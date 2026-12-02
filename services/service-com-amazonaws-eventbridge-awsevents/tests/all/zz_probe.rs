// SPDX-License-Identifier: CC0-1.0

//! A bus-to-bus forward under the SCOPED documents a client actually writes, end
//! to end over the wire through the real `MultiServiceRouter` with Amazon SQS, IAM
//! and CloudWatch mounted beside EventBridge — so what the forward did is read
//! where a client reads it: on the queue each bus's own rule delivers to.
//!
//! The RULE asserted here: a rule whose target names another event bus publishes
//! the event onto that bus UNDER THE ROLE the target names, and the copy is then
//! matched by that bus's own rules and handed to their targets. Both halves of the
//! decision are taken against the documents in force at that instant — the role's
//! own permissions for the publication (`events:PutEvents` on the destination bus)
//! and the destination queue's `Policy` for the delivery (`sqs:SendMessage` by
//! `events.amazonaws.com`, "for Amazon SQS queues, EventBridge relies on
//! resource-based policies") — so a document that NAMES the bus, the rule or the
//! rules of a bus admits exactly the same handovers a document that names every
//! resource does. A forwarded copy carries the published envelope and an `id` the
//! receiving bus minted, and the forward happens once: the bus that received it by
//! a forward does not forward it on.
//!
//! Why this suite beside `tests/all/bus_forward_happens_once.rs`, which pins the
//! hop limit over whole meshes: that one grants the forward and the deliveries
//! UNCONDITIONALLY, so it cannot see whether a SCOPED grant — the form a client
//! writes, conditioned on the ARN of the rule or of the bus whose rules invoke the
//! queue, and listing the destination buses by ARN rather than `*` — admits the
//! same handovers. The rows here differ along exactly that: how the queue's own
//! document is scoped (unconditional, `ArnLike` over the rules of the receiving
//! bus, `ArnEquals` on the one rule ARN that invokes it) and how the role's policy
//! names the destination (every resource, or the destination buses by ARN).
//!
//! The harness (the router with EventBridge, SQS, IAM and CloudWatch on one
//! engine) is `tests/all/target_dispatch.rs`'s, and the bus and rule helpers are
//! `tests/all/bus_forward_authorization.rs`'s, which every suite that NAMES the
//! bus a rule is on shares.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::SERVICE_PRINCIPAL;

use crate::bus_forward_authorization::{bus_arn, given_bus, given_rule};
use crate::target_dispatch::{
    drain, emulator, events, given_queue_with_policy, iam, xml_text, Emulator, DETAIL_TYPE, REGION,
    SOURCE,
};

/// The detail every publication below carries, so a delivered envelope is read as
/// the event the row published rather than as any event.
fn detail(nonce: &str) -> Value {
    json!({ "nonce": nonce })
}

/// The action a forward is made under, which is the publication onto the
/// destination bus.
const PUT_EVENTS_ACTION: &str = "events:PutEvents";

/// The action a queue's own document admits this service's deliveries under.
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// How long a delivery is waited for before the sink is read as not having
/// received, and how often it is read again meanwhile: generous, because what is
/// asserted is WHICH sinks received rather than how fast the host is.
const DELIVERY_BUDGET: Duration = Duration::from_secs(30);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// How a row scopes the `aws:SourceArn` of the grant in a queue's own `Policy`.
#[derive(Clone, Copy)]
enum QueueScope {
    /// No condition at all: every delivery this service makes is admitted.
    Unconditional,
    /// `ArnLike` over every rule of the bus whose rule invokes the queue.
    EveryRuleOfTheBus,
    /// `ArnEquals` on the ARN of the one rule that invokes the queue.
    TheInvokingRule,
}

/// How a row's role names the buses the forward publishes onto.
#[derive(Clone, Copy)]
enum RoleScope {
    /// `"Resource": "*"`.
    EveryResource,
    /// The destination buses, by ARN.
    TheDestinationBuses,
}

struct Row {
    case: &'static str,
    /// A label keeping one row's resources apart from another's.
    label: &'static str,
    queue: QueueScope,
    role: RoleScope,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an unconditional queue grant and a role naming every resource",
            label: "plain",
            queue: QueueScope::Unconditional,
            role: RoleScope::EveryResource,
        },
        Row {
            case: "a queue grant scoped to the receiving bus's rules",
            label: "bus-wide",
            queue: QueueScope::EveryRuleOfTheBus,
            role: RoleScope::TheDestinationBuses,
        },
        Row {
            case: "a queue grant scoped to the one rule that invokes it",
            label: "rule-exact",
            queue: QueueScope::TheInvokingRule,
            role: RoleScope::TheDestinationBuses,
        },
    ]
}

