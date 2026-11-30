// SPDX-License-Identifier: CC0-1.0

//! The `ActionsEnabled` switch in front of an alarm action that is NOT a message to a topic:
//! a LAMBDA FUNCTION, invoked with the transition — end to end over the wire through the real
//! `MultiServiceRouter` with CloudWatch, AWS Lambda and CloudWatch Logs on one engine, so what
//! is asserted is what a client sees: the lines the running handler wrote into the function's
//! own log group, and the `Action` items the alarm's history accounts the executions for.
//!
//! The RULE asserted here: **`ActionsEnabled` ("Indicates whether actions should be executed
//! during any changes to the alarm state", `MetricAlarm$ActionsEnabled`, written by
//! `PutMetricAlarm` and by `DisableAlarmActions` / `EnableAlarmActions`) gates the INVOCATION of
//! whatever the action list of the state an alarm moved to names, whatever kind of target that
//! is — so while it is false the transition still happens and NOTHING is invoked and nothing is
//! recorded as executed, and once it is true again the next transition into a state whose list
//! names the target invokes it, exactly once, with no invocation replayed for a transition the
//! switch had withheld.**
//!
//! What this adds over the suites that already assert the differential: every one of them
//! measures it on an SNS topic action, where the thing withheld is a message to a target
//! (`forced_state_actions.rs`, `standing_alarm_suppression.rs`,
//! `actions_disabled_evaluation_delivery.rs`, `forced_transition_notification.rs`), or on the two
//! action kinds whose own suites carry a gated arm beside the armed one
//! (`ec2_instance_action_arming.rs`, and the OpsItem suites under `core/router/tests/all/`). A
//! LAMBDA action is neither: it is an invocation of another service's function, decided by that
//! function's own resource-based policy, and `lambda_alarm_actions.rs` drives it only with the
//! switch left at its default. A dispatch that read the switch for the publish path alone would
//! pass every one of those and fail here.
//!
//! The rows differ along what the rule generalises over: WHICH action list names the function —
//! all three an alarm carries, so the transition that fires it is into `ALARM` for one row, into
//! `OK` for another and into `INSUFFICIENT_DATA` for the third — and whether the switch was
//! written OFF by the create or turned off by `DisableAlarmActions` afterwards. Every leg of
//! every row drives the same three-legged round (as born, flipped, flipped back), so each row
//! reads the suppression in both directions.
//!
//! Every wait is on a CONDITION: a leg that must invoke looks until the invocations it expects
//! have been made, and a leg that must invoke nothing is read over a watch that keeps looking
//! while the service's own alarm clock wakes up several times over (that clock re-reads the store
//! at least twice a second, `MAX_ALARM_WAIT` in
//! `src/state/alarm_actions.rs`), after the transition the leg made is already VISIBLE on the
//! alarm — so an unchanged count there is an absence rather than an invocation still in flight.

use std::time::Instant;

use serde_json::{json, Value};

use crate::harness::{Emulator, LOOK_INTERVAL, QUIET_WATCH, WORK_WAIT};
use crate::lambda_alarm_actions::{
    action_items, add_permission, create_function, emulator_with_lambda, logged, monitoring,
    until_active, INVOKE_ACTION, PRINTED_PREFIX,
};

/// The namespace every alarm of this suite watches, under a metric of its own that nothing ever
/// publishes into: the only thing that moves one of these alarms is a leg's own force.
const NAMESPACE: &str = "Custom/ActionSuppression";

/// One row: which action list names the function, which transition that list is fired by, and
/// the switch the alarm is created with.
struct Row {
    /// What this row is about, named by every assertion it makes.
    case: &'static str,
    /// The action list member the function ARN is written into.
    list: &'static str,
    /// The state that list belongs to, so the transition INTO it is what fires the function.
    firing_state: &'static str,
    /// The state each leg forces the alarm out to first, so the force into the firing state is a
    /// state CHANGE. No row's alarm carries an action for its neutral state.
    neutral_state: &'static str,
    /// The `ActionsEnabled` the create writes, which is also the setting the first leg reads.
    born_enabled: bool,
}

