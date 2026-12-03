// SPDX-License-Identifier: CC0-1.0

//! A transition made while an alarm's actions are OFF is never delivered — not then, and not
//! once the switch comes back ON.
//!
//! The RULE under test: **the `ActionsEnabled` switch decides each transition on its own, at the
//! transition. The actions configured for the state an alarm moves TO are executed when the
//! switch is true at that moment, and when it is false the transition still happens and the
//! action is never queued at all — so turning the switch back on delivers nothing of what it
//! withheld, however long the alarm is left suppressed and however often the alarm's own
//! evaluation re-grades it meanwhile; only the NEXT transition notifies.** Sources: "Disables
//! the actions for the specified alarms. When an alarm's actions are disabled, the alarm actions
//! do not execute when the alarm state changes" (`DisableAlarmActions`), "Indicates whether
//! actions should be executed during any changes to the alarm state"
//! (`MetricAlarm$ActionsEnabled`) and "When the updated state differs from the previous value,
//! the action configured for the appropriate state is invoked"
//! (`smithy_query(query="operation",operation="SetAlarmState")`).
//!
//! What only this suite reaches is the LATE half of that rule, over the three services the chain
//! needs (CloudWatch publishes, SNS fans out, SQS holds what arrived). The sibling suites turn
//! the switch off, read the queue once, turn it back on and force the next transition
//! immediately — [`crate::cloudwatch_alarm_action_reaches_its_subscribed_queue`] in process and
//! [`crate::cloudwatch_client_forced_alarm_action_on_a_started_emulator`] on the started binary
//! — so a notification the emulator remembered and handed over a moment later, or one the alarm
//! clock delivered on a re-evaluation after the switch came back, is a failure none of them can
//! see. Here the queue is WATCHED across both: the suppressed state is held while the alarm's
//! own evaluation runs over it again and again, and the restored switch is left standing with
//! nothing forced, before the next transition is made at all.
//!
//! The rows differ along what the rule generalises over: which action list the firing transition
//! executes (`AlarmActions`, on a move into `ALARM`, and `OKActions`, on a move into `OK`), the
//! Region the whole wiring lives in and how the subscribed queue's policy scopes its grant to
//! SNS. Every wait is a POLL for a notification: the absence legs look again and again for one
//! that must never come, so an empty queue there is an absence rather than a delivery still in
//! flight.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{
    cw, drain, drain_until, given_topic_with_subscriber, Grant, router,
};

/// How many times an absence leg looks again for a notification that must never arrive. Each
/// look long-polls the queue, so the suppressed state is held — and the alarm re-graded by its
/// own evaluation, which falls due a short span after every write — several times over while
/// the queue is watched.
const ABSENCE_POLLS: usize = 5;

/// The state an alarm is in while it is not in the one a row's action list fires on, so every
/// force a row makes is a state CHANGE.
fn resting_state(firing: &str) -> &'static str {
    match firing {
        "OK" => "ALARM",
        _ => "OK",
    }
}

/// Force `alarm` into `state` with `reason`, which is the transition that executes the actions
/// configured for `state`.
async fn force(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    alarm: &str,
    state: &str,
    reason: &str,
) {
    cw(
        router,
        case,
        region,
        "SetAlarmState",
        &json!({
            "AlarmName": alarm,
            "StateValue": state,
            "StateReason": reason,
        }),
    )
    .await;
}

/// Turn `alarm`'s actions on or off, and answer what `DescribeAlarms` then reports for the
/// switch.
async fn switch_actions(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    alarm: &str,
    enabled: bool,
) -> Option<bool> {
    let operation = match enabled {
        true => "EnableAlarmActions",
        false => "DisableAlarmActions",
    };
    cw(router, case, region, operation, &json!({"AlarmNames": [alarm]})).await;
    let described = cw(
        router,
        case,
        region,
        "DescribeAlarms",
        &json!({"AlarmNames": [alarm]}),
    )
    .await;
    described["MetricAlarms"][0]["ActionsEnabled"].as_bool()
}

/// Look again for a notification [`ABSENCE_POLLS`] times over, and answer everything that
/// arrived — which this leg expects to be nothing.
async fn nothing_arrives(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
) -> Vec<Value> {
    let mut arrived: Vec<Value> = Vec::new();
    for _ in 0..ABSENCE_POLLS {
        arrived.extend(drain(router, case, region, url).await);
    }
    arrived
}