/// The document a queue carries for `scope`: this service's principal allowed
/// [`SEND_MESSAGE_ACTION`] on that queue, conditioned the way the row scopes it.
///
/// `source` is the `aws:SourceArn` pattern the condition names, which is the ARN of
/// the RULE whose target is being invoked — the key AWS publishes for a service
/// acting on a caller's behalf.
fn queue_policy(scope: QueueScope, source: String) -> impl Fn(&str) -> String {
    move |queue_arn: &str| {
        let mut statement = json!({
            "Sid": "AllowEventBridge",
            "Effect": "Allow",
            "Principal": { "Service": SERVICE_PRINCIPAL },
            "Action": SEND_MESSAGE_ACTION,
            "Resource": queue_arn,
        });
        match scope {
            QueueScope::Unconditional => {}
            QueueScope::EveryRuleOfTheBus => {
                statement["Condition"] = json!({ "ArnLike": { "aws:SourceArn": source } });
            }
            QueueScope::TheInvokingRule => {
                statement["Condition"] = json!({ "ArnEquals": { "aws:SourceArn": source } });
            }
        }
        json!({ "Version": "2012-10-17", "Statement": [statement] }).to_string()
    }
}

/// A role `events.amazonaws.com` may assume, carrying an inline policy that allows
/// the publication on the resources `scope` names.
async fn given_scoped_role(
    emulator: &Emulator,
    case: &str,
    name: &str,
    scope: RoleScope,
    buses: &[String],
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": SERVICE_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, created) = iam(
        emulator,
        "CreateRole",
        &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole answered {status}: {created}"
    );
    let arn = xml_text(&created, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: no role Arn in {created}"));
    let resource = match scope {
        RoleScope::EveryResource => json!("*"),
        RoleScope::TheDestinationBuses => json!(buses),
    };
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": [PUT_EVENTS_ACTION],
            "Resource": resource,
        }],
    })
    .to_string();
    let (status, written) = iam(
        emulator,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "forward"),
            ("PolicyDocument", &policy),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status}: {written}"
    );
    arn
}

