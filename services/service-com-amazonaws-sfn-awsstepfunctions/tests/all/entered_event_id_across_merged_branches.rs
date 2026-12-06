// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ENTRY EVENT a failure's cause names when the state that failed
//! ran inside one branch of a `Parallel` state, driven over this service's own wire protocol
//! (`awsJson1_0`, `POST /` with `X-Amz-Target: AWSStepFunctions.<Operation>`) through the
//! production `MultiServiceRouter`.
//!
//! RULE: the id the "(entered at the event id #<id>)" clause of a failure's cause names is
//! the id this execution's history really holds the failing state's own `StateEntered`
//! event under. The branches of a `Parallel` state run concurrently, so their events are
//! reported as ONE clock-ordered history rather than one block per branch — which means the
//! events a sibling branch records can be numbered ahead of the failing state's own entry,
//! and the id in that sentence has to be the one the history ends up holding that entry
//! under.
//!
//! Why it is a rule and not a preference: that id is the only pointer from a failure cause
//! back into `GetExecutionHistory`, so an operator or an automated triage that looks the
//! event up has to land on the entry of the state that failed and not on a sibling
//! branch's unrelated event.
//!
//! The rows differ along what the rule generalises over: where the failing unit sits among
//! the branches (first, last, between two siblings), how many events the siblings record
//! ahead of it, whether the failing state sits one container deep (straight in the branch)
//! or two (inside an inline `Map`), and how far behind its siblings a `Wait` puts the
//! failing state's entry on the clock (not at all, one second, two).
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `describe_execution`) is
//! the one `state_machine_lifecycle` builds, the activity helpers are `activity_tasks`'
//! and the history reader is `execution_history`'s; `tests/all/main.rs` picks this file up,
//! so each is reached through `crate::<suite>`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::activity_tasks::{activity_arn, create_activity};
use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, describe_execution, start_execution, Emulator,
};

/// How long a poll waits for the status the clock owes before giving up.
///
/// Generous: what the loop waits for is the CONDITION, so no row turns on how fast this
/// host runs.
const PATIENCE: Duration = Duration::from_secs(90);

/// How long one poll pauses between two looks.
const POLL_PAUSE: Duration = Duration::from_millis(25);

/// The error the language names a JSONata expression that misevaluated with.
const QUERY_EVALUATION_ERROR: &str = "States.QueryEvaluationError";

/// The state whose `Arguments` cannot be evaluated, and the expression written in it.
const FAILING_STATE: &str = "BadTask";
const FAILING_EXPRESSION: &str = "$number('not-a-number')";
const FAILING_FIELD: &str = "Arguments";

/// What the engine throws for that expression: the code and the message the language's
/// own numeric cast reports for a text that spells no number.
const THROWN: &str = "D3030: Unable to cast value to a number: \"not-a-number\"";

/// What one branch of the row's `Parallel` state is.
enum Unit {
    /// The unit that FAILS: the `Task` whose `Arguments` expression throws, behind a
    /// `Wait` where the row declares one and inside an inline `Map` where it nests it.
    Failing,
    /// A chain of this many `Pass` states, which records two events each and reaches its
    /// end at the instant it was entered — the sibling events that are numbered ahead of
    /// a failing unit the clock puts later.
    Passing(usize),
    /// One `Task` naming an activity, whose task a worker claims: the branch that hands
    /// work over, as the recorded shape has it.
    HandingOver,
}

/// The `Task` state whose `Arguments` expression throws.
fn failing_state() -> Value {
    json!({
        "Type": "Task",
        "Resource": "arn:aws:states:::lambda:invoke",
        "Arguments": format!("{{% {FAILING_EXPRESSION} %}}"),
        "End": true,
    })
}

/// The states of the unit that fails: a `Wait` of `waits` seconds before the failing
/// state, and the failing state alone where the row declares no wait.
fn failing_states(waits: Option<u64>) -> (Value, &'static str) {
    let Some(seconds) = waits else {
        return (json!({ FAILING_STATE: failing_state() }), FAILING_STATE);
    };
    (
        json!({
            "Hold": { "Type": "Wait", "Seconds": seconds, "Next": FAILING_STATE },
            FAILING_STATE: failing_state(),
        }),
        "Hold",
    )
}

