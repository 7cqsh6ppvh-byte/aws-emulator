// SPDX-License-Identifier: CC0-1.0

//! The FORM the execution instants of a command invocation are written in, driven end to end
//! with Systems Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: `GetCommandInvocationResult`'s `ExecutionStartDateTime` and
//! `ExecutionEndDateTime` are `StringDateTime` members — "date and time are written in ISO
//! 8601 format" — and Systems Manager writes them the way every AWS renderer writes a JSON
//! timestamp: `<date>T<time>.<milliseconds>Z`, with the fraction always THREE digits wide, so
//! the form a client parses does not vary with the instant (a trimmed fraction is what it
//! would vary with). RECORDED behaviour: the shipped `@pattern` of that shape
//! (`smithy_query(query="shape",shape="StringDateTime")`) spells one fractional digit, and
//! the instants the service actually writes carry the millisecond.
//!
//! `ExecutionElapsedTime` is the other half of the triple — "duration since
//! `ExecutionStartDateTime`" — so it is an ISO 8601 DURATION rather than an instant, and the
//! duration it states is the span between the two instants the same read reports.
//!
//! The rows span what the rule generalises over: several commands sent one after another (so
//! the instants differ between rows and are not one memorised value), scripts whose guest
//! runs end differently (a script the guest performs and one it has no program for), and the
//! invocation that has NOT run yet, whose three members are the empty string the model
//! documents ("if the plugin hasn't started to run, the string is empty").

use serde_json::{json, Value};

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, hold_pending, send};

/// The three members whose form this suite pins.
const INSTANT_MEMBERS: [&str; 2] = ["ExecutionStartDateTime", "ExecutionEndDateTime"];

/// How long `<date>T<time>.<milliseconds>Z` is: `2026-11-30T06:50:21.180Z`.
const MILLISECOND_PRECISION_LENGTH: usize = 24;

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(
            case,
            "instant-shape-role",
            &Grant::Attached(SSM_CORE_POLICY_ARN),
        )
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Assert `written` is an ISO 8601 instant stated to the millisecond:
/// `<date>T<time>.<milliseconds>Z`, every other character a digit or one of the separators
/// the form carries, and the fraction three digits wide whatever the instant — the form the
/// recorded responses of this operation carry.
fn assert_millisecond_precision_instant(case: &str, member: &str, written: &str) {
    assert_eq!(
        written.len(),
        MILLISECOND_PRECISION_LENGTH,
        "case {case:?}: {member} must be an ISO 8601 instant stated to the millisecond, got \
         {written:?}"
    );
    assert!(
        written.ends_with('Z'),
        "case {case:?}: {member} must close on the UTC designator, got {written:?}"
    );
    for (position, character) in written.char_indices() {
        let expected_separator = match position {
            4 | 7 => Some('-'),
            10 => Some('T'),
            13 | 16 => Some(':'),
            19 => Some('.'),
            23 => Some('Z'),
            _ => None,
        };
        match expected_separator {
            Some(separator) => assert_eq!(
                character, separator,
                "case {case:?}: {member} must carry {separator:?} at position {position}, got \
                 {written:?}"
            ),
            None => assert!(
                character.is_ascii_digit(),
                "case {case:?}: {member} must carry a digit at position {position}, got \
                 {written:?}"
            ),
        }
    }
}

/// The seconds `written` names, counted from the start of its own minute — enough to read the
/// span between two instants of one command without parsing a calendar.
fn seconds_of_day(case: &str, member: &str, written: &str) -> u64 {
    let read = |range: std::ops::Range<usize>| -> u64 {
        written[range]
            .parse::<u64>()
            .unwrap_or_else(|_| panic!("case {case:?}: {member} must carry digits: {written:?}"))
    };
    read(11..13) * 3_600 + read(14..16) * 60 + read(17..19)
}

