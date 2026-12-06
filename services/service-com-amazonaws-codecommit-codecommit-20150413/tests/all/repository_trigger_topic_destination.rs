// SPDX-License-Identifier: CC0-1.0

//! What a repository trigger's Amazon SNS TOPIC destination has to be for the record to reach
//! it: the topic's TYPE, and the grant the topic's own access policy states.
//!
//! THE RULE UNDER TEST, in two parts.
//!
//! A trigger's record is published by CodeCommit itself, as the `codecommit.amazonaws.com`
//! service principal and on behalf of the repository the trigger is on —
//! `RepositoryTrigger` carries no role for the service to assume
//! (`smithy_query(query="shape",shape="RepositoryTrigger")`) — so the topic's own access policy
//! is a document in force over that publish, evaluated for that principal on `sns:Publish` over
//! the topic, under the condition keys the publish carries: the repository it is made for
//! (`aws:SourceArn`) and the account that owns it (`aws:SourceAccount`, and `AWS:SourceOwner`,
//! the key the document Amazon SNS generates for a topic whose owner set none is written
//! against). A topic whose policy states no such grant admits nothing, so its trigger did not
//! run: `TestRepositoryTriggers` reports it under `failedExecutions` with the one fixed sentence
//! CodeCommit states an unreachable destination in, leaves it out of `successfulExecutions`, and
//! the queue subscribed to that topic receives nothing. The policy is read on EVERY delivery, so
//! adding the grant makes the identical test succeed.
//!
//! And CodeCommit delivers only to a STANDARD topic: a destination naming an Amazon SNS FIFO
//! topic is a destination type the service does not deliver to at all, so its trigger is
//! reported under `failedExecutions` with the fixed sentence that states that condition and
//! names the remedy — settled from what the topic IS, before any publish is attempted, so the
//! message is CodeCommit's own diagnosis rather than an answer a publish gave — while a standard
//! twin in the same call succeeds and delivers.
//!
//! The tables below span what those rules generalise over: which of the four things a statement
//! names differs from the publish being made (the principal, the action, the resource, the
//! repository the grant is scoped to), the form that repository scope takes (an exact ARN, a
//! wildcard covering it, another repository's), the document Amazon SNS generates for a topic
//! whose owner set none, a `Deny` standing beside a grant, and — for the type rule — whether the
//! FIFO topic also carries the publish grant or deduplicates by content, which is what a publish
//! to it could have been accepted for.
//!
//! Everything is driven over the real wire path: this service, Amazon SNS and Amazon SQS are
//! mounted on ONE shared engine ([`crate::repository_trigger_test_notifications::emulator`]),
//! every topic, policy, subscription and queue is written through those services' own APIs, and
//! what the trigger test reports is read off the CodeCommit answer — with the record itself read
//! where a client reads it, off the queue subscribed to the topic.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_codecommit_codecommit_20150413::state::MAX_TRIGGERS_PER_REPOSITORY;

use crate::repository_lifecycle::{ok, REGION};
use crate::repository_trigger_destination_grant::{
    repository_arn, DESTINATION_INACCESSIBLE_MESSAGE,
};
use crate::repository_trigger_test_notifications::{
    awaited_records, drain_into, element, emulator, grant_to_sns, sns, sqs, test_triggers,
};

/// The service principal a repository trigger's publish is made as, which is what the
/// destination topic's own access policy has to admit.
const CODECOMMIT_PRINCIPAL: &str = "codecommit.amazonaws.com";

/// The IAM action that publish performs on the topic.
const PUBLISH_ACTION: &str = "sns:Publish";

/// The `failureMessage` CodeCommit reports for a trigger whose destination is an Amazon SNS
/// FIFO topic: entirely fixed text, naming the condition and the two remedies and nothing of
/// the request. Spelled out here rather than imported from the service crate, so a wrong
/// constant in the implementation cannot make this test pass.
const FIFO_TOPIC_UNSUPPORTED_MESSAGE: &str = "The SNS topic type is not valid. Amazon SNS FIFO \
     (first in, first out) topics are not supported for CodeCommit triggers. Either choose an \
     SNS topic that has its type set to Standard, or configure an Amazon EventBridge rule for \
     CodeCommit events that has the SNS FIFO topic configured as its target.";

/// The suffix the name of a FIFO topic carries ("the name of a FIFO topic must end with the
/// .fifo suffix", `CreateTopicInput$Name` doc).
const FIFO_SUFFIX: &str = ".fifo";

