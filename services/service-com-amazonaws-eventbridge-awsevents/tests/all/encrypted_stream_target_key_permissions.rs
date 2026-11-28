// SPDX-License-Identifier: CC0-1.0

//! The KEY a Kinesis data stream target encrypts its records under decides
//! whether a rule's delivery to that stream is written at all, end to end over
//! the wire (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`)
//! through the real `MultiServiceRouter` with Amazon Kinesis, KMS, IAM and Amazon
//! SQS mounted on one engine — so the key and the role are read where their own
//! handlers wrote them and the outcome is asserted where a client sees it: on the
//! stream's shards and on the target's dead-letter queue.
//!
//! The RULE asserted here: a stream whose `EncryptionType` is `KMS` has every
//! record written to it encrypted under the customer managed key its `KeyId`
//! names, and Amazon Kinesis performs that encryption by calling
//! `kms:GenerateDataKey` for the PRODUCER — so that key is a second authority in
//! force over such a delivery, beside the `kinesis:PutRecord` the target's role
//! has to be allowed. A data stream is one of the kinds EventBridge invokes AS the
//! role the target names ("for EC2 instances, Kinesis data streams, Step Functions
//! state machines and API Gateway APIs, EventBridge relies on IAM roles that you
//! specify in the `RoleARN` argument in `PutTargets`"), so the data key is asked
//! for THAT role: the key's own policy and the role's identity-based policies are
//! the two authorities over the use, either of which can grant it and an explicit
//! deny in either refusing it. Where they refuse, nothing reaches the stream; the
//! delivery FAILED, so the event goes to the target's dead-letter queue under the
//! condition `NO_PERMISSIONS`, carrying the two nested refusals the call produced —
//! KMS's denial of the `kms:GenerateDataKey` inside Amazon Kinesis's
//! `KMSAccessDeniedException`.
//!
//! It is the same rule the queue and topic branches are asserted under
//! (`tests/all/encrypted_queue_target_key_policy.rs`), applied to the target kind
//! whose delivery is made as a ROLE rather than as this service's own principal —
//! so the rows differ along both authorities: whether the stream names a key at
//! all, what the ROLE's documents say about the data key (nothing, the action, its
//! wildcard form, another key, a condition on the service the use arrives
//! through), and what the KEY's own policy says about the role (nothing, a grant to
//! the role itself, a deny beside the role's own grant).
//!
//! The harness (the router with EventBridge, Kinesis, KMS, IAM, Amazon SQS and
//! CloudWatch on one engine, and the stream, queue, role and rule fixtures) is
//! `tests/all/target_dispatch.rs`'s.

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state::{
    rule_arn, target_role_session_name, InvocationOutcome, DEFAULT_EVENT_BUS_NAME, NO_PERMISSIONS,
    SERVICE_PRINCIPAL,
};

use crate::target_dispatch::{
    drain, emulator, given_queue, given_role, given_rule, given_stream, iam, invocations, kinesis,
    publish, read_shards, rpc, shard_map, Emulator, REGION,
};

/// The rule, the stream and the target id every case below delivers through.
const RULE: &str = "to-the-encrypted-stream";
const STREAM: &str = "encrypted-telemetry";
const TARGET_ID: &str = "stream";

/// One shard: the record every row writes is keyed on the event's own id (a target
/// carrying no `KinesisParameters` "uses the `eventId` as the partition key"), so
/// which shard serves it is another suite's subject
/// (`tests/all/kinesis_target_delivery.rs`).
const SHARD_COUNT: i64 = 1;

/// The action a data stream target's invocation performs, which every row's role
/// is allowed: what is under test is the KEY, so nothing about the write itself
/// may withhold the delivery.
const WRITE_ACTION: &str = "kinesis:PutRecord";

/// The KMS action the encryption of one written record performs
/// (`kms:GenerateDataKey`), and the wildcard form a policy may grant it by.
const DATA_KEY_ACTION: &str = "kms:GenerateDataKey";
const DATA_KEY_ACTION_FAMILY: &str = "kms:GenerateDataKey*";

