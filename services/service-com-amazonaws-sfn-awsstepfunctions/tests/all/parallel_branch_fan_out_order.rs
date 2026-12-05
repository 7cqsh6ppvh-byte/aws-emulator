// SPDX-License-Identifier: CC0-1.0

//! The ORDER a `Parallel` state's branches leave in the execution's history.
//!
//! RULE: "the branches run concurrently", so entering the state starts EVERY branch
//! before any of them does its work: the events of the branches are interleaved in the
//! history — by the instant each happened and, where two are due at the same instant, by
//! how far each branch has progressed — so every branch's first state is entered before
//! any branch's second, no branch's later event sits ahead of a sibling's earlier one,
//! and the ids a client reads out of the history are those of a fan-out rather than of
//! one branch run after another.
//!
//! The rows span what the rule generalises over: HOW MANY branches there are (two,
//! three, five), how many states each branch declares (one, two, three), whether the
//! branches are the same length or not, and whether a branch's own clock moves (a `Wait`
//! inside one branch, which puts its later events after a sibling's earlier ones). The
//! last test is the one the ordering is read for: an execution's events are numbered in
//! the order the history reports them, and their timestamps never go backwards.//!
//! Driven end to end over this service's own wire protocol through the production router,
//! so what is asserted is what a signed SDK request observes.
//!
//! The harness (`Emulator`, `create_machine`, `start_execution`, `settled_execution`) is
//! the one `state_machine_lifecycle` builds and the history reader is
//! `execution_history`'s; `tests/all/main.rs` picks this file up, so each is reached
//! through `crate::<suite>`.

use serde_json::{json, Value};

use crate::execution_history::history;
use crate::state_machine_lifecycle::{
    create_machine, settled_execution, start_execution, Emulator,
};

/// A branch of `states` `Pass` states, named `<prefix>-1`, `<prefix>-2`, … and run one
/// after another: the state the branch starts at is its first.
fn legs(prefix: &str, states: usize) -> Value {
    let names: Vec<String> = (1..=states).map(|step| format!("{prefix}-{step}")).collect();
    let mut declared = serde_json::Map::new();
    for (step, name) in names.iter().enumerate() {
        let mut state = json!({ "Type": "Pass" });
        match names.get(step + 1) {
            Some(next) => state["Next"] = json!(next),
            None => state["End"] = json!(true),
        }
        declared.insert(name.clone(), state);
    }
    json!({ "StartAt": names[0], "States": Value::Object(declared) })
}

/// A branch that WAITS `seconds` before its one `Pass` state, so its own clock moves
/// past its siblings'.
fn waiting(prefix: &str, seconds: u64) -> Value {
    let wait = format!("{prefix}-wait");
    let then = format!("{prefix}-1");
    let mut declared = serde_json::Map::new();
    declared.insert(
        wait.clone(),
        json!({ "Type": "Wait", "Seconds": seconds, "Next": &then }),
    );
    declared.insert(then, json!({ "Type": "Pass", "End": true }));
    json!({ "StartAt": wait, "States": Value::Object(declared) })
}

/// A definition whose one `Parallel` state runs `branches`.
fn fanning(branches: Vec<Value>) -> String {
    json!({
        "StartAt": "Fan",
        "States": { "Fan": { "Type": "Parallel", "Branches": branches, "End": true } },
    })
    .to_string()
}

/// The history of one execution of `definition`, once it has left `RUNNING`.
async fn ran(emulator: &Emulator, case: &str, name: &str, definition: &str) -> Vec<Value> {
    let machine = create_machine(emulator, name, definition).await;
    let execution = start_execution(emulator, &machine, "only", "{}").await;
    let described = settled_execution(emulator, case, &execution).await;
    assert_eq!(
        described.get("status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected the execution to succeed, got {described:?}"
    );
    history(emulator, &execution, json!({ "maxResults": 1000 })).await
}

/// The STATE one event is about, which the history reports inside that event type's own
/// detail member (`stateEnteredEventDetails.name`, `stateExitedEventDetails.name`): the
/// detail member is named for the event, so the name is looked for in whichever of them
/// the event carries.
fn named(event: &Value) -> Option<&str> {
    event
        .as_object()?
        .values()
        .filter_map(|detail| detail.get("name"))
        .find_map(Value::as_str)
}

/// The id of the event that names `state_name` and is of type `event_type`, which the
/// history must carry exactly once.
fn id_of(events: &[Value], case: &str, state_name: &str, event_type: &str) -> i64 {
    let matching: Vec<i64> = events
        .iter()
        .filter(|event| {
            event.get("type").and_then(Value::as_str) == Some(event_type)
                && named(event) == Some(state_name)
        })
        .filter_map(|event| event.get("id").and_then(Value::as_i64))
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "case {case:?}: expected exactly one {event_type} for {state_name}, got {events:?}"
    );
    matching[0]
}