/// The three action lists an alarm carries, each on a row of its own
/// (`smithy_query(query="operation",operation="PutMetricAlarm")` declares `OKActions`,
/// `AlarmActions` and `InsufficientDataActions`, one per `StateValue`).
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the function in AlarmActions, the alarm created with its actions on",
            list: "AlarmActions",
            firing_state: "ALARM",
            neutral_state: "OK",
            born_enabled: true,
        },
        Row {
            case: "the function in OKActions, the alarm created with its actions off",
            list: "OKActions",
            firing_state: "OK",
            neutral_state: "ALARM",
            born_enabled: false,
        },
        Row {
            case: "the function in InsufficientDataActions, the alarm created with its actions on",
            list: "InsufficientDataActions",
            firing_state: "INSUFFICIENT_DATA",
            neutral_state: "OK",
            born_enabled: true,
        },
    ]
}

/// Write one row's alarm: its own series, the function named in the one action list the row
/// drives, and the switch the row is born with.
async fn put_alarm(emulator: &Emulator, name: &str, row: &Row, function_arn: &str) {
    let mut request = json!({
        "AlarmName": name,
        "Namespace": NAMESPACE,
        "MetricName": "Backlog",
        "Dimensions": [{"Name": "QueueName", "Value": name}],
        "Statistic": "Average",
        "Period": 60,
        "EvaluationPeriods": 1,
        "Threshold": 1.0,
        "ComparisonOperator": "GreaterThanThreshold",
        // "ignore — the current alarm state is maintained"
        // (`PutMetricAlarmInput$TreatMissingData`): nothing is ever published into the series, so
        // no evaluation of this alarm moves it and every transition counted below is a force.
        "TreatMissingData": "ignore",
        "ActionsEnabled": row.born_enabled,
    });
    request[row.list] = json!([function_arn]);
    monitoring(emulator, "PutMetricAlarm", &request).await;
}

/// The metric alarm `DescribeAlarms` reports under `name`.
async fn described(emulator: &Emulator, name: &str) -> Value {
    let body = monitoring(
        emulator,
        "DescribeAlarms",
        &json!({"AlarmNames": [name], "AlarmTypes": ["MetricAlarm"]}),
    )
    .await;
    body["MetricAlarms"][0].clone()
}

/// Force the alarm `name` into `state`, giving the transition `reason` — which is what tells one
/// leg's transition from another's on the alarm itself.
async fn force(emulator: &Emulator, name: &str, state: &str, reason: &str) {
    monitoring(
        emulator,
        "SetAlarmState",
        &json!({
            "AlarmName": name,
            "StateValue": state,
            "StateReason": reason,
        }),
    )
    .await;
}

/// Turn the alarm's actions on or off, and answer what `DescribeAlarms` then reports for the
/// switch.
async fn switch_actions(emulator: &Emulator, name: &str, enabled: bool) -> Option<bool> {
    let operation = if enabled {
        "EnableAlarmActions"
    } else {
        "DisableAlarmActions"
    };
    monitoring(emulator, operation, &json!({"AlarmNames": [name]})).await;
    described(emulator, name).await["ActionsEnabled"].as_bool()
}

/// How many invocations the function was handed for this alarm's move into `state`, and how many
/// executions the alarm's own history accounts for: the handler prints one line per run into the
/// function's log group, and CloudWatch records one `Action` item per action it executed.
async fn executions(
    emulator: &Emulator,
    function: &str,
    alarm: &str,
    state: &str,
) -> (usize, usize) {
    let printed = format!("{PRINTED_PREFIX}{alarm}:{state}");
    let ran = logged(emulator, function)
        .await
        .iter()
        .filter(|line| line.contains(&printed))
        .count();
    (ran, action_items(emulator, alarm).await.len())
}

