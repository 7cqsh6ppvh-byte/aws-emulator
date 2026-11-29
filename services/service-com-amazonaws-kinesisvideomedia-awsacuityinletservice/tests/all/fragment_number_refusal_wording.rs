// SPDX-License-Identifier: CC0-1.0

//! The WORDING of `GetMedia`'s third state-level refusal: a `StartSelector` of type
//! `FRAGMENT_NUMBER` whose `AfterFragmentNumber` names no fragment on the stream the
//! request addressed.
//!
//! The rule under test, one level above any single call:
//!
//! > A fragment number a request carried that the addressed stream's log does not hold is
//! > refused HTTP 400 `InvalidArgumentException` with this family's one sentence for that
//! > condition — the fixed text `Fragment numbers are invalid : [`, then the offending
//! > fragment numbers exactly as the request sent them, then `]` — and with no value this
//! > service's STATE holds: not the stream's registered name, not the ARN the control plane
//! > minted for it, and nothing about which fragments it does hold. So the refusal states
//! > which of the caller's own values missed the requirement and tells it nothing about the
//! > streams this emulator serves.
//!
//! The rows span what the rule generalises over: the fragment number's VALUE (below the
//! log, one past its end, an arbitrary mid-length number), its LENGTH (the modelled minimum
//! and maximum), its FORM (a spelling of a value the log does hold, and a number shaped like
//! a real Kinesis Video fragment number), and how the stream was addressed (by name and by
//! the minted ARN). The same number is refused against TWO streams whose registered names
//! and ARNs differ, which is what pins the sentence as independent of the state: a message
//! carrying anything the registry holds could not read the same for both.

use crate::control_plane_stream_reads::{error_code, status, Harness};
use crate::refusal_message_fidelity::message;

/// The media each stream of this suite is seeded with: three chunks, so the log holds the
/// fragment numbers a row can sit below, inside and past.
const MEDIA: &[&[u8]] = &[b"first-chunk", b"second-chunk", b"third-chunk"];

/// The modelled bounds the length rows are built against: `StartSelector$AfterFragmentNumber`
/// targets `FragmentNumberString`, `@length(min: 1, max: 128)` and `@pattern("^[0-9]+$")`
/// (`smithy_query(query="shape", shape="StartSelector",
/// model_path="services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/smithy-model/com-amazonaws-kinesisvideomedia-awsacuityinletservice.json")`).
/// A value outside either constraint is refused by the boundary validator instead, which is
/// a different refusal and not this one.
const FRAGMENT_NUMBER_MIN_LENGTH: usize = 1;
const FRAGMENT_NUMBER_MAX_LENGTH: usize = 128;

/// The sentence Kinesis Video Streams refuses fragment numbers that name no fragment on the
/// stream with, written out here rather than read off the handler's own renderer: a test
/// that re-asserted that renderer would follow any drift of it instead of pinning the
/// wording. The fixed text is this family's own — it is what the archive read plane's
/// `GetMediaForFragmentList` answers for the same condition — and the bracketed part is the
/// fragment numbers the request carried, in request order.
fn expected_sentence(fragment_number: &str) -> String {
    format!("Fragment numbers are invalid : [{fragment_number}]")
}

/// The fragment numbers no seeded log holds, spanning value, length and form.
///
/// The seeded logs hold the numbers this service mints for the first three fragments of a
/// stream, so every row here is chosen to sit outside that set: below it, past its end, a
/// different spelling of a value inside it, and arbitrary numbers far away from it.
fn fragment_numbers_not_on_the_log() -> Vec<(&'static str, String)> {
    vec![
        (
            "a number below every number the log holds",
            "0".to_string(),
        ),
        (
            "the number the next fragment received would take",
            "4".to_string(),
        ),
        (
            "another spelling of a value the log does hold",
            "01".to_string(),
        ),
        (
            "an arbitrary mid-length number",
            "987654321".to_string(),
        ),
        (
            "a number shaped like a real Kinesis Video fragment number",
            "91343852333181432392682062607743920146599560823".to_string(),
        ),
        (
            "a number at the modelled minimum length",
            "7".repeat(FRAGMENT_NUMBER_MIN_LENGTH),
        ),
        (
            "a number at the modelled maximum length",
            "9".repeat(FRAGMENT_NUMBER_MAX_LENGTH),
        ),
    ]
}

