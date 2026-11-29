// SPDX-License-Identifier: CC0-1.0

//! What a QUEUE target's own documents say decides the delivery, read in the
//! Amazon SQS store rather than asked of that service's API — so one publication
//! reaches every granting queue of every matched rule without a round trip per
//! target, and the account's event history records nothing for the decision.
//!
//! The RULE asserted here: whether a rule's Amazon SQS queue target accepts a
//! delivery is decided from THAT QUEUE's own current `Policy` ("for Lambda
//! functions, Amazon SNS topics and Amazon SQS queues, EventBridge relies on
//! resource-based policies", `PutTargets`), and the decision is EventBridge's own
//! — it is not a call made on the account's behalf, so it is no management event
//! of the account and nothing of it appears where CloudTrail's `LookupEvents`
//! reads. The deliveries themselves are what the account sees: one batched
//! `sqs:SendMessage` per queue, carrying every event of the publication that
//! queue's rule matched, with no ordering guarantee between the targets.
//!
//! The rows span what the queue's document SAYS AT THE INSTANT OF THE
//! PUBLICATION, which is what the decision is read from: no document at all, an
//! unconditional grant, a grant scoped to this rule's ARN, a grant scoped to
//! another rule's, a grant beside an explicit deny, a grant written only after
//! the rule and its target were (so the decision cannot be one taken when the
//! target was added), and a grant replaced by another rule's before the
//! publication. Every row's queue is a target of its own rule on ONE custom bus
//! and every rule matches the one publication, so the publication fans out to all
//! of them at once: each row asserts the exact set of published ids its queue
//! received, and the suite asserts that the publication added no Amazon SQS
//! management event to the account's history.
//!
//! The harness is the crate's shared one (`tests/all/target_dispatch.rs`), and the
//! drain is `tests/all/bulk_fan_out.rs`'s. The refusal a withheld delivery
//! REPORTS — the answer Amazon SQS gives a send it does not disclose a queue for,
//! on the dead-letter queue and on `FailedInvocations` — is
//! `tests/all/queue_target_policy_authorization.rs`'s subject; this suite is about
//! where the decision is read and what one publication's fan-out delivers.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{rule_arn, SERVICE_PRINCIPAL};

use crate::bulk_fan_out::drained;
use crate::target_dispatch::{
    emulator, events, given_queue_with_policy, management_events, sqs, Emulator, DETAIL_TYPE,
    REGION, SOURCE,
};

/// How many entries the one publication carries: `Entries` is modelled `@length`
/// max 10 ("you can batch multiple event entries into one request"), so one
/// request's fan-out to each granting queue is one batched send of this many
/// messages.
const EVENTS: usize = 10;

/// The event source of Amazon SQS's own management events, as CloudTrail stamps
/// it: the records this publication must add none of.
const SQS_EVENT_SOURCE: &str = "sqs.amazonaws.com";

/// The IAM action a delivery to a queue target performs on that queue.
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// A document granting this service `sqs:SendMessage` on `queue_arn`
/// unconditionally.
fn granting(queue_arn: &str, _rule_arn: &str) -> String {
    document(json!([statement("Allow", queue_arn)]))
}

/// The same grant, scoped by `aws:SourceArn` to the deliveries of ONE rule — the
/// ARN a client builds for the rule it is subscribing, which is the form a
/// subscriber of a single rule is granted by.
fn granting_the_rule(queue_arn: &str, rule_arn: &str) -> String {
    document(json!([scoped(statement("Allow", queue_arn), rule_arn)]))
}

/// The same grant scoped to ANOTHER rule's deliveries, which authorizes none of
/// this rule's.
fn granting_another_rule(queue_arn: &str, rule_arn: &str) -> String {
    document(json!([scoped(
        statement("Allow", queue_arn),
        &format!("{rule_arn}-elsewhere"),
    )]))
}

/// A grant with an explicit deny about the same principal, action and queue
/// beside it.
fn granting_and_denying(queue_arn: &str, _rule_arn: &str) -> String {
    document(json!([
        statement("Allow", queue_arn),
        statement("Deny", queue_arn),
    ]))
}

/// One statement about this service's principal, `sqs:SendMessage` and `resource`.
fn statement(effect: &str, resource: &str) -> Value {
    json!({
        "Sid": format!("{effect}EventBridge"),
        "Effect": effect,
        "Principal": {"Service": SERVICE_PRINCIPAL},
        "Action": SEND_MESSAGE,
        "Resource": resource,
    })
}

/// `statement` scoped by `aws:SourceArn` to the rule `source_arn` names.
fn scoped(mut statement: Value, source_arn: &str) -> Value {
    statement["Condition"] = json!({"ArnEquals": {"aws:SourceArn": source_arn}});
    statement
}

/// The policy document those statements sit in.
fn document(statements: Value) -> String {
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// An ENABLED rule called `rule` on `bus` matching the publication below, whose
/// only target is the queue `arn`.
async fn given_rule_on(emulator: &Emulator, bus: &str, rule: &str, arn: &str) {
    let pattern = json!({"source": [SOURCE], "detail-type": [DETAIL_TYPE]}).to_string();
    let (status, body) = events(
        emulator,
        "PutRule",
        &json!({
            "Name": rule,
            "EventBusName": bus,
            "EventPattern": pattern,
            "State": "ENABLED",
        }),
    )
    .await;
    assert_eq!(status, 200, "case {rule}: PutRule answered {status} {body}");
    let (status, body) = events(
        emulator,
        "PutTargets",
        &json!({
            "Rule": rule,
            "EventBusName": bus,
            "Targets": [{"Id": "q", "Arn": arn}],
        }),
    )
    .await;
    assert_eq!(status, 200, "case {rule}: PutTargets answered {status} {body}");
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "case {rule}: PutTargets reported a failed entry: {body}"
    );
}

