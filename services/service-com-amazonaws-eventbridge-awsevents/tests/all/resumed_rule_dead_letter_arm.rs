// SPDX-License-Identifier: CC0-1.0

//! A rule that is disabled and then RESUMED, read in the handover log this
//! service keeps — the record of every target invocation it decided, including the
//! refusal that is the dead-letter arm of such a rule — driven end to end over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through
//! the real `MultiServiceRouter` with Amazon SQS beside EventBridge on one engine.
//!
//! The RULE asserted here: a rule is evaluated only while its `State` is not
//! `DISABLED` (`RuleState` is `ENABLED | DISABLED |
//! ENABLED_WITH_ALL_CLOUDTRAIL_MANAGEMENT_EVENTS`, `smithy_query(query="shape",
//! shape="RuleState")`; `DisableRule`: "a disabled rule won't match any events"),
//! so an event published inside a disabled window is handed to NO target: not one
//! handover is decided for it, and none is decided for it LATE when the rule is
//! enabled again. The switch is read per PUBLICATION, so a rule switched back and
//! forth is silent for exactly the events published while it was off; from the
//! first event published after `EnableRule` one handover per target is decided
//! again, and what the target's own documents did with it — took it, or refused it
//! — is what the log records.
//!
//! What the queues receive and what the counters count under the same gate are
//! `tests/all/rule_state_gates_evaluation_and_dead_lettering.rs`' and
//! `tests/all/rule_state_gates_the_delivery_accounting.rs`' rules; the log is the
//! third observable, and the only one that names the handover per TARGET.
//!
//! The rows span the class rather than one recorded case: they differ along how
//! the rule reached `DISABLED` (created so; created `ENABLED` and disabled;
//! switched off, on and off again), along how many events the silent window
//! swallows, and along what the target's own policy does with the handover it is
//! finally given (grants the send, so the log records an invocation; grants
//! nothing, so it records a refusal).
//!
//! The harness (the router with EventBridge and Amazon SQS on one engine) is
//! `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::InvocationOutcome;

use crate::target_dispatch::{
    emulator, events, given_queue, given_queue_with_policy, invocations, Emulator, DETAIL_TYPE,
    SOURCE,
};

/// The custom bus, the rule and the target id every row below publishes through.
const BUS: &str = "handover-log.bus";
const RULE: &str = "handover-log-rule";
const TARGET_ID: &str = "queue";

/// One EventBridge call that must answer 200.
async fn served(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = events(emulator, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
    );
    answered
}

/// Publish one matching event onto the custom bus.
async fn publish(emulator: &Emulator, case: &str, marker: &str) {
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
}

/// Call `DisableRule`/`EnableRule` for the rule under test.
async fn state_call(emulator: &Emulator, case: &str, operation: &str) {
    served(
        emulator,
        case,
        operation,
        &json!({ "Name": RULE, "EventBusName": BUS }),
    )
    .await;
}

/// One row: the `State` the rule is created with, the state calls made before the
/// silent window, how many events that window swallows, and whether the target's
/// own policy grants the send it is finally given.
struct Row {
    case: &'static str,
    /// `None` states no `State` at all, which is `ENABLED`.
    created: Option<&'static str>,
    /// The state calls made, in order, before the silent window.
    switched: &'static [&'static str],
    silent_events: usize,
    target_grants: bool,
}

/// A disabled rule decides no handover, then or later; the first event after
/// `EnableRule` decides exactly one, carrying what the target did with it.
#[tokio::test]
async fn a_disabled_rule_decides_no_handover_and_the_resumed_rule_decides_one_per_event() {
    let rows = [
        Row {
            case: "a rule created ENABLED and then disabled, one silent event, a target \
                   granting the send",
            created: Some("ENABLED"),
            switched: &["DisableRule"],
            silent_events: 1,
            target_grants: true,
        },
        Row {
            case: "a rule created DISABLED, two silent events, a target granting nothing",
            created: Some("DISABLED"),
            switched: &[],
            silent_events: 2,
            target_grants: false,
        },
        Row {
            case: "a rule switched off, on and off again, three silent events, a target \
                   granting the send",
            created: None,
            switched: &["DisableRule", "EnableRule", "DisableRule"],
            silent_events: 3,
            target_grants: true,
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
        served(&emulator, case, "PutRule", &put_rule).await;

        let name = format!("handover-target-{index}");
        let (_, target_arn) = if row.target_grants {
            given_queue(&emulator, &name).await
        } else {
            given_queue_with_policy(&emulator, &name, None).await
        };
        let (_, dead_letter_arn) =
            given_queue(&emulator, &format!("handover-dead-letter-{index}")).await;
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

        for operation in row.switched {
            state_call(&emulator, case, operation).await;
        }
        for event in 0..row.silent_events {
            publish(&emulator, case, &format!("silent-{event}")).await;
        }
        let while_disabled = invocations(&emulator);
        assert!(
            while_disabled.is_empty(),
            "case {case:?}: a disabled rule hands nothing to its target, so it decides no \
             handover; got {while_disabled:?} after {} event(s)",
            row.silent_events
        );

        state_call(&emulator, case, "EnableRule").await;
        let on_enable = invocations(&emulator);
        assert!(
            on_enable.is_empty(),
            "case {case:?}: enabling a rule decides no handover for an event published while \
             it was disabled; got {on_enable:?}"
        );

        publish(&emulator, case, "resumed").await;
        let recorded = invocations(&emulator);
        assert_eq!(
            recorded.len(),
            1,
            "case {case:?}: expected exactly one handover for the first event after \
             EnableRule, got {recorded:?}"
        );
        let (rule, arn, outcome) = &recorded[0];
        assert_eq!(
            (rule.as_str(), arn.as_str()),
            (RULE, target_arn.as_str()),
            "case {case:?}: expected the handover to name the rule and its target, got \
             {recorded:?}"
        );
        if row.target_grants {
            assert!(
                matches!(outcome, InvocationOutcome::Invoked),
                "case {case:?}: a target whose policy grants the send takes the event, got \
                 {outcome:?}"
            );
        } else {
            assert!(
                matches!(outcome, InvocationOutcome::Failed { .. }),
                "case {case:?}: a target whose policy grants nothing refuses the event, got \
                 {outcome:?}"
            );
        }
    }
}
