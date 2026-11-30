// SPDX-License-Identifier: CC0-1.0

//! Which offender a `statusDetails` refusal names when a request carries SEVERAL.
//!
//! The rule under test: one request has one answer — a refusal that quotes part of
//! the request picks what it quotes by a function of the request's CONTENT, so the
//! same request is always refused with the same message. For a map carrying more
//! than one pair whose VALUE is past the published ceiling this plane answers for the
//! first of them in NAME order, which is the same normalisation the rest of the
//! surface applies to a map before it reaches the wire (a command execution's
//! `parameters` are rendered in sorted name order, and a stored details map is kept
//! ordered). A NAME the map's KEY shape does not admit is refused with the clause
//! about the MEMBER's value instead — the whole map, quoted in key order — so that
//! refusal names no single pair at all and reads the same however many names offend.
//!
//! The table spans the dimensions the rule generalises over: how MANY pairs offend,
//! which KIND of bound each breaks (a name past the key shape's length, a name
//! outside its pattern, a value past the published ceiling), where the offenders sit
//! among admissible pairs, and how the names order against each other (case, digits,
//! punctuation, one name a prefix of another). Each row is sent repeatedly, because
//! a map's iteration order is a function of its hasher's seed rather than of the
//! keys it holds: a single answer proves nothing, a run of identical answers does.
//!
//! Asserted on BOTH operations that accept the member —
//! `StartNextPendingJobExecution` and `UpdateJobExecution` — and over the wire
//! (restJson1 through the multi-service router), so what is pinned is the HTTP
//! message a device agent reads.

use serde_json::{json, Value};
use service_com_amazonaws_iotjobsdataplane_iotlaserthingjobmanagerexternalservice::state::{
    MAX_STATUS_DETAIL_NAME_LEN, MAX_STATUS_DETAIL_VALUE_LEN,
};

use crate::support::{error_code, error_message, Emulator};

/// The operation's own modelled client error, which both handlers refuse a map the
/// details cannot hold with.
const MODELED_REFUSAL: &str = "InvalidRequestException";

/// How many times each row's request is sent. A map's iteration order is decided per
/// instance, so a row carrying `n` offenders would agree with itself by chance with
/// probability `n.pow(1 - REPEATS)` if the answer were read off that order.
const REPEATS: usize = 12;

/// One row: the `statusDetails` pairs a request carries and the one message every
/// send of it must be refused with.
struct Row {
    case: &'static str,
    details: Value,
    expected: String,
}

/// The refusal a VALUE past the published ceiling is reported with, naming the pair
/// it belongs to.
fn over_bound_value(name: &str, length: usize) -> String {
    format!(
        "the statusDetails value for {name} is {length} characters, over the \
         {MAX_STATUS_DETAIL_VALUE_LEN} character maximum"
    )
}

/// The refusal a NAME the map's KEY shape does not admit is reported with: the
/// counted envelope over the clause about the MEMBER — the map the request carried,
/// quoted in key order — listing every requirement `DetailsKey` declares, in that
/// order. Spelled out here, from the key shape's own bounds, so the suite pins the
/// wire text a device agent reads rather than re-asserting whatever the service
/// built.
///
/// The expression is the one this family PUBLISHES for the shape — the declared
/// pattern without the whole-value pair the model wraps it in, which is the `Pattern`
/// the IoT API reference documents for a status-detail name.
fn key_refusal(quoted_map: &str) -> String {
    format!(
        "1 validation error detected: Value '{quoted_map}' at 'statusDetails' failed to satisfy \
         constraint: Map keys must satisfy constraint: [Member must have length less than or \
         equal to {MAX_STATUS_DETAIL_NAME_LEN}, Member must have length greater than or equal to \
         1, Member must satisfy regular expression pattern: [a-zA-Z0-9:_-]+]"
    )
}