/// A topic access policy holding `statements`.
fn policy(statements: Vec<Value>) -> String {
    json!({"Version": "2012-10-17", "Statement": statements}).to_string()
}

/// The statement AWS documents for a topic a repository trigger publishes to: this service's
/// principal, allowed `actions` on `resource`, scoped as `condition` states.
fn grant_to_codecommit(actions: Value, resource: &str, condition: Option<Value>) -> Value {
    let mut statement = json!({
        "Sid": "CodeCommitPublishesTheRecord",
        "Effect": "Allow",
        "Principal": {"Service": CODECOMMIT_PRINCIPAL},
        "Action": actions,
        "Resource": resource,
    });
    if let Some(condition) = condition {
        statement["Condition"] = condition;
    }
    statement
}

/// The queue name a destination's inbox is created under: a queue name carries no `.`, so a
/// FIFO topic's suffix is not part of it.
fn queue_name(topic: &str) -> String {
    format!("{}-inbox", topic.replace('.', "-"))
}

/// A topic named `topic`, created with `attributes`, with one Amazon SQS queue subscribed to
/// it: the topic's ARN (what a `destinationArn` names) and the queue's URL (where a delivered
/// record is read).
async fn given_topic(
    router: &MultiServiceRouter,
    topic: &str,
    attributes: &[(&str, String)],
) -> (String, String) {
    let name = queue_name(topic);
    let created = sqs(router, "CreateQueue", &json!({"QueueName": name})).await;
    let queue_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateQueue({name}) answered no QueueUrl: {created}"))
        .to_string();
    let reported = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": queue_url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let queue_arn = reported["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the queue {name} reported no QueueArn: {reported}"))
        .to_string();
    sqs(
        router,
        "SetQueueAttributes",
        &json!({"QueueUrl": queue_url, "Attributes": {"Policy": grant_to_sns(&queue_arn)}}),
    )
    .await;

    let mut parameters: Vec<(String, String)> = vec![("Name".to_string(), topic.to_string())];
    for (index, (attribute, value)) in attributes.iter().enumerate() {
        let entry = index + 1;
        parameters.push((
            format!("Attributes.entry.{entry}.key"),
            (*attribute).to_string(),
        ));
        parameters.push((format!("Attributes.entry.{entry}.value"), value.clone()));
    }
    let borrowed: Vec<(&str, &str)> = parameters
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let topic_arn = element(&sns(router, "CreateTopic", &borrowed).await, "TopicArn");
    sns(
        router,
        "Subscribe",
        &[
            ("TopicArn", &topic_arn),
            ("Protocol", "sqs"),
            ("Endpoint", &queue_arn),
        ],
    )
    .await;
    (topic_arn, queue_url)
}

/// Write `document` as the access policy of the topic `topic_arn`, through Amazon SNS's own
/// `SetTopicAttributes` — the call an operator makes to repair a destination.
async fn set_topic_policy(router: &MultiServiceRouter, topic_arn: &str, document: &str) {
    sns(
        router,
        "SetTopicAttributes",
        &[
            ("TopicArn", topic_arn),
            ("AttributeName", "Policy"),
            ("AttributeValue", document),
        ],
    )
    .await;
}

/// One trigger named `name`, pointing at the topic `destination`, in scope for every event and
/// every branch.
fn trigger(name: &str, destination: &str) -> Value {
    json!({
        "name": name,
        "destinationArn": destination,
        "events": ["all"],
        "branches": [],
    })
}

/// The `failureMessage` reported for the trigger `name`, or `None` when it was not reported as
/// a failure at all.
fn failure_of(failed: &[(String, String)], name: &str) -> Option<String> {
    failed
        .iter()
        .find(|(trigger, _)| trigger == name)
        .map(|(_, message)| message.clone())
}

