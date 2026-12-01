// SPDX-License-Identifier: CC0-1.0

//! What a `LanguageCode` a request names may BE — the member's whole accepted domain.
//!
//! RULE: the value set a refusal STATES is what the service publishes, not what the
//! member accepts: a `LanguageCode` naming a language this service SPEAKS is accepted in
//! any region spelling of that language — including a code neither the model's enum nor
//! the stated set lists — and is kept on the resource it was sent to, while a value that
//! names no language the service speaks is refused with HTTP 400 `ValidationException`
//! stating the published set. So the set drives the message and the language drives
//! acceptance.
//!
//! Each test checks the rule over a TABLE spanning what it generalises over: the language,
//! the region spelling (one the enum declares and one it does not), a code with no region
//! at all, and the forms that name no language (an unassigned primary subtag, the wrong
//! separator, the wrong case, a language name, a primary subtag alone, a three-letter
//! region) — each driven through every operation that takes the member, in each binding
//! the model gives it: a body member of the two synthesis operations and the
//! `@httpQuery` member of the voice catalog.
//!
//! The parent suite (`crate::stated_enum_value_set`, which declares this one) is the suite
//! for the SET a refusal states; this one is the suite for the domain that set does not
//! bound.

use std::time::Duration;

use bytes::Bytes;
use service_com_amazonaws_polly_parrot_v1::ops::types::LANGUAGE_CODE_VALUES;
use service_com_amazonaws_polly_parrot_v1::service::validation::STATED_LANGUAGE_CODE_VALUES;

use crate::lexicons_and_speech::{error_code, json, Polly};
use crate::support::get_task;
use crate::synthesis_tasks::list_ids;

/// The Region the rows are signed for.
const REGION: &str = "us-east-1";

/// The bucket a started task writes its output to.
const OUTPUT_BUCKET: &str = "polly-language-domain";

/// How long a row waits for a started task to reach its terminal status, and how often it
/// looks. The wait is on the CONDITION, with a deadline generous enough for a loaded
/// machine.
const TERMINAL_WAIT: Duration = Duration::from_secs(30);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// Language codes this service ACCEPTS, each with what the row is about.
///
/// The first row is the recorded one: `en-CA` is no value of the model's `LanguageCode`
/// enum and of no stated set, and Amazon Polly accepts it, keeps it on the task it starts
/// and completes that task (recorded trace
/// `polly.start-speech-synthesis-task-unlisted-language-code-rejected`). The rest widen
/// along the same rule: another region of the same language, other languages the service
/// speaks in regions its enum does not declare, a code the enum does declare, one the
/// enum declares and the stated set omits, and a language whose code carries no region at
/// all.
const ACCEPTED: &[(&str, &str)] = &[
    ("a region of a spoken language the enum omits", "en-CA"),
    ("another region of the same language", "en-PH"),
    ("a three-letter primary subtag with another region", "yue-HK"),
    ("a European language in a region the enum omits", "fr-CH"),
    ("a declared code", "ja-JP"),
    ("a declared code the stated set omits", "en-SG"),
    ("a language whose code names no region", "arb"),
];

/// Values that name no language this service speaks, each with what the row is about.
///
/// A value whose primary subtag is no language the service speaks is refused — which is
/// the recorded refusal (`xx-XX`) — and so is anything that is not a language with a
/// two-letter region behind it.
const REFUSED: &[(&str, &str)] = &[
    ("an unassigned primary subtag", "xx-XX"),
    ("another unassigned primary subtag", "zz-ZZ"),
    ("a spoken language with the wrong separator", "en_CA"),
    ("a spoken language in the wrong case", "EN-CA"),
    ("a lower-case region", "en-ca"),
    ("a three-letter region", "en-CAN"),
    ("a one-letter region", "en-C"),
    ("a language name rather than a code", "canadian"),
    ("a primary subtag alone", "en"),
    ("a declared code with a suffix", "en-US-x"),
];

