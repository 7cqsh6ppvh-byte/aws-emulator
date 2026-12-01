// SPDX-License-Identifier: CC0-1.0

//! Three rules of the synthesis path that a caller reads off the output itself: WHERE a
//! completed task's object is keyed, WHAT a request is billed for, and what an `ssml`
//! speech mark reports.
//!
//! RULE (output key): a completed task writes exactly ONE object, keyed
//! `<OutputS3KeyPrefix>.<TaskId>.<suffix>` — the prefix the request asked for, the id the
//! service minted and the suffix of the requested `OutputFormat`, each part separated from
//! the next by a `.` — and a request naming no prefix has no part in front of the id, so
//! its object is keyed `<TaskId>.<suffix>`. The task's own `OutputUri` addresses that very
//! key.
//!
//! RULE (billing): what a request is billed for is what is SPOKEN, so the whitespace at
//! the edges of a plain text is not billable: `RequestCharacters` is the length of the
//! submitted text with that whitespace removed, on both synthesis paths, and for `ssml`
//! input it stays the document's text content. (`crate::speech_synthesis_stream` is the
//! suite for a stream, where an event's text is a PIECE of one utterance rather than a
//! whole submitted text.)
//!
//! RULE (ssml marks): an `ssml` speech mark covers the `<mark/>` element it was left by,
//! so it reports that element's byte offsets in `Text` beside its name — `start` is where
//! the element begins and `end` is where it ends.
//!
//! Each rule is checked over a TABLE rather than one request: the key rows differ along
//! the prefix (none, a bare one, a folder-like one, a deep one, one already carrying a
//! `.`) and the output format; the billing rows along where the whitespace sits and what
//! it is; the mark rows along where the element sits in the document, how many there are,
//! and whether multi-byte text precedes it.

use std::time::Duration;

use bytes::Bytes;
use serde_json::Value;

use crate::lexicons_and_speech::{header, json, Polly};
use crate::speech_synthesis_task_creation::output_key;
use crate::support::get_task;

/// The Region the rows are signed for.
const REGION: &str = "us-east-1";

/// How long a row waits for a started task to reach its terminal status, and how often it
/// looks. The wait is on the CONDITION, with a deadline generous enough for a loaded
/// machine.
const TERMINAL_WAIT: Duration = Duration::from_secs(30);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// One output-key row: what it is about, the prefix the request names, the format it asks
/// for, the mark types `json` output carries, and the suffix that format's object takes.
struct KeyRow {
    case: &'static str,
    key_prefix: Option<&'static str>,
    output_format: &'static str,
    marks: &'static [&'static str],
    suffix: &'static str,
}

/// The key rows: the two recorded prefixes and three more spellings of one, across the
/// formats whose objects take different suffixes.
fn key_rows() -> Vec<KeyRow> {
    vec![
        KeyRow {
            case: "no prefix at all, so no part in front of the id",
            key_prefix: None,
            output_format: "mp3",
            marks: &[],
            suffix: "mp3",
        },
        KeyRow {
            case: "a folder-like prefix, as the recording spells one",
            key_prefix: Some("narration-drafts/"),
            output_format: "mp3",
            marks: &[],
            suffix: "mp3",
        },
        KeyRow {
            case: "a bare prefix, which is a key prefix and not a folder",
            key_prefix: Some("ssml-audio"),
            output_format: "mp3",
            marks: &[],
            suffix: "mp3",
        },
        KeyRow {
            case: "a deep prefix",
            key_prefix: Some("deep/nested/path/"),
            output_format: "pcm",
            marks: &[],
            suffix: "pcm",
        },
        KeyRow {
            case: "a prefix already carrying a separator",
            key_prefix: Some("takes.one"),
            output_format: "ogg_vorbis",
            marks: &[],
            suffix: "ogg",
        },
        KeyRow {
            case: "speech marks, whose object is a mark stream",
            key_prefix: Some("marks"),
            output_format: "json",
            marks: &["word"],
            suffix: "marks",
        },
    ]
}

/// The bucket one key row writes into. One per row, so the row's own listing holds its one
/// object whatever prefix it asked for; the spelling satisfies `OutputS3BucketName`'s
/// modelled pattern.
fn bucket_for(index: usize) -> String {
    format!("polly-task-key-{index}")
}

/// The start request one key row makes.
fn key_request(row: &KeyRow, bucket: &str) -> Value {
    let mut body = serde_json::json!({
        "Text": "A short note read aloud into the archive.",
        "VoiceId": "Matthew",
        "Engine": "standard",
        "OutputFormat": row.output_format,
        "OutputS3BucketName": bucket,
    });
    if let Some(prefix) = row.key_prefix {
        body["OutputS3KeyPrefix"] = Value::from(prefix);
    }
    if !row.marks.is_empty() {
        body["SpeechMarkTypes"] = Value::from(row.marks.to_vec());
    }
    body
}