/// The dead-letter attributes EventBridge stamps on an undeliverable event — the
/// EXACT set a refusal that is not retried carries.
const DEAD_LETTER_ATTRIBUTES: [&str; 4] = ["ERROR_CODE", "ERROR_MESSAGE", "RULE_ARN", "TARGET_ARN"];

/// The account every resource below belongs to.
fn account() -> &'static str {
    engine::emulator_account_id()
}

/// A key ARN of this account and Region that names no key at all: what a role's
/// grant scoped to ANOTHER key is written against.
fn another_key_arn() -> String {
    format!(
        "arn:aws:kms:{REGION}:{}:key/11111111-2222-3333-4444-555555555555",
        account()
    )
}

/// One KMS call (`awsJson1_1`, `TrentService.<Operation>`) that must answer 200.
async fn kms(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let (status, answered) = rpc(emulator, "kms", "TrentService", "1.1", operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: KMS {operation} answered {status}: {answered}"
    );
    answered
}

/// The statement every key policy carries beside what a row states: the account
/// root's own authority over the key, which is what `CreateKey` writes and what
/// the lockout safety check of `PutKeyPolicy` requires of a replacement. It is
/// what DELEGATES the decision to the account's own identity-based policies.
fn root_statement() -> Value {
    json!({
        "Sid": "Enable IAM policies",
        "Effect": "Allow",
        "Principal": { "AWS": format!("arn:aws:iam::{}:root", account()) },
        "Action": "kms:*",
        "Resource": "*",
    })
}

/// A key policy document carrying the root statement and whatever `statements`
/// adds to it.
fn key_policy(statements: Vec<Value>) -> String {
    let mut all = vec![root_statement()];
    all.extend(statements);
    json!({ "Version": "2012-10-17", "Id": "key-default", "Statement": all }).to_string()
}

/// A key-policy statement about the IAM principal `principal`: `effect` of
/// `actions` on the key.
fn about_principal(effect: &str, principal: &str, actions: Value) -> Value {
    json!({
        "Effect": effect,
        "Principal": { "AWS": principal },
        "Action": actions,
        "Resource": "*",
    })
}

/// An identity-policy statement allowing `actions` on `resource`, scoped by
/// `condition` when the row states one.
fn allow(actions: Value, resource: Value, condition: Option<Value>) -> Value {
    let mut statement = json!({
        "Effect": "Allow",
        "Action": actions,
        "Resource": resource,
    });
    if let Some(condition) = condition {
        statement["Condition"] = condition;
    }
    statement
}

/// The statement allowing the write itself, which every row's role carries.
fn allow_the_write() -> Value {
    allow(json!(WRITE_ACTION), json!("*"), None)
}

/// A customer managed key carrying `policy` when a row states one, answered as its
/// ARN.
async fn given_key(emulator: &Emulator, case: &str, policy: Option<String>) -> String {
    let created = kms(emulator, case, "CreateKey", &json!({})).await;
    let arn = created["KeyMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no KeyMetadata.Arn in {created}"))
        .to_string();
    if let Some(policy) = policy {
        kms(
            emulator,
            case,
            "PutKeyPolicy",
            &json!({ "KeyId": arn, "PolicyName": "default", "Policy": policy }),
        )
        .await;
    }
    arn
}