/// Look until the function has run `wanted` times for this transition and the alarm accounts for
/// `wanted` executions, and answer what was counted last.
///
/// An invocation is made as the transition is settled and the handler's own log delivery follows
/// it, so a leg waits for the COUNT it expects rather than assuming the forcing call's answer
/// also means the run is over.
async fn until_executed(
    emulator: &Emulator,
    function: &str,
    alarm: &str,
    state: &str,
    wanted: usize,
) -> (usize, usize) {
    let deadline = Instant::now() + WORK_WAIT;
    loop {
        let counted = executions(emulator, function, alarm, state).await;
        if (counted.0 >= wanted && counted.1 >= wanted) || Instant::now() >= deadline {
            return counted;
        }
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The HIGHEST counts seen over [`QUIET_WATCH`], which is how a leg that must invoke nothing is
/// read: it looks again every [`LOOK_INTERVAL`] for as long as the service's own alarm clock
/// takes several wake-ups (that clock waits at most half a second for each one, `MAX_ALARM_WAIT`
/// in `src/state/alarm_actions.rs`), so an invocation the switch had admitted — made inside the
/// forcing call, or by the clock afterwards — would have been counted by the end of it.
async fn over_the_watch(
    emulator: &Emulator,
    function: &str,
    alarm: &str,
    state: &str,
) -> (usize, usize) {
    let deadline = Instant::now() + QUIET_WATCH;
    let mut highest = (0usize, 0usize);
    while Instant::now() < deadline {
        let counted = executions(emulator, function, alarm, state).await;
        highest = (highest.0.max(counted.0), highest.1.max(counted.1));
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
    highest
}

/// RULE: the `ActionsEnabled` switch decides whether the transition into a state invokes the
/// Lambda function that state's action list names — the transition itself happening either way,
/// and a withheld invocation never made late.
#[tokio::test]
async fn the_actions_enabled_switch_decides_whether_a_lambda_alarm_action_is_invoked() {
    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let emulator = emulator_with_lambda();
        let function = format!("suppression-fn-{index}");
        let alarm = format!("suppression-alarm-{index}");

        let function_arn = create_function(&emulator, case, &function).await;
        // The function's own resource-based policy admits this service the invocation, so the
        // alarm's switch is the only thing left that can withhold it.
        add_permission(&emulator, case, &function, INVOKE_ACTION, None).await;
        // The created function leaves `Pending` by Lambda's own clock; this looks until that
        // service reports it `Active` rather than waiting out a span.
        until_active(&emulator, case, &function).await;
        put_alarm(&emulator, &alarm, row, &function_arn).await;

        // Three legs: the alarm as it was born, the switch flipped, and flipped back — so each
        // row reads the suppression in both directions, and the count the legs are asserted on
        // is cumulative, which is what makes a withheld invocation made late a failure.
        let mut executed = 0usize;
        for leg in 0..3usize {
            let enabled = if leg % 2 == 0 {
                row.born_enabled
            } else {
                !row.born_enabled
            };
            if leg > 0 {
                let reported = switch_actions(&emulator, &alarm, enabled).await;
                assert_eq!(
                    reported,
                    Some(enabled),
                    "case {case:?} leg {leg}: the switch must report {enabled} after the call \
                     that writes it, got {reported:?}"
                );
            }

            force(
                &emulator,
                &alarm,
                row.neutral_state,
                &format!("leg {leg}: out to {}", row.neutral_state),
            )
            .await;
            let reason = format!("leg {leg}: into {}", row.firing_state);
            force(&emulator, &alarm, row.firing_state, &reason).await;

            // The transition happened whatever the switch says: the switch governs the actions
            // it fires, not the state the alarm moves to. Read before the counts, so a leg that
            // must invoke nothing reads them with its own transition already visible.
            let reported = described(&emulator, &alarm).await;
            assert_eq!(
                reported["StateValue"].as_str(),
                Some(row.firing_state),
                "case {case:?} leg {leg}: the forced transition must move the alarm whatever \
                 ActionsEnabled says, got {reported}"
            );
            assert_eq!(
                reported["StateReason"].as_str(),
                Some(reason.as_str()),
                "case {case:?} leg {leg}: the alarm must carry this leg's own reason, got \
                 {reported}"
            );

            if enabled {
                executed += 1;
            }
            let (ran, recorded) = if enabled {
                until_executed(&emulator, &function, &alarm, row.firing_state, executed).await
            } else {
                over_the_watch(&emulator, &function, &alarm, row.firing_state).await
            };
            assert_eq!(
                ran, executed,
                "case {case:?} leg {leg} (actions enabled: {enabled}): the handler must have run \
                 {executed} time(s) for the move into {} by now, got {ran}",
                row.firing_state
            );
            assert_eq!(
                recorded, executed,
                "case {case:?} leg {leg} (actions enabled: {enabled}): the alarm must account \
                 for {executed} executed action(s), got {recorded}"
            );
        }
    }
}