/// The branch that fails: the failing states themselves, or one `Map` iteration over them
/// — which puts the failing state two containers below the `Parallel`.
fn failing_branch(waits: Option<u64>, in_a_map: bool) -> Value {
    let (states, start_at) = failing_states(waits);
    if !in_a_map {
        return json!({ "StartAt": start_at, "States": states });
    }
    json!({
        "StartAt": "Each",
        "States": {
            "Each": {
                "Type": "Map",
                "Items": [1],
                "ItemProcessor": { "StartAt": start_at, "States": states },
                "End": true,
            }
        },
    })
}

/// A branch of `states` `Pass` states, each named after its own position so the names stay
/// unique across the definition.
fn passing_branch(index: usize, states: usize) -> Value {
    let mut declared = serde_json::Map::new();
    for position in 0..states {
        let next = format!("Step-{index}-{}", position + 1);
        let mut state = json!({ "Type": "Pass" });
        match position + 1 == states {
            true => state["End"] = json!(true),
            false => state["Next"] = json!(next),
        }
        declared.insert(format!("Step-{index}-{position}"), state);
    }
    json!({ "StartAt": format!("Step-{index}-0"), "States": Value::Object(declared) })
}

/// A branch that hands its work to a worker: one `Task` state naming `activity`, whose
/// task a poll of that activity claims.
fn handing_over(index: usize, activity: &str) -> Value {
    let state = format!("Handed-{index}");
    json!({
        "StartAt": state,
        "States": { state: { "Type": "Task", "Resource": activity, "End": true } },
    })
}

/// One row: the branches the `Parallel` declares in order, where the failing state sits
/// inside its own branch, and how long that branch waits before reaching it.
struct Row {
    case: &'static str,
    /// The branches, in the order the definition lists them: exactly one is
    /// [`Unit::Failing`].
    units: Vec<Unit>,
    /// Whether the failing state sits inside an inline `Map` in its branch.
    in_a_map: bool,
    /// The seconds a `Wait` before the failing state declares, which is how far behind its
    /// siblings' events that state's own entry sits on the clock; `None` for a unit that
    /// reaches the failing state at once.
    ///
    /// A row whose siblings hand work over declares one: "if any branch fails … all the
    /// branches are stopped", so a sibling listed AFTER the failing unit only hands its
    /// work over where the failure falls due after that work began.
    waits: Option<u64>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the failing Map iteration first, a worker's branch listed after it",
            units: vec![Unit::Failing, Unit::HandingOver],
            in_a_map: true,
            waits: Some(1),
        },
        Row {
            case: "the same with the failing Task straight in its branch",
            units: vec![Unit::Failing, Unit::HandingOver],
            in_a_map: false,
            waits: Some(1),
        },
        Row {
            case: "the failing unit first, one Pass chain after it, no wait at all",
            units: vec![Unit::Failing, Unit::Passing(3)],
            in_a_map: true,
            waits: None,
        },
        Row {
            case: "the failing unit between two Pass chains",
            units: vec![Unit::Passing(1), Unit::Failing, Unit::Passing(4)],
            in_a_map: false,
            waits: None,
        },
        Row {
            case: "the failing unit last, two Pass chains and a worker's branch before it",
            units: vec![
                Unit::Passing(2),
                Unit::HandingOver,
                Unit::Passing(1),
                Unit::Failing,
            ],
            in_a_map: true,
            waits: Some(2),
        },
        Row {
            case: "the failing unit first, a worker's branch and two Pass chains after it",
            units: vec![
                Unit::Failing,
                Unit::HandingOver,
                Unit::Passing(2),
                Unit::Passing(3),
            ],
            in_a_map: false,
            waits: Some(1),
        },
    ]
}

/// The definition a row runs: its branches, in the order it lists them, under one
/// `Parallel` state.
fn definition(row: &Row, activity: Option<&String>) -> String {
    let branches: Vec<Value> = row
        .units
        .iter()
        .enumerate()
        .map(|(index, unit)| match unit {
            Unit::Failing => failing_branch(row.waits, row.in_a_map),
            Unit::Passing(states) => passing_branch(index, *states),
            Unit::HandingOver => {
                handing_over(index, activity.map(String::as_str).unwrap_or_default())
            }
        })
        .collect();
    json!({
        "QueryLanguage": "JSONata",
        "StartAt": "Fan",
        "States": { "Fan": { "Type": "Parallel", "Branches": branches, "End": true } },
    })
    .to_string()
}

