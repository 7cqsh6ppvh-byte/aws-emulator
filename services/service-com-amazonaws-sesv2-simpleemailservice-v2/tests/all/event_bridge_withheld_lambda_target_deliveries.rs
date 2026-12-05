// SPDX-License-Identifier: CC0-1.0

//! Which Lambda targets of a bus carrying a SESv2 email event are invoked, and which are not:
//! a function whose resource-based policy admits this invocation runs, and one whose policy
//! does not — or whose rule's `EventPattern` does not match the envelope — is never handed the
//! event at all, while the grant a client adds afterwards decides the deliveries that follow
//! it.
//!
//! The RULE pinned here: **an event published onto a bus is handed to the targets of every
//! rule of that bus whose `EventPattern` matches it, and each handover to a Lambda target is
//! decided on its own against that function's resource-based policy — "for Lambda functions,
//! Amazon SNS topics and Amazon SQS queues, EventBridge relies on resource-based policies" —
//! evaluated for the INVOKING rule, so a statement admitting `lambda:InvokeFunction` to
//! `events.amazonaws.com` whose `SourceArn` names that rule (or an ARN pattern covering it)
//! admits the invocation, one scoped to another resource does not, a function carrying no such
//! statement is not invoked, and a rule whose pattern does not match hands its targets
//! nothing.**
//!
//! That asymmetry is what makes the NEGATIVE half of such a deployment observable: a client
//! that wires SES telemetry to a function through EventBridge has to be able to tell "the event
//! was never published" from "this rule did not match it" and from "this target may not be
//! invoked", and each of those is a different remedy. So every leg is read against ONE
//! published event: the admitted targets run — which is what proves the event was published and
//! routed at all — and the withheld ones do not, until a grant naming the invoking rule is
//! added and the next event reaches the very target that was withheld.
//!
//! Six crates have to agree for that to hold, so the suite drives the harness of
//! [`super::event_bridge_rule_invokes_a_lambda_target`] (the positive path of the same
//! pipeline over those six crates on one engine) rather than a second copy of it; what only
//! this suite adds is the set of withheld deliveries beside the admitted ones.
//!
//! The targets differ along what the rule generalises over: WHICH document withholds the
//! delivery (no statement at all, a statement scoped to another rule's ARN, a rule pattern that
//! does not match), the FORM of the scoping ARN that admits it (the invoking rule's own ARN, and
//! an ARN pattern covering every rule of the account), and WHEN the grant was made (before the
//! event, and after an event the same target was withheld).

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::event_bridge_event_destination_delivery::SUCCESS;
use crate::event_bridge_rule_invokes_a_lambda_target::{
    one_email_event, Emulator, EVENTS_PRINCIPAL, INVOKE_ACTION,
};

/// The configuration set every send here goes through, and the one event type its EventBridge
/// destination publishes: the acceptance of the message, which is the event the matching rule
/// names.
const SET: &str = "withheld-relay-set";
const MATCHED_EVENT_TYPES: &[&str] = &["SEND"];

/// The `detail-type` Amazon SES publishes that acceptance under, which the matching rule's
/// pattern names.
const SENT_DETAIL_TYPE: &str = "Email Sent";

/// A `detail-type` of the same source that no send here produces, which is what the
/// mismatched rule's pattern names: SES publishes it for a recipient's click on a tracked link
/// (`EventType` `CLICK`, see `crate::ops::types::EVENT_TYPE_VALUES`), which no send here asks
/// for.
const UNPRODUCED_DETAIL_TYPE: &str = "Email Clicked";

/// The two rules of the bus: one whose pattern names the event every send here produces, and
/// one whose pattern names the event none of them produces.
const MATCHING_RULE: &str = "withheld-relay-matching";
const MISMATCHED_RULE: &str = "withheld-relay-mismatched";

/// How long an observation of work the clock owes — a function becoming `Active`, the
/// publication, the handover and the handler's own relay — waits before giving up, and how long
/// between two looks. Generous on purpose: what is under test is that the work happens at all,
/// never how fast this host gets to it, and nothing waits for the deadline.
const BUDGET: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// How many further reads confirm that what the relay queue holds has settled, so a target that
/// must not be invoked is read again after the admitted ones have already written. Each pass
/// reads the queue and yields to the runtime; nothing here waits for a span.
const SETTLED_READS: usize = 64;