/// Put `statements` in force on the role `name` as its one inline policy.
async fn given_role_policy(emulator: &Emulator, case: &str, name: &str, statements: Vec<Value>) {
    let document =
        json!({ "Version": "2012-10-17", "Statement": statements }).to_string();
    let (status, written) = iam(
        emulator,
        "PutRolePolicy",
        &[
            ("RoleName", name),
            ("PolicyName", "delivery"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: PutRolePolicy answered {status}: {written}"
    );
}

/// A stream past its creation, encrypted under `key` when the row names one;
/// answered with the ARN a target names it by.
async fn given_encrypted_stream(emulator: &Emulator, case: &str, key: Option<&str>) -> String {
    let arn = given_stream(emulator, case, STREAM, SHARD_COUNT).await;
    if let Some(key) = key {
        kinesis(
            emulator,
            case,
            "StartStreamEncryption",
            &json!({ "StreamName": STREAM, "EncryptionType": "KMS", "KeyId": key }),
        )
        .await;
    }
    arn
}

/// The records `STREAM` holds, as (partition key, data text) pairs.
async fn records(emulator: &Emulator, case: &str) -> Vec<(String, String)> {
    let map = shard_map(emulator, case, STREAM, SHARD_COUNT).await;
    read_shards(emulator, case, STREAM, &map)
        .await
        .into_iter()
        .map(|record| (record.key, record.data))
        .collect()
}

/// The identity a refusal of this delivery names: the SESSION of the target's role
/// EventBridge opened for this rule target, which is how a role is ever acted as.
fn session_principal(role_arn: &str, rule: &str) -> String {
    let name = role_arn
        .rsplit('/')
        .next()
        .expect("a role ARN names the role");
    format!(
        "arn:aws:sts::{}:assumed-role/{name}/{}",
        account(),
        target_role_session_name(rule, TARGET_ID)
    )
}

/// The two nested refusals the dead letter reports, with every request id
/// normalized away: KMS's own sentence for the refused `kms:GenerateDataKey`,
/// inside the metadata block of that answer, inside Amazon Kinesis's own
/// `KMSAccessDeniedException` — the error that service declares for a key "that
/// you don't have access to" (`smithy_query(query="operation",
/// operation="PutRecord")` of the Kinesis model names it).
///
/// `clause` is the closing of KMS's sentence, which says WHICH document has to
/// change; both spellings are that service's own
/// (`service_com_amazonaws_kms_trentservice::state::authorization`).
fn expected_message(session: &str, key_arn: &str, clause: &str) -> String {
    format!(
        "User: {session} is not authorized to perform: {DATA_KEY_ACTION} on resource: {key_arn} \
         {clause} (Service: AWSKMS; Status Code: 400; Error Code: AccessDeniedException; Request \
         ID: <id>; Proxy: null) (Service: Kinesis; Status Code: 400; Error Code: \
         KMSAccessDeniedException; Request ID: <id>; Proxy: null)"
    )
}

/// The closing clause KMS words when the key policy DELEGATES the action to the
/// account and the role's own documents do not allow it.
const NO_IDENTITY_POLICY: &str =
    "because no identity-based policy allows the kms:GenerateDataKey action";

/// The closing clause KMS words when the KEY's own policy explicitly denies it.
const RESOURCE_POLICY_DENY: &str = "with an explicit deny in a resource-based policy";

/// `message` with each request id it reports replaced by `<id>`, asserting on the
/// way that each one has the 8-4-4-4-12 form an AWS request id carries: the ids
/// identify the two calls that were refused, so they differ per delivery and are
/// no part of the sentence.
fn normalized(case: &str, message: &str) -> String {
    const MARKER: &str = "Request ID: ";

    let mut rest = message;
    let mut out = String::with_capacity(message.len());
    let mut found = 0usize;
    while let Some(at) = rest.find(MARKER) {
        let (before, after) = rest.split_at(at + MARKER.len());
        out.push_str(before);
        let end = after
            .find(';')
            .unwrap_or_else(|| panic!("case {case:?}: an unterminated request id in {message:?}"));
        let id = &after[..end];
        let widths: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(
            widths,
            vec![8, 4, 4, 4, 12],
            "case {case:?}: expected a request id in the 8-4-4-4-12 form, got {id:?}"
        );
        out.push_str("<id>");
        rest = &after[end..];
        found += 1;
    }
    out.push_str(rest);
    assert_eq!(
        found, 2,
        "case {case:?}: expected one request id per nested refusal, got {message:?}"
    );
    out
}

/// What a row expects of the delivery.
enum Expected {
    /// The record is written and nothing is dead-lettered.
    Written,
    /// Nothing is written and the event is dead-lettered under
    /// [`NO_PERMISSIONS`], reporting KMS's sentence with this closing clause.
    Refused(&'static str),
}

/// One row: what the stream encrypts with, what the ROLE's documents state (built
/// from the stream's key ARN, which is empty for a row on no key), what the KEY's
/// policy states beside the account root's authority (built from the role's ARN; an
/// empty list leaves the policy `CreateKey` writes), and what comes of the
/// delivery.
struct Row {
    case: &'static str,
    encrypted: bool,
    role: fn(&str) -> Vec<Value>,
    key: fn(&str) -> Vec<Value>,
    expected: Expected,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a stream on no customer managed key, with a role allowed the write alone",
            encrypted: false,
            role: |_key| vec![allow_the_write()],
            key: |_role| Vec::new(),
            expected: Expected::Written,
        },
        Row {
            case: "an encrypted stream with a role allowed the write alone",
            encrypted: true,
            role: |_key| vec![allow_the_write()],
            key: |_role| Vec::new(),
            expected: Expected::Refused(NO_IDENTITY_POLICY),
        },
        Row {
            case: "a role allowed the data key on the stream's own key",
            encrypted: true,
            role: |key| {
                vec![
                    allow_the_write(),
                    allow(json!(DATA_KEY_ACTION), json!(key), None),
                ]
            },
            key: |_role| Vec::new(),
            expected: Expected::Written,
        },
        Row {
            case: "a role whose data-key grant is written in the wildcard form",
            encrypted: true,
            role: |_key| {
                vec![
                    allow_the_write(),
                    allow(json!(DATA_KEY_ACTION_FAMILY), json!("*"), None),
                ]
            },
            key: |_role| Vec::new(),
            expected: Expected::Written,
        },
        Row {
            case: "a role whose data-key grant names another key",
            encrypted: true,
            role: |_key| {
                vec![
                    allow_the_write(),
                    allow(json!(DATA_KEY_ACTION), json!(another_key_arn()), None),
                ]
            },
            key: |_role| Vec::new(),
            expected: Expected::Refused(NO_IDENTITY_POLICY),
        },
        Row {
            case: "a role whose data-key grant is scoped to this stream's own service",
            encrypted: true,
            role: |_key| {
                vec![
                    allow_the_write(),
                    allow(
                        json!(DATA_KEY_ACTION),
                        json!("*"),
                        Some(json!({
                            "StringEquals": {
                                "kms:ViaService": format!("kinesis.{REGION}.amazonaws.com"),
                            },
                        })),
                    ),
                ]
            },
            key: |_role| Vec::new(),
            expected: Expected::Written,
        },
        Row {
            case: "a role whose data-key grant is scoped to another service",
            encrypted: true,
            role: |_key| {
                vec![
                    allow_the_write(),
                    allow(
                        json!(DATA_KEY_ACTION),
                        json!("*"),
                        Some(json!({
                            "StringEquals": {
                                "kms:ViaService": format!("sqs.{REGION}.amazonaws.com"),
                            },
                        })),
                    ),
                ]
            },
            key: |_role| Vec::new(),
            expected: Expected::Refused(NO_IDENTITY_POLICY),
        },
        Row {
            case: "a key policy granting the role the data key, with a role allowed the write \
                   alone",
            encrypted: true,
            role: |_key| vec![allow_the_write()],
            key: |role| {
                vec![about_principal(
                    "Allow",
                    role,
                    json!(DATA_KEY_ACTION_FAMILY),
                )]
            },
            expected: Expected::Written,
        },
        Row {
            case: "a key policy denying the role the data key its own documents allow",
            encrypted: true,
            role: |_key| {
                vec![
                    allow_the_write(),
                    allow(json!(DATA_KEY_ACTION), json!("*"), None),
                ]
            },
            key: |role| vec![about_principal("Deny", role, json!(DATA_KEY_ACTION))],
            expected: Expected::Refused(RESOURCE_POLICY_DENY),
        },
    ]
}

/// The key a data stream target encrypts its records under, and the role the
/// record is written as, decide each delivery together — over a table of role
/// documents and key policies.
#[tokio::test]
async fn an_encrypted_stream_target_is_written_only_where_its_key_admits_the_role() {
    for (index, row) in rows().into_iter().enumerate() {
        let emulator = emulator();
        let case = row.case;
        let (dead_letter_url, dead_letter_arn) =
            given_queue(&emulator, &format!("encrypted-stream-dlq-{index}")).await;
        // The role is created first (its ARN is what a key policy names), then the
        // key (whose ARN is what the role's own documents name), then the role's
        // documents: each row states both halves of the decision.
        let role_name = format!("stream-writer-{index}");
        let role_arn = given_role(&emulator, &role_name, SERVICE_PRINCIPAL, None).await;
        let key = if row.encrypted {
            let statements = (row.key)(&role_arn);
            let policy = (!statements.is_empty()).then(|| key_policy(statements));
            Some(given_key(&emulator, case, policy).await)
        } else {
            None
        };
        given_role_policy(
            &emulator,
            case,
            &role_name,
            (row.role)(key.as_deref().unwrap_or_default()),
        )
        .await;
        let stream_arn = given_encrypted_stream(&emulator, case, key.as_deref()).await;
        given_rule(
            &emulator,
            RULE,
            json!([{
                "Id": TARGET_ID,
                "Arn": stream_arn,
                "RoleArn": role_arn,
                // No retry at all: a refusal the authorities over the key decided
                // is permanent, so the dead letter carries no retry attributes.
                "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 },
                "DeadLetterConfig": { "Arn": dead_letter_arn },
            }]),
        )
        .await;

        let event_id = publish(&emulator).await;
        let held = records(&emulator, case).await;
        let dead_lettered = drain(&emulator, &dead_letter_url).await;
        let recorded = invocations(&emulator);

        match row.expected {
            Expected::Written => {
                assert_eq!(
                    held.len(),
                    1,
                    "case {case:?}: expected the record to be written, got {held:?}"
                );
                assert_eq!(
                    held[0].0, event_id,
                    "case {case:?}: expected the record keyed on the event id, got {held:?}"
                );
                let delivered: Value = serde_json::from_str(&held[0].1).unwrap_or_else(|error| {
                    panic!("case {case:?}: a record's data is not JSON ({error})")
                });
                assert_eq!(
                    delivered["id"],
                    json!(event_id),
                    "case {case:?}: expected the record to carry the delivered event, got \
                     {delivered}"
                );
                assert!(
                    dead_lettered.is_empty(),
                    "case {case:?}: a delivery that succeeded dead-letters nothing, got \
                     {dead_lettered:?}"
                );
                assert!(
                    recorded
                        .iter()
                        .all(|(_, _, outcome)| *outcome == InvocationOutcome::Invoked),
                    "case {case:?}: expected the handover to be recorded as invoked, got \
                     {recorded:?}"
                );
            }
            Expected::Refused(clause) => {
                assert!(
                    held.is_empty(),
                    "case {case:?}: expected no record for a write the key refuses, got {held:?}"
                );
                assert_eq!(
                    dead_lettered.len(),
                    1,
                    "case {case:?}: an undeliverable event goes to the dead-letter queue, got \
                     {dead_lettered:?}"
                );
                let message = &dead_lettered[0];
                let attributes = message["MessageAttributes"]
                    .as_object()
                    .unwrap_or_else(|| panic!("case {case:?}: no MessageAttributes in {message}"));
                let mut names: Vec<&str> = attributes.keys().map(String::as_str).collect();
                names.sort_unstable();
                let mut expected = DEAD_LETTER_ATTRIBUTES.to_vec();
                expected.sort_unstable();
                assert_eq!(
                    names, expected,
                    "case {case:?}: expected exactly {expected:?} on the dead letter, got \
                     {message}"
                );
                assert_eq!(
                    attributes["ERROR_CODE"]["StringValue"],
                    json!(NO_PERMISSIONS),
                    "case {case:?}: expected the dead letter to name the permission that stopped \
                     the write, got {message}"
                );
                assert_eq!(
                    attributes["RULE_ARN"]["StringValue"],
                    json!(rule_arn(REGION, DEFAULT_EVENT_BUS_NAME, RULE)),
                    "case {case:?}: expected the dead letter to name the publishing rule, got \
                     {message}"
                );
                assert_eq!(
                    attributes["TARGET_ARN"]["StringValue"],
                    json!(stream_arn),
                    "case {case:?}: expected the dead letter to name the stream, got {message}"
                );
                let reported = attributes["ERROR_MESSAGE"]["StringValue"]
                    .as_str()
                    .unwrap_or_default();
                let key_arn = key.as_deref().unwrap_or_default();
                assert_eq!(
                    normalized(case, reported),
                    expected_message(&session_principal(&role_arn, RULE), key_arn, clause),
                    "case {case:?}: expected KMS's own refusal of the data key inside Amazon \
                     Kinesis's answer, got {reported:?}"
                );
            }
        }
    }
}

/// Two rules on ONE encrypted stream, differing only in the key permission their
/// target roles hold: the keyed one's record is written and the other's event is
/// dead-lettered, from the SAME publication — so the refusal is a property of the
/// identity the delivery is made as rather than of the stream or the event.
#[tokio::test]
async fn a_keyed_twin_role_delivers_while_the_key_less_one_dead_letters() {
    let case = "twin roles on one encrypted stream";
    let emulator = emulator();
    let (keyed_dlq_url, keyed_dlq_arn) = given_queue(&emulator, "twin-keyed-dlq").await;
    let (key_less_dlq_url, key_less_dlq_arn) = given_queue(&emulator, "twin-key-less-dlq").await;
    let key = given_key(&emulator, case, None).await;
    let stream_arn = given_encrypted_stream(&emulator, case, Some(&key)).await;

    let keyed_role = given_role(&emulator, "twin-keyed", SERVICE_PRINCIPAL, None).await;
    given_role_policy(
        &emulator,
        case,
        "twin-keyed",
        vec![
            allow_the_write(),
            allow(json!(DATA_KEY_ACTION), json!(&key), None),
        ],
    )
    .await;
    let key_less_role = given_role(&emulator, "twin-key-less", SERVICE_PRINCIPAL, None).await;
    given_role_policy(&emulator, case, "twin-key-less", vec![allow_the_write()]).await;

    given_rule(
        &emulator,
        "twin-keyed-rule",
        json!([{
            "Id": TARGET_ID,
            "Arn": stream_arn,
            "RoleArn": keyed_role,
            "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 },
            "DeadLetterConfig": { "Arn": keyed_dlq_arn },
        }]),
    )
    .await;
    given_rule(
        &emulator,
        "twin-key-less-rule",
        json!([{
            "Id": TARGET_ID,
            "Arn": stream_arn,
            "RoleArn": key_less_role,
            "RetryPolicy": { "MaximumRetryAttempts": 0, "MaximumEventAgeInSeconds": 60 },
            "DeadLetterConfig": { "Arn": key_less_dlq_arn },
        }]),
    )
    .await;

    let event_id = publish(&emulator).await;

    let held = records(&emulator, case).await;
    assert_eq!(
        held.len(),
        1,
        "case {case:?}: expected the keyed role's record and no other, got {held:?}"
    );
    assert_eq!(
        held[0].0, event_id,
        "case {case:?}: expected the record keyed on the event id, got {held:?}"
    );

    let keyed_dead_letters = drain(&emulator, &keyed_dlq_url).await;
    assert!(
        keyed_dead_letters.is_empty(),
        "case {case:?}: the keyed role's delivery went through, so nothing may be dead-lettered \
         for it, got {keyed_dead_letters:?}"
    );

    let key_less_dead_letters = drain(&emulator, &key_less_dlq_url).await;
    assert_eq!(
        key_less_dead_letters.len(),
        1,
        "case {case:?}: expected the key-less role's event on its dead-letter queue, got \
         {key_less_dead_letters:?}"
    );
    let message = &key_less_dead_letters[0];
    assert_eq!(
        message["MessageAttributes"]["ERROR_CODE"]["StringValue"],
        json!(NO_PERMISSIONS),
        "case {case:?}: expected the dead-letter ERROR_CODE {NO_PERMISSIONS}, got {message}"
    );
    let reported = message["MessageAttributes"]["ERROR_MESSAGE"]["StringValue"]
        .as_str()
        .unwrap_or_default();
    assert_eq!(
        normalized(case, reported),
        expected_message(
            &session_principal(&key_less_role, "twin-key-less-rule"),
            &key,
            NO_IDENTITY_POLICY
        ),
        "case {case:?}: expected KMS's own refusal of the data key for the key-less role's \
         session, got {reported:?}"
    );
}
