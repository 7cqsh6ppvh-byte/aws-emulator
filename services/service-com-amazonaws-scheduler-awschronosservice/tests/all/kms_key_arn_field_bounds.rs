// SPDX-License-Identifier: CC0-1.0

//! What a `KmsKeyArn` is held to when the value names no key AWS KMS could hold: end to
//! end over the wire through the real `MultiServiceRouter`, with Amazon SQS, IAM and KMS
//! mounted beside EventBridge Scheduler on ONE engine.
//!
//! RULE: `KmsKeyArn`'s modelled `@pattern`
//! (`^arn:aws(-[a-z]+)?:kms:[a-z0-9\-]+:\d{12}:(key|alias)\/[0-9a-zA-Z-_]*$`,
//! `smithy_query(query="shape", shape="KmsKeyArn")`) is WIDER than the identifiers AWS KMS
//! issues, so a value inside that expression can name nothing KMS has or could ever have
//! had. Such a value is a reference with nothing to resolve: it is accepted on the member's
//! own modelled constraints alone and reported back unchanged, and the one refusal a client
//! can rely on for it stays the modelled `@length` bound of 1..2048, answered at the request
//! boundary in that constraint's own sentence. A value that DOES name a key KMS could hold
//! is still resolved against KMS, which is `tests/all/kms_key_resolution.rs`.
//!
//! The rows span the class rather than one recorded case: they differ along which KIND of
//! resource the ARN names (a key, an alias), along the FORM of the identifier (a key id KMS
//! issues, one it never would, an alias name within KMS's own bound and one past it), and
//! along the SIZE of the value — including each published bound of the member's length and
//! one character past it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::kms_key_resolution::emulator_with_kms;
use crate::schedule_invocation::{
    at_expression_body, given_execution_role_for, given_queue, schedule_read, scheduler,
    seconds_from_now, REGION,
};
use crate::wire_harness::{account_id, error_code, error_message};

/// The group a schedule lands in when a write names none.
const DEFAULT_GROUP: &str = "default";

/// The error code every write of this service declares for an input it does not admit
/// (`smithy_query(query="operation", operation="CreateSchedule")`: `ValidationException`,
/// `@httpError 400`).
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The member's modelled maximum length (`KmsKeyArn`, `@length(min: 1, max: 2048)`).
const MAX_KMS_KEY_ARN: usize = 2048;

/// The member path the request boundary reports a `KmsKeyArn` violation at, which is the
/// member's name as this `restJson1` service spells it on the wire.
const MEMBER_PATH: &str = "kmsKeyArn";

/// How far ahead the schedules below state their one occurrence: far enough that no
/// occurrence falls due while the suite writes and reads them, because what is asserted
/// here is the WRITE.
const OCCURRENCE_IN: u64 = 3_600;

/// The emulator every row below is driven against: EventBridge Scheduler, the service its
/// targets live in, IAM and KMS on ONE engine — the crate's one construction of that router
/// ([`crate::kms_key_resolution::emulator_with_kms`]). KMS is mounted so a row whose key
/// COULD be held is really asked about.
fn emulator() -> MultiServiceRouter {
    emulator_with_kms(true)
}

/// A key ARN of this account and the suite's Region, naming `key_id`.
fn key_arn(key_id: &str) -> String {
    format!("arn:aws:kms:{REGION}:{}:key/{key_id}", account_id())
}

/// An alias ARN of this account and the suite's Region, naming `alias`.
fn alias_arn(alias: &str) -> String {
    format!("arn:aws:kms:{REGION}:{}:alias/{alias}", account_id())
}

/// A key ARN of exactly `length` characters, padded after `key/` with a character the
/// member's pattern admits — a value no key id KMS issues has the form of.
fn padded_key_arn(length: usize) -> String {
    let prefix = key_arn("");
    format!("{prefix}{}", "a".repeat(length - prefix.len()))
}

/// An alias ARN of exactly `length` characters, padded the same way.
fn padded_alias_arn(length: usize) -> String {
    let prefix = alias_arn("");
    format!("{prefix}{}", "a".repeat(length - prefix.len()))
}

/// The schedule body a write states: one occurrence far enough ahead that nothing is
/// invoked while the suite runs, the target the suite's role may reach, and the key the row
/// is about.
fn schedule_body(target_arn: &str, role_arn: &str, kms_key_arn: &str) -> Value {
    json!({
        "ScheduleExpression": format!("at({})", at_expression_body(seconds_from_now(OCCURRENCE_IN))),
        "ScheduleExpressionTimezone": "UTC",
        "FlexibleTimeWindow": { "Mode": "OFF" },
        "State": "ENABLED",
        "KmsKeyArn": kms_key_arn,
        "Target": {
            "Arn": target_arn,
            "RoleArn": role_arn,
            "Input": "{}",
        },
    })
}

