// SPDX-License-Identifier: CC0-1.0

//! WHEN a forced transition's action has been executed: by the time `SetAlarmState` ANSWERS.
//!
//! The RULE under test: **a `SetAlarmState` that moves an alarm's `StateValue` has already
//! executed the actions configured for the state it moved to by the time it answers, so a
//! consumer that reads the subscribed queue once, waiting for nothing, finds the notification
//! there — and while the alarm's `ActionsEnabled` is false that same read finds nothing, the
//! transition itself happening either way.** "Temporarily sets the state of an alarm for testing
//! purposes. When the updated state differs from the previous value, the action configured for the
//! appropriate state is invoked. For example, if your alarm is configured to send an Amazon SNS
//! message when an alarm is triggered, temporarily changing the alarm state to ALARM sends an SNS
//! message." (`smithy_query(query="operation",operation="SetAlarmState")`), and `ActionsEnabled` is
//! the switch: "Indicates whether actions should be executed during any changes to the alarm
//! state" (`MetricAlarm$ActionsEnabled`).
//!
//! What only this suite pins is the WHEN. Every sibling suite reads the queue in a POLLING loop or
//! with a long poll ([`crate::forced_transition_notification`],
//! [`crate::forced_state_actions`], and the started-binary suites of `core/router`), which is what
//! a client waiting for an asynchronous notification does — and which passes just as well for an
//! emulator that executes the action some seconds after the forcing call returned. A consumer that
//! measures how long the delivery took, and then scales a later observation window by what it
//! measured, is reading exactly that span: so the span is asserted here, by reading the queue ONCE
//! with `WaitTimeSeconds` left at its default of no wait at all, immediately after the force. No
//! row sleeps, polls or looks at the clock: a notification the emulator had not published yet when
//! it answered is a failure this suite reports rather than one it waits out.
//!
//! The rows differ along what the rule generalises over: which state is forced and therefore which
//! of the three action lists selects the targets ("The actions to execute when this alarm
//! transitions to the ALARM state from any other state", `PutMetricAlarmInput$AlarmActions`, and
//! the same sentence for `OKActions` and `InsufficientDataActions`), the state the alarm is moved
//! out of, and how many topics that list carries — one, and two, which fan the one transition out
//! to two subscribed queues.
//!
//! Every row's alarm is written `TreatMissingData` `ignore` — "the current alarm state is
//! maintained" (`PutMetricAlarmInput$TreatMissingData`) — over a series nothing publishes into, so
//! the only thing that ever moves these alarms is a force this suite makes: what arrives on a queue
//! is the force's own notification whenever the host gets round to running the next line.

use serde_json::{json, Value};

use crate::harness::{
    element, emulator, given_queue, grant_sns_delivery_from, rpc, sns, subscribe_queue, Emulator,
    TARGET_PREFIX,
};

/// CloudWatch's signing name (`sigv4Name: monitoring`).
const CLOUDWATCH: &str = "monitoring";

/// The SQS signing name and `X-Amz-Target` prefix.
const SQS: (&str, &str) = ("sqs", "AmazonSQS");

/// Call one CloudWatch operation, requiring a 200.
async fn cw(emulator: &Emulator, operation: &str, body: &Value) -> Value {
    rpc(emulator, CLOUDWATCH, TARGET_PREFIX, operation, body).await
}

/// Call one SQS operation, requiring a 200.
async fn sqs(emulator: &Emulator, operation: &str, body: &Value) -> Value {
    rpc(emulator, SQS.0, SQS.1, operation, body).await
}

/// Read the queue at `url` ONCE, waiting for nothing: `WaitTimeSeconds` is left out, so the call
/// answers with what is on the queue at the instant it is made
/// (`ReceiveMessageRequest$WaitTimeSeconds` is "the duration (in seconds) for which the call waits
/// for a message to arrive in the queue before returning"; a queue's own
/// `ReceiveMessageWaitTimeSeconds` defaults to 0).
///
/// What it receives it DELETES, so a later read of the same queue counts only what arrived since.
/// Answers the alarm notification each message's SNS envelope carried.
async fn read_once(emulator: &Emulator, url: &str) -> Vec<Value> {
    let received = sqs(
        emulator,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    for message in &messages {
        if let Some(receipt) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                "DeleteMessage",
                &json!({"QueueUrl": url, "ReceiptHandle": receipt}),
            )
            .await;
        }
    }
    messages
        .iter()
        .map(|message| {
            let body = message["Body"].as_str().unwrap_or_default();
            let envelope: Value = serde_json::from_str(body)
                .unwrap_or_else(|error| panic!("the body is not an SNS envelope ({error}): {body}"));
            let inner = envelope["Message"].as_str().unwrap_or_default();
            serde_json::from_str(inner).unwrap_or_else(|error| {
                panic!("the message is not an alarm notification ({error}): {inner}")
            })
        })
        .collect()
}