/// Everything the queue at `url` holds once it holds `want` messages, so a
/// delivery still in flight is read again rather than read as missing; gives up
/// after [`DELIVERY_BUDGET`] so a delivery that never arrives fails the assertion
/// that follows instead of hanging.
async fn held_once(emulator: &Emulator, url: &str, want: usize) -> Vec<Value> {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut held: Vec<Value> = Vec::new();
    loop {
        held.extend(drain(emulator, url).await);
        if held.len() >= want || Instant::now() >= deadline {
            return held;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The envelopes of `messages`, each read out of the body a delivery carried.
fn envelopes(case: &str, where_from: &str, messages: &[Value]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| {
            let text = message["Body"].as_str().unwrap_or_default();
            serde_json::from_str(text).unwrap_or_else(|error| {
                panic!("case {case:?}: a body delivered on {where_from} is not JSON ({error}): {text:?}")
            })
        })
        .collect()
}

/// Publish one event onto `bus`, carrying `nonce` in its detail; answers the
/// `EventId` the publication minted.
async fn publish(emulator: &Emulator, case: &str, bus: &str, nonce: &str) -> String {
    let (status, body) = events(
        emulator,
        "PutEvents",
        &json!({
            "Entries": [{
                "EventBusName": bus,
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "Detail": detail(nonce).to_string(),
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutEvents answered {status} {body}"
    );
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutEvents reported a failed entry: {body}"
    );
    body["Entries"][0]["EventId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: PutEvents minted no EventId: {body}"))
        .to_string()
}

/// RULE: a forward is made under the role the target names and delivered under the
/// destination queue's own document, so a SCOPED pair of documents admits exactly
/// the handovers an unconditional pair does — and the copy that crossed the link is
/// not forwarded on.
#[tokio::test]
async fn a_forward_crosses_one_link_under_the_documents_a_client_scopes() {
    for row in rows() {
        let case = row.case;
        let label = row.label;
        // Three buses in a chain: the event is published on the middle one, whose
        // rule forwards onto the last one; the first one is the row's control —
        // nothing forwards onto it, so its sink must stay empty.
        let (first, middle, last) = (
            format!("{label}-first"),
            format!("{label}-middle"),
            format!("{label}-last"),
        );
        let emulator = emulator();
        for bus in [&first, &middle, &last] {
            given_bus(&emulator, case, bus).await;
        }
        let role = given_scoped_role(
            &emulator,
            case,
            &format!("{label}-forward-role"),
            row.role,
            &[bus_arn(&middle), bus_arn(&last)],
        )
        .await;

        // One sink per bus, each admitting the deliveries of its OWN bus's rule the
        // way the row scopes that grant.
        let sink_rule = |bus: &str| format!("{bus}-sink");
        let source_of = |bus: &str| match row.queue {
            QueueScope::Unconditional => String::new(),
            QueueScope::EveryRuleOfTheBus => format!(
                "arn:aws:events:{REGION}:{}:rule/{bus}/*",
                engine::emulator_account_id()
            ),
            QueueScope::TheInvokingRule => format!(
                "arn:aws:events:{REGION}:{}:rule/{bus}/{}",
                engine::emulator_account_id(),
                sink_rule(bus)
            ),
        };
        let mut sinks: Vec<(String, String, String)> = Vec::new();
        for bus in [&first, &middle, &last] {
            let policy = queue_policy(row.queue, source_of(bus));
            let (url, arn) = given_queue_with_policy(
                &emulator,
                &format!("{bus}-sink-queue"),
                Some(&policy),
            )
            .await;
            sinks.push((bus.clone(), url, arn));
        }

        // The rules: a sink on every bus, and a bus target on the middle and the
        // last one, so the hop limit is what stops the chain rather than a missing
        // target.
        for (bus, _, arn) in &sinks {
            given_rule(
                &emulator,
                case,
                bus,
                &sink_rule(bus),
                json!([{ "Id": "sink", "Arn": arn }]),
            )
            .await;
        }
        given_rule(
            &emulator,
            case,
            &middle,
            &format!("{middle}-forwards"),
            json!([{ "Id": "bus", "Arn": bus_arn(&last), "RoleArn": role }]),
        )
        .await;
        given_rule(
            &emulator,
            case,
            &last,
            &format!("{last}-forwards"),
            json!([{ "Id": "bus", "Arn": bus_arn(&first), "RoleArn": role }]),
        )
        .await;

        let event_id = publish(&emulator, case, &middle, label).await;

        // The two sinks that must receive are read first, each until it holds the
        // one copy: once both have, this publication's routing and delivery are
        // done, so the control sink is read as EMPTY rather than as not yet
        // delivered to.
        let on_middle = held_once(&emulator, &sinks[1].1, 1).await;
        let on_last = held_once(&emulator, &sinks[2].1, 1).await;
        let on_first = drain(&emulator, &sinks[0].1).await;

        let direct = envelopes(case, &middle, &on_middle);
        let forwarded = envelopes(case, &last, &on_last);
        assert_eq!(
            direct.len(),
            1,
            "case {case:?}: expected the publication on {middle} to reach its own sink, got \
             {direct:?}"
        );
        assert_eq!(
            forwarded.len(),
            1,
            "case {case:?}: expected the forward onto {last} to reach that bus's sink, got \
             {forwarded:?}"
        );
        assert!(
            on_first.is_empty(),
            "case {case:?}: the copy on {last} arrived by a forward, so it is not forwarded on \
             and {first} holds nothing, got {on_first:?}"
        );

        // What crossed the link is the event that was published, under an id the
        // receiving bus minted. The published values are asserted on the direct
        // copy first, so the comparison that follows cannot hold by both copies
        // being silent about a member.
        let published: [(&str, Value); 4] = [
            ("source", json!(SOURCE)),
            ("detail-type", json!(DETAIL_TYPE)),
            ("detail", detail(label)),
            ("resources", json!([])),
        ];
        for (member, value) in &published {
            assert_eq!(
                direct[0][member], *value,
                "case {case:?}: expected the direct delivery to carry the published {member} \
                 {value:?}, got {:?}",
                direct[0][member]
            );
        }
        for member in ["source", "detail-type", "detail", "resources"] {
            assert_eq!(
                forwarded[0][member], direct[0][member],
                "case {case:?}: the forwarded copy carries the published {member}, got {:?} \
                 against {:?}",
                forwarded[0][member], direct[0][member]
            );
        }
        assert_eq!(
            direct[0]["id"].as_str().unwrap_or_default(),
            event_id,
            "case {case:?}: the bus the event was published on delivers it under the id \
             PutEvents answered, got {:?}",
            direct[0]
        );
        let minted = forwarded[0]["id"].as_str().unwrap_or_default();
        assert!(
            !minted.is_empty() && minted != event_id,
            "case {case:?}: the copy that crossed the link carries an id of its own, got \
             {minted:?} for a publication of {event_id:?}"
        );
    }
}