/// The sentence a refusal of `value` carries: the one clause the boundary walk words for
/// an enumerated member, naming the member as it names members, the value the request
/// sent, and the set this service publishes.
fn refusal_message(value: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at 'languageCode' failed to satisfy \
         constraint: Member must satisfy enum value set: [{}]",
        STATED_LANGUAGE_CODE_VALUES.join(", ")
    )
}

/// A `SynthesizeSpeech` body naming `language`.
fn speech_request(language: &str) -> serde_json::Value {
    serde_json::json!({
        "Text": "A short sentence read aloud.",
        "VoiceId": "Joanna",
        "OutputFormat": "pcm",
        "LanguageCode": language,
    })
}

/// A `StartSpeechSynthesisTask` body naming `language`, writing into `bucket`.
fn task_request(language: &str, bucket: &str) -> serde_json::Value {
    serde_json::json!({
        "Text": "A short sentence read aloud whatever language code the task names.",
        "VoiceId": "Joanna",
        "OutputFormat": "mp3",
        "OutputS3BucketName": bucket,
        "OutputS3KeyPrefix": "lang",
        "LanguageCode": language,
    })
}

/// Start one task and answer the response, whatever it was.
async fn start(polly: &Polly, body: &serde_json::Value) -> http::Response<Bytes> {
    polly
        .call_in_region(REGION, "POST", "/v1/synthesisTasks", &body.to_string())
        .await
}

/// RULE: a language the service speaks is accepted in any region spelling, by every
/// operation that takes the member — the enum the model declares bounds the MESSAGE of a
/// refusal, not the values a request may name.
#[tokio::test]
async fn a_spoken_language_is_accepted_in_any_region_spelling() {
    // The premise the rule rests on, pinned so a model refresh that declares the recorded
    // value cannot make this suite vacuous.
    assert!(
        !LANGUAGE_CODE_VALUES.contains(&"en-CA") && !STATED_LANGUAGE_CODE_VALUES.contains(&"en-CA"),
        "the recorded accepted value must be one neither set lists"
    );

    let polly = Polly::new();
    for (case, language) in ACCEPTED {
        let spoken = polly.synthesize(&speech_request(language)).await;
        assert_eq!(
            spoken.status().as_u16(),
            200,
            "case {case:?} ({language:?}): SynthesizeSpeech must serve it, got {} {:?}",
            spoken.status(),
            String::from_utf8_lossy(spoken.body())
        );

        let listed = polly
            .call("GET", &format!("/v1/voices?LanguageCode={language}"), "")
            .await;
        assert_eq!(
            listed.status().as_u16(),
            200,
            "case {case:?} ({language:?}): the catalog must answer the filter, got {} {:?}",
            listed.status(),
            String::from_utf8_lossy(listed.body())
        );
        assert!(
            json(&listed)["Voices"].is_array(),
            "case {case:?} ({language:?}): the filter answers a list of the voices that \
             speak it, got {:?}",
            json(&listed)
        );

        let started = start(&polly, &task_request(language, OUTPUT_BUCKET)).await;
        assert_eq!(
            started.status().as_u16(),
            200,
            "case {case:?} ({language:?}): the task must be created, got {} {:?}",
            started.status(),
            String::from_utf8_lossy(started.body())
        );
        // ... and the task KEEPS the code as it was sent: the member is recorded, not
        // narrowed to the enum.
        let reported = json(&started)["SynthesisTask"].clone();
        assert_eq!(
            reported["LanguageCode"].as_str(),
            Some(*language),
            "case {case:?}: the task must report the language it was started with, got \
             {reported}"
        );
        let task_id = reported["TaskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no TaskId in {reported}"))
            .to_string();
        let read = get_task(&polly, &task_id).await;
        assert_eq!(
            json(&read)["SynthesisTask"]["LanguageCode"].as_str(),
            Some(*language),
            "case {case:?}: the task read must report the same language, got {:?}",
            json(&read)
        );
    }
}