/// The handler every function here runs: it relays the `detail-type` it was handed onto the
/// relay queue, stamped with the marker of the TARGET that was invoked, so one queue tells the
/// targets apart.
const RELAY_SOURCE: &str = r#"
import json
import os

import boto3


def lambda_handler(event, context):
    boto3.client("sqs").send_message(
        QueueUrl=os.environ["RELAY_QUEUE_URL"],
        MessageBody=json.dumps(
            {"target": "TARGET_MARKER", "detail-type": event["detail-type"]},
            sort_keys=True,
        ),
    )
    return {"relayed": event["detail-type"]}
"#;

/// What a target's grant is scoped to, which is what decides whether the invoking rule's
/// handover is admitted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Grant {
    /// No statement at all: the function has granted this service nothing.
    None,
    /// A statement whose `SourceArn` names the rule that invokes this target.
    ItsOwnRule,
    /// A statement whose `SourceArn` is an ARN pattern covering every rule of the account —
    /// "Lambda configures the comparison using the `StringLike` operator"
    /// (`smithy_query(query="doc",shape="AddPermissionRequest",member="SourceArn")`), so a
    /// wildcard in the ARN matches.
    EveryRule,
    /// A statement whose `SourceArn` names ANOTHER rule of the same bus.
    AnotherRule,
}

/// One target of the deployment: the marker its handler stamps its writes with, the rule that
/// targets it, what its policy grants, and whether that adds up to an invocation.
struct Target {
    case: &'static str,
    marker: &'static str,
    rule: &'static str,
    grant: Grant,
    invoked: bool,
}

const TARGETS: &[Target] = &[
    Target {
        case: "the matching rule's target whose grant names that rule is invoked",
        marker: "granted",
        rule: MATCHING_RULE,
        grant: Grant::ItsOwnRule,
        invoked: true,
    },
    Target {
        case: "the matching rule's target whose grant covers every rule is invoked",
        marker: "granted-by-pattern",
        rule: MATCHING_RULE,
        grant: Grant::EveryRule,
        invoked: true,
    },
    Target {
        case: "the matching rule's target carrying no grant at all is not invoked",
        marker: "ungranted",
        rule: MATCHING_RULE,
        grant: Grant::None,
        invoked: false,
    },
    Target {
        case: "the matching rule's target whose grant names another rule is not invoked",
        marker: "granted-elsewhere",
        rule: MATCHING_RULE,
        grant: Grant::AnotherRule,
        invoked: false,
    },
    Target {
        case: "the granted target of the rule whose pattern does not match is not invoked",
        marker: "mismatched",
        rule: MISMATCHED_RULE,
        grant: Grant::ItsOwnRule,
        invoked: false,
    },
];

/// The marker of the target the grant added mid-flight is about: the one that carried no
/// statement while the first event was routed.
const REPAIRED: &str = "ungranted";

/// The handler of the target `marker` names.
fn relay_source(marker: &str) -> String {
    RELAY_SOURCE.replace("TARGET_MARKER", marker)
}

/// The function name the target `marker` names is deployed under.
fn function_name(marker: &str) -> String {
    format!("withheld-relay-{marker}")
}

/// The ARN pattern covering every rule of the account the rule `rule_arn` belongs to: that
/// ARN's own resource type with `*` for the rule's name.
fn every_rule_arn(rule_arn: &str) -> String {
    let (prefix, _) = rule_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("a rule ARN names a rule resource, got {rule_arn:?}"));
    format!("{prefix}/*")
}

