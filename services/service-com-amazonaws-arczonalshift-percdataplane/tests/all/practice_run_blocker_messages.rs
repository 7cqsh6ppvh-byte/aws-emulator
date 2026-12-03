// SPDX-License-Identifier: CC0-1.0

//! The WORDING of every refusal to start a practice run, driven end to end over the wire.
//!
//! RULE: a `StartPracticeRun` blocked by the resource's practice run configuration is
//! refused 409 `ConflictException` whose `message` is ARC's own fixed sentence for the
//! `ConflictExceptionReason` that refusal carries — the action it cannot take ("Cannot
//! start practice run") followed by the condition that stands in its way — so the sentence
//! is identical for every resource, zone, alarm, calendar and caller that runs into the
//! same blocker, and carries nothing of the request or of the store: no resource
//! identifier, no alarm name, no Availability Zone, no comment, no instant.
//!
//! The rows span the five blockers a configuration can hold — a blocking alarm that
//! sounds, an outcome alarm that sounds, a blocked date the call falls on, a blocked
//! window it falls in, allowed windows it falls outside of — and differ along everything
//! the rule generalises over: WHICH resource (a different ARN, name and set of zones per
//! row), WHICH zone traffic would move away from, WHICH alarm the configuration names and
//! how many entries each list holds, and the comment the caller sent. Any of those spliced
//! into the sentence would make the row differ from the literal it is asserted against.
//!
//! The expected sentences are written out here as literals rather than read off the
//! constants the handler builds its refusal from, so what is pinned is the TEXT a client
//! sees and not merely that the handler and the test agree. The sibling suites assert the
//! same refusals through those constants — which list sounds, which calendar entry covers
//! the instant (`practice_run_alarm_blockers.rs`, `practice_run_start.rs`) — so this suite
//! adds the words and the one thing a refused start must leave behind: nothing.

use serde_json::{json, Value};

use service_com_amazonaws_arczonalshift_percdataplane::ops::types::CONFLICT_EXCEPTION_REASON_VALUES;

use super::practice_run_alarm_blockers::{emulator_with_cloudwatch, given_alarm};
use super::practice_run_configuration::{alarm_arn, get_managed_resource};
use super::practice_run_start::{
    date_in, given_configuration, start_practice_run, window_covering_now, window_on_another_day,
};
use super::registered_managed_resources::register;
use super::zonal_shift_lifecycle::error_code;

/// The control conditions naming `names` by their ARNs, which is what a `ControlCondition`
/// names an alarm by; `CLOUDWATCH` is the only condition type the model declares
/// (`ControlConditionType`).
fn conditions(names: &[&str]) -> Value {
    Value::Array(
        names
            .iter()
            .map(|name| json!({"type": "CLOUDWATCH", "alarmIdentifier": alarm_arn(name)}))
            .collect(),
    )
}

/// What one row sets up and the refusal it expects.
struct Row {
    case: &'static str,
    /// The alarms CREATED in CloudWatch, each with the state it is forced into; the first
    /// list is also the configuration's `outcomeAlarms`.
    alarms: &'static [(&'static str, &'static str)],
    /// The configuration members the row writes, built per row because a calendar member
    /// is relative to the instant of the call.
    members: Vec<(&'static str, Value)>,
    /// The zones the row's resource is deployed in; traffic moves away from the first.
    zones: &'static [&'static str],
    /// The comment the caller sends, which no refusal restates.
    comment: &'static str,
    /// The `ConflictExceptionReason` and the sentence, written out, the row is refused
    /// with.
    reason: &'static str,
    message: &'static str,
}