/// Only a topic whose own access policy admits this service the publish FOR THIS REPOSITORY is
/// published to; every other statement leaves the trigger in `failedExecutions` with
/// CodeCommit's fixed no-access sentence.
#[tokio::test]
async fn a_topic_is_published_to_only_when_its_policy_admits_this_service_the_publish() {
    let router = emulator();
    let repository = "trigger-topic-policy";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let arn = repository_arn(repository);
    let elsewhere = repository_arn("another-repository");
    let every_repository = format!(
        "arn:aws:codecommit:{REGION}:{}:*",
        engine::emulator_account_id()
    );
    let account = engine::emulator_account_id();
    let another_topic = format!("arn:aws:sns:{REGION}:{account}:another-topic");

    // (case, the trigger/topic name, the access policy the topic carries — `None` for the
    //  document Amazon SNS generates for a topic whose owner set none, whether the record is
    //  published)
    let rows: Vec<(&str, &str, Option<String>, bool)> = vec![
        (
            "the document Amazon SNS generates for a topic whose owner set no policy",
            "generated-policy",
            None,
            true,
        ),
        (
            "the grant AWS documents: the publish to this service, on this topic",
            "granted-unscoped",
            Some(policy(vec![grant_to_codecommit(
                json!(PUBLISH_ACTION),
                "*",
                None,
            )])),
            true,
        ),
        (
            "the grant scoped to this repository by aws:SourceArn",
            "granted-this-repository",
            Some(policy(vec![grant_to_codecommit(
                json!(PUBLISH_ACTION),
                "*",
                Some(json!({"ArnLike": {"aws:SourceArn": arn}})),
            )])),
            true,
        ),
        (
            "a grant whose repository scope is a wildcard this repository matches",
            "granted-by-wildcard",
            Some(policy(vec![grant_to_codecommit(
                json!(PUBLISH_ACTION),
                "*",
                Some(json!({"ArnLike": {"aws:SourceArn": every_repository}})),
            )])),
            true,
        ),
        (
            "a grant of every Amazon SNS action to this service",
            "granted-every-action",
            Some(policy(vec![grant_to_codecommit(json!("sns:*"), "*", None)])),
            true,
        ),
        (
            "a grant scoped to another repository",
            "withheld-other-repository",
            Some(policy(vec![grant_to_codecommit(
                json!(PUBLISH_ACTION),
                "*",
                Some(json!({"ArnLike": {"aws:SourceArn": elsewhere}})),
            )])),
            false,
        ),
        (
            "a grant of another action",
            "withheld-other-action",
            Some(policy(vec![grant_to_codecommit(
                json!("sns:Subscribe"),
                "*",
                None,
            )])),
            false,
        ),
        (
            "a grant to another service principal",
            "withheld-other-principal",
            Some(policy(vec![json!({
                "Sid": "EventsPublishes",
                "Effect": "Allow",
                "Principal": {"Service": "events.amazonaws.com"},
                "Action": PUBLISH_ACTION,
                "Resource": "*",
            })])),
            false,
        ),
        (
            "a grant on another topic's ARN",
            "withheld-other-resource",
            Some(policy(vec![grant_to_codecommit(
                json!(PUBLISH_ACTION),
                &another_topic,
                None,
            )])),
            false,
        ),
        (
            "a deny of the publish beside the grant",
            "withheld-denied",
            Some(policy(vec![
                grant_to_codecommit(json!(PUBLISH_ACTION), "*", None),
                json!({
                    "Sid": "NeverFromCodeCommit",
                    "Effect": "Deny",
                    "Principal": {"Service": CODECOMMIT_PRINCIPAL},
                    "Action": PUBLISH_ACTION,
                    "Resource": "*",
                }),
            ])),
            false,
        ),
    ];

    let mut submitted: Vec<Value> = Vec::new();
    for (case, name, document, _) in &rows {
        let attributes: Vec<(&str, String)> = document
            .clone()
            .map(|document| vec![("Policy", document)])
            .unwrap_or_default();
        let (topic, _) = given_topic(&router, name, &attributes).await;
        assert!(
            topic.ends_with(name),
            "case {case:?}: the topic created for it is {topic}"
        );
        submitted.push(trigger(name, &topic));
    }

    // Every row's trigger is tested, in batches of what one configuration may hold
    // (`MAX_TRIGGERS_PER_REPOSITORY`, which the operation refuses a longer list for): each
    // trigger is reported on its own, so the two lists are a per-trigger report of what each
    // destination's policy admits.
    let mut successful: Vec<String> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    for batch in submitted.chunks(MAX_TRIGGERS_PER_REPOSITORY) {
        let (tested, refused) = test_triggers(&router, repository, &json!(batch)).await;
        successful.extend(tested);
        failed.extend(refused);
    }

    let expected_successes: Vec<String> = rows
        .iter()
        .filter(|(_, _, _, published)| *published)
        .map(|(_, name, _, _)| (*name).to_string())
        .collect();
    assert_eq!(
        successful, expected_successes,
        "only the topics whose policy admits this service the publish are successful \
         executions, got {successful:?} with failures {failed:?}"
    );
    for (case, name, _, published) in &rows {
        let reported = failure_of(&failed, name);
        if *published {
            assert_eq!(
                reported, None,
                "case {case:?}: a topic that admits the publish is no failed execution, got \
                 {reported:?}"
            );
            continue;
        }
        assert_eq!(
            reported.as_deref(),
            Some(DESTINATION_INACCESSIBLE_MESSAGE),
            "case {case:?}: a topic that withholds the publish is reported with CodeCommit's \
             fixed sentence, got {reported:?}"
        );
    }
    assert_eq!(
        failed.len(),
        rows.iter()
            .filter(|(_, _, _, published)| !*published)
            .count(),
        "every trigger that did not run is reported exactly once, got {failed:?}"
    );
}