/// How many messages the queue at `url` reports as available.
async fn available(emulator: &Emulator, url: &str) -> String {
    let attributes = sqs(
        emulator,
        "GetQueueAttributes",
        &json!({
            "QueueUrl": url,
            "AttributeNames": ["ApproximateNumberOfMessages"],
        }),
    )
    .await;
    attributes["Attributes"]["ApproximateNumberOfMessages"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Force `name` into `state` with `reason`.
async fn force(emulator: &Emulator, name: &str, state: &str, reason: &str) {
    cw(
        emulator,
        "SetAlarmState",
        &json!({"AlarmName": name, "StateValue": state, "StateReason": reason}),
    )
    .await;
}

/// Turn the actions of the alarm `name` on or off, and answer what `DescribeAlarms` then reports
/// for its `ActionsEnabled`.
async fn switch_actions(emulator: &Emulator, name: &str, enabled: bool) -> Option<bool> {
    let operation = if enabled {
        "EnableAlarmActions"
    } else {
        "DisableAlarmActions"
    };
    cw(emulator, operation, &json!({"AlarmNames": [name]})).await;
    let described = cw(emulator, "DescribeAlarms", &json!({"AlarmNames": [name]})).await;
    described["MetricAlarms"][0]["ActionsEnabled"].as_bool()
}

/// The `HistorySummary` texts of the alarm's `StateUpdate` history items — the record of the state
/// changes it went through, which is what tells a transition that happened and published nothing
/// from one that never happened at all.
async fn state_updates(emulator: &Emulator, name: &str) -> Vec<String> {
    let history = cw(
        emulator,
        "DescribeAlarmHistory",
        &json!({"AlarmName": name, "HistoryItemType": "StateUpdate"}),
    )
    .await;
    history["AlarmHistoryItems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| item["HistorySummary"].as_str().map(str::to_string))
        .collect()
}

/// Which action list a state's ARNs live on.
fn action_member(state: &str) -> &'static str {
    match state {
        "ALARM" => "AlarmActions",
        "OK" => "OKActions",
        _ => "InsufficientDataActions",
    }
}

/// One row: which state the force moves the alarm INTO, which state it is moved out of, and how
/// many topics the moved-to state's action list carries.
struct Row {
    case: &'static str,
    /// The state whose action list carries the row's topics, and which the row forces LAST.
    state: &'static str,
    /// The state the row forces FIRST: the alarm carries no action for it, so that force moves the
    /// alarm into place and publishes nothing.
    from: &'static str,
    /// How many topics the moved-to state's action list names, each with a queue of its own
    /// subscribed to it.
    topics: usize,
}

/// A topic with a queue of this emulator subscribed to it, the queue's policy granting the SNS
/// service principal the send and scoping it to that topic. Answers the topic's ARN and the
/// queue's url.
async fn given_topic_with_subscriber(emulator: &Emulator, name: &str) -> (String, String) {
    let (url, queue_arn) = given_queue(emulator, name).await;
    let topic = element(
        &sns(emulator, "CreateTopic", &[("Name", name)]).await,
        "TopicArn",
    );
    grant_sns_delivery_from(emulator, &url, &queue_arn, &[&topic]).await;
    subscribe_queue(emulator, &topic, &queue_arn).await;
    (topic, url)
}

/// RULE: the actions of the state a force moves an alarm into have been executed by the time that
/// force answers — the notification is on every subscribed queue at a read that waits for nothing —
/// and while `ActionsEnabled` is false that read finds nothing although the alarm still moved.
#[tokio::test]
async fn a_forced_transitions_action_is_already_delivered_when_the_call_answers() {
    let rows = [
        Row {
            case: "ALARM out of OK, one topic",
            state: "ALARM",
            from: "OK",
            topics: 1,
        },
        Row {
            case: "OK out of ALARM, one topic",
            state: "OK",
            from: "ALARM",
            topics: 1,
        },
        Row {
            case: "INSUFFICIENT_DATA out of OK, two topics",
            state: "INSUFFICIENT_DATA",
            from: "OK",
            topics: 2,
        },
    ];

    for row in rows {
        let Row {
            case,
            state,
            from,
            topics,
        } = row;
        let emulator = emulator();
        let mut arns: Vec<String> = Vec::with_capacity(topics);
        let mut urls: Vec<String> = Vec::with_capacity(topics);
        for index in 0..topics {
            let (topic, url) =
                given_topic_with_subscriber(&emulator, &format!("forced-target-{index}")).await;
            arns.push(topic);
            urls.push(url);
        }

        let alarm = "errors-high";
        let mut request = json!({
            "AlarmName": alarm,
            "Namespace": "Custom/ForcedDispatch",
            "MetricName": "Errors",
            "Statistic": "Average",
            "Period": 60,
            "EvaluationPeriods": 1,
            "Threshold": 1.0,
            "ComparisonOperator": "GreaterThanThreshold",
            // "ignore: the current alarm state is maintained" — nothing is published into this
            // series, so no evaluation of it ever moves this alarm and every transition below is
            // one this suite asked for.
            "TreatMissingData": "ignore",
        });
        // Only the moved-to state's list carries the topics, so the move into place has nothing to
        // execute and the move under test has exactly these ARNs.
        request[action_member(state)] = json!(arns);
        cw(&emulator, "PutMetricAlarm", &request).await;

        // Into place: a transition to a state this alarm carries no action for.
        force(&emulator, alarm, from, "moving the alarm into place").await;
        for (index, url) in urls.iter().enumerate() {
            let quiet = read_once(&emulator, url).await;
            assert!(
                quiet.is_empty(),
                "case {case:?}: queue {index} must receive nothing for a transition into a state \
                 the alarm carries no action for, got {quiet:?}"
            );
        }

        // The force under test. Nothing is waited for between it and the read: the notification is
        // on each queue already, or this row fails.
        force(&emulator, alarm, state, "delivered by the forcing call").await;
        for (index, url) in urls.iter().enumerate() {
            let delivered = read_once(&emulator, url).await;
            assert_eq!(
                delivered.len(),
                1,
                "case {case:?}: queue {index} must hold the notification when SetAlarmState has \
                 answered, got {delivered:?}"
            );
            let notification = &delivered[0];
            assert_eq!(
                (
                    notification["AlarmName"].as_str(),
                    notification["NewStateValue"].as_str(),
                    notification["OldStateValue"].as_str(),
                    notification["NewStateReason"].as_str(),
                ),
                (
                    Some(alarm),
                    Some(state),
                    Some(from),
                    Some("delivered by the forcing call"),
                ),
                "case {case:?}: queue {index} must hold the forced transition's own notification, \
                 got {notification}"
            );
            // One transition owes one notification, and that one is accounted for.
            let settled = read_once(&emulator, url).await;
            assert!(
                settled.is_empty(),
                "case {case:?}: queue {index} must hold nothing further after the one \
                 notification, got {settled:?}"
            );
        }

        // With the switch off, the same pair of forces moves the alarm and publishes nothing — read
        // the same way, waiting for nothing, so an emulator that published late would be caught by
        // the read after the NEXT force rather than hidden by a window.
        let reported = switch_actions(&emulator, alarm, false).await;
        assert_eq!(
            reported,
            Some(false),
            "case {case:?}: DisableAlarmActions must turn the switch off, got {reported:?}"
        );
        force(&emulator, alarm, from, "clearing while suppressed").await;
        force(&emulator, alarm, state, "suppressed").await;
        let moved = state_updates(&emulator, alarm).await;
        assert!(
            moved.iter().any(|summary| summary.ends_with(state)),
            "case {case:?}: the suppressed transition must still be recorded as a state update \
             into {state}, got {moved:?}"
        );
        for (index, url) in urls.iter().enumerate() {
            let withheld = read_once(&emulator, url).await;
            assert!(
                withheld.is_empty(),
                "case {case:?}: queue {index} must receive nothing while the actions are off, got \
                 {withheld:?}"
            );
            let waiting = available(&emulator, url).await;
            assert_eq!(
                waiting, "0",
                "case {case:?}: queue {index} must hold no message while the actions are off, got \
                 {waiting:?}"
            );
        }

        // And back on: the next differing transition is delivered by the call that makes it, and
        // what was withheld is not delivered late — so each queue holds exactly this one, carrying
        // this transition's own reason.
        let reported = switch_actions(&emulator, alarm, true).await;
        assert_eq!(
            reported,
            Some(true),
            "case {case:?}: EnableAlarmActions must turn the switch back on, got {reported:?}"
        );
        force(&emulator, alarm, from, "clearing before the restored force").await;
        force(&emulator, alarm, state, "restored").await;
        for (index, url) in urls.iter().enumerate() {
            let restored = read_once(&emulator, url).await;
            assert_eq!(
                restored.len(),
                1,
                "case {case:?}: queue {index} must hold the restored transition's notification \
                 when SetAlarmState has answered, got {restored:?}"
            );
            assert_eq!(
                (
                    restored[0]["NewStateValue"].as_str(),
                    restored[0]["NewStateReason"].as_str(),
                ),
                (Some(state), Some("restored")),
                "case {case:?}: queue {index} must hold the restored transition's own \
                 notification, got {}",
                restored[0]
            );
        }
    }
}