/// Grant `events.amazonaws.com` the invocation of `function`, scoped to `source_arn` when the
/// grant names one: "for Lambda functions, Amazon SNS topics and Amazon SQS queues, EventBridge
/// relies on resource-based policies" (`PutTargets`).
async fn grant_invoke(
    emulator: &Emulator,
    case: &str,
    function: &str,
    statement_id: &str,
    source_arn: Option<&str>,
) {
    let mut body = json!({
        "StatementId": statement_id,
        "Action": INVOKE_ACTION,
        "Principal": EVENTS_PRINCIPAL,
    });
    if let Some(source_arn) = source_arn {
        body["SourceArn"] = json!(source_arn);
    }
    let (status, granted) = emulator
        .lambda(
            "POST",
            &format!("/2015-03-31/functions/{function}/policy"),
            &body,
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: AddPermission must answer 201, got {status} {granted}"
    );
}

/// Whether any body `held` carries was written by the target `marker` names.
fn wrote(held: &[Value], marker: &str) -> bool {
    held.iter().any(|body| body["target"] == json!(marker))
}

/// How many bodies `held` carries were written by the target `marker` names for the event
/// `detail_type` names.
fn writes_of(held: &[Value], marker: &str, detail_type: &str) -> usize {
    held.iter()
        .filter(|body| {
            body["target"] == json!(marker) && body["detail-type"] == json!(detail_type)
        })
        .count()
}