/// Start one task, which must be accepted, and answer the `SynthesisTask` it reported.
async fn start(polly: &Polly, case: &str, body: &Value) -> Value {
    let response: http::Response<Bytes> = polly
        .call_in_region(REGION, "POST", "/v1/synthesisTasks", &body.to_string())
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case {case:?}: the task must be created, got {} {:?}",
        response.status(),
        String::from_utf8_lossy(response.body())
    );
    json(&response)["SynthesisTask"].clone()
}

/// Poll until `task_id` reaches a terminal status, and answer what it then reports.
async fn awaited_terminal(polly: &Polly, case: &str, task_id: &str) -> Value {
    let looks = TERMINAL_WAIT.as_millis() / LOOK_INTERVAL.as_millis();
    let mut last = Value::Null;
    for _ in 0..looks {
        let read = get_task(polly, task_id).await;
        last = json(&read)["SynthesisTask"].clone();
        match last["TaskStatus"].as_str() {
            Some("completed" | "failed") => return last,
            _ => tokio::time::sleep(LOOK_INTERVAL).await,
        }
    }
    panic!("case {case:?}: the task never reached a terminal status, last report {last}")
}

/// RULE (output key): the one object a completed task leaves behind is keyed
/// `<prefix>.<task id>.<suffix>`, and the location the task announces addresses it.
#[tokio::test]
async fn a_completed_task_keys_its_object_prefix_then_id_then_suffix() {
    let polly = Polly::with_s3();
    for (index, row) in key_rows().into_iter().enumerate() {
        let case = row.case;
        let bucket = bucket_for(index);
        let bucket = bucket.as_str();
        let s3 = polly.s3(REGION);
        s3.create_bucket()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the bucket must be created: {error}"));

        let started = start(&polly, case, &key_request(&row, bucket)).await;
        let task_id = started["TaskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no TaskId in {started}"))
            .to_string();
        let expected_key = output_key(row.key_prefix.unwrap_or_default(), &task_id, row.suffix);

        // The announced location addresses that key, path-style under the bucket, from the
        // moment the task is created.
        let announced = started["OutputUri"].as_str().unwrap_or_default().to_string();
        assert!(
            announced.ends_with(&format!("/{bucket}/{expected_key}")),
            "case {case:?}: the announced location must address {expected_key:?} in \
             {bucket:?}, got {announced:?}"
        );

        let terminal = awaited_terminal(&polly, case, &task_id).await;
        assert_eq!(
            terminal["TaskStatus"].as_str(),
            Some("completed"),
            "case {case:?}: a task whose bucket exists must complete, got {terminal}"
        );
        assert_eq!(
            terminal["OutputUri"].as_str(),
            Some(announced.as_str()),
            "case {case:?}: the completed task reports the location it announced, got \
             {terminal}"
        );

        // ... and the object is there, under that key and no other: exactly one object in
        // the whole bucket, keyed as the rule spells it.
        let listed = s3
            .list_objects_v2()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the bucket must list: {error}"));
        let keys: Vec<&str> = listed
            .contents()
            .iter()
            .filter_map(::aws_sdk_s3::types::Object::key)
            .collect();
        assert_eq!(
            keys,
            vec![expected_key.as_str()],
            "case {case:?}: the bucket must hold exactly the object the key rule names"
        );
    }
}

/// RULE (billing): the billed characters of a submitted plain text are its characters
/// with the whitespace at its edges removed, and the two synthesis paths bill one text
/// alike; `ssml` input is billed for its text content, which the markup contributes
/// nothing to.
#[tokio::test]
async fn billed_characters_leave_out_the_whitespace_at_a_texts_edges() {
    let polly = Polly::new();
    // (case, Text, TextType, the characters it bills)
    let rows: [(&str, &str, &str, i64); 9] = [
        ("no edge whitespace at all", "Nothing to trim here", "text", 20),
        (
            "one trailing space, as the recording carries it",
            "Counting begins in one event, ",
            "text",
            29,
        ),
        (
            "another recorded text with a trailing space",
            "continues in a second one, ",
            "text",
            26,
        ),
        ("a leading space", " and one in front", "text", 16),
        ("both edges", "  room on both sides  ", "text", 18),
        ("a tab and a newline at the edges", "\tmixed blanks\n", "text", 12),
        ("nothing but whitespace", "   ", "text", 0),
        (
            "a multi-byte character beside the edges",
            " caf\u{e9} au lait ",
            "text",
            12,
        ),
        (
            "an ssml document, billed for its text content",
            "<speak>Hi <prosody rate=\"slow\">there</prosody>.</speak>",
            "ssml",
            9,
        ),
    ];

    for (case, text, text_type, billed) in rows {
        // The synchronous path reports the count in its own header.
        let spoken = polly
            .synthesize(&serde_json::json!({
                "Text": text,
                "TextType": text_type,
                "VoiceId": "Ruth",
                "Engine": "generative",
                "OutputFormat": "pcm",
            }))
            .await;
        assert_eq!(
            spoken.status().as_u16(),
            200,
            "case {case:?}: SynthesizeSpeech must serve it, got {} {:?}",
            spoken.status(),
            String::from_utf8_lossy(spoken.body())
        );
        let reported = header(&spoken, "x-amzn-RequestCharacters");
        assert_eq!(
            reported,
            billed.to_string(),
            "case {case:?}: SynthesizeSpeech must bill {billed} for {text:?}, got {reported:?}"
        );

        // ... and the asynchronous path records the same count on the task, because the
        // rule is a property of the request rather than of the operation serving it.
        let started = start(
            &polly,
            case,
            &serde_json::json!({
                "Text": text,
                "TextType": text_type,
                "VoiceId": "Ruth",
                "Engine": "generative",
                "OutputFormat": "mp3",
                "OutputS3BucketName": "polly-billing-rows",
            }),
        )
        .await;
        assert_eq!(
            started["RequestCharacters"].as_i64(),
            Some(billed),
            "case {case:?}: the task must bill {billed} for {text:?}, got {started}"
        );
    }
}