/// The record follows the report, and the policy is read on EVERY delivery: the withheld
/// topic's queue receives nothing, and the same grant written onto it makes the IDENTICAL call
/// succeed and its record arrive.
#[tokio::test]
async fn a_publish_grant_added_after_a_failed_test_makes_the_identical_test_succeed() {
    let router = emulator();
    let repository = "trigger-topic-policy-repair";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let arn = repository_arn(repository);
    let granting = policy(vec![grant_to_codecommit(
        json!(PUBLISH_ACTION),
        "*",
        Some(json!({"ArnLike": {"aws:SourceArn": arn}})),
    )]);
    // The withheld topic carries a policy of its own that grants the publish to another
    // service, which is a document stating no grant to this one.
    let withholding = policy(vec![json!({
        "Sid": "EventsPublishes",
        "Effect": "Allow",
        "Principal": {"Service": "events.amazonaws.com"},
        "Action": PUBLISH_ACTION,
        "Resource": "*",
    })]);

    let (granted_topic, granted_queue) =
        given_topic(&router, "granted", &[("Policy", granting.clone())]).await;
    let (withheld_topic, withheld_queue) =
        given_topic(&router, "withheld", &[("Policy", withholding)]).await;

    let submitted = json!([
        trigger("granted", &granted_topic),
        trigger("withheld", &withheld_topic),
    ]);
    let (successful, failed) = test_triggers(&router, repository, &submitted).await;
    assert_eq!(
        successful,
        vec!["granted".to_string()],
        "only the trigger whose topic admits the publish is a successful execution, got \
         {successful:?} with {failed:?}"
    );
    assert_eq!(
        failed,
        vec![(
            "withheld".to_string(),
            DESTINATION_INACCESSIBLE_MESSAGE.to_string()
        )],
        "the trigger whose topic withholds the publish is the one failed execution, got \
         {failed:?}"
    );

    // What the report says is what the subscriber sees: the granted topic's queue holds the
    // record, and the withheld topic's queue — looked at once the granted one has arrived, so
    // the deliveries of this call are done — holds nothing at all.
    let delivered = awaited_records(&router, &granted_queue, 1).await;
    assert_eq!(
        delivered.len(),
        1,
        "case \"a topic that admits the publish\": its queue holds the one record, got \
         {delivered:?}"
    );
    assert_eq!(
        delivered[0]["Records"][0]["eventSourceARN"].as_str(),
        Some(repository_arn(repository).as_str()),
        "the delivered record names the repository the trigger is on, got {:?}",
        delivered[0]
    );
    let mut withheld_records: Vec<Value> = Vec::new();
    drain_into(&router, &withheld_queue, &mut withheld_records).await;
    assert!(
        withheld_records.is_empty(),
        "case \"a topic that withholds the publish\": its queue receives nothing, got \
         {withheld_records:?}"
    );

    // The repair: the same grant on the second topic, and the IDENTICAL call.
    set_topic_policy(&router, &withheld_topic, &granting).await;
    let (successful, failed) = test_triggers(&router, repository, &submitted).await;
    assert_eq!(
        (successful.as_slice(), failed.as_slice()),
        (
            &["granted".to_string(), "withheld".to_string()][..],
            &[][..]
        ),
        "once both topics admit the publish, both triggers run, got {successful:?} with \
         {failed:?}"
    );
    let repaired = awaited_records(&router, &withheld_queue, 1).await;
    assert_eq!(
        repaired.len(),
        1,
        "the repaired destination receives the record of the identical test, got {repaired:?}"
    );
}

