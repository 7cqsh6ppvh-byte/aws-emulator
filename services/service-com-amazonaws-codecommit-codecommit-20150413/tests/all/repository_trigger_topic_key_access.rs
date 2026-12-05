// SPDX-License-Identifier: CC0-1.0

//! Whether a repository trigger REACHES an Amazon SNS topic that is encrypted with a customer
//! managed key: the KEY's own policy decides, and `TestRepositoryTriggers` reports it.
//!
//! THE RULE UNDER TEST: a repository trigger's record is delivered by CodeCommit itself, as the
//! `codecommit.amazonaws.com` service principal and on behalf of the repository the trigger is
//! on — `RepositoryTrigger` carries no role for the service to assume
//! (`smithy_query(query="shape",shape="RepositoryTrigger")`) — and a topic carrying
//! `KmsMasterKeyId` has every message published to it sealed under that key as the publish is
//! accepted. So the key's own policy is a document in force over the delivery, evaluated for
//! that service principal on the operations sealing one record performs
//! (`kms:GenerateDataKey*` and `kms:Decrypt`), over the key, with the repository's ARN as the
//! `aws:SourceArn` such a grant is scoped by and Amazon SNS's regional endpoint as the
//! `kms:ViaService` the use arrives through. A key whose policy admits that principal neither
//! operation — including the policy `CreateKey` writes for the account alone — seals nothing,
//! so its trigger did not run: `TestRepositoryTriggers` reports it under `failedExecutions`
//! with the one fixed sentence CodeCommit states an unreachable destination in, and leaves it
//! out of `successfulExecutions`. The decision is taken on EVERY delivery, so adding the
//! grant makes the identical test succeed.
//!
//! The table below spans what that rule generalises over: whether the topic is on a customer
//! managed key at all, which principal the key policy grants to, which of the two sealing
//! operations it grants, which resource it grants them on, how the grant is scoped by
//! condition (the repository it is made for, the service the use arrives through), and whether
//! a `Deny` of one of those operations stands beside the grant — rather than the one recorded
//! pair of triggers.
//!
//! Everything is driven over the real wire path: this service, Amazon SNS, Amazon SQS and AWS
//! KMS are mounted on ONE shared engine, every key, key policy, topic, subscription and queue
//! is written through those services' own APIs, and what the trigger test reports is read off
//! the CodeCommit answer — with the record itself read where a client reads it, off the queue
//! subscribed to the topic.

use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_codecommit_codecommit_20150413::state::MAX_TRIGGERS_PER_REPOSITORY;

use crate::repository_lifecycle::{ok, REGION};
use crate::repository_trigger_destination_grant::{
    repository_arn, DESTINATION_INACCESSIBLE_MESSAGE,
};
use crate::repository_trigger_test_notifications::{
    test_triggers, DELIVERY_DEADLINE, POLL_INTERVAL,
};
use crate::wire::{hold_long_term_key, DEFAULT_ACCESS_KEY_ID};

/// The caller the CONSUMER side — Amazon SNS, Amazon SQS and AWS KMS — is driven as: the
/// account's own credential, which is the principal an emulator publishes for its operator, so
/// creating a topic, a queue or a key needs no identity-based policy of its own.
const CONSUMER: &str = "AKIDACCOUNT";

/// The service principal a repository trigger's delivery is made as, which is what the key of
/// an encrypted destination has to admit for the record to be sealed.
const CODECOMMIT_PRINCIPAL: &str = "codecommit.amazonaws.com";

/// The permissions AWS documents on the key of a topic a cross-service publisher writes to:
/// the data key one message is sealed under is generated, and a data key already in use is
/// decrypted to seal another message under it.
const SEALING_ACTIONS: [&str; 2] = ["kms:GenerateDataKey*", "kms:Decrypt"];

/// This service beside Amazon SNS, Amazon SQS and AWS KMS on one shared engine: the topic a
/// trigger names is SNS's, the queue the record is read off is SQS's, and the key the topic
/// seals its messages under — with the policy that decides this service's delivery — is KMS's.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_codecommit_codecommit_20150413::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
    );
    hold_long_term_key(&engine, DEFAULT_ACCESS_KEY_ID);
    router
}