/// RULE: every instant a finished invocation reports is an ISO 8601 instant stated to the
/// millisecond, and the elapsed time it reports is the ISO 8601 duration between them.
#[tokio::test]
async fn a_finished_invocation_states_its_instants_to_the_millisecond() {
    let case = "the instant-form table";
    let emulator = Emulator::new();
    let instance = node(&emulator, case).await;

    // (case, the script sent) — rows whose guest runs end differently, each sent after the
    // one before it, so no two rows share an instant.
    let rows: [(&str, Vec<&str>); 3] = [
        ("a script the guest performs", vec!["echo one"]),
        (
            "a script of several lines",
            vec!["echo first", "echo second"],
        ),
        (
            "a command the guest has no program for",
            vec!["definitely-not-a-program"],
        ),
    ];

    for (row, commands) in rows {
        let command_id = send(&emulator, row, &instance, &commands).await;
        finish_due(&emulator, &command_id);
        let read = finished(&emulator, row, &command_id, &instance).await;

        let mut instants: Vec<u64> = Vec::new();
        for member in INSTANT_MEMBERS {
            let written = read[member].as_str().unwrap_or_else(|| {
                panic!("case {row:?}: a finished invocation reports {member}, got {read}")
            });
            assert_millisecond_precision_instant(row, member, written);
            instants.push(seconds_of_day(row, member, written));
        }

        // "Duration since ExecutionStartDateTime": the span between the two instants the
        // same read reported, as an ISO 8601 duration. Both instants are stated to the
        // second they fall in, so the span READ OFF them can differ from the duration by the
        // one second truncation drops.
        let elapsed = read["ExecutionElapsedTime"].as_str().unwrap_or_else(|| {
            panic!("case {row:?}: a finished invocation reports ExecutionElapsedTime, got {read}")
        });
        let seconds = elapsed
            .strip_prefix("PT")
            .and_then(|rest| rest.strip_suffix('S'))
            .and_then(|digits| digits.parse::<u64>().ok())
            .unwrap_or_else(|| {
                panic!(
                    "case {row:?}: ExecutionElapsedTime must be an ISO 8601 duration in seconds, \
                     got {elapsed:?}"
                )
            });
        let span = instants[1].saturating_sub(instants[0]);
        assert!(
            span.abs_diff(seconds) <= 1,
            "case {row:?}: expected the duration between the instants reported, got {elapsed:?} \
             for {instants:?}"
        );
    }
}

/// RULE, the other end of it: an invocation whose plugin has not started reports the empty
/// string for all three members — "if the plugin hasn't started to run, the string is empty"
/// — rather than an instant it could not have.
#[tokio::test]
async fn an_invocation_that_has_not_run_reports_the_empty_string() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "an invocation still pending").await;

    // The rows span the scripts the rule generalises over: whatever the guest would go on to
    // do, an invocation whose plugin has not started reports no instant for it.
    let rows: [(&str, Vec<&str>); 3] = [
        ("a script the guest would perform", vec!["echo pending"]),
        (
            "a script of several lines",
            vec!["echo first", "echo second"],
        ),
        (
            "a command the guest has no program for",
            vec!["definitely-not-a-program"],
        ),
    ];

    for (case, commands) in rows {
        let command_id = send(&emulator, case, &instance, &commands).await;
        // Held BEFORE the instant its terminal move is owed, so the read lands on the
        // invocation a send answers with whatever the host was doing in between — the store
        // decides the case, not how fast the host got here.
        hold_pending(&emulator, &command_id);
        let (status, read) = emulator
            .ssm(
                REGION,
                "GetCommandInvocation",
                &json!({"CommandId": command_id, "InstanceId": instance}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the read must be served, got {status}: {read}"
        );
        assert_eq!(
            read["Status"].as_str(),
            Some("Pending"),
            "case {case:?}: the invocation must still be Pending, got {read}"
        );
        for member in [
            "ExecutionStartDateTime",
            "ExecutionEndDateTime",
            "ExecutionElapsedTime",
        ] {
            assert_eq!(
                read[member],
                Value::String(String::new()),
                "case {case:?}: {member} must be the empty string before the plugin ran, got \
                 {read}"
            );
        }
    }
}
