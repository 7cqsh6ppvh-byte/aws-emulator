// SPDX-License-Identifier: CC0-1.0

//! What a rule's `State` decides about the rule's own TELEMETRY: the counters an
//! operator watches, read end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`
//! with Amazon SQS and CloudWatch beside EventBridge on one engine.
//!
//! The RULE asserted here: a rule is evaluated only while its `State` is not
//! `DISABLED` (`RuleState` is `ENABLED | DISABLED |
//! ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS`, `smithy_query(query="shape",
//! shape="RuleState")`; `DisableRule`: "a disabled rule won't match any events"),
//! so an event published inside a disabled window is matched by nothing and
//! therefore counted NOWHERE — not on the rule's routing counters, not on its
//! handover counters — and nothing is counted LATE once the rule is enabled
//! again. From the first event published after `EnableRule` the rule is evaluated
//! as before: the match is counted once, and a handover the target's own
//! documents refuse is counted once on `FailedInvocations` and once on
//! `InvocationsSentToDlq` exactly when the queue `Targets[].DeadLetterConfig.Arn`
//! names admits the dead-letter write — the write being the same
//! `sqs:SendMessage` by the same service principal, so that queue's own policy
//! decides it and one whose grant is scoped to another rule admits nothing.
//!
//! What the queues RECEIVE under the same gate is
//! `tests/all/rule_state_gates_evaluation_and_dead_lettering.rs`'s rule, and what
//! a dead letter's `ERROR_CODE`/`ERROR_MESSAGE` must say for one refusal class is
//! `tests/all/queue_policy_refusal_is_not_disclosed.rs`'s; neither is re-asserted
//! here. This suite is about the COUNTERS, which is the half an operator reads
//! when the queues are empty: a disabled window and a target nobody may write to
//! are indistinguishable on the queues and must not be on the series.
//!
//! The rows span the class rather than one recorded case: they differ along how
//! the rule reached `DISABLED` (created so, and created `ENABLED` then disabled),
//! along how many events the silent window swallows (so a rule that replayed them
//! on enable fails), and along the SPELLING of the dead-letter queue's grant —
//! unconditioned, scoped by `aws:SourceArn` to the invoking rule, and scoped to
//! ANOTHER rule's ARN, which is the one row where the refused delivery is counted
//! but no dead letter is parked.
//!
//! The harness (the router with EventBridge, Amazon SQS and CloudWatch on one
//! engine) is `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{
    FAILED_INVOCATIONS_METRIC, INVOCATIONS_METRIC, INVOCATIONS_SENT_TO_DLQ_METRIC,
    MATCHED_EVENTS_METRIC, TRIGGERED_RULES_METRIC,
};

use crate::target_dispatch::{
    drain, emulator, events, given_queue_with_policy, metric_sum, Emulator, DETAIL_TYPE, SOURCE,
};

/// The service principal a delivery to a resource-policy-governed target — and
/// the dead-letter write beside it — is made as. Written out here rather than
/// imported so a wrong constant in the implementation cannot make a row pass.
const SERVICE_PRINCIPAL: &str = "events.amazonaws.com";

/// The custom bus and the rule every row below publishes through, and the id of
/// the single target that rule carries.
const BUS: &str = "accounting.bus";
const RULE: &str = "accounted-rule";
const TARGET_ID: &str = "bare";

/// The dead-letter attribute naming the rule whose delivery failed, which is what
/// a consumer of that queue joins the letter to its rule by.
const RULE_ARN_ATTRIBUTE: &str = "RULE_ARN";

/// The bounds `PutTargets` is given for the target's `RetryPolicy`, the ones a
/// client that wants every retry AWS allows writes: `MaximumRetryAttempts` 185 and
/// `MaximumEventAgeInSeconds` 86400, each its member's published maximum
/// (`smithy_query(query="shape", shape="RetryPolicy")`). They are part of the row
/// because a refusal nothing retries must be counted as ONE failed invocation
/// however many retries the target allows.
const MAX_RETRY_ATTEMPTS: i64 = 185;
const MAX_EVENT_AGE_SECONDS: i64 = 86400;

/// How the DEAD-LETTER queue grants the write, which is the axis that decides
/// whether a refused delivery is parked as well as counted.
#[derive(Clone, Copy, Debug)]
enum DeadLetterGrant {
    /// `sqs:SendMessage` for the service principal, with no condition at all.
    Unconditioned,
    /// The same grant scoped by `aws:SourceArn` to the ARN of the rule being
    /// delivered for — the form AWS's own dead-letter guidance writes.
    ScopedToThisRule,
    /// The same grant scoped by `aws:SourceArn` to ANOTHER rule's ARN, which
    /// admits that rule's deliveries and no other's.
    ScopedToAnotherRule,
}