/// Every branch's first state is entered before any branch's second: the state starts
/// them all, so none of them runs to its end while a sibling has not begun.
///
/// The rows differ along the number of branches, the number of states in each and
/// whether the branches are of the same length.
#[tokio::test]
async fn every_branch_begins_before_any_branch_goes_on() {
    // (case, the branch prefixes, how many states each of them declares)
    let rows: Vec<(&str, Vec<(&str, usize)>)> = vec![
        (
            "two branches of two states",
            vec![("left", 2), ("right", 2)],
        ),
        (
            "three branches of two states",
            vec![("one", 2), ("two", 2), ("three", 2)],
        ),
        (
            "three branches of three states",
            vec![("a", 3), ("b", 3), ("c", 3)],
        ),
        (
            "five branches of two states",
            vec![("v", 2), ("w", 2), ("x", 2), ("y", 2), ("z", 2)],
        ),
        (
            "branches of unequal length",
            vec![("short", 1), ("middle", 2), ("long", 3)],
        ),
    ];

    let emulator = Emulator::new();
    for (index, (case, branches)) in rows.iter().enumerate() {
        let definition = fanning(
            branches
                .iter()
                .map(|(prefix, states)| legs(prefix, *states))
                .collect(),
        );
        let events = ran(&emulator, case, &format!("fan-{index}"), &definition).await;

        // Where each branch BEGAN, and where each branch that has more than one state
        // went on to its second.
        let began: Vec<i64> = branches
            .iter()
            .map(|(prefix, _)| {
                id_of(&events, case, &format!("{prefix}-1"), "PassStateEntered")
            })
            .collect();
        let went_on: Vec<i64> = branches
            .iter()
            .filter(|(_, states)| *states > 1)
            .map(|(prefix, _)| {
                id_of(&events, case, &format!("{prefix}-2"), "PassStateEntered")
            })
            .collect();
        let last_began = began.iter().copied().max().unwrap_or_default();
        let first_went_on = went_on.iter().copied().min().unwrap_or(i64::MAX);
        assert!(
            last_began < first_went_on,
            "case {case:?}: every branch must begin (ids {began:?}) before any goes on \
             (ids {went_on:?})"
        );

        // And each branch's own states are still in the order the branch declares them.
        for (prefix, states) in branches {
            let own: Vec<i64> = (1..=*states)
                .map(|step| {
                    id_of(
                        &events,
                        case,
                        &format!("{prefix}-{step}"),
                        "PassStateEntered",
                    )
                })
                .collect();
            let mut sorted = own.clone();
            sorted.sort_unstable();
            assert_eq!(
                own, sorted,
                "case {case:?}: branch {prefix} must keep the order it declares, got {own:?}"
            );
        }
    }
}

/// A branch whose own clock moves records its later events AFTER a sibling's earlier
/// ones: the interleaving is by the clock first, so a `Wait` inside one branch does not
/// put that branch's whole run ahead of its siblings'.
#[tokio::test]
async fn a_branch_that_waits_records_its_later_events_after_its_siblings() {
    let case = "a waiting branch beside two that do not wait";
    let emulator = Emulator::new();
    let definition = fanning(vec![
        waiting("slow", 2),
        legs("quick", 1),
        legs("prompt", 1),
    ]);
    let events = ran(&emulator, case, "fan-waiting", &definition).await;

    let waited = id_of(&events, case, "slow-1", "PassStateEntered");
    for prompt in ["quick-1", "prompt-1"] {
        let sibling = id_of(&events, case, prompt, "PassStateExited");
        assert!(
            sibling < waited,
            "case {case:?}: the waiting branch's state (id {waited}) must follow {prompt}'s \
             own (id {sibling})"
        );
    }
    // The branch that waits still ENTERED its wait before its siblings ran: the state
    // started every branch.
    let entered_wait = id_of(&events, case, "slow-wait", "WaitStateEntered");
    for prompt in ["quick-1", "prompt-1"] {
        let sibling = id_of(&events, case, prompt, "PassStateEntered");
        assert!(
            entered_wait < sibling,
            "case {case:?}: the waiting branch must have begun (id {entered_wait}) before \
             {prompt} (id {sibling})"
        );
    }
}

/// The history a client reads is ordered: the ids run from one without a gap and the
/// timestamps never go backwards — which is what makes the interleaving above readable
/// as a sequence of what happened.
#[tokio::test]
async fn the_history_of_a_fan_out_is_numbered_and_in_clock_order() {
    let case = "three branches, one of which waits";
    let emulator = Emulator::new();
    let definition = fanning(vec![legs("one", 2), waiting("two", 1), legs("three", 2)]);
    let events = ran(&emulator, case, "fan-ordered", &definition).await;

    let mut previous: Option<(i64, f64)> = None;
    for (position, event) in events.iter().enumerate() {
        let id = event
            .get("id")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| panic!("case {case:?}: expected an id in {event:?}"));
        let stamped = event
            .get("timestamp")
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("case {case:?}: expected a timestamp in {event:?}"));
        let expected = i64::try_from(position).unwrap_or_default() + 1;
        assert_eq!(
            id, expected,
            "case {case:?}: the events are numbered from one, got {event:?}"
        );
        if let Some((before, stamped_before)) = previous {
            assert!(
                stamped >= stamped_before,
                "case {case:?}: the timestamps may not go backwards, got {stamped} after \
                 {stamped_before} at event {id} (after {before})"
            );
        }
        previous = Some((id, stamped));
    }
}
