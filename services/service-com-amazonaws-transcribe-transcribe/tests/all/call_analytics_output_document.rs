// SPDX-License-Identifier: CC0-1.0

//! The output document a finished CALL ANALYTICS job serves at the location it reports,
//! end to end over the wire: a start, `GetCallAnalyticsJob` polled to `COMPLETED`, then a
//! plain object-store GET of every location that read reported.
//!
//! THE RULE THESE ROWS ASSERT: a job family's reported output location serves the
//! document of ITS OWN family, in the schema that family's consumers read — so a Call
//! Analytics job's location serves the Call Analytics output document, whose top level
//! names the job it is the output of (`JobName`), the status that job finished in
//! (`JobStatus`), the account that ran it, the language the service identified for the
//! call, the `ChannelDefinitions` the job was started with, and the per-turn `Transcript`
//! with the `ConversationCharacteristics` and `Categories` an analysis fills in, every one
//! of them PRESENT and empty because nothing listened to the call. It is NOT the batch
//! transcription envelope (lowercase `jobName` with a `results` object), which is the
//! document of another family: a consumer that collects several jobs' outputs from one
//! prefix attributes each document to its own job through the member its own family spells
//! that in.
//!
//! The Smithy model describes only the LOCATION — `OutputLocation` on the start and
//! `Transcript$TranscriptFileUri` on the finished job (`smithy_query(query="operation",
//! operation="StartCallAnalyticsJob")`, `smithy_query(query="doc", shape="Transcript",
//! member="TranscriptFileUri")`) — so the document's members are the family's published
//! output schema rather than a modelled shape.
//!
//! The rows differ along what the rule generalises over: where the start directed the
//! output (none at all, so the service-managed location answers; an `OutputLocation`
//! naming a folder; one naming the output file itself), how many locations the job
//! therefore reports (redaction asks for a second document beside the first), which
//! channel definitions the job was started with (each participant on its own channel, the
//! participants swapped, and definitions naming no participant at all — the member is
//! optional), and which language identification was narrowed to. Every row asserts the
//! whole document, so no member of the schema may go missing on any of them.
//!
//! The emulator, the staged media and the raw object-store request are the
//! media-resolution suite's harness (`crate::media_object_resolution`), and the start, the
//! poll and the reported-location reading are the job-output suite's
//! (`crate::job_output_objects`), reused rather than stood up a second time.

use serde_json::{json, Value};

use crate::job_output_objects::{
    finished_job, given_output_buckets, object_path, start_request, Family, Row, OUTPUT_BUCKET,
};
use crate::media_object_resolution::{call, emulator, given_staged_media, s3};

/// One row: a Call Analytics start, and what the document every location it reports must
/// carry.
struct Case {
    /// What this row varies, named in every assertion it fails.
    case: &'static str,
    name: &'static str,
    /// The members merged into the smallest valid start request of this family.
    asked: fn() -> Value,
    /// The buckets the row's start names, which the CALLER creates before starting the
    /// job, exactly as the real service requires.
    buckets: &'static [&'static str],
    /// How many output locations the finished job reports, so a row cannot pass by
    /// reporting none.
    locations: usize,
    /// The `ChannelDefinitions` the document must report: the ones the start named, in the
    /// order it named them.
    channels: fn() -> Value,
    /// The `LanguageCode` the document must report — the language the job identified,
    /// which `LanguageOptions` narrows ("you can specify two or more language codes that
    /// represent the languages you think may be present in your media",
    /// `smithy_query(query="shape", shape="CallAnalyticsJobSettings")`).
    language: &'static str,
}

/// The language a job identifies over media that evidences none and a request that
/// narrowed identification to nothing.
const IDENTIFIED_BY_DEFAULT: &str = "en-US";

/// A `LanguageCode` other than [`IDENTIFIED_BY_DEFAULT`], from the modelled enum
/// (`smithy_query(query="shape", shape="LanguageCode")`), used to narrow identification on
/// the row that varies the language.
const NARROWED_LANGUAGE: &str = "de-DE";