/// The rows, spanning the offender count, the kinds of bound broken and the orderings
/// the names can stand in.
fn rows() -> Vec<Row> {
    let over_long_value = "v".repeat(MAX_STATUS_DETAIL_VALUE_LEN + 1);
    let over_value_len = MAX_STATUS_DETAIL_VALUE_LEN + 1;
    let just_over_long_name = "n".repeat(MAX_STATUS_DETAIL_NAME_LEN + 1);
    let far_over_long_name = "n".repeat(MAX_STATUS_DETAIL_NAME_LEN * 2);

    vec![
        Row {
            case: "two over-bound values",
            details: json!({"alpha": over_long_value, "beta": over_long_value}),
            expected: over_bound_value("alpha", over_value_len),
        },
        Row {
            case: "five over-bound values",
            details: json!({
                "gamma": over_long_value,
                "epsilon": over_long_value,
                "beta": over_long_value,
                "delta": over_long_value,
                "alpha": over_long_value,
            }),
            expected: over_bound_value("alpha", over_value_len),
        },
        Row {
            case: "over-bound values whose names differ only in case, ordered by byte",
            details: json!({"alpha": over_long_value, "Zebra": over_long_value}),
            expected: over_bound_value("Zebra", over_value_len),
        },
        Row {
            case: "over-bound values whose names differ in a digit, one a prefix of another",
            details: json!({
                "step-2": over_long_value,
                "step-10": over_long_value,
                "step-1": over_long_value,
            }),
            expected: over_bound_value("step-1", over_value_len),
        },
        Row {
            case: "one over-bound value among admissible pairs",
            details: json!({"aaa": "v", "mmm": over_long_value, "zzz": "v"}),
            expected: over_bound_value("mmm", over_value_len),
        },
        Row {
            case: "a name outside the pattern beside an over-bound value, the name sorting first",
            details: json!({"bad name": "v", "zz": over_long_value}),
            expected: key_refusal(&format!("{{bad name=v, zz={over_long_value}}}")),
        },
        Row {
            case: "an over-bound name beside an over-bound value, the value's name sorting first",
            details: json!({just_over_long_name.clone(): "v", "alpha": over_long_value}),
            expected: over_bound_value("alpha", over_value_len),
        },
        Row {
            case: "two over-bound names of different lengths",
            details: json!({
                far_over_long_name.clone(): "v",
                just_over_long_name.clone(): "v",
            }),
            // Key order: the shorter name is a prefix of the longer one, so it sorts
            // first.
            expected: key_refusal(&format!(
                "{{{just_over_long_name}=v, {far_over_long_name}=v}}"
            )),
        },
        Row {
            case: "two names outside the pattern",
            details: json!({"step.name": "v", "étape": "v"}),
            expected: key_refusal("{step.name=v, étape=v}"),
        },
    ]
}

/// RULE: a `statusDetails` map carrying more than one inadmissible pair is refused
/// with ONE message, decided from the request's own content — the first offending
/// pair in name order — so two identical requests, and the same request in two
/// processes, are always answered alike.
#[tokio::test]
async fn a_status_details_refusal_names_one_offender_whatever_the_map_order() {
    let emulator = Emulator::new();

    for (index, row) in rows().into_iter().enumerate() {
        let Row {
            case,
            details,
            expected,
        } = row;
        // One thing per row, so a row's own queue holds exactly its own execution —
        // which every send below leaves exactly as it found it.
        let thing = format!("laser-offender-{index}");
        let id = emulator.start_command_on(&thing, None).await;

        for send in 1..=REPEATS {
            let (status, started) = emulator
                .start_next(&thing, json!({"statusDetails": details}))
                .await;
            assert_eq!(
                status, 400,
                "case {case:?} (send {send} of $next): expected 400, got {status} {started}"
            );
            assert_eq!(
                error_code(&started),
                MODELED_REFUSAL,
                "case {case:?} (send {send} of $next): expected {MODELED_REFUSAL}, got {started}"
            );
            assert_eq!(
                error_message(&started),
                expected,
                "case {case:?} (send {send} of $next): expected {expected:?}, got {:?}",
                error_message(&started)
            );

            let (status, updated) = emulator
                .update(
                    &thing,
                    &id,
                    json!({
                        "status": "IN_PROGRESS",
                        "statusDetails": details,
                        "includeJobExecutionState": true,
                    }),
                )
                .await;
            assert_eq!(
                status, 400,
                "case {case:?} (send {send} of the update): expected 400, got {status} {updated}"
            );
            assert_eq!(
                error_code(&updated),
                MODELED_REFUSAL,
                "case {case:?} (send {send} of the update): expected {MODELED_REFUSAL}, got \
                 {updated}"
            );
            assert_eq!(
                error_message(&updated),
                expected,
                "case {case:?} (send {send} of the update): expected {expected:?}, got {:?}",
                error_message(&updated)
            );
        }

        // Every send was refused before anything was written, so the execution is
        // still the queued one the start left.
        let (status, described) = emulator.describe(&thing, &id, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected to be able to read the execution back, got {status} \
             {described}"
        );
        let execution = &described["execution"];
        assert_eq!(
            execution["status"], "QUEUED",
            "case {case:?}: expected the refused sends to change nothing, got {described}"
        );
        assert_eq!(
            execution["versionNumber"], 1,
            "case {case:?}: expected the refused sends to change nothing, got {described}"
        );
        assert!(
            execution["statusDetails"].is_null(),
            "case {case:?}: expected the refused sends to store no details, got {described}"
        );
    }
}