/// The policy document `grant` describes for the dead-letter queue `queue_arn`,
/// written for the rule `rule_arn` is the invoking rule's ARN.
fn dead_letter_policy(grant: DeadLetterGrant, queue_arn: &str, rule_arn: &str) -> String {
    let condition = match grant {
        DeadLetterGrant::Unconditioned => Value::Null,
        DeadLetterGrant::ScopedToThisRule => {
            json!({ "ArnEquals": { "aws:SourceArn": rule_arn } })
        }
        DeadLetterGrant::ScopedToAnotherRule => json!({
            "ArnEquals": { "aws:SourceArn": format!("{rule_arn}-elsewhere") },
        }),
    };
    let mut statement = json!({
        "Sid": "AllowEventBridgeDeadLetter",
        "Effect": "Allow",
        "Principal": { "Service": SERVICE_PRINCIPAL },
        "Action": "sqs:SendMessage",
        "Resource": queue_arn,
    });
    if !condition.is_null() {
        statement["Condition"] = condition;
    }
    json!({ "Version": "2012-10-17", "Statement": [statement] }).to_string()
}

/// One EventBridge call that must answer 200.
async fn served(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = events(emulator, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
    );
    answered
}

/// Publish one matching event onto the custom bus, and answer its `EventId`.
async fn publish(emulator: &Emulator, case: &str, marker: &str) -> String {
    let answered = served(
        emulator,
        case,
        "PutEvents",
        &json!({
            "Entries": [{
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": json!({ "marker": marker }).to_string(),
                "EventBusName": BUS,
            }],
        }),
    )
    .await;
    assert_eq!(
        answered["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents reported a failed entry: {answered}"
    );
    let event_id = answered["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !event_id.is_empty(),
        "case {case:?}: PutEvents answered no EventId: {answered}"
    );
    event_id
}

/// The `State` `DescribeRule` reports for the rule under test.
async fn rule_state(emulator: &Emulator, case: &str) -> String {
    let described = served(
        emulator,
        case,
        "DescribeRule",
        &json!({ "Name": RULE, "EventBusName": BUS }),
    )
    .await;
    described["State"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// What each counter of the rule under test sums to, in the order
/// [`COUNTERS`] names them.
async fn counters(emulator: &Emulator) -> Vec<f64> {
    let mut sums = Vec::with_capacity(COUNTERS.len());
    for metric in COUNTERS {
        sums.push(metric_sum(emulator, metric, BUS, RULE).await);
    }
    sums
}

/// The counters a row reads, each one EventBridge publishes for a rule: the two
/// that count what the bus's routing table did with an event, and the three that
/// count what became of the handover it decided.
const COUNTERS: [&str; 5] = [
    MATCHED_EVENTS_METRIC,
    TRIGGERED_RULES_METRIC,
    INVOCATIONS_METRIC,
    FAILED_INVOCATIONS_METRIC,
    INVOCATIONS_SENT_TO_DLQ_METRIC,
];

/// One row: how the rule reaches `DISABLED`, how many events are published while
/// it is, and how the dead-letter queue grants the write.
struct Row {
    case: &'static str,
    /// The `State` `PutRule` states, or `None` to state none at all (which is
    /// `ENABLED`, so such a row is disabled by `DisableRule`).
    created: Option<&'static str>,
    /// Whether `DisableRule` is called before the silent window.
    disable_call: bool,
    silent_events: usize,
    grant: DeadLetterGrant,
    /// Whether the dead-letter queue admits the write, which is what `grant`
    /// decides.
    parks: bool,
}

/// A disabled rule is counted nowhere, and the first event after `EnableRule` is
/// counted once — as a match, as a failed invocation, and as a dead letter
/// exactly where the dead-letter queue admits the write.
#[tokio::test]
async fn a_disabled_rule_counts_nothing_and_the_resumed_rule_counts_each_refusal_once() {
    let rows = [
        Row {
            case: "a rule created ENABLED and then disabled, one silent event, an \
                   unconditioned dead-letter grant",
            created: Some("ENABLED"),
            disable_call: true,
            silent_events: 1,
            grant: DeadLetterGrant::Unconditioned,
            parks: true,
        },
        Row {
            case: "a rule created DISABLED, three silent events, a dead-letter grant scoped to \
                   this rule",
            created: Some("DISABLED"),
            disable_call: false,
            silent_events: 3,
            grant: DeadLetterGrant::ScopedToThisRule,
            parks: true,
        },
        Row {
            case: "a rule created with no State and then disabled, two silent events, a \
                   dead-letter grant scoped to another rule",
            created: None,
            disable_call: true,
            silent_events: 2,
            grant: DeadLetterGrant::ScopedToAnotherRule,
            parks: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let emulator = emulator();
        served(&emulator, case, "CreateEventBus", &json!({ "Name": BUS })).await;

        let pattern = json!({ "source": [SOURCE] }).to_string();
        let mut put_rule = json!({ "Name": RULE, "EventPattern": pattern, "EventBusName": BUS });
        if let Some(state) = row.created {
            put_rule["State"] = json!(state);
        }
        let rule_arn = served(&emulator, case, "PutRule", &put_rule).await["RuleArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            !rule_arn.is_empty(),
            "case {case:?}: PutRule answered no RuleArn"
        );

        // The TARGET queue carries no policy at all, so every handover it is
        // given is refused and the failure counters are the only place the
        // delivery shows up.
        let (target_url, target_arn) =
            given_queue_with_policy(&emulator, &format!("bare-target-{index}"), None).await;
        let grant = row.grant;
        let invoking = rule_arn.clone();
        let policy = move |queue_arn: &str| dead_letter_policy(grant, queue_arn, &invoking);
        let (dead_letter_url, dead_letter_arn) = given_queue_with_policy(
            &emulator,
            &format!("dead-letter-{index}"),
            Some(&policy),
        )
        .await;

        let put_targets = served(
            &emulator,
            case,
            "PutTargets",
            &json!({
                "Rule": RULE,
                "EventBusName": BUS,
                "Targets": [{
                    "Id": TARGET_ID,
                    "Arn": target_arn,
                    "RetryPolicy": {
                        "MaximumRetryAttempts": MAX_RETRY_ATTEMPTS,
                        "MaximumEventAgeInSeconds": MAX_EVENT_AGE_SECONDS,
                    },
                    "DeadLetterConfig": { "Arn": dead_letter_arn },
                }],
            }),
        )
        .await;
        assert_eq!(
            put_targets["FailedEntryCount"],
            json!(0),
            "case {case:?}: PutTargets reported a failed entry: {put_targets}"
        );

        if row.disable_call {
            served(
                &emulator,
                case,
                "DisableRule",
                &json!({ "Name": RULE, "EventBusName": BUS }),
            )
            .await;
        }
        let state = rule_state(&emulator, case).await;
        assert_eq!(
            state, "DISABLED",
            "case {case:?}: expected the rule to read back DISABLED, got {state:?}"
        );

        // The silent window: every event published inside it is evaluated by
        // nothing, so nothing is counted for it.
        let mut silent = Vec::with_capacity(row.silent_events);
        for event in 0..row.silent_events {
            silent.push(publish(&emulator, case, &format!("silent-{event}")).await);
        }
        let while_disabled = counters(&emulator).await;
        assert_eq!(
            while_disabled,
            vec![0.0; COUNTERS.len()],
            "case {case:?}: expected a disabled rule to be counted nowhere over {COUNTERS:?}, \
             got {while_disabled:?} after {} event(s)",
            row.silent_events
        );

        served(
            &emulator,
            case,
            "EnableRule",
            &json!({ "Name": RULE, "EventBusName": BUS }),
        )
        .await;
        let state = rule_state(&emulator, case).await;
        assert_eq!(
            state, "ENABLED",
            "case {case:?}: expected the rule to read back ENABLED, got {state:?}"
        );
        // Enabling evaluates nothing that was published while the rule was
        // disabled, so the counters stand exactly where the window left them.
        let on_enable = counters(&emulator).await;
        assert_eq!(
            on_enable,
            vec![0.0; COUNTERS.len()],
            "case {case:?}: enabling a rule evaluates no event published while it was \
             disabled, so nothing is counted for one; got {on_enable:?}"
        );

        let resumed = publish(&emulator, case, "resumed").await;
        let after = counters(&emulator).await;
        let expected = vec![
            // The match is counted once, whatever became of the handover it
            // decided.
            1.0,
            1.0,
            // Nothing was invoked: the target's own policy granted nothing.
            0.0,
            // One permanently refused invocation, however many retries the
            // target's `RetryPolicy` allows — a refusal nothing retries.
            1.0,
            // And one event parked, exactly where the dead-letter queue's own
            // policy admits the write.
            f64::from(u8::from(row.parks)),
        ];
        assert_eq!(
            after, expected,
            "case {case:?}: expected {expected:?} over {COUNTERS:?} for the first event after \
             EnableRule ({resumed}), got {after:?}"
        );

        // And the queues: the un-policied target receives nothing in any state,
        // while the dead-letter queue holds the resumed event alone — never one
        // from the silent window.
        let delivered = drain(&emulator, &target_url).await;
        assert!(
            delivered.is_empty(),
            "case {case:?}: a target granting nothing receives nothing, got {delivered:?}"
        );
        let parked = drain(&emulator, &dead_letter_url).await;
        assert_eq!(
            parked.len(),
            usize::from(row.parks),
            "case {case:?}: expected {} dead letter(s), got {parked:?}",
            usize::from(row.parks)
        );
        for message in &parked {
            let body: Value = serde_json::from_str(message["Body"].as_str().unwrap_or_default())
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: the dead letter's body is not JSON ({error})")
                });
            assert_eq!(
                body["id"],
                json!(resumed),
                "case {case:?}: expected the dead letter to carry the resumed event, got {body}"
            );
            assert!(
                !silent.contains(&body["id"].as_str().unwrap_or_default().to_string()),
                "case {case:?}: an event published while the rule was disabled was parked: \
                 {body}"
            );
            assert_eq!(
                message["MessageAttributes"][RULE_ARN_ATTRIBUTE]["StringValue"],
                json!(rule_arn),
                "case {case:?}: expected the dead letter to name the rule, got {message:?}"
            );
        }
    }
}