/// RULE (ssml marks): an `ssml` mark reports the name of the `<mark/>` element it was left
/// by and the byte offsets of that element in `Text`.
#[tokio::test]
async fn an_ssml_mark_reports_the_offsets_of_its_mark_element() {
    let polly = Polly::new();
    // (case, Text, the mark names it must report, in order)
    let rows: [(&str, &str, &[&str]); 5] = [
        (
            "a mark between two runs of text, as the recording spells it",
            "<speak>The bell rang twice before <mark name=\"turnpoint\"/>the doors \
             opened.</speak>",
            &["turnpoint"],
        ),
        (
            "a mark at the very start of the document",
            "<speak><mark name=\"opening\"/>Straight into it.</speak>",
            &["opening"],
        ),
        (
            "a mark at the very end of the document",
            "<speak>And that is all.<mark name=\"closing\"/></speak>",
            &["closing"],
        ),
        (
            "two marks, each covering its own element",
            "<speak><mark name=\"first\"/>one <mark name=\"second\"/>two</speak>",
            &["first", "second"],
        ),
        (
            "multi-byte text in front of the mark, whose offsets are BYTES",
            "<speak>caf\u{e9} cr\u{e8}me <mark name=\"after\"/>and then.</speak>",
            &["after"],
        ),
    ];

    for (case, text, names) in rows {
        let response = polly
            .synthesize(&serde_json::json!({
                "Text": text,
                "TextType": "ssml",
                "SpeechMarkTypes": ["ssml"],
                "VoiceId": "Joanna",
                "OutputFormat": "json",
            }))
            .await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: the mark stream must be served, got {} {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let body = String::from_utf8(response.body().to_vec())
            .unwrap_or_else(|error| panic!("case {case:?}: the stream must be UTF-8: {error}"));
        let marks: Vec<Value> = body
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|error| panic!("case {case:?}: each line is JSON: {error}"))
            })
            .collect();

        // What each mark must report: its name, and the byte span of the element that left
        // it — found in the request's own text, so the expectation is computed from the
        // input rather than copied from a run.
        let mut searched_from = 0usize;
        let expected: Vec<(String, u64, u64)> = names
            .iter()
            .map(|name| {
                let element = format!("<mark name=\"{name}\"/>");
                let start = searched_from
                    + text[searched_from..]
                        .find(&element)
                        .unwrap_or_else(|| panic!("case {case:?}: {element:?} is in the text"));
                searched_from = start + element.len();
                (
                    (*name).to_string(),
                    start as u64,
                    (start + element.len()) as u64,
                )
            })
            .collect();

        let seen: Vec<(String, u64, u64)> = marks
            .iter()
            .map(|mark| {
                assert_eq!(
                    mark["type"].as_str(),
                    Some("ssml"),
                    "case {case:?}: the stream carries the mark type the request asked for, \
                     got {mark}"
                );
                assert!(
                    mark["time"].as_u64().is_some(),
                    "case {case:?}: every mark reports its time, got {mark}"
                );
                (
                    mark["value"].as_str().unwrap_or_default().to_string(),
                    mark["start"].as_u64().unwrap_or_else(|| {
                        panic!("case {case:?}: an ssml mark reports its start, got {mark}")
                    }),
                    mark["end"].as_u64().unwrap_or_else(|| {
                        panic!("case {case:?}: an ssml mark reports its end, got {mark}")
                    }),
                )
            })
            .collect();
        assert_eq!(
            seen, expected,
            "case {case:?}: wrong marks for {text:?}, got {marks:?}"
        );
    }
}