/// One row of the key-constraint table: the case, the `statusDetails` the request
/// carries, and that map as the refusal's clause quotes it.
struct KeyRow {
    case: &'static str,
    details: Value,
    quoted_map: String,
}

/// The rows, spanning WHICH requirement of the key shape the name breaks (its pattern,
/// through each character class outside it; its declared minimum; its declared maximum,
/// one past it and far past it), how many names offend, and how many admissible pairs
/// stand beside them.
fn key_rows() -> Vec<KeyRow> {
    let just_over_long_name = "n".repeat(MAX_STATUS_DETAIL_NAME_LEN + 1);
    let far_over_long_name = "n".repeat(MAX_STATUS_DETAIL_NAME_LEN * 2);

    vec![
        KeyRow {
            case: "a name carrying a space",
            details: json!({"bad key": "fetching"}),
            quoted_map: "{bad key=fetching}".to_string(),
        },
        KeyRow {
            case: "a name carrying punctuation outside the pattern",
            details: json!({"step.name": "v"}),
            quoted_map: "{step.name=v}".to_string(),
        },
        KeyRow {
            case: "a name carrying a slash",
            details: json!({"step/name": "v"}),
            quoted_map: "{step/name=v}".to_string(),
        },
        KeyRow {
            case: "a name carrying a non-ASCII letter",
            details: json!({"étape": "v"}),
            quoted_map: "{étape=v}".to_string(),
        },
        KeyRow {
            case: "the empty name, under the declared minimum",
            details: json!({"": "v"}),
            quoted_map: "{=v}".to_string(),
        },
        KeyRow {
            case: "a name one character past the declared maximum",
            details: json!({just_over_long_name.clone(): "v"}),
            quoted_map: format!("{{{just_over_long_name}=v}}"),
        },
        KeyRow {
            case: "a name far past the declared maximum",
            details: json!({far_over_long_name.clone(): "v"}),
            quoted_map: format!("{{{far_over_long_name}=v}}"),
        },
        KeyRow {
            case: "one inadmissible name among admissible pairs",
            details: json!({"zzz": "done", "bad key": "fetching", "aaa": "start"}),
            quoted_map: "{aaa=start, bad key=fetching, zzz=done}".to_string(),
        },
        KeyRow {
            case: "two inadmissible names of different classes",
            details: json!({"bad key": "fetching", "step.name": "v"}),
            quoted_map: "{bad key=fetching, step.name=v}".to_string(),
        },
    ]
}