/// Claim the task `activity` holds for a worker: `GetActivityTask` is itself a long poll,
/// so one call waits for the task to arrive.
async fn claim(emulator: &Emulator, case: &str, activity: &str) {
    let answered = emulator
        .ok("GetActivityTask", &json!({ "activityArn": activity }))
        .await;
    let token = answered.get("taskToken").and_then(Value::as_str);
    assert!(
        token.is_some_and(|token| !token.is_empty()),
        "case {case:?}: expected a task on {activity}, got {answered:?}"
    );
}

/// Describe `execution` until it has left `RUNNING`, and answer what it then said.
async fn settled(emulator: &Emulator, case: &str, execution: &str) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let described = describe_execution(emulator, execution).await;
        if described.get("status").and_then(Value::as_str) != Some("RUNNING") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {execution} to settle, got {described:?}"
        );
        ::tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The id the history holds `state`'s own `StateEntered` event under.
fn entered_at(case: &str, events: &[Value], state: &str) -> i64 {
    events
        .iter()
        .find(|event| {
            event
                .get("stateEnteredEventDetails")
                .and_then(|details| details.get("name"))
                .and_then(Value::as_str)
                == Some(state)
        })
        .and_then(|event| event.get("id").and_then(Value::as_i64))
        .unwrap_or_else(|| panic!("case {case:?}: expected {state} to be entered in {events:?}"))
}

/// The cause of a query-evaluation failure inside a `Parallel` branch names the id this
/// history really holds the failing state's entry under, whatever its siblings recorded
/// ahead of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cause_names_the_entry_event_the_merged_history_holds() {
    let emulator = Emulator::new();
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("merged-entered-id-{index}");
        let hands_over = row
            .units
            .iter()
            .any(|unit| matches!(unit, Unit::HandingOver));
        let activity = match hands_over {
            false => None,
            true => {
                let activity = create_activity(&emulator, &name).await;
                assert_eq!(
                    activity,
                    activity_arn(&name),
                    "case {case:?}: expected the activity's own ARN, got {activity:?}"
                );
                Some(activity)
            }
        };
        let machine = create_machine(&emulator, &name, &definition(&row, activity.as_ref())).await;
        let execution = start_execution(&emulator, &machine, "only", "{}").await;
        // The worker's claim puts that branch's own events in the history beside the
        // failing branch's.
        if let Some(activity) = &activity {
            claim(&emulator, case, activity).await;
        }

        let ended = settled(&emulator, case, &execution).await;
        assert_eq!(
            (
                ended.get("status").and_then(Value::as_str),
                ended.get("error").and_then(Value::as_str)
            ),
            (Some("FAILED"), Some(QUERY_EVALUATION_ERROR)),
            "case {case:?}: expected the misevaluation to fail the execution, got {ended:?}"
        );

        let events = history(&emulator, &execution, json!({})).await;
        // The numbering is ONE unbroken series over every branch's events.
        let ids: Vec<i64> = events
            .iter()
            .filter_map(|event| event.get("id").and_then(Value::as_i64))
            .collect();
        let series: Vec<i64> = (1..=i64::try_from(events.len()).unwrap_or(0)).collect();
        assert_eq!(
            ids, series,
            "case {case:?}: expected one unbroken series of event ids, got {ids:?}"
        );
        let entered = entered_at(case, &events, FAILING_STATE);
        let expected = format!(
            "An error occurred while executing the state '{FAILING_STATE}' (entered at the \
             event id #{entered}). The JSONata expression '{FAILING_EXPRESSION}' specified for \
             the field '{FAILING_FIELD}' threw an error during evaluation. {THROWN}"
        );
        let cause = ended.get("cause").and_then(Value::as_str);
        assert_eq!(
            cause,
            Some(expected.as_str()),
            "case {case:?}: expected the cause {expected:?}, got {cause:?}"
        );
        // The event the failure itself was recorded by carries the same bytes, so a
        // caller reading the history and a caller reading the execution are told the same
        // thing about the same event.
        let recorded = events
            .iter()
            .find(|event| event.get("type").and_then(Value::as_str) == Some("EvaluationFailed"))
            .and_then(|event| event.get("evaluationFailedEventDetails"))
            .and_then(|details| details.get("cause"))
            .and_then(Value::as_str);
        assert_eq!(
            recorded,
            Some(expected.as_str()),
            "case {case:?}: expected the recorded failure to carry the same cause, got \
             {recorded:?}"
        );
    }
}