/// Drain the relay queue until every target `markers` names has written to it, reporting every
/// body seen. The wait is on that CONDITION, never on a span.
async fn drain_until_wrote(
    emulator: &Emulator,
    case: &str,
    url: &str,
    markers: &[&str],
) -> Vec<Value> {
    let deadline = Instant::now() + BUDGET;
    let mut held: Vec<Value> = Vec::new();
    loop {
        held.extend(emulator.relayed(case, url).await);
        let every = markers.iter().all(|marker| wrote(&held, marker));
        if every || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Keep reading the relay queue after the admitted targets have written, adding whatever else
/// arrives to `held`, so a target that must not be invoked is judged on a queue that has
/// settled. Each pass yields to the runtime rather than waiting for a span.
async fn drain_until_settled(emulator: &Emulator, case: &str, url: &str, held: &mut Vec<Value>) {
    for _ in 0..SETTLED_READS {
        ::tokio::task::yield_now().await;
        held.extend(emulator.relayed(case, url).await);
    }
}

/// The whole deployment of this suite on one emulator: the relay queue, the five functions, the
/// two rules targeting them, and each function's own grant. Answers the relay queue's url and
/// the ARN of the rule whose pattern matches the event every send produces.
async fn given_deployment(emulator: &Emulator, case: &str) -> (String, String) {
    let (relay_url, relay_arn) = emulator
        .given_relay_queue(case, "withheld-relay-queue")
        .await;
    let role_arn = emulator
        .given_execution_role(case, "withheld-relay-role", &relay_arn)
        .await;

    // Every function first, so each rule's targets exist before the rule names them, and every
    // rule before any grant, because a grant is scoped to the ARN of the rule that invokes it.
    let mut functions: Vec<(&Target, String)> = Vec::with_capacity(TARGETS.len());
    for target in TARGETS {
        let arn = emulator
            .given_function(
                case,
                &function_name(target.marker),
                &role_arn,
                &relay_url,
                &relay_source(target.marker),
            )
            .await;
        functions.push((target, arn));
    }

    let mut rule_arns: Vec<(&str, String)> = Vec::with_capacity(2);
    for (rule, pattern) in [
        (MATCHING_RULE, one_email_event(SENT_DETAIL_TYPE)),
        (MISMATCHED_RULE, one_email_event(UNPRODUCED_DETAIL_TYPE)),
    ] {
        let targets: Vec<Value> = functions
            .iter()
            .filter(|(target, _)| target.rule == rule)
            .map(|(target, arn)| json!({"Id": target.marker, "Arn": arn}))
            .collect();
        let created = emulator
            .events(
                case,
                "PutRule",
                &json!({
                    "Name": rule,
                    "EventPattern": pattern.to_string(),
                    "State": "ENABLED",
                }),
            )
            .await;
        let rule_arn = created["RuleArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: PutRule reported no RuleArn: {created}"))
            .to_string();
        let answered = emulator
            .events(
                case,
                "PutTargets",
                &json!({"Rule": rule, "Targets": targets}),
            )
            .await;
        assert_eq!(
            answered["FailedEntryCount"],
            json!(0),
            "case {case:?}: PutTargets reported a failed entry: {answered}"
        );
        rule_arns.push((rule, rule_arn));
    }
    let arn_of = |wanted: &str| -> String {
        rule_arns
            .iter()
            .find(|(rule, _)| *rule == wanted)
            .map(|(_, arn)| arn.clone())
            .unwrap_or_else(|| panic!("case {case:?}: no ARN was held for the rule {wanted:?}"))
    };

    for (target, _) in &functions {
        let scoped = match target.grant {
            Grant::None => None,
            Grant::ItsOwnRule => Some(arn_of(target.rule)),
            Grant::EveryRule => Some(every_rule_arn(&arn_of(target.rule))),
            // The other rule of the same bus, so the ONLY thing withholding this target's
            // invocation is which resource its grant is scoped to.
            Grant::AnotherRule => Some(arn_of(MISMATCHED_RULE)),
        };
        if let Some(source_arn) = scoped {
            grant_invoke(
                emulator,
                target.case,
                &function_name(target.marker),
                "AllowEventBridgeInvoke",
                Some(&source_arn),
            )
            .await;
        }
    }

    emulator.given_verified_sender(case).await;
    emulator
        .given_destination(case, SET, MATCHED_EVENT_TYPES)
        .await;
    (relay_url, arn_of(MATCHING_RULE))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_email_event_reaches_the_rule_targets_the_documents_in_force_admit() {
    let case = "two rules over one SES email event, five targets, four grants";
    let emulator = Emulator::new();
    let (relay_url, matching_rule_arn) = given_deployment(&emulator, case).await;

    // ONE send, so one SEND event on the bus — and every leg below is a verdict about that
    // same event.
    emulator.send(case, SET, SUCCESS).await;

    // The admitted targets run, which is what proves the event was published onto the bus and
    // routed at all; the queue is then read until it has settled, so the targets that must not
    // be invoked are judged after the others have had their chance.
    let admitted: Vec<&str> = TARGETS
        .iter()
        .filter(|target| target.invoked)
        .map(|target| target.marker)
        .collect();
    let mut held = drain_until_wrote(&emulator, case, &relay_url, &admitted).await;
    drain_until_settled(&emulator, case, &relay_url, &mut held).await;
    for target in TARGETS {
        let case = target.case;
        let writes = writes_of(&held, target.marker, SENT_DETAIL_TYPE);
        let expected = usize::from(target.invoked);
        assert_eq!(
            writes, expected,
            "case {case:?}: expected the one {SENT_DETAIL_TYPE:?} event to reach \
             {:?} {expected} time(s), got {writes} among {held:?}",
            target.marker
        );
    }

    // The other half of the withheld legs: the grant a client adds decides the deliveries that
    // follow it, so the SAME target is invoked by the next event once a statement naming the
    // invoking rule admits this service — which is what tells a missing grant apart from an
    // event that was never published.
    grant_invoke(
        &emulator,
        case,
        &function_name(REPAIRED),
        "AllowEventBridgeInvokeAfterRepair",
        Some(&matching_rule_arn),
    )
    .await;
    emulator.send(case, SET, SUCCESS).await;
    let mut after = drain_until_wrote(&emulator, case, &relay_url, &[REPAIRED]).await;
    drain_until_settled(&emulator, case, &relay_url, &mut after).await;
    assert!(
        wrote(&after, REPAIRED),
        "case {case:?}: expected the grant just added to admit the next delivery to {:?}, got \
         {after:?}",
        function_name(REPAIRED)
    );
    // Nothing the next event changed about the OTHER withheld targets: their documents are the
    // ones they were, so neither is invoked by this event either.
    for target in TARGETS
        .iter()
        .filter(|target| !target.invoked && target.marker != REPAIRED)
    {
        let case = target.case;
        assert!(
            !wrote(&after, target.marker),
            "case {case:?}: expected {:?} never to be invoked, got {after:?}",
            target.marker
        );
    }
}