/// RULE: a task started with such a language completes, like any other — the accepted
/// code reaches the synthesis the clock owes rather than only the record.
#[tokio::test]
async fn a_task_naming_an_unlisted_region_completes_and_keeps_its_language() {
    let polly = Polly::with_s3();
    polly
        .s3(REGION)
        .create_bucket()
        .bucket(OUTPUT_BUCKET)
        .send()
        .await
        .expect("the output bucket must be created");

    // The recorded value, and one more region of another spoken language beside it.
    for (case, language) in [("the recorded value", "en-CA"), ("another region", "de-LU")] {
        let started = start(&polly, &task_request(language, OUTPUT_BUCKET)).await;
        assert_eq!(
            started.status().as_u16(),
            200,
            "case {case:?}: the task must be created, got {} {:?}",
            started.status(),
            String::from_utf8_lossy(started.body())
        );
        let task_id = json(&started)["SynthesisTask"]["TaskId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no TaskId in {:?}", json(&started)))
            .to_string();

        let looks = TERMINAL_WAIT.as_millis() / LOOK_INTERVAL.as_millis();
        let mut last = serde_json::Value::Null;
        for _ in 0..looks {
            let read = get_task(&polly, &task_id).await;
            last = json(&read)["SynthesisTask"].clone();
            if last["TaskStatus"].as_str() == Some("completed") {
                break;
            }
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
        assert_eq!(
            last["TaskStatus"].as_str(),
            Some("completed"),
            "case {case:?}: the task must complete, last report {last}"
        );
        assert_eq!(
            last["LanguageCode"].as_str(),
            Some(language),
            "case {case:?}: a completed task still reports the language it named, got {last}"
        );
    }
}

/// RULE: a value naming no language the service speaks is refused with HTTP 400
/// `ValidationException` stating the published set — in the same sentence whichever
/// operation and whichever binding carried it — and the refused start call records no
/// task.
#[tokio::test]
async fn a_value_naming_no_spoken_language_is_refused_with_the_published_set() {
    let polly = Polly::new();
    for (case, value) in REFUSED {
        // Three carriers: a body member of each synthesis operation, and the catalog's
        // own query member.
        let calls: [(&str, http::Response<Bytes>); 3] = [
            (
                "SynthesizeSpeech body",
                polly.synthesize(&speech_request(value)).await,
            ),
            (
                "StartSpeechSynthesisTask body",
                start(&polly, &task_request(value, OUTPUT_BUCKET)).await,
            ),
            (
                "DescribeVoices query",
                polly
                    .call("GET", &format!("/v1/voices?LanguageCode={value}"), "")
                    .await,
            ),
        ];
        for (binding, response) in calls {
            let case = format!("{binding}: {case} ({value:?})");
            assert_eq!(
                (response.status().as_u16(), error_code(&response)),
                (400, "ValidationException".to_string()),
                "case {case:?}: expected a refused request, got {} {:?}",
                response.status(),
                String::from_utf8_lossy(response.body())
            );
            let message = json(&response)["message"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert_eq!(
                message,
                refusal_message(value),
                "case {case:?}: wrong refusal sentence, got {message:?}"
            );
        }
    }

    // Nothing was recorded for any of those refused start calls.
    let held = list_ids(&polly, "").await;
    assert!(
        held.is_empty(),
        "a refused start call records no task, got {held:?}"
    );
}

/// RULE: every value the model DOES declare is accepted too, so widening the domain took
/// nothing out of it.
#[tokio::test]
async fn every_declared_language_is_still_accepted() {
    let polly = Polly::new();
    for language in LANGUAGE_CODE_VALUES {
        let response = polly
            .synthesize(&serde_json::json!({
                "Text": "hi",
                "VoiceId": "Joanna",
                "OutputFormat": "pcm",
                "LanguageCode": language,
            }))
            .await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {language:?}: a declared language code must be accepted, got {} {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
    }
}