/// Write `policy` onto the queue at `url`, as a client rewriting its own
/// subscriber grant does.
async fn rewrite_policy(emulator: &Emulator, case: &str, url: &str, policy: &str) {
    let (status, body) = sqs(
        emulator,
        "SetQueueAttributes",
        &json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: SetQueueAttributes answered {status} {body}"
    );
}

/// RULE: the queue's own current document decides the delivery, the publication
/// reaches every queue it admits, and the decision is no call of the account's.
#[tokio::test]
async fn one_publication_reaches_every_queue_its_own_document_admits() {
    let emulator = emulator();
    let bus = "decision-bus";
    let (status, body) = events(&emulator, "CreateEventBus", &json!({"Name": bus})).await;
    assert_eq!(status, 200, "CreateEventBus answered {status} {body}");

    /// What a row's document is built by: the queue's ARN and the ARN of the rule
    /// whose deliveries it is about.
    type Policy = fn(&str, &str) -> String;
    /// One row: the case, the document the queue carries when its rule and target
    /// are written, the document it carries at the instant of the publication, and
    /// whether this service's delivery is admitted then.
    type Row = (&'static str, Option<Policy>, Option<Policy>, bool);
    let rows: [Row; 7] = [
        ("no-document", None, None, false),
        ("granting", Some(granting), None, true),
        ("granting-this-rule", Some(granting_the_rule), None, true),
        (
            "granting-another-rule",
            Some(granting_another_rule),
            None,
            false,
        ),
        ("granting-and-denying", Some(granting_and_denying), None, false),
        ("granted-after-the-target", None, Some(granting), true),
        (
            "granted-then-narrowed-elsewhere",
            Some(granting),
            Some(granting_another_rule),
            false,
        ),
    ];

    // One row's subscriber: the case, its queue's url, and whether its document
    // admits the delivery.
    let mut subscribers: Vec<(&str, String, bool)> = Vec::new();
    for (case, written, rewritten, admitted) in &rows {
        // The ARN a client builds for the rule it is about to write, which is what
        // a rule-scoped grant names before that rule exists.
        let rule = rule_arn(REGION, bus, case);
        let first = written.map(|policy| {
            let rule = rule.clone();
            move |queue_arn: &str| policy(queue_arn, &rule)
        });
        let (url, arn) = given_queue_with_policy(
            &emulator,
            &format!("decision-{case}"),
            first.as_ref().map(|policy| policy as &dyn Fn(&str) -> String),
        )
        .await;
        given_rule_on(&emulator, bus, case, &arn).await;
        if let Some(policy) = rewritten {
            rewrite_policy(&emulator, case, &url, &policy(&arn, &rule)).await;
        }
        subscribers.push((case, url, *admitted));
    }

    // Every Amazon SQS management event the account holds BEFORE the publication:
    // the queues the suite created and granted are calls the account made, and
    // they are already recorded. There is at least one per row, so the comparison
    // below is reading a live log rather than an absent one.
    let before = management_events(&emulator)
        .into_iter()
        .filter(|(source, _)| source == SQS_EVENT_SOURCE)
        .count();
    assert!(
        before >= rows.len(),
        "expected the account's history to hold the Amazon SQS calls this suite made — a \
         `CreateQueue` per row at least — it holds {before}"
    );

    // ONE publication, fanned out to every rule of the bus.
    let entries: Vec<Value> = (0..EVENTS)
        .map(|index| {
            json!({
                "Source": SOURCE,
                "DetailType": DETAIL_TYPE,
                "EventBusName": bus,
                "Detail": json!({"id": index}).to_string(),
            })
        })
        .collect();
    let (status, body) = events(&emulator, "PutEvents", &json!({"Entries": entries})).await;
    assert_eq!(status, 200, "PutEvents answered {status} {body}");
    assert_eq!(
        body["FailedEntryCount"],
        json!(0),
        "PutEvents reported a failed entry: {body}"
    );

    // The decision is read in the store, so the publication made no call on the
    // account's behalf: its event history gained no Amazon SQS record. The
    // deliveries themselves are the data plane, which is no management event
    // either.
    let after: Vec<(String, String)> = management_events(&emulator)
        .into_iter()
        .filter(|(source, _)| source == SQS_EVENT_SOURCE)
        .collect();
    assert_eq!(
        after.len(),
        before,
        "expected the publication to add no Amazon SQS management event to the account's \
         history, it holds {} of them now and held {before}: {after:?}",
        after.len()
    );

    let published: BTreeSet<i64> = (0..EVENTS)
        .map(|index| i64::try_from(index).unwrap_or_default())
        .collect();
    for (case, url, admitted) in &subscribers {
        let received = drained(&emulator, case, url).await;
        let expected = if *admitted {
            published.clone()
        } else {
            BTreeSet::new()
        };
        assert_eq!(
            received, expected,
            "case {case}: expected the {} published ids this queue's own document admits, got \
             {received:?}",
            expected.len()
        );
    }
}