/// RULE: every fragment number the addressed stream's log does not hold is refused 400
/// `InvalidArgumentException` with the one sentence over that number and no value this
/// service's state holds, whichever identifier form addressed the stream.
#[tokio::test]
async fn every_fragment_number_not_on_the_log_states_the_number_and_no_state() {
    let harness = Harness::new();

    // Two streams, so a sentence that leaked anything the registry holds could not read the
    // same for both: their registered names differ in length and content, and each carries
    // its own minted ARN.
    let alpha_arn = harness.create_stream("fragment-wording-alpha").await;
    let beta_arn = harness
        .create_stream("fragment-wording-beta-with-a-much-longer-name")
        .await;
    let alpha_held = harness.produce(Some("fragment-wording-alpha"), None, MEDIA);
    let beta_held = harness.produce(None, Some(&beta_arn), MEDIA);
    assert_eq!(
        alpha_held.len(),
        MEDIA.len(),
        "setup \"alpha\": every seeded chunk must be stored, got {alpha_held:?}"
    );
    assert_eq!(
        beta_held.len(),
        MEDIA.len(),
        "setup \"beta\": every seeded chunk must be stored, got {beta_held:?}"
    );

    // (case, the addressing members, the stream's registered name, its minted ARN)
    let streams: Vec<(&str, serde_json::Value, &str, &str)> = vec![
        (
            "alpha by name",
            serde_json::json!({ "StreamName": "fragment-wording-alpha" }),
            "fragment-wording-alpha",
            alpha_arn.as_str(),
        ),
        (
            "alpha by ARN",
            serde_json::json!({ "StreamARN": alpha_arn.clone() }),
            "fragment-wording-alpha",
            alpha_arn.as_str(),
        ),
        (
            "beta by name",
            serde_json::json!({ "StreamName": "fragment-wording-beta-with-a-much-longer-name" }),
            "fragment-wording-beta-with-a-much-longer-name",
            beta_arn.as_str(),
        ),
        (
            "beta by ARN",
            serde_json::json!({ "StreamARN": beta_arn.clone() }),
            "fragment-wording-beta-with-a-much-longer-name",
            beta_arn.as_str(),
        ),
    ];

    for (number_case, fragment_number) in &fragment_numbers_not_on_the_log() {
        // Every stream and addressing form's answer for THIS number, so the invariant —
        // one sentence per number, independent of which stream was addressed and how — is
        // asserted across the whole row rather than within one call.
        let mut answered_sentences: Vec<(String, String)> = Vec::new();
        for (stream_case, addressing, registered_name, arn) in &streams {
            let case = format!("{number_case}, addressed as {stream_case}");
            let response = harness
                .get_media(
                    addressing,
                    serde_json::json!({
                        "StartSelectorType": "FRAGMENT_NUMBER",
                        "AfterFragmentNumber": fragment_number,
                    }),
                )
                .await;
            assert_eq!(
                status(&response),
                400,
                "case {case:?}: expected HTTP 400, got {} ({})",
                status(&response),
                error_code(&response)
            );
            assert_eq!(
                error_code(&response),
                "InvalidArgumentException",
                "case {case:?}: expected InvalidArgumentException, got {:?}",
                error_code(&response)
            );
            let answered = message(&response);
            let expected = expected_sentence(fragment_number);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
            assert!(
                !answered.contains(registered_name) && !answered.contains(arn),
                "case {case:?}: the refusal states no value this service's state holds, but \
                 {answered:?} carries one of {registered_name:?} / {arn:?}"
            );
            answered_sentences.push((case, answered));
        }

        let (first_case, first_sentence) = answered_sentences
            .first()
            .cloned()
            .expect("the stream table has rows");
        for (case, answered) in &answered_sentences {
            assert_eq!(
                *answered, first_sentence,
                "case {case:?}: the sentence depends on the number the request sent and on \
                 nothing in the state, so it must read exactly as case {first_case:?}'s \
                 ({first_sentence:?}), got {answered:?}"
            );
        }
    }

    // The positive control: every number the log DOES hold still reads the stream, so the
    // rows above refuse a number that names no fragment rather than every fragment number.
    for (stream_case, addressing, held) in [
        (
            "alpha by name",
            serde_json::json!({ "StreamName": "fragment-wording-alpha" }),
            &alpha_held,
        ),
        (
            "beta by ARN",
            serde_json::json!({ "StreamARN": beta_arn.clone() }),
            &beta_held,
        ),
    ] {
        for fragment_number in held {
            let case = format!("a fragment number on the log ({fragment_number}), {stream_case}");
            let response = harness
                .get_media(
                    &addressing,
                    serde_json::json!({
                        "StartSelectorType": "FRAGMENT_NUMBER",
                        "AfterFragmentNumber": fragment_number,
                    }),
                )
                .await;
            assert_eq!(
                status(&response),
                200,
                "case {case:?}: expected HTTP 200, got {} ({})",
                status(&response),
                error_code(&response)
            );
        }
    }
}

/// RULE, at the other end of the same channel: a fragment number no fragment of an EMPTY
/// log answers to is refused the very same sentence, so the refusal does not vary with how
/// much media the addressed stream holds either.
#[tokio::test]
async fn an_empty_log_refuses_a_fragment_number_with_the_same_sentence() {
    let harness = Harness::new();
    let seeded_arn = harness.create_stream("fragment-wording-seeded").await;
    harness.produce(Some("fragment-wording-seeded"), None, MEDIA);
    let empty_arn = harness.create_stream("fragment-wording-empty").await;

    let fragment_number = "987654321";
    let rows: Vec<(&str, serde_json::Value, &str, &str)> = vec![
        (
            "a stream holding media",
            serde_json::json!({ "StreamARN": seeded_arn.clone() }),
            "fragment-wording-seeded",
            seeded_arn.as_str(),
        ),
        (
            "a registered stream nothing has produced to",
            serde_json::json!({ "StreamARN": empty_arn.clone() }),
            "fragment-wording-empty",
            empty_arn.as_str(),
        ),
    ];

    for (case, addressing, registered_name, arn) in &rows {
        let response = harness
            .get_media(
                addressing,
                serde_json::json!({
                    "StartSelectorType": "FRAGMENT_NUMBER",
                    "AfterFragmentNumber": fragment_number,
                }),
            )
            .await;
        assert_eq!(
            status(&response),
            400,
            "case {case:?}: expected HTTP 400, got {} ({})",
            status(&response),
            error_code(&response)
        );
        assert_eq!(
            error_code(&response),
            "InvalidArgumentException",
            "case {case:?}: expected InvalidArgumentException, got {:?}",
            error_code(&response)
        );
        let answered = message(&response);
        let expected = expected_sentence(fragment_number);
        assert_eq!(
            answered, expected,
            "case {case:?}: expected {expected:?}, got {answered:?}"
        );
        assert!(
            !answered.contains(registered_name) && !answered.contains(arn),
            "case {case:?}: the refusal states no value this service's state holds, but \
             {answered:?} carries one of {registered_name:?} / {arn:?}"
        );
    }
}