/// One `awsQuery` call against the Amazon SNS emulator through the same front door, answering
/// its XML body.
async fn sns(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version=2010-03-31");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sns.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", credential("sns"))
        .body(bytes::Bytes::from(body))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "setup: SNS {action} must succeed, got {status} with {text}"
    );
    text
}

/// One `awsJson1_0` call against the Amazon SQS emulator through the same front door.
async fn sqs(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    json_call(
        router,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
    .await
}

/// One `awsJson1_1` call against the AWS KMS emulator through the same front door.
async fn kms(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    json_call(
        router,
        "kms",
        &format!("TrentService.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
    .await
}

/// The ONE awsJson call both consumer-side services above go through, asserting it succeeded.
async fn json_call(
    router: &MultiServiceRouter,
    service: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header("authorization", credential(service))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "setup: {target} must succeed, got {status} with {parsed}"
    );
    parsed
}

/// The `Authorization` header a consumer-side call carries: the account's own credential,
/// signed for `service`.
fn credential(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={CONSUMER}/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Percent-encode one `awsQuery` form field.
fn form_encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The text of one element of an `awsQuery` XML answer.
fn element(body: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body
        .find(&open)
        .unwrap_or_else(|| panic!("no <{name}> in {body}"))
        + open.len();
    let end = body[start..]
        .find(&close)
        .unwrap_or_else(|| panic!("no </{name}> in {body}"));
    body[start..start + end].to_string()
}

/// The statement every key policy below carries: the one `CreateKey` writes by default, which
/// "gives the Amazon Web Services account that owns the KMS key permission to use it in all
/// cryptographic operations" — and grants no service principal anything.
fn administers() -> Value {
    json!({
        "Sid": "AccountAdministers",
        "Effect": "Allow",
        "Principal": {"AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id())},
        "Action": "kms:*",
        "Resource": "*",
    })
}

/// A key policy document: the administrative statement, plus whatever `statements` the row
/// adds to it.
fn key_policy(statements: Vec<Value>) -> String {
    let mut all = vec![administers()];
    all.extend(statements);
    json!({"Version": "2012-10-17", "Statement": all}).to_string()
}

/// The statement AWS documents for a key whose topic receives CodeCommit's trigger records:
/// this service's principal, allowed the sealing operations, with `resource` as the row scopes
/// them and `condition` as the row conditions them.
fn grant_to_codecommit(actions: Value, resource: &str, condition: Option<Value>) -> Value {
    let mut statement = json!({
        "Sid": "CodeCommitSealsTheRecord",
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

/// A key this emulator's KMS minted, with `policy` attached to it when the row states one: its
/// ARN, which is what a topic's `KmsMasterKeyId` names it by.
async fn given_key(router: &MultiServiceRouter, policy: Option<String>) -> String {
    let created = kms(router, "CreateKey", &json!({})).await;
    let key_arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateKey answered no KeyMetadata.Arn: {created}"))
        .to_string();
    if let Some(policy) = policy {
        put_key_policy(router, &key_arn, &policy).await;
    }
    key_arn
}

/// Attach `policy` to the key `key_arn`, through KMS's own `PutKeyPolicy`.
async fn put_key_policy(router: &MultiServiceRouter, key_arn: &str, policy: &str) {
    kms(
        router,
        "PutKeyPolicy",
        &json!({"KeyId": key_arn, "PolicyName": "default", "Policy": policy}),
    )
    .await;
}

/// The queue policy AWS documents for a queue subscribed to a topic: the `sns.amazonaws.com`
/// service principal, allowed `sqs:SendMessage` on that queue.
fn grant_to_sns(queue_arn: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowSNSDelivery",
            "Effect": "Allow",
            "Principal": {"Service": "sns.amazonaws.com"},
            "Action": "sqs:SendMessage",
            "Resource": queue_arn,
        }],
    })
    .to_string()
}

/// A topic named `name`, sealed under the key `master_key_id` names when the row names one,
/// with one Amazon SQS queue subscribed to it: the topic's ARN (what a `destinationArn` names)
/// and the queue's URL (where a delivered record is read).
async fn given_topic(
    router: &MultiServiceRouter,
    name: &str,
    master_key_id: Option<&str>,
) -> (String, String) {
    let created = sqs(
        router,
        "CreateQueue",
        &json!({"QueueName": format!("{name}-inbox")}),
    )
    .await;
    let queue_url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: CreateQueue({name}) answered no QueueUrl: {created}"))
        .to_string();
    let attributes = sqs(
        router,
        "GetQueueAttributes",
        &json!({"QueueUrl": queue_url, "AttributeNames": ["QueueArn"]}),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: the queue {name} reported no QueueArn: {attributes}"))
        .to_string();
    sqs(
        router,
        "SetQueueAttributes",
        &json!({"QueueUrl": queue_url, "Attributes": {"Policy": grant_to_sns(&queue_arn)}}),
    )
    .await;

    let mut parameters: Vec<(&str, &str)> = vec![("Name", name)];
    if let Some(master_key_id) = master_key_id {
        parameters.push(("Attributes.entry.1.key", "KmsMasterKeyId"));
        parameters.push(("Attributes.entry.1.value", master_key_id));
    }
    let topic_arn = element(&sns(router, "CreateTopic", &parameters).await, "TopicArn");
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

/// Receive everything waiting on the queue at `url`, as the record this service published,
/// DELETING what was received so a later look reports only what arrived since.
async fn drain_into(router: &MultiServiceRouter, url: &str, records: &mut Vec<Value>) {
    let received = sqs(
        router,
        "ReceiveMessage",
        &json!({"QueueUrl": url, "MaxNumberOfMessages": 10}),
    )
    .await;
    for message in received["Messages"].as_array().cloned().unwrap_or_default() {
        let body = message["Body"].as_str().unwrap_or_default();
        let envelope: Value = serde_json::from_str(body)
            .unwrap_or_else(|error| panic!("a delivery is not an SNS envelope ({error}): {body}"));
        let published = envelope["Message"].as_str().unwrap_or_default().to_string();
        let record: Value = serde_json::from_str(&published).unwrap_or_else(|error| {
            panic!("a published notification is not a JSON document ({error}): {published}")
        });
        records.push(record);
        sqs(
            router,
            "DeleteMessage",
            &json!({
                "QueueUrl": url,
                "ReceiptHandle": message["ReceiptHandle"].as_str().unwrap_or_default(),
            }),
        )
        .await;
    }
}

/// Poll the queue at `url` until it holds `expected` records, answering them.
///
/// A POLL LOOP, not a wait: it ends as soon as the records are there, and [`DELIVERY_DEADLINE`]
/// is the generous bound that fails a delivery that never arrives.
async fn awaited_records(router: &MultiServiceRouter, url: &str, expected: usize) -> Vec<Value> {
    let mut records: Vec<Value> = Vec::new();
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        drain_into(router, url, &mut records).await;
        if records.len() >= expected {
            return records;
        }
        assert!(
            Instant::now() < deadline,
            "expected {expected} delivered record(s) on {url}, got {}: {records:?}",
            records.len()
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The `failureMessage` reported for the trigger `name`, or `None` when it was not reported as
/// a failure at all.
fn failure_of(failed: &[(String, String)], name: &str) -> Option<String> {
    failed
        .iter()
        .find(|(trigger, _)| trigger == name)
        .map(|(_, message)| message.clone())
}

/// Only a topic whose encryption key admits this service BOTH sealing operations, for this
/// repository and through Amazon SNS, is published to; every other key policy, and no statement
/// at all, leaves the trigger in `failedExecutions` with CodeCommit's fixed no-access sentence.
#[tokio::test]
async fn a_topic_is_published_to_only_where_its_key_admits_this_service_the_data_key() {
    let router = emulator();
    let repository = "trigger-topic-keys";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let arn = repository_arn(repository);
    let elsewhere = repository_arn("another-repository");
    let sns_endpoint = format!("sns.{REGION}.amazonaws.com");

    // (case, the trigger/topic name, the key policy — `None` for a topic on no customer
    //  managed key at all, whether the record is sealed and so delivered)
    let rows: Vec<(&str, &str, Option<String>, bool)> = vec![
        (
            "a topic on no customer managed key, so no key policy is in force",
            "unencrypted",
            None,
            true,
        ),
        (
            "the grant AWS documents: both sealing operations to this service",
            "granted-both-operations",
            Some(key_policy(vec![grant_to_codecommit(
                json!(SEALING_ACTIONS),
                "*",
                None,
            )])),
            true,
        ),
        (
            "the grant scoped to this repository by aws:SourceArn",
            "granted-this-repository",
            Some(key_policy(vec![grant_to_codecommit(
                json!(SEALING_ACTIONS),
                "*",
                Some(json!({"ArnLike": {"aws:SourceArn": arn}})),
            )])),
            true,
        ),
        (
            "the grant scoped by kms:ViaService to Amazon SNS",
            "granted-via-sns",
            Some(key_policy(vec![grant_to_codecommit(
                json!(SEALING_ACTIONS),
                "*",
                Some(json!({"StringEquals": {"kms:ViaService": sns_endpoint}})),
            )])),
            true,
        ),
        (
            "a grant of every KMS action to this service",
            "granted-every-action",
            Some(key_policy(vec![grant_to_codecommit(
                json!("kms:*"),
                "*",
                None,
            )])),
            true,
        ),
        (
            "a grant of the data-key operation alone, without the decrypt",
            "withheld-one-operation",
            Some(key_policy(vec![grant_to_codecommit(
                json!("kms:GenerateDataKey*"),
                "*",
                None,
            )])),
            false,
        ),
        (
            "a grant to another service principal",
            "withheld-other-principal",
            Some(key_policy(vec![json!({
                "Sid": "SnsSealsTheRecord",
                "Effect": "Allow",
                "Principal": {"Service": "sns.amazonaws.com"},
                "Action": SEALING_ACTIONS,
                "Resource": "*",
            })])),
            false,
        ),
        (
            "a grant scoped to another repository",
            "withheld-other-repository",
            Some(key_policy(vec![grant_to_codecommit(
                json!(SEALING_ACTIONS),
                "*",
                Some(json!({"ArnLike": {"aws:SourceArn": elsewhere}})),
            )])),
            false,
        ),
        (
            "a grant scoped by kms:ViaService to another service",
            "withheld-other-via-service",
            Some(key_policy(vec![grant_to_codecommit(
                json!(SEALING_ACTIONS),
                "*",
                Some(json!({
                    "StringEquals": {"kms:ViaService": format!("lambda.{REGION}.amazonaws.com")}
                })),
            )])),
            false,
        ),
        (
            "a grant on another key's ARN",
            "withheld-other-resource",
            Some(key_policy(vec![grant_to_codecommit(
                json!(SEALING_ACTIONS),
                &format!(
                    "arn:aws:kms:{REGION}:{}:key/00000000-0000-0000-0000-000000000000",
                    engine::emulator_account_id()
                ),
                None,
            )])),
            false,
        ),
        (
            "the key policy CreateKey writes for the account alone",
            "withheld-account-only",
            Some(key_policy(Vec::new())),
            false,
        ),
        (
            "a deny of one sealing operation beside the grant",
            "withheld-denied",
            Some(key_policy(vec![
                grant_to_codecommit(json!(SEALING_ACTIONS), "*", None),
                json!({
                    "Sid": "NeverDecrypt",
                    "Effect": "Deny",
                    "Principal": {"Service": CODECOMMIT_PRINCIPAL},
                    "Action": "kms:Decrypt",
                    "Resource": "*",
                }),
            ])),
            false,
        ),
    ];

    let mut submitted: Vec<Value> = Vec::new();
    for (case, name, policy, _) in &rows {
        let key = match policy {
            Some(policy) => Some(given_key(&router, Some(policy.clone())).await),
            None => None,
        };
        let (topic, _) = given_topic(&router, name, key.as_deref()).await;
        assert!(
            topic.ends_with(name),
            "case {case:?}: the topic created for it is {topic}"
        );
        submitted.push(trigger(name, &topic));
    }

    // Every row's trigger is tested, in batches of what one configuration may hold
    // (`MAX_TRIGGERS_PER_REPOSITORY`, which the operation refuses a longer list for): each
    // trigger is reported on its own, so the two lists are a per-trigger report of what each
    // destination's key admits.
    let mut successful: Vec<String> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    for batch in submitted.chunks(MAX_TRIGGERS_PER_REPOSITORY) {
        let (tested, refused) = test_triggers(&router, repository, &json!(batch)).await;
        successful.extend(tested);
        failed.extend(refused);
    }

    let expected_successes: Vec<String> = rows
        .iter()
        .filter(|(_, _, _, sealed)| *sealed)
        .map(|(_, name, _, _)| (*name).to_string())
        .collect();
    assert_eq!(
        successful, expected_successes,
        "only the topics whose key admits this service the data key are successful executions, \
         got {successful:?} with failures {failed:?}"
    );
    for (case, name, _, sealed) in &rows {
        let reported = failure_of(&failed, name);
        if *sealed {
            assert_eq!(
                reported, None,
                "case {case:?}: a destination whose key seals the record is no failed \
                 execution, got {reported:?}"
            );
            continue;
        }
        assert_eq!(
            reported.as_deref(),
            Some(DESTINATION_INACCESSIBLE_MESSAGE),
            "case {case:?}: a destination whose key withholds the data key is reported with \
             CodeCommit's fixed sentence, got {reported:?}"
        );
    }
    assert_eq!(
        failed.len(),
        rows.iter().filter(|(_, _, _, sealed)| !*sealed).count(),
        "every trigger that did not run is reported exactly once, got {failed:?}"
    );
}

/// The record itself follows the report: the granted topic's subscribed queue receives it while
/// the excluded topic's queue receives nothing — and the key policy is read on EVERY delivery,
/// so granting the excluded key makes the identical test succeed and its record arrive.
#[tokio::test]
async fn the_record_reaches_only_the_topic_whose_key_grants_this_service() {
    let router = emulator();
    let repository = "trigger-topic-key-repair";
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;

    let granting = key_policy(vec![grant_to_codecommit(json!(SEALING_ACTIONS), "*", None)]);
    let granted_key = given_key(&router, Some(granting.clone())).await;
    // The excluded key carries only the policy `CreateKey` writes for the account.
    let excluded_key = given_key(&router, Some(key_policy(Vec::new()))).await;
    let (granted_topic, granted_queue) = given_topic(&router, "granted", Some(&granted_key)).await;
    let (excluded_topic, excluded_queue) =
        given_topic(&router, "excluded", Some(&excluded_key)).await;

    let submitted = json!([
        trigger("granted", &granted_topic),
        trigger("excluded", &excluded_topic),
    ]);
    let (successful, failed) = test_triggers(&router, repository, &submitted).await;
    assert_eq!(
        successful,
        vec!["granted".to_string()],
        "only the trigger whose topic key grants this service is a successful execution, got \
         {successful:?} with {failed:?}"
    );
    assert_eq!(
        failed,
        vec![(
            "excluded".to_string(),
            DESTINATION_INACCESSIBLE_MESSAGE.to_string()
        )],
        "the trigger whose topic key excludes this service is the one failed execution, got \
         {failed:?}"
    );

    // What the report says is what the subscriber sees: the granted topic's queue holds the
    // record, and the excluded topic's queue — looked at once the granted one has arrived, so
    // the deliveries of this call are done — holds nothing at all.
    let delivered = awaited_records(&router, &granted_queue, 1).await;
    assert_eq!(
        delivered.len(),
        1,
        "case \"a key that grants the data key\": its queue holds the one record, got \
         {delivered:?}"
    );
    assert_eq!(
        delivered[0]["Records"][0]["eventSourceARN"].as_str(),
        Some(repository_arn(repository).as_str()),
        "the delivered record names the repository the trigger is on, got {:?}",
        delivered[0]
    );
    let mut withheld: Vec<Value> = Vec::new();
    drain_into(&router, &excluded_queue, &mut withheld).await;
    assert!(
        withheld.is_empty(),
        "case \"a key that excludes this service\": its queue receives nothing, got {withheld:?}"
    );

    // The repair: the same grant on the second key, and the IDENTICAL call.
    put_key_policy(&router, &excluded_key, &granting).await;
    let (successful, failed) = test_triggers(&router, repository, &submitted).await;
    assert_eq!(
        (successful.as_slice(), failed.as_slice()),
        (
            &["granted".to_string(), "excluded".to_string()][..],
            &[][..]
        ),
        "once both keys grant the data key, both triggers run, got {successful:?} with {failed:?}"
    );
    let repaired = awaited_records(&router, &excluded_queue, 1).await;
    assert_eq!(
        repaired.len(),
        1,
        "the repaired destination receives the record of the identical test, got {repaired:?}"
    );
}