/// One row of the destination-TYPE table: a destination of one topic type, and whether the
/// record reaches it.
struct TypeRow {
    /// What the row is a case of.
    case: &'static str,
    /// The name of the trigger that points at it.
    trigger: &'static str,
    /// The name of the topic itself, which carries the FIFO suffix for a FIFO topic.
    topic: String,
    /// The attributes that topic is created with.
    attributes: Vec<(&'static str, String)>,
    /// Whether the record reaches the queue subscribed to it.
    delivered: bool,
}

/// A FIFO topic is not a destination type CodeCommit delivers to: every FIFO destination is
/// reported with the fixed unsupported-type sentence and receives nothing, whatever else its
/// configuration would have allowed, while the standard twins in the same call succeed and
/// deliver.
#[tokio::test]
async fn a_fifo_topic_destination_is_reported_as_an_unsupported_topic_type() {
    let router = emulator();
    let repository = "trigger-topic-types";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let granting = policy(vec![grant_to_codecommit(
        json!(PUBLISH_ACTION),
        "*",
        None,
    )]);

    // Each row is a destination of one TYPE, with the configuration that type can carry.
    let rows = vec![
        TypeRow {
            case: "a standard topic whose owner set no policy",
            trigger: "standard-generated",
            topic: "standard-generated".to_string(),
            attributes: vec![],
            delivered: true,
        },
        TypeRow {
            case: "a standard topic carrying the publish grant",
            trigger: "standard-granted",
            topic: "standard-granted".to_string(),
            attributes: vec![("Policy", granting.clone())],
            delivered: true,
        },
        TypeRow {
            case: "a FIFO topic whose owner set no policy",
            trigger: "fifo-generated",
            topic: format!("fifo-generated{FIFO_SUFFIX}"),
            attributes: vec![("FifoTopic", "true".to_string())],
            delivered: false,
        },
        TypeRow {
            case: "a FIFO topic carrying the publish grant, which the type settles before it",
            trigger: "fifo-granted",
            topic: format!("fifo-granted{FIFO_SUFFIX}"),
            attributes: vec![
                ("FifoTopic", "true".to_string()),
                ("Policy", granting.clone()),
            ],
            delivered: false,
        },
        TypeRow {
            case: "a FIFO topic that deduplicates by content, which a publish to it needs",
            trigger: "fifo-dedup",
            topic: format!("fifo-dedup{FIFO_SUFFIX}"),
            attributes: vec![
                ("FifoTopic", "true".to_string()),
                ("ContentBasedDeduplication", "true".to_string()),
                ("Policy", granting.clone()),
            ],
            delivered: false,
        },
    ];

    let mut submitted: Vec<Value> = Vec::new();
    let mut queues: Vec<(&str, String, bool)> = Vec::new();
    for row in &rows {
        let (topic_arn, queue_url) = given_topic(&router, &row.topic, &row.attributes).await;
        assert!(
            topic_arn.ends_with(&row.topic),
            "case {:?}: the topic created for it is {topic_arn}",
            row.case
        );
        submitted.push(trigger(row.trigger, &topic_arn));
        queues.push((row.case, queue_url, row.delivered));
    }

    let (successful, failed) = test_triggers(&router, repository, &json!(submitted)).await;
    let expected_successes: Vec<String> = rows
        .iter()
        .filter(|row| row.delivered)
        .map(|row| row.trigger.to_string())
        .collect();
    assert_eq!(
        successful, expected_successes,
        "only the standard topics are successful executions, got {successful:?} with failures \
         {failed:?}"
    );
    for row in &rows {
        let reported = failure_of(&failed, row.trigger);
        if row.delivered {
            assert_eq!(
                reported, None,
                "case {:?}: a standard topic is no failed execution, got {reported:?}",
                row.case
            );
            continue;
        }
        assert_eq!(
            reported.as_deref(),
            Some(FIFO_TOPIC_UNSUPPORTED_MESSAGE),
            "case {:?}: a FIFO destination is reported with CodeCommit's fixed \
             unsupported-type sentence, got {reported:?}",
            row.case
        );
    }

    // The standard twins' records arrive; every FIFO destination's queue — looked at once they
    // have, so the deliveries of this call are done — holds nothing, because nothing was
    // published to it at all.
    for (case, queue_url, delivered) in &queues {
        if !delivered {
            continue;
        }
        let records = awaited_records(&router, queue_url, 1).await;
        assert_eq!(
            records.len(),
            1,
            "case {case:?}: a standard destination holds the one record, got {records:?}"
        );
    }
    for (case, queue_url, delivered) in &queues {
        if *delivered {
            continue;
        }
        let mut records: Vec<Value> = Vec::new();
        drain_into(&router, queue_url, &mut records).await;
        assert!(
            records.is_empty(),
            "case {case:?}: a FIFO destination receives nothing, got {records:?}"
        );
    }
}