/// RULE: a `statusDetails` map holding a NAME outside what the map's KEY shape declares
/// is refused 400 with the aggregated key clause — the counted envelope, the member, the
/// map the request carried quoted in key order, and the bracketed list of EVERY
/// requirement that key shape declares (its maximum length, its minimum length, its
/// pattern in the form this family publishes) — whichever of those requirements the name
/// broke and however many names broke one. Nothing is written: the execution the row
/// found is the execution it leaves.
#[tokio::test]
async fn a_status_details_key_refusal_states_the_whole_key_constraint() {
    let emulator = Emulator::new();

    for (index, row) in key_rows().into_iter().enumerate() {
        let KeyRow {
            case,
            details,
            quoted_map,
        } = row;
        let expected = key_refusal(&quoted_map);
        // One thing per row, so a row's own queue holds exactly its own execution.
        let thing = format!("laser-key-clause-{index}");
        let id = emulator.start_command_on(&thing, None).await;

        let (status, started) = emulator
            .start_next(&thing, json!({"statusDetails": details}))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?} ($next): expected 400, got {status} {started}"
        );
        assert_eq!(
            error_code(&started),
            MODELED_REFUSAL,
            "case {case:?} ($next): expected {MODELED_REFUSAL}, got {started}"
        );
        assert_eq!(
            error_message(&started),
            expected,
            "case {case:?} ($next): expected {expected:?}, got {:?}",
            error_message(&started)
        );

        let (status, updated) = emulator
            .update(
                &thing,
                &id,
                json!({
                    "status": "IN_PROGRESS",
                    "statusDetails": details,
                    "includeJobExecutionState": true,
                }),
            )
            .await;
        assert_eq!(
            status, 400,
            "case {case:?} (the update): expected 400, got {status} {updated}"
        );
        assert_eq!(
            error_code(&updated),
            MODELED_REFUSAL,
            "case {case:?} (the update): expected {MODELED_REFUSAL}, got {updated}"
        );
        assert_eq!(
            error_message(&updated),
            expected,
            "case {case:?} (the update): expected {expected:?}, got {:?}",
            error_message(&updated)
        );

        let (status, described) = emulator.describe(&thing, &id, "").await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected to be able to read the execution back, got {status} \
             {described}"
        );
        let execution = &described["execution"];
        assert_eq!(
            (&execution["status"], &execution["versionNumber"]),
            (&json!("QUEUED"), &json!(1)),
            "case {case:?}: expected the refused sends to change nothing, got {described}"
        );
        assert!(
            execution["statusDetails"].is_null(),
            "case {case:?}: expected the refused sends to store no details, got {described}"
        );
    }
}

/// RULE: the offender a refusal names is a function of the request alone, so a map
/// holding the same pairs is refused alike however it was built — asserted here by
/// sending one row's pairs as several requests whose maps the service builds anew
/// each time, and requiring every answer to equal the answer to the first.
///
/// This is the invariant the row table above pins message by message, asserted once
/// more without naming an expected string: whatever the message is, there is only
/// one of it.
#[tokio::test]
async fn repeated_identical_requests_are_refused_with_one_message() {
    let emulator = Emulator::new();
    let thing = "laser-offender-repeat";
    let id = emulator.start_command_on(thing, None).await;

    // Ten offenders, so a map-order answer would agree with itself by chance about
    // once in 10^(REPEATS - 1) runs.
    let over_long_value = "v".repeat(MAX_STATUS_DETAIL_VALUE_LEN + 1);
    let details: Value = (0..10)
        .map(|index| (format!("detail-{index}"), Value::from(over_long_value.clone())))
        .collect::<serde_json::Map<String, Value>>()
        .into();

    let mut first: Option<String> = None;
    for send in 1..=REPEATS {
        let (status, refused) = emulator
            .start_next(thing, json!({"statusDetails": details}))
            .await;
        assert_eq!(
            status, 400,
            "send {send}: expected 400, got {status} {refused}"
        );
        let message = error_message(&refused).to_string();
        match &first {
            None => first = Some(message),
            Some(expected) => assert_eq!(
                &message, expected,
                "send {send}: expected the same refusal as the first send ({expected:?}), got \
                 {message:?}"
            ),
        }
    }

    let (status, described) = emulator.describe(thing, &id, "").await;
    assert_eq!(
        status, 200,
        "expected to be able to read the execution back, got {status} {described}"
    );
    assert_eq!(
        described["execution"]["status"], "QUEUED",
        "expected the refused sends to change nothing, got {described}"
    );
}
