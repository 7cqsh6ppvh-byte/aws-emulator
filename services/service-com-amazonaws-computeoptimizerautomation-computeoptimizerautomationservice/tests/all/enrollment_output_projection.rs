// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the projection `UpdateEnrollmentConfiguration` answers
//! with, on both the paths that answer it.
//!
//! The rule under test: the response reports the account's enrollment
//! configuration as the store holds it — its `status` ("The updated enrollment
//! status"), its `statusReason` ("The reason for the updated enrollment status")
//! and its `lastUpdatedTimestamp` ("The timestamp when the enrollment
//! configuration was last updated")
//! (`smithy_query(query="operation",operation="UpdateEnrollmentConfiguration")`)
//! — whether the call applied a write or replayed an earlier call's idempotency
//! token, so the two paths cannot report one stored configuration differently.
//!
//! The rows differ along what the rule generalises over: which settable
//! `EnrollmentStatus` the account is configured at, and whether the stored
//! configuration carries a `statusReason` at the moment the replay is answered —
//! the one member a successful write always clears, so it is present in the
//! answer only when the replay reads it out of the store rather than repeating
//! the write's own answer.
//!
//! Every case drives the service over the wire through the same router the
//! emulator binary mounts (the harness lives in
//! [`super::automation_rule_lifecycle`]), and cross-checks each answer against
//! the store and against `GetEnrollmentConfiguration`.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;

use super::account_association::{seed_enrollment, stored_enrollment};
use super::automation_rule_lifecycle::{
    call_ok, member, string_member, timestamp, unenrolled_emulator_with_engine,
};

/// How close two epoch-seconds readings have to be to be the SAME instant.
///
/// A stored instant is read both off the wire and out of the store, and the two
/// renderings of one microsecond-resolution instant differ in the last bits of a
/// `f64` that large.
const SAME_INSTANT: f64 = 1e-3;

/// Are these two epoch-seconds readings the same stored instant?
fn same_instant(left: f64, right: f64) -> bool {
    (left - right).abs() < SAME_INSTANT
}

/// The instant the store holds for `account_id`, as epoch seconds.
fn stored_instant(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    account_id: &str,
    case: &str,
) -> f64 {
    let stored = stored_enrollment(engine, account_id);
    let at = stored.last_updated_timestamp;
    assert!(
        at.is_some(),
        "case {case:?}: a configuration some call wrote carries the instant it wrote it, got \
         {stored:?}"
    );
    at.map(|at| at.as_secs_f64()).unwrap_or_default()
}

/// Assert that `answer` reports the three members of `account_id`'s stored
/// configuration.
fn assert_answers_from_the_store(
    engine: &std::sync::Arc<engine::InMemoryEngine>,
    account_id: &str,
    answer: &Value,
    case: &str,
) {
    let stored = stored_enrollment(engine, account_id);
    assert_eq!(
        string_member(answer, "status"),
        stored.status,
        "case {case:?}: expected the stored status {:?}, got {answer}",
        stored.status
    );
    assert_eq!(
        member(answer, "statusReason").as_str().map(str::to_string),
        stored.status_reason,
        "case {case:?}: expected the stored statusReason {:?}, got {answer}",
        stored.status_reason
    );
    let reported = timestamp(answer, "lastUpdatedTimestamp", case);
    let held = stored_instant(engine, account_id, case);
    assert!(
        same_instant(reported, held),
        "case {case:?}: expected the stored lastUpdatedTimestamp {held}, got {reported}"
    );
}

/// One row: the settable status the account is configured at, and the
/// `statusReason` the store carries by the time the replay is answered.
struct Case {
    name: &'static str,
    /// One of the two `EnrollmentStatus` values a caller may send
    /// (`state::SETTABLE_ENROLLMENT_STATUSES`).
    status: &'static str,
    /// The reason recorded on the stored configuration after the write and
    /// before the replay, if any.
    reason_at_replay: Option<&'static str>,
    /// The `clientToken` the write and its replay both carry.
    client_token: &'static str,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "active-with-no-reason",
            status: "Active",
            reason_at_replay: None,
            client_token: "enroll-projection-active",
        },
        Case {
            name: "active-with-a-reason",
            status: "Active",
            reason_at_replay: Some("opt-in complete"),
            client_token: "enroll-projection-active-reason",
        },
        Case {
            name: "inactive-with-no-reason",
            status: "Inactive",
            reason_at_replay: None,
            client_token: "enroll-projection-inactive",
        },
        Case {
            name: "inactive-with-a-reason",
            status: "Inactive",
            reason_at_replay: Some("opted out"),
            client_token: "enroll-projection-inactive-reason",
        },
    ]
}