/// RULE: an action withheld because the alarm's actions were off is never delivered — not while
/// they are off, and not when they are turned back on; the next transition is what notifies.
#[tokio::test]
async fn a_withheld_action_is_not_delivered_when_the_switch_comes_back_on() {
    // (case, the Region the wiring lives in, how the queue grants SNS the send, the state the
    //  row's action list fires on, the member that list is configured under)
    let rows: &[(&str, &str, Grant, &str, &str)] = &[
        (
            "AlarmActions, fired by a move into ALARM",
            "us-west-2",
            Grant::ScopedToTopic,
            "ALARM",
            "AlarmActions",
        ),
        (
            "OKActions, fired by a move into OK in another Region",
            "eu-west-1",
            Grant::Unscoped,
            "OK",
            "OKActions",
        ),
    ];

    for (case, region, grant, firing, member) in rows {
        let router = router();
        let (topic, url) =
            given_topic_with_subscriber(&router, case, region, "late-delivery", *grant).await;

        // A static threshold over a series nothing publishes into, so the only thing that moves
        // this alarm's state is a force. `missing` is what keeps the alarm's own evaluation from
        // taking a forced state back to another one: "the current alarm state is maintained"
        // (`PutMetricAlarmInput$TreatMissingData`).
        let alarm = "suppression-is-not-deferred";
        let mut written = json!({
            "AlarmName": alarm,
            "Namespace": "Custom/LateDelivery",
            "MetricName": "Errors",
            "Statistic": "Average",
            "Period": 60,
            "EvaluationPeriods": 1,
            "Threshold": 1.0,
            "ComparisonOperator": "GreaterThanThreshold",
            "TreatMissingData": "missing",
        });
        written[*member] = json!([topic.clone()]);
        cw(&router, case, region, "PutMetricAlarm", &written).await;

        let resting = resting_state(firing);

        // The positive control: the switch is on by default, so the transition into the firing
        // state executes the list configured for it and the subscribed queue receives it.
        force(&router, case, region, alarm, resting, "resting before the baseline").await;
        force(&router, case, region, alarm, firing, "baseline").await;
        let delivered = drain_until(&router, case, region, &url, 1).await;
        assert_eq!(
            delivered.len(),
            1,
            "case {case:?}: the firing transition must reach the subscribed queue once, got \
             {delivered:?}"
        );
        assert_eq!(
            delivered[0]["NewStateReason"].as_str(),
            Some("baseline"),
            "case {case:?}: the notification must carry the reason its own transition supplied, \
             got {}",
            delivered[0]
        );

        // Off: the transition still happens, and nothing is delivered for as long as the queue
        // is watched — the alarm's own evaluation falling due over it again and again meanwhile.
        let reported = switch_actions(&router, case, region, alarm, false).await;
        assert_eq!(
            reported,
            Some(false),
            "case {case:?}: DisableAlarmActions must turn the switch off, got {reported:?}"
        );
        force(&router, case, region, alarm, resting, "resting while suppressed").await;
        force(&router, case, region, alarm, firing, "suppressed").await;
        let described = cw(
            &router,
            case,
            region,
            "DescribeAlarms",
            &json!({"AlarmNames": [alarm]}),
        )
        .await;
        assert_eq!(
            described["MetricAlarms"][0]["StateValue"].as_str(),
            Some(*firing),
            "case {case:?}: the suppressed transition must still move the alarm's state, got \
             {described}"
        );
        let withheld = nothing_arrives(&router, case, region, &url).await;
        assert!(
            withheld.is_empty(),
            "case {case:?}: nothing may be delivered while the actions are off, got {withheld:?}"
        );

        // Back on, with NOTHING forced: the withheld transition is not handed over late, by the
        // switch itself or by any evaluation the clock makes due while the queue is watched.
        let reported = switch_actions(&router, case, region, alarm, true).await;
        assert_eq!(
            reported,
            Some(true),
            "case {case:?}: EnableAlarmActions must turn the switch back on, got {reported:?}"
        );
        let late = nothing_arrives(&router, case, region, &url).await;
        assert!(
            late.is_empty(),
            "case {case:?}: an action withheld while the switch was off must not be delivered \
             once it is back on, got {late:?}"
        );

        // And the next transition notifies, carrying ITS own reason rather than the suppressed
        // one.
        force(&router, case, region, alarm, resting, "resting before the restored force").await;
        force(&router, case, region, alarm, firing, "restored").await;
        let restored = drain_until(&router, case, region, &url, 1).await;
        assert_eq!(
            restored.len(),
            1,
            "case {case:?}: the transition made with the switch back on must be delivered, and \
             only that one, got {restored:?}"
        );
        assert_eq!(
            restored[0]["NewStateReason"].as_str(),
            Some("restored"),
            "case {case:?}: the restored notification must carry its own transition's reason, \
             got {}",
            restored[0]
        );
        assert_eq!(
            restored[0]["NewStateValue"].as_str(),
            Some(*firing),
            "case {case:?}: the restored notification must carry the state moved to, got {}",
            restored[0]
        );
        // And only that one: the queue is watched again, so "one transition owes one
        // notification" is something this leg observes rather than something it assumes.
        let after = nothing_arrives(&router, case, region, &url).await;
        assert!(
            after.is_empty(),
            "case {case:?}: one transition owes one notification, got {after:?} after it"
        );
    }
}