/// Every row: a write whose `KmsKeyArn` names nothing KMS could hold is SERVED and reports
/// the value back unchanged, whatever its size, while one naming a key KMS could have held
/// and does not is refused — so what decides such a write is the member's own constraints
/// and not a lookup whose answer could only ever have been "not found".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_naming_no_key_kms_could_hold_is_stored_as_it_stands() {
    let emulator = emulator();
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-bounds-target").await;
    let role =
        given_execution_role_for(&emulator, "the suite", "kms-bounds-role", &[&target_arn]).await;

    // (case, the value the write states, whether the write is served)
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "a key id padded to the member's whole length",
            padded_key_arn(MAX_KMS_KEY_ARN),
            true,
        ),
        (
            "a key id one character short of it",
            padded_key_arn(MAX_KMS_KEY_ARN - 1),
            true,
        ),
        ("a key id of a single word", key_arn("not-a-key-id"), true),
        (
            "a key id of the right length but not hexadecimal",
            key_arn("zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz"),
            true,
        ),
        (
            "an alias name longer than KMS holds an alias under",
            padded_alias_arn(MAX_KMS_KEY_ARN),
            true,
        ),
        // The control: a value in a form KMS DOES issue is resolved, and this account holds
        // no key under it, so the write is refused on what KMS answered.
        (
            "a key id KMS could have issued, naming a key it holds none of",
            key_arn("1234abcd-12ab-34cd-56ef-1234567890ab"),
            false,
        ),
        (
            "a multi-Region key id KMS could have issued, naming no key",
            key_arn("mrk-1234abcd12ab34cd56ef1234567890ab"),
            false,
        ),
        (
            "an alias name within KMS's bound, naming no alias",
            alias_arn("never-created-here"),
            false,
        ),
    ];

    for (index, (case, stated, served)) in rows.into_iter().enumerate() {
        let name = format!("kms-bounds-{index}");
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &stated)),
        )
        .await;
        let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, &name).await;
        if served {
            assert_eq!(
                status, 200,
                "case {case:?} ({} characters): expected the create to be served, got {status} \
                 {answered}",
                stated.len()
            );
            assert_eq!(
                (read_status, read["KmsKeyArn"].as_str()),
                (200, Some(stated.as_str())),
                "case {case:?}: expected the stored key reported back unchanged, got \
                 {read_status} {read}"
            );
            continue;
        }
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal, got {status} {answered}"
        );
        assert_eq!(
            read_status, 404,
            "case {case:?}: a refused create must store no schedule, got {read_status} {read}"
        );
    }
}

/// The bound itself: a value one character past the member's modelled maximum is refused at
/// the request boundary, in the constraint's own sentence naming the value, the member and
/// the bound — and nothing is stored. The row at the bound is served above, so the two
/// together pin the boundary from both sides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_past_the_modelled_length_is_refused_on_that_constraint() {
    let emulator = emulator();
    let (_, target_arn) = given_queue(&emulator, "the suite", "kms-length-target").await;
    let role =
        given_execution_role_for(&emulator, "the suite", "kms-length-role", &[&target_arn]).await;

    // Both resource kinds the member's pattern admits, each one character past the bound.
    for (case, stated) in [
        ("a key ARN", padded_key_arn(MAX_KMS_KEY_ARN + 1)),
        ("an alias ARN", padded_alias_arn(MAX_KMS_KEY_ARN + 1)),
    ] {
        let name = "kms-over-length";
        let (status, answered) = scheduler(
            &emulator,
            "POST",
            &format!("/schedules/{name}"),
            Some(schedule_body(&target_arn, &role, &stated)),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_EXCEPTION),
            "case {case:?}: expected the modelled refusal, got {status} {answered}"
        );
        let expected = format!(
            "1 validation error detected: Value '{stated}' at '{MEMBER_PATH}' failed to satisfy \
             constraint: Member must have length less than or equal to {MAX_KMS_KEY_ARN}"
        );
        assert_eq!(
            error_message(&answered),
            expected,
            "case {case:?}: expected the length constraint's own sentence, got {answered}"
        );
        let (read_status, read) = schedule_read(&emulator, DEFAULT_GROUP, name).await;
        assert_eq!(
            read_status, 404,
            "case {case:?}: a refused create must store no schedule, got {read_status} {read}"
        );
    }
}