/// A fresh write and the replay of its idempotency token both report the
/// account's configuration as the store holds it at the moment each answers.
#[tokio::test]
async fn both_paths_report_the_stored_enrollment_configuration() {
    for case in cases() {
        let name = case.name;
        // One fresh store per row, so each row starts from an account that has
        // never configured an enrollment.
        let (router, engine) = unenrolled_emulator_with_engine();
        let caller = state::caller_account_id();
        let request = json!({"status": case.status, "clientToken": case.client_token});

        // The fresh path: the write's own answer is the stored configuration.
        let written = call_ok(&router, "UpdateEnrollmentConfiguration", &request, name).await;
        assert_answers_from_the_store(&engine, &caller, &written, name);
        assert_eq!(
            string_member(&written, "status"),
            case.status,
            "case {name:?}: the write reports the status it stored, got {written}"
        );
        assert!(
            written.get("statusReason").is_none(),
            "case {name:?}: a status the caller set successfully has no reason, got {written}"
        );

        // Record on the stored configuration the state the replay must report:
        // the same status (so the replayed token still ties the same request),
        // the row's reason, and a fresh update instant. No wire path sets
        // another account's reason, so it is seeded where the service holds it.
        seed_enrollment(&engine, &caller, case.status, case.reason_at_replay, None);

        // The replay path: the same request under the same token answers from
        // the store too, so it reports what the store holds NOW.
        let replayed = call_ok(&router, "UpdateEnrollmentConfiguration", &request, name).await;
        assert_answers_from_the_store(&engine, &caller, &replayed, name);
        assert_eq!(
            member(&replayed, "statusReason").as_str(),
            case.reason_at_replay,
            "case {name:?}: the replay reports the stored reason, got {replayed}"
        );

        // The reader a caller has for its own configuration agrees with both.
        let read_back = call_ok(&router, "GetEnrollmentConfiguration", &json!({}), name).await;
        assert_eq!(
            string_member(&read_back, "status"),
            string_member(&replayed, "status"),
            "case {name:?}: Get must report the status the replay reported, got {read_back}"
        );
        assert_eq!(
            member(&read_back, "statusReason").as_str(),
            member(&replayed, "statusReason").as_str(),
            "case {name:?}: Get must report the reason the replay reported, got {read_back}"
        );
        assert!(
            same_instant(
                timestamp(&read_back, "lastUpdatedTimestamp", name),
                timestamp(&replayed, "lastUpdatedTimestamp", name),
            ),
            "case {name:?}: Get must report the instant the replay reported, got {read_back}"
        );
    }
}

/// A replay that changes nothing: with the stored configuration left exactly as
/// the write left it, the replay's answer is the write's answer, member for
/// member — the two paths share one projection.
#[tokio::test]
async fn a_replay_repeats_the_writes_answer_when_the_store_has_not_moved() {
    for case in cases() {
        let name = case.name;
        let (router, engine) = unenrolled_emulator_with_engine();
        let caller = state::caller_account_id();
        let request = json!({"status": case.status, "clientToken": case.client_token});

        let written = call_ok(&router, "UpdateEnrollmentConfiguration", &request, name).await;
        let replayed = call_ok(&router, "UpdateEnrollmentConfiguration", &request, name).await;
        assert_eq!(
            replayed, written,
            "case {name:?}: the replay of an unchanged configuration answers exactly what the \
             write answered ({written}), got {replayed}"
        );
        assert_answers_from_the_store(&engine, &caller, &replayed, name);
    }
}