/// RULE (above), asserted over the table this suite's module documentation describes.
#[tokio::test]
async fn every_practice_run_blocker_states_arcs_own_sentence_for_its_reason() {
    let mut rows: Vec<Row> = vec![
        Row {
            case: "a blocking alarm that sounds",
            alarms: &[
                ("wording-calm-outcome", "OK"),
                ("wording-red-blocking", "ALARM"),
            ],
            members: vec![
                ("outcomeAlarms", conditions(&["wording-calm-outcome"])),
                ("blockingAlarms", conditions(&["wording-red-blocking"])),
            ],
            zones: &["use1-az1", "use1-az2"],
            comment: "blocked-attempt",
            reason: "PracticeBlockingAlarmsRed",
            message: "Cannot start practice run when blocking alarms are red",
        },
        Row {
            case: "the third of three blocking alarms sounding, for a resource of six zones",
            alarms: &[
                ("wording-six-outcome", "OK"),
                ("wording-six-first", "OK"),
                ("wording-six-second", "OK"),
                ("wording-six-third", "ALARM"),
            ],
            members: vec![
                ("outcomeAlarms", conditions(&["wording-six-outcome"])),
                (
                    "blockingAlarms",
                    conditions(&[
                        "wording-six-first",
                        "wording-six-second",
                        "wording-six-third",
                    ]),
                ),
            ],
            zones: &[
                "usw2-az1", "usw2-az2", "usw2-az3", "usw2-az4", "usw2-az5", "usw2-az6",
            ],
            comment: "another resource, another alarm, another caller",
            reason: "PracticeBlockingAlarmsRed",
            message: "Cannot start practice run when blocking alarms are red",
        },
        Row {
            case: "an outcome alarm that sounds",
            alarms: &[("wording-red-outcome", "ALARM")],
            members: vec![("outcomeAlarms", conditions(&["wording-red-outcome"]))],
            zones: &["euw1-az3", "euw1-az1"],
            comment: "the outcome alarm is already red",
            reason: "PracticeOutcomeAlarmsRed",
            message: "Cannot start practice run when outcome alarms are red",
        },
        Row {
            case: "a blocked date the call falls on, among later ones",
            alarms: &[("wording-dated-outcome", "OK")],
            members: vec![
                ("outcomeAlarms", conditions(&["wording-dated-outcome"])),
                (
                    "blockedDates",
                    json!([date_in(2), date_in(0), date_in(5), date_in(9)]),
                ),
            ],
            zones: &["apne1-az4", "apne1-az1", "apne1-az2"],
            comment: "today is blocked",
            reason: "PracticeInBlockedDates",
            message: "Cannot start practice run during blocked dates",
        },
        Row {
            case: "allowed windows the call falls outside of",
            alarms: &[],
            members: vec![
                (
                    "outcomeAlarms",
                    conditions(&["wording-windowed-outcome", "wording-windowed-second"]),
                ),
                ("allowedWindows", json!([window_on_another_day()])),
            ],
            zones: &["use2-az1"],
            comment: "outside the allowed windows",
            reason: "PracticeOutsideAllowedWindows",
            message: "Cannot start practice run outside allowed windows",
        },
    ];
    // The blocked-window row needs a window covering the instant of the call, which exists
    // at every instant but the end of a UTC day, where a window a caller can write covers
    // none.
    if let Some(window) = window_covering_now() {
        rows.push(Row {
            case: "a blocked window the call falls in, beside one on another day",
            alarms: &[("wording-blocked-window-outcome", "OK")],
            members: vec![
                (
                    "outcomeAlarms",
                    conditions(&["wording-blocked-window-outcome"]),
                ),
                (
                    "blockedWindows",
                    json!([window_on_another_day(), window.clone()]),
                ),
            ],
            zones: &["cac1-az2", "cac1-az1"],
            comment: "now is inside a blocked window",
            reason: "PracticeInBlockedWindows",
            message: "Cannot start practice run during blocked windows",
        });
    }

    for (index, row) in rows.iter().enumerate() {
        let (router, engine) = emulator_with_cloudwatch();
        let name = format!("wording-{index}");
        let resource = format!(
            "arn:aws:elasticloadbalancing:us-east-1:000000000000:loadbalancer/net/{name}/0123456789abcdef"
        );
        register(&engine, &resource, &name, row.zones);
        for (alarm, state) in row.alarms {
            given_alarm(&router, alarm, state).await;
        }
        given_configuration(&router, &resource, &row.members).await;

        let (status, refused) =
            start_practice_run(&router, &resource, row.zones[0], row.comment).await;
        assert_eq!(
            status, 409,
            "case {:?}: expected the blocker to refuse the run, got {status} {refused}",
            row.case
        );
        assert_eq!(
            (
                error_code(&refused).as_str(),
                refused["reason"].as_str(),
                refused["message"].as_str(),
            ),
            ("ConflictException", Some(row.reason), Some(row.message)),
            "case {:?}: expected ARC's sentence for {} with that reason, got {refused}",
            row.case,
            row.reason
        );
        assert!(
            CONFLICT_EXCEPTION_REASON_VALUES.contains(&row.reason),
            "case {:?}: {} is not a ConflictExceptionReason the model declares",
            row.case,
            row.reason
        );
        // Nothing of the request or of the store is spliced into the sentence.
        let message = refused["message"].as_str().unwrap_or_default();
        for spliced in [resource.as_str(), name.as_str(), row.zones[0], row.comment]
            .into_iter()
            .chain(row.alarms.iter().map(|(alarm, _)| *alarm))
        {
            assert!(
                !message.contains(spliced),
                "case {:?}: expected the sentence for the class alone, but {message:?} \
                 restates {spliced:?}",
                row.case
            );
        }
        // A refused start is a refusal and nothing else: the resource holds no shift and
        // its weights are untouched, so the sentence above is all that came of the call.
        let (status, read_back) = get_managed_resource(&router, &resource).await;
        assert_eq!(
            status, 200,
            "case {:?}: the resource reads back, got {status} {read_back}",
            row.case
        );
        let shifts: Vec<&Value> = read_back["zonalShifts"]
            .as_array()
            .map(|shifts| shifts.iter().collect())
            .unwrap_or_default();
        assert!(
            shifts.is_empty(),
            "case {:?}: a refused start leaves the resource with no shift, got {read_back}",
            row.case
        );
    }
}