/// Both participants the model publishes (`smithy_query(query="shape",
/// shape="ParticipantRole")`: AGENT | CUSTOMER), each on its own channel — `ChannelId` is
/// `@range(min: 0, max: 1)`.
fn agent_first() -> Value {
    json!([
        {"ChannelId": 0, "ParticipantRole": "AGENT"},
        {"ChannelId": 1, "ParticipantRole": "CUSTOMER"},
    ])
}

/// The same two participants on the opposite channels.
fn customer_first() -> Value {
    json!([
        {"ChannelId": 0, "ParticipantRole": "CUSTOMER"},
        {"ChannelId": 1, "ParticipantRole": "AGENT"},
    ])
}

/// Definitions naming no participant: "Omitting this parameter is equivalent to
/// specifying both participants" (`smithy_query(query="shape", shape="ChannelDefinition")`),
/// so the member is simply absent from each definition.
fn unnamed_roles() -> Value {
    json!([{"ChannelId": 0}, {"ChannelId": 1}])
}

/// The rows.
fn cases() -> Vec<Case> {
    vec![
        Case {
            case: "a job that named no output location and no channel definitions",
            name: "document-service-managed",
            asked: || json!({}),
            buckets: &[],
            locations: 1,
            // A job started with no definitions has none invented for it, and the member
            // is still there to be walked.
            channels: || json!([]),
            language: IDENTIFIED_BY_DEFAULT,
        },
        Case {
            case: "a job whose OutputLocation names a folder, each participant on its own \
                   channel",
            name: "document-folder",
            asked: || {
                json!({
                    "OutputLocation": format!("s3://{OUTPUT_BUCKET}/document-calls/"),
                    "ChannelDefinitions": agent_first(),
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
            channels: agent_first,
            language: IDENTIFIED_BY_DEFAULT,
        },
        Case {
            case: "a job whose OutputLocation names the output file, the participants on \
                   the opposite channels",
            name: "document-named-file",
            asked: || {
                json!({
                    "OutputLocation":
                        format!("s3://{OUTPUT_BUCKET}/document-calls/chosen-call.json"),
                    "ChannelDefinitions": customer_first(),
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
            channels: customer_first,
            language: IDENTIFIED_BY_DEFAULT,
        },
        Case {
            case: "a job whose channel definitions name no participant",
            name: "document-unnamed-roles",
            asked: || {
                json!({
                    "OutputLocation": format!("s3://{OUTPUT_BUCKET}/document-unnamed/"),
                    "ChannelDefinitions": unnamed_roles(),
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
            channels: unnamed_roles,
            language: IDENTIFIED_BY_DEFAULT,
        },
        Case {
            case: "a job asking for the redacted document beside the unredacted one",
            name: "document-redacted",
            asked: || {
                json!({
                    "OutputLocation": format!("s3://{OUTPUT_BUCKET}/document-redacted/"),
                    "ChannelDefinitions": agent_first(),
                    "Settings": {
                        "ContentRedaction": {
                            "RedactionType": "PII",
                            "RedactionOutput": "redacted_and_unredacted",
                        },
                    },
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 2,
            channels: agent_first,
            language: IDENTIFIED_BY_DEFAULT,
        },
        Case {
            case: "a job whose LanguageOptions narrow what identification may answer with",
            name: "document-narrowed-language",
            asked: || {
                json!({
                    "OutputLocation": format!("s3://{OUTPUT_BUCKET}/document-language/"),
                    "Settings": {"LanguageOptions": [NARROWED_LANGUAGE, IDENTIFIED_BY_DEFAULT]},
                })
            },
            buckets: &[OUTPUT_BUCKET],
            locations: 1,
            channels: || json!([]),
            language: NARROWED_LANGUAGE,
        },
    ]
}

/// The row as the shared harness's own `Row`, so the start, the poll and the reported
/// locations are the ones the job-output suite already spells.
fn row(case: &Case) -> Row {
    Row {
        case: case.case,
        family: Family::CallAnalytics,
        name: case.name,
        output: case.asked,
        buckets: case.buckets,
        locations: case.locations,
    }
}

/// Assert the Call Analytics output document `document`, fetched from `path`, is the one
/// `case` describes.
fn assert_call_analytics_document(case: &Case, path: &str, document: &Value) {
    let what = case.case;
    assert_eq!(
        document["JobName"].as_str(),
        Some(case.name),
        "case {what:?}: the document at {path} names the job it is the output of, got \
         {document:?}"
    );
    assert_eq!(
        document["JobStatus"].as_str(),
        Some("COMPLETED"),
        "case {what:?}: the document at {path} reports the status the job finished in, got \
         {document:?}"
    );
    assert_eq!(
        document["AccountId"].as_str(),
        Some(engine::emulator_account_id()),
        "case {what:?}: the document at {path} names the account that ran the job, got \
         {document:?}"
    );
    assert_eq!(
        document["LanguageCode"].as_str(),
        Some(case.language),
        "case {what:?}: the document at {path} reports the language the service identified, \
         got {document:?}"
    );
    assert_eq!(
        document["Transcript"],
        json!([]),
        "case {what:?}: no call was transcribed, so the document at {path} holds no turn — \
         and the member is there to be walked, got {document:?}"
    );
    assert_eq!(
        document["ChannelDefinitions"],
        (case.channels)(),
        "case {what:?}: the document at {path} reports the channel definitions the job was \
         started with, got {document:?}"
    );
    assert_eq!(
        document["Categories"]["MatchedCategories"],
        json!([]),
        "case {what:?}: nothing evaluates a category against a call, so the document at \
         {path} matched none, got {document:?}"
    );
    assert_eq!(
        document["Categories"]["MatchedDetails"],
        json!({}),
        "case {what:?}: a document that matched no category details none, got {document:?}"
    );

    // What the analysis measured ACROSS the conversation: the time nobody talked, the
    // interruptions, how long the call ran, the sentiment and the per-participant talk
    // speed and talk time. Nothing listened to the call, so each is the measurement of a
    // conversation with no turn in it — present, and empty or zero.
    let characteristics = &document["ConversationCharacteristics"];
    for (member, expected) in [
        ("NonTalkTime", json!({"Instances": [], "TotalTimeMillis": 0})),
        (
            "Interruptions",
            json!({"InterruptionsByInterrupter": {}, "TotalCount": 0, "TotalTimeMillis": 0}),
        ),
        ("TotalConversationDurationMillis", json!(0)),
        (
            "Sentiment",
            json!({"OverallSentiment": {}, "SentimentByPeriod": {}}),
        ),
        ("TalkSpeed", json!({"DetailsByParticipant": {}})),
        (
            "TalkTime",
            json!({"DetailsByParticipant": {}, "TotalTimeMillis": 0}),
        ),
    ] {
        assert_eq!(
            characteristics[member], expected,
            "case {what:?}: ConversationCharacteristics.{member} of the document at {path} \
             must be present and empty, expected {expected:?}, got {:?}",
            characteristics[member]
        );
    }

    // It is this family's document and not another's: the batch transcription envelope's
    // own members are absent entirely.
    for member in ["jobName", "status", "results"] {
        assert!(
            document.get(member).is_none(),
            "case {what:?}: the document at {path} is the Call Analytics schema, so it \
             carries no {member:?} of the batch transcription envelope, got {document:?}"
        );
    }
}

/// Every location a finished Call Analytics job reports serves this family's own output
/// document, naming the job that produced it.
#[tokio::test]
async fn every_reported_location_serves_the_call_analytics_output_document() {
    let router = emulator();
    given_staged_media(&router).await;

    for case in &cases() {
        let row = row(case);
        given_output_buckets(&router, &row).await;
        call(&router, row.family.start(), start_request(&row))
            .await
            .ok(case.case);
        let job = finished_job(&router, &row).await;

        // The document reports what the JOB reports: one determination, read back at the
        // location the same read named.
        assert_eq!(
            job["LanguageCode"].as_str(),
            Some(case.language),
            "case {:?}: the finished job reports the language it identified, got {job:?}",
            case.case
        );

        let locations = row.family.reported_locations(&job);
        assert_eq!(
            locations.len(),
            case.locations,
            "case {:?}: expected {} reported output location(s), got {locations:?}",
            case.case,
            case.locations
        );
        for location in &locations {
            let path = object_path(case.case, location);
            let (status, body) = s3(&router, "GET", &path, &[]).await;
            assert_eq!(
                status, 200,
                "case {:?}: the reported location {location:?} must serve its document, got \
                 HTTP {status} with body {:?}",
                case.case,
                String::from_utf8_lossy(&body)
            );
            let text = String::from_utf8_lossy(&body).to_string();
            let document: Value = serde_json::from_str(&text).unwrap_or_else(|error| {
                panic!(
                    "case {:?}: the document at {path} is JSON ({error}), got {text:?}",
                    case.case
                )
            });
            assert_call_analytics_document(case, &path, &document);
        }
    }
}

/// The document is the FAMILY's: a Call Analytics job and a batch transcription job
/// started side by side into the same folder each serve their own family's schema, so a
/// consumer reading one prefix tells the two apart and attributes each document to its own
/// job.
#[tokio::test]
async fn each_family_serves_its_own_document_schema() {
    let router = emulator();
    given_staged_media(&router).await;

    let analytics = Row {
        case: "the Call Analytics job",
        family: Family::CallAnalytics,
        name: "schema-analytics",
        output: || json!({"OutputLocation": format!("s3://{OUTPUT_BUCKET}/schema/")}),
        buckets: &[OUTPUT_BUCKET],
        locations: 1,
    };
    let transcription = Row {
        case: "the batch transcription job beside it",
        family: Family::Transcription,
        name: "schema-transcription",
        output: || json!({"OutputBucketName": OUTPUT_BUCKET, "OutputKey": "schema/"}),
        buckets: &[OUTPUT_BUCKET],
        locations: 1,
    };

    let mut served = Vec::new();
    for row in [&analytics, &transcription] {
        given_output_buckets(&router, row).await;
        call(&router, row.family.start(), start_request(row))
            .await
            .ok(row.case);
        let job = finished_job(&router, row).await;
        let locations = row.family.reported_locations(&job);
        assert_eq!(
            locations.len(),
            row.locations,
            "case {:?}: expected one reported output location, got {locations:?}",
            row.case
        );
        let path = object_path(row.case, &locations[0]);
        let (status, body) = s3(&router, "GET", &path, &[]).await;
        assert_eq!(
            status, 200,
            "case {:?}: the reported location must serve its document, got HTTP {status}",
            row.case
        );
        let document: Value = serde_json::from_slice(body.as_ref()).unwrap_or_else(|error| {
            panic!(
                "case {:?}: the document at {path} is JSON ({error}), got {:?}",
                row.case,
                String::from_utf8_lossy(&body)
            )
        });
        served.push((row.case, row.name, document));
    }

    let (case, name, analytics_document) = &served[0];
    assert_eq!(
        analytics_document["JobName"].as_str(),
        Some(*name),
        "case {case:?}: the Call Analytics document names its own job under JobName, got \
         {analytics_document:?}"
    );
    let (case, name, transcription_document) = &served[1];
    assert_eq!(
        transcription_document["jobName"].as_str(),
        Some(*name),
        "case {case:?}: the batch transcription document still names its own job under \
         jobName, got {transcription_document:?}"
    );
    assert!(
        transcription_document["results"]["transcripts"][0]["transcript"].is_string(),
        "case {case:?}: the batch transcription document still carries its results \
         envelope, got {transcription_document:?}"
    );
}
