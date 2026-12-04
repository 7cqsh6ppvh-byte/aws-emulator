// SPDX-License-Identifier: CC0-1.0

//! A stream's KMS key on the DATA plane, end to end over the wire, with KMS mounted beside
//! Kinesis on one engine exactly as the assembled emulator mounts it: `StartStreamEncryption`
//! -> `PutRecord` / `PutRecords` / `GetRecords`, across a `DisableKey` and an `EnableKey`.
//!
//! RULE: the records of a stream encrypted under a customer managed CMK are wrapped with that
//! key, so every data-plane call RESOLVES the key against KMS and is served only while KMS
//! reports it usable:
//!
//! * a record read back through `GetRecords` reports the `EncryptionType` it was stored
//!   under, which is the stream's at the instant of the write ("You can verify that
//!   encryption is applied by inspecting the API response from PutRecord or PutRecords",
//!   `StartStreamEncryption`);
//! * while the CMK is DISABLED, `PutRecord`, `PutRecords` and `GetRecords` are each refused
//!   HTTP 400 `KMSDisabledException` — the error all three model for exactly this ("The
//!   request was rejected because the specified customer master key (CMK) isn't enabled") —
//!   with the sentence KMS itself refuses a disabled key with, `<key ARN> is disabled.`, whose
//!   only variable part is the ARN of the key the STREAM is encrypted under, whatever
//!   identifier form the encryption named it by;
//! * `StartStreamEncryption` with that disabled key is refused 400 `InvalidArgumentException`
//!   with the fixed sentence `Key is not enabled.`, so the stream keeps the configuration it
//!   had;
//! * re-enabling the key makes the identical calls succeed again, and the shard holds exactly
//!   the records that were accepted — nothing a refusal answered was stored.
//!
//! The recorded flow this was derived from encrypts ONE stream under a CMK named by its key
//! ARN, reads a record back, disables the key and polls `PutRecord`, which is one row of the
//! table below. The rows differ along what the rule generalises over: the FORM the encryption
//! named the key by (key id, key ARN), and which data-plane operation the refusal is asked of
//! (the two writers and the reader).
//!
//! The wire harness is [`crate::encryption_key_resolution`]', reused rather than copied: the
//! same two services over one engine.
//!
//! ## The second authority over the same calls: WHO may use the key
//!
//! RULE: a data-plane call on a stream encrypted under a customer managed key performs a KMS
//! operation on that key AS THE CALLER and THROUGH this service — a write seals its record
//! under a data key KMS mints (`kms:GenerateDataKey`), a read opens that data key
//! (`kms:Decrypt`) — so the key is a SECOND authority over the call, beside the
//! `kinesis:<Operation>` the principal has to be allowed. The use is weighed by KMS's own two
//! authorities over a key: the key policy, which grants outright when it names the principal
//! and delegates to the account's identity-based policies when it names the account, with an
//! explicit deny in either refusing it. A use they withhold is refused HTTP 400
//! `KMSAccessDeniedException` — the error every one of those operations models — carrying the
//! sentence KMS words for the refused use, and the call has NO effect: nothing is appended to
//! the shard and no record is served.
//!
//! The recorded flow those rows were derived from calls `PutRecord` on a CMK-encrypted stream
//! with the credentials of an assumed-role session whose policy allows only the Kinesis
//! actions, and then again once that role is granted the two key actions. The rows differ
//! along what the rule generalises over: the OPERATION (the two writers and the reader, which
//! ask different actions of the key), the ROLE's document (neither action, each of the two on
//! its own, both, the wildcard form of the data-key action, both scoped to another key), the
//! KEY's own policy (the default one, one naming the role itself, one denying everyone, one
//! naming another principal only) and the PRINCIPAL (the session, and the account's own
//! published credential, which no identity policy bounds).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    key_disabled_message, shard_id, CONSUMER_ACTIVE, ENCRYPTION_TYPE_KMS, KEY_NOT_ENABLED_MESSAGE,
    STREAM_ACTIVE,
};
use service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::encryption_key_resolution::{Emulator, KMS_TARGET_PREFIX};
use crate::enhanced_fanout_subscriptions::{decode_frames, DATA_EVENT, EVENT_STREAM, INITIAL_RESPONSE};
use crate::request_authorization::{
    given_role_policy, given_session, role_arn, session_arn, ACCOUNT, ACCOUNT_KEY_ID,
    SESSION_KEY_ID,
};
use crate::stream_tags::{
    error_code, error_message, poll_until, stream_arn, BETWEEN_LOOKS, POLL_DEADLINE,
    THROUGHPUT_EXCEEDED, REGION,
};

/// Wait until `name` reports `ACTIVE` with `EncryptionType` `KMS`, which is when the
/// encryption the request accepted has settled on the stream — through the crate's one poll
/// loop ([`poll_until`]).
async fn poll_until_encrypted(emulator: &Emulator, case: &str, name: &str) {
    poll_until(
        case,
        &format!("the stream {name} reports {STREAM_ACTIVE} with EncryptionType {ENCRYPTION_TYPE_KMS}"),
        || async {
            let summary = emulator
                .ok(case, "DescribeStreamSummary", &json!({ "StreamName": name }))
                .await;
            let summary = &summary["StreamDescriptionSummary"];
            summary["StreamStatus"].as_str() == Some(STREAM_ACTIVE)
                && summary["EncryptionType"].as_str() == Some(ENCRYPTION_TYPE_KMS)
        },
    )
    .await;
}

/// One `PutRecord` body for `name`.
fn write_of(name: &str, payload: &str) -> Value {
    json!({
        "StreamName": name,
        "PartitionKey": "one-shard",
        "Data": aws_smithy_types::base64::encode(payload),
    })
}

/// One `PutRecords` body for `name`, carrying one entry.
fn batch_of(name: &str, payload: &str) -> Value {
    json!({
        "StreamName": name,
        "Records": [{
            "PartitionKey": "one-shard",
            "Data": aws_smithy_types::base64::encode(payload),
        }],
    })
}

/// A fresh `TRIM_HORIZON` iterator over the stream's only shard.
async fn horizon_iterator(emulator: &Emulator, case: &str, name: &str) -> String {
    let answer = emulator
        .ok(
            case,
            "GetShardIterator",
            &json!({
                "StreamName": name,
                "ShardId": shard_id(0),
                "ShardIteratorType": "TRIM_HORIZON",
            }),
        )
        .await;
    answer["ShardIterator"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: GetShardIterator answers an iterator"))
        .to_string()
}

/// The records the shard holds, as (payload, encryption type) pairs.
async fn read_back(emulator: &Emulator, case: &str, name: &str) -> Vec<(String, String)> {
    let iterator = horizon_iterator(emulator, case, name).await;
    let page = emulator
        .ok(case, "GetRecords", &json!({ "ShardIterator": iterator }))
        .await;
    page["Records"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|record| {
            let data = record["Data"].as_str().unwrap_or_default();
            let decoded = aws_smithy_types::base64::decode(data).unwrap_or_default();
            (
                String::from_utf8(decoded).unwrap_or_default(),
                record["EncryptionType"]
                    .as_str()
                    .unwrap_or("<none>")
                    .to_string(),
            )
        })
        .collect()
}

/// Set the key's state through the mounted KMS.
async fn set_key_enabled(emulator: &Emulator, case: &str, key_id: &str, enabled: bool) {
    let operation = if enabled { "EnableKey" } else { "DisableKey" };
    let (status, response) = emulator
        .send(KMS_TARGET_PREFIX, operation, &json!({ "KeyId": key_id }))
        .await;
    assert_eq!(
        status, 200,
        "case {case}: {operation} must answer 200, got {status} with body {response}"
    );
}

/// The whole contract, over both forms the encryption may name the key by.
#[tokio::test]
async fn a_disabled_cmk_blocks_the_data_plane_until_it_is_re_enabled() {
    let emulator = Emulator::new();
    // (case, whether the encryption names the key by its ARN rather than by its key id)
    let rows: [(&str, bool); 2] = [("cmk-named-by-key-id", false), ("cmk-named-by-key-arn", true)];

    for (case, by_arn) in rows {
        emulator.active_stream(case, case).await;
        let (key_id, key_arn) = emulator.create_key().await;
        let named_by = if by_arn { &key_arn } else { &key_id };
        emulator
            .ok(
                case,
                "StartStreamEncryption",
                &json!({
                    "StreamName": case,
                    "EncryptionType": ENCRYPTION_TYPE_KMS,
                    "KeyId": named_by,
                }),
            )
            .await;
        poll_until_encrypted(&emulator, case, case).await;

        // The positive control: a record written under the enabled key is stored and reads
        // back reporting the encryption it was stored under.
        let answer = emulator.ok(case, "PutRecord", &write_of(case, "first")).await;
        assert_eq!(
            answer["EncryptionType"].as_str(),
            Some(ENCRYPTION_TYPE_KMS),
            "case {case}: a write to an encrypted stream reports the encryption it applied, \
             got {answer}"
        );
        assert_eq!(
            read_back(&emulator, case, case).await,
            vec![("first".to_string(), ENCRYPTION_TYPE_KMS.to_string())],
            "case {case}: expected the record read back reporting EncryptionType \
             {ENCRYPTION_TYPE_KMS}"
        );

        // With the CMK disabled, every data-plane call is refused — the two writers and the
        // reader — in KMS's own wording for a disabled key, naming the key's ARN.
        set_key_enabled(&emulator, case, &key_id, false).await;
        let iterator = horizon_iterator(&emulator, case, case).await;
        let refused: [(&str, Value); 3] = [
            ("PutRecord", write_of(case, "while-disabled")),
            ("PutRecords", batch_of(case, "while-disabled")),
            ("GetRecords", json!({ "ShardIterator": iterator })),
        ];
        for (operation, body) in refused {
            let (status, response) = emulator.call(operation, &body).await;
            assert_eq!(
                (status, error_code(&response).as_str()),
                (400, "KMSDisabledException"),
                "case {case}/{operation}: expected the modelled refusal while the CMK is \
                 disabled, got {status} with body {response}"
            );
            assert_eq!(
                error_message(&response),
                key_disabled_message(&key_arn),
                "case {case}/{operation}: expected the sentence naming the key's ARN, got \
                 {response}"
            );
        }

        // Applying that key to a stream is refused too, in the sentence the control plane
        // states for a key that is not enabled.
        let (status, response) = emulator
            .call(
                "StartStreamEncryption",
                &json!({
                    "StreamName": case,
                    "EncryptionType": ENCRYPTION_TYPE_KMS,
                    "KeyId": named_by,
                }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "InvalidArgumentException"),
            "case {case}: expected the control plane to refuse a key that is not enabled, got \
             {status} with body {response}"
        );
        assert_eq!(
            error_message(&response),
            KEY_NOT_ENABLED_MESSAGE,
            "case {case}: expected the fixed sentence for a key that is not enabled, got \
             {response}"
        );

        // Nothing the refusals answered was stored: the shard still holds the one record it
        // took.
        set_key_enabled(&emulator, case, &key_id, true).await;
        assert_eq!(
            read_back(&emulator, case, case).await,
            vec![("first".to_string(), ENCRYPTION_TYPE_KMS.to_string())],
            "case {case}: expected the shard to hold exactly the accepted record"
        );

        // And the identical calls are served again.
        emulator
            .ok(case, "PutRecord", &write_of(case, "re-enabled"))
            .await;
        emulator
            .ok(case, "PutRecords", &batch_of(case, "batched"))
            .await;
        assert_eq!(
            read_back(&emulator, case, case).await,
            vec![
                ("first".to_string(), ENCRYPTION_TYPE_KMS.to_string()),
                ("re-enabled".to_string(), ENCRYPTION_TYPE_KMS.to_string()),
                ("batched".to_string(), ENCRYPTION_TYPE_KMS.to_string()),
            ],
            "case {case}: expected the records accepted after the key was re-enabled, in \
             write order"
        );
    }
}

/// A stream nothing encrypted is untouched by the key state of any CMK: its data plane has no
/// key to resolve, so it serves while a key of the account is disabled.
#[tokio::test]
async fn an_unencrypted_stream_is_unaffected_by_a_disabled_key() {
    let emulator = Emulator::new();
    let case = "cmk-unencrypted-stream";
    emulator.active_stream(case, case).await;
    let (key_id, _) = emulator.create_key().await;
    set_key_enabled(&emulator, case, &key_id, false).await;

    emulator.ok(case, "PutRecord", &write_of(case, "plain")).await;
    let read = read_back(&emulator, case, case).await;
    assert_eq!(
        read.len(),
        1,
        "case {case}: expected the write to an unencrypted stream to be served, got {read:?}"
    );
    assert_ne!(
        read.first().map(|(_, encryption)| encryption.as_str()),
        Some(ENCRYPTION_TYPE_KMS),
        "case {case}: a record of an unencrypted stream reports no KMS encryption, got \
         {read:?}"
    );
}

/// The `X-Amz-Target` prefix of Kinesis, for the harness below, which signs each call as a
/// named principal (`OPERATIONS.md`, "Wire protocol").
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";

/// The two KMS operations a data-plane call performs on the stream's key, as the fully
/// qualified IAM actions a policy statement spells them: a write seals its record under a data
/// key KMS mints for it, a read opens that data key.
const DATA_KEY_ACTION: &str = "kms:GenerateDataKey";
const DECRYPT_ACTION: &str = "kms:Decrypt";

/// The wildcard form a key policy or an identity policy may grant the data-key action by,
/// which covers every `GenerateDataKey…` operation KMS publishes.
const DATA_KEY_ACTION_FAMILY: &str = "kms:GenerateDataKey*";

/// The Kinesis actions every row's role is allowed, so nothing about the WRITE or the READ
/// itself withholds a call and what is under test is the KEY alone.
const STREAM_ACTIONS: [&str; 2] = ["kinesis:PutRecord", "kinesis:PutRecords"];

/// The error code and status a refused USE of the stream's key answers with: the shape this
/// model declares for it is a client error defaulted to HTTP 400
/// (`smithy_query(query="operation", operation="PutRecord")`).
const KMS_ACCESS_DENIED_EXCEPTION: &str = "KMSAccessDeniedException";
const KMS_ACCESS_DENIED_STATUS: u16 = 400;

/// Kinesis, KMS, IAM and STS over ONE engine — the shape `core/router/src/lib.rs` mounts them
/// in — so the key, its policy, the role's documents and the session a call signs with are the
/// records those services' own handlers hold.
struct Authorities {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Authorities {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, so requests are unauthenticated; the
        // router still routes by the SigV4 credential scope, which is where the request's
        // region and its access key id come from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// Call `operation` of the service `target_prefix` names, signed with `access_key_id` —
    /// what names the principal the request speaks for — answering the RAW body, which is what
    /// an event-stream answer has to be read from.
    async fn dispatch(
        &self,
        target_prefix: &str,
        access_key_id: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Option<String>, Vec<u8>) {
        let signing_name = if target_prefix == KMS_TARGET_PREFIX {
            "kms"
        } else {
            "kinesis"
        };
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{target_prefix}.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/\
                     {signing_name}/aws4_request, SignedHeaders=host;x-amz-target, \
                     Signature=deadbeef"
                ),
            )
            .body(Bytes::from(body.to_string()))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let media_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase()
            });
        (status, media_type, response.into_body().to_vec())
    }

    /// Call `operation`, signed with `access_key_id`, reading the answer as the JSON envelope
    /// this service's protocol carries.
    async fn send(
        &self,
        target_prefix: &str,
        access_key_id: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let (status, _, payload) = self
            .dispatch(target_prefix, access_key_id, operation, body)
            .await;
        let parsed: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One Kinesis call signed with `access_key_id`.
    async fn call_as(&self, access_key_id: &str, operation: &str, body: &Value) -> (u16, Value) {
        self.send(KINESIS_TARGET_PREFIX, access_key_id, operation, body)
            .await
    }

    /// One Kinesis call as the account's own published credential — the administrator every
    /// fixture is set up through — asserting a 200.
    async fn admin(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, response) = self.call_as(ACCOUNT_KEY_ID, operation, body).await;
        assert_eq!(
            status, 200,
            "case {case}: expected {operation} to answer 200 for the administrator, got \
             {status} with body {response}"
        );
        response
    }

    /// One KMS call as the administrator, asserting a 200.
    async fn kms(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, response) = self
            .send(KMS_TARGET_PREFIX, ACCOUNT_KEY_ID, operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected KMS {operation} to answer 200, got {status} with body \
             {response}"
        );
        response
    }

    /// A customer managed key of this account carrying `policy` (the default policy KMS
    /// writes when it is `None`), as its `(KeyId, Arn)`.
    async fn create_key(&self, case: &str, policy: Option<&Value>) -> (String, String) {
        let mut body = json!({});
        if let Some(policy) = policy {
            body["Policy"] = json!(policy.to_string());
        }
        let created = self.kms(case, "CreateKey", &body).await;
        let metadata = &created["KeyMetadata"];
        (
            metadata["KeyId"].as_str().unwrap_or_default().to_string(),
            metadata["Arn"].as_str().unwrap_or_default().to_string(),
        )
    }

    /// Create the single-shard stream `name`, as the administrator.
    async fn create_stream(&self, case: &str, name: &str) {
        self.admin(
            case,
            "CreateStream",
            &json!({ "StreamName": name, "ShardCount": 1 }),
        )
        .await;
    }

    /// Put the stream `name` under the key `key_id`, once the stream reports `ACTIVE`, and
    /// wait until the stream reports that encryption.
    async fn encrypt_stream(&self, case: &str, name: &str, key_id: &str) {
        poll_until(case, &format!("the stream {name} reports {STREAM_ACTIVE}"), || async {
            let (status, response) = self
                .call_as(
                    ACCOUNT_KEY_ID,
                    "DescribeStreamSummary",
                    &json!({ "StreamName": name }),
                )
                .await;
            status == 200
                && response["StreamDescriptionSummary"]["StreamStatus"].as_str()
                    == Some(STREAM_ACTIVE)
        })
        .await;
        self.admin(
            case,
            "StartStreamEncryption",
            &json!({
                "StreamName": name,
                "EncryptionType": ENCRYPTION_TYPE_KMS,
                "KeyId": key_id,
            }),
        )
        .await;
        poll_until(
            case,
            &format!("the stream {name} reports EncryptionType {ENCRYPTION_TYPE_KMS}"),
            || async {
                let (status, response) = self
                    .call_as(
                        ACCOUNT_KEY_ID,
                        "DescribeStreamSummary",
                        &json!({ "StreamName": name }),
                    )
                    .await;
                let summary = &response["StreamDescriptionSummary"];
                status == 200
                    && summary["StreamStatus"].as_str() == Some(STREAM_ACTIVE)
                    && summary["EncryptionType"].as_str() == Some(ENCRYPTION_TYPE_KMS)
            },
        )
        .await;
    }

    /// A fresh `TRIM_HORIZON` iterator over the stream's only shard, taken as the
    /// administrator so a row's read is decided on the KEY alone.
    ///
    /// Asked for AGAIN while the shard's published rate refuses the transaction
    /// ("GetShardIterator has a limit of five transactions per second per account per open
    /// shard"): a case that reads the shard back after every row asks for more than that, as
    /// a client would, so the throttle is a look-again rather than a failure.
    async fn iterator(&self, case: &str, name: &str) -> String {
        let body = json!({
            "StreamName": name,
            "ShardId": shard_id(0),
            "ShardIteratorType": "TRIM_HORIZON",
        });
        let deadline = std::time::Instant::now() + POLL_DEADLINE;
        let answer = loop {
            let (status, response) = self
                .call_as(ACCOUNT_KEY_ID, "GetShardIterator", &body)
                .await;
            if status == 200 {
                break response;
            }
            assert!(
                error_code(&response) == THROUGHPUT_EXCEEDED
                    && std::time::Instant::now() < deadline,
                "case {case}: expected GetShardIterator to answer 200 for the administrator, \
                 got {status} with body {response}"
            );
            tokio::time::sleep(BETWEEN_LOOKS).await;
        };
        answer["ShardIterator"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: GetShardIterator answers an iterator"))
            .to_string()
    }

    /// Every payload the stream's shard holds, read by the administrator — which is what says
    /// whether a refused write landed anything.
    async fn stored(&self, case: &str, name: &str) -> Vec<String> {
        let iterator = self.iterator(case, name).await;
        let page = self
            .admin(case, "GetRecords", &json!({ "ShardIterator": iterator }))
            .await;
        page["Records"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|record| {
                let decoded =
                    aws_smithy_types::base64::decode(record["Data"].as_str().unwrap_or_default())
                        .unwrap_or_default();
                String::from_utf8(decoded).unwrap_or_default()
            })
            .collect()
    }
}

/// An identity policy allowing the Kinesis actions every row needs plus `kms_actions` on
/// `kms_resource`, which is the document `iam:PutRolePolicy` holds for the role.
fn role_document(kms_actions: &[&str], kms_resource: &str) -> Value {
    let mut statements = vec![json!({
        "Effect": "Allow",
        "Action": [
            "kinesis:GetShardIterator",
            "kinesis:GetRecords",
            "kinesis:SubscribeToShard",
            STREAM_ACTIONS[0],
            STREAM_ACTIONS[1],
        ],
        "Resource": "*",
    })];
    if !kms_actions.is_empty() {
        statements.push(json!({
            "Effect": "Allow",
            "Action": kms_actions,
            "Resource": kms_resource,
        }));
    }
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// A key policy whose one statement under test names `principal`, beside the statement every
/// key policy has to carry: KMS refuses a document that would lock the account out of
/// `kms:PutKeyPolicy`, and that statement grants the account nothing else about the WRITE —
/// so what decides the data-key action is the statement under test alone. It does delegate
/// `kms:Decrypt` to the account, because the administrator's read is how the table sees
/// whether a refused write landed anything, and a key policy granting the account nothing
/// could not be read through either.
fn key_policy(effect: &str, principal: Value, actions: &[&str]) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "KeepTheAccountAbleToUpdateThisPolicyAndReadTheStream",
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
                "Action": ["kms:PutKeyPolicy", "kms:GetKeyPolicy", "kms:DescribeKey", DECRYPT_ACTION],
                "Resource": "*",
            },
            {
                "Sid": "ThePolicyUnderTest",
                "Effect": effect,
                "Principal": principal,
                "Action": actions,
                "Resource": "*",
            },
        ]
    })
}

/// The sentence KMS words a refused use of a key with when the key's policy DELEGATES the
/// action to the account and the principal's own documents do not allow it: fixed text whose
/// variable parts are the caller's ARN, the action the call performed and the ARN of the key
/// the stream is encrypted under. Source: KMS's own refusal wording
/// (`service_com_amazonaws_kms_trentservice::state::authorization::no_identity_policy_message`).
fn no_identity_policy_sentence(principal: &str, action: &str, key_arn: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {key_arn} \
         because no identity-based policy allows the {action} action"
    )
}

/// The same sentence for a key whose own policy grants the action to neither the caller nor
/// its account: there the KEY's policy is the document that withheld it.
fn no_resource_policy_sentence(principal: &str, action: &str, key_arn: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {key_arn} \
         because no resource-based policy allows the {action} action"
    )
}

/// And for a use a statement of the key's own policy explicitly DENIES, which refuses whatever
/// else allows it.
fn resource_policy_deny_sentence(principal: &str, action: &str, key_arn: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {key_arn} \
         with an explicit deny in a resource-based policy"
    )
}

/// One row of the role-document table: what the role's own policy allows on the key, and which
/// halves of the data plane that leaves it.
struct KeyUseRow {
    case: &'static str,
    /// The KMS actions the role's policy allows.
    kms_actions: &'static [&'static str],
    /// Whether that grant is scoped to ANOTHER key's ARN rather than to the stream's key.
    on_another_key: bool,
    /// Whether a write — which asks `kms:GenerateDataKey` of the key — is served.
    write_served: bool,
    /// Whether a read — which asks `kms:Decrypt` — is served.
    read_served: bool,
}

/// THE ROWS: the role's document against the two actions the data plane asks of the key.
fn key_use_rows() -> Vec<KeyUseRow> {
    vec![
        // The recorded case: a principal allowed only the Kinesis actions. Neither half of
        // the data plane may use the key.
        KeyUseRow {
            case: "role-allowed-neither-key-action",
            kms_actions: &[],
            on_another_key: false,
            write_served: false,
            read_served: false,
        },
        KeyUseRow {
            case: "role-allowed-the-decrypt-only",
            kms_actions: &[DECRYPT_ACTION],
            on_another_key: false,
            write_served: false,
            read_served: true,
        },
        KeyUseRow {
            case: "role-allowed-the-data-key-only",
            kms_actions: &[DATA_KEY_ACTION],
            on_another_key: false,
            write_served: true,
            read_served: false,
        },
        KeyUseRow {
            case: "role-allowed-both-key-actions",
            kms_actions: &[DATA_KEY_ACTION, DECRYPT_ACTION],
            on_another_key: false,
            write_served: true,
            read_served: true,
        },
        // The wildcard form of the data-key action covers the operation the write performs.
        KeyUseRow {
            case: "role-allowed-the-data-key-family",
            kms_actions: &[DATA_KEY_ACTION_FAMILY, DECRYPT_ACTION],
            on_another_key: false,
            write_served: true,
            read_served: true,
        },
        // Both actions, but on another key of the account: nothing in the document reaches
        // the key this stream is encrypted under.
        KeyUseRow {
            case: "role-allowed-both-on-another-key",
            kms_actions: &[DATA_KEY_ACTION, DECRYPT_ACTION],
            on_another_key: true,
            write_served: false,
            read_served: false,
        },
    ]
}

/// RULE: every data-plane call on a CMK-encrypted stream is authorized against that key for
/// the action it performs, and a use the documents in force withhold is refused
/// `KMSAccessDeniedException` with KMS's own sentence and changes nothing.
#[tokio::test]
async fn the_data_plane_authorizes_the_caller_against_the_streams_key() {
    let emulator = Authorities::new();
    given_session(&emulator.engine);
    let setup = "key-use-setup";
    let stream = "cmk-caller-key-use";
    emulator.create_stream(setup, stream).await;
    let (key_id, key_arn) = emulator.create_key(setup, None).await;
    let (_, other_key_arn) = emulator.create_key(setup, None).await;
    emulator.encrypt_stream(setup, stream, &key_id).await;

    // The administrator's own write: the account's published credential is bounded by no
    // identity policy, so the stream's key refuses it nothing. It is also the positive
    // control the rows below measure the shard against.
    let mut expected = vec!["by-the-administrator".to_string()];
    emulator
        .admin(setup, "PutRecord", &write_of(stream, &expected[0]))
        .await;

    for row in key_use_rows() {
        let case = row.case;
        let scope = if row.on_another_key {
            other_key_arn.clone()
        } else {
            key_arn.clone()
        };
        given_role_policy(
            &emulator.engine,
            Some(&role_document(row.kms_actions, &scope)),
        );

        let single = format!("{case}-single");
        let batched = format!("{case}-batched");
        let iterator = emulator.iterator(case, stream).await;
        // (what the call is, its body, the action it asks of the key, whether it is served)
        let calls: [(&str, Value, &str, bool); 3] = [
            (
                "PutRecord",
                write_of(stream, &single),
                DATA_KEY_ACTION,
                row.write_served,
            ),
            (
                "PutRecords",
                batch_of(stream, &batched),
                DATA_KEY_ACTION,
                row.write_served,
            ),
            (
                "GetRecords",
                json!({ "ShardIterator": iterator }),
                DECRYPT_ACTION,
                row.read_served,
            ),
        ];
        for (operation, body, action, served) in calls {
            let (status, response) = emulator.call_as(SESSION_KEY_ID, operation, &body).await;
            if served {
                assert_eq!(
                    status, 200,
                    "case {case}/{operation}: expected the key's authorities to serve the \
                     call, got {status} with body {response}"
                );
                continue;
            }
            assert_eq!(
                (status, error_code(&response).as_str()),
                (KMS_ACCESS_DENIED_STATUS, KMS_ACCESS_DENIED_EXCEPTION),
                "case {case}/{operation}: expected the modelled refusal of this use of the \
                 stream's key, got {status} with body {response}"
            );
            assert_eq!(
                error_message(&response),
                no_identity_policy_sentence(&session_arn(), action, &key_arn),
                "case {case}/{operation}: expected KMS's sentence naming the session, the \
                 action and the key, got {response}"
            );
        }

        // What the shard holds afterwards: exactly the writes the key let through. Nothing a
        // refusal answered was appended, and a served read reports that same set.
        if row.write_served {
            expected.push(single.clone());
            expected.push(batched.clone());
        }
        assert_eq!(
            emulator.stored(case, stream).await,
            expected,
            "case {case}: expected the shard to hold exactly the records the key let through"
        );
        if row.read_served {
            let iterator = emulator.iterator(case, stream).await;
            let page = emulator
                .call_as(
                    SESSION_KEY_ID,
                    "GetRecords",
                    &json!({ "ShardIterator": iterator }),
                )
                .await;
            let served = page.1["Records"].as_array().cloned().unwrap_or_default();
            assert_eq!(
                served.len(),
                expected.len(),
                "case {case}: expected the permitted read to serve every stored record, got \
                 {page:?}"
            );
        }
    }
}

/// Which principal the statement under test names.
#[derive(Clone, Copy)]
enum Named {
    /// The role the session is of, which a key-policy statement grants outright.
    TheRole,
    /// Another role of this account, which nothing of this caller's spellings reaches.
    AnotherRole,
    /// Every principal, which is how a key policy denies the account at large.
    Everyone,
}

/// One row of the key-policy table: what the KEY's own policy says about the role, beside
/// what the role's document says.
struct KeyPolicyRow {
    case: &'static str,
    /// The KMS actions the role's own policy allows on the key.
    role_actions: &'static [&'static str],
    /// The statement under test: its effect, the principal it names and the actions it
    /// covers; `None` leaves the key on the default policy KMS writes.
    statement: Option<(&'static str, Named, &'static [&'static str])>,
    /// `None` when the write is served, else the sentence the refusal must carry, built from
    /// the caller, the action and the key.
    refusal: Option<fn(&str, &str, &str) -> String>,
}

/// THE ROWS: the key's own policy as the second authority over one write.
fn key_policy_rows() -> Vec<KeyPolicyRow> {
    vec![
        // The key policy names the ROLE and allows the data-key action, which grants it
        // outright: the role needs no identity policy of its own for the key.
        KeyPolicyRow {
            case: "key-policy-names-the-role",
            role_actions: &[],
            statement: Some(("Allow", Named::TheRole, &[DATA_KEY_ACTION_FAMILY, DECRYPT_ACTION])),
            refusal: None,
        },
        // An explicit deny in the key's policy refuses the write whatever the role's own
        // document allows.
        KeyPolicyRow {
            case: "key-policy-denies-the-data-key",
            role_actions: &[DATA_KEY_ACTION, DECRYPT_ACTION],
            statement: Some(("Deny", Named::Everyone, &[DATA_KEY_ACTION_FAMILY])),
            refusal: Some(resource_policy_deny_sentence),
        },
        // A key policy that allows another principal only delegates nothing to this account's
        // identity policies, so the KEY's policy is the document that withheld the action.
        KeyPolicyRow {
            case: "key-policy-names-another-principal",
            role_actions: &[DATA_KEY_ACTION, DECRYPT_ACTION],
            statement: Some((
                "Allow",
                Named::AnotherRole,
                &[DATA_KEY_ACTION_FAMILY, DECRYPT_ACTION],
            )),
            refusal: Some(no_resource_policy_sentence),
        },
        // The default key policy delegates to the account, and the role's own document allows
        // the action: the write is served.
        KeyPolicyRow {
            case: "default-key-policy-and-a-granting-role",
            role_actions: &[DATA_KEY_ACTION],
            statement: None,
            refusal: None,
        },
    ]
}

/// RULE, the other authority: the key's OWN policy decides the use beside the role's
/// documents — it grants outright where it names the principal, delegates where it names the
/// account, and an explicit deny in it refuses.
#[tokio::test]
async fn the_keys_own_policy_decides_the_use_beside_the_roles() {
    let emulator = Authorities::new();
    given_session(&emulator.engine);
    let rows = key_policy_rows();

    // Every stream is created first, so the table waits out one activation span rather than
    // one per row.
    for row in &rows {
        emulator.create_stream(row.case, row.case).await;
    }
    let another_principal = format!("arn:aws:iam::{ACCOUNT}:role/another-writer");
    for row in &rows {
        let case = row.case;
        let policy = row.statement.map(|(effect, named, actions)| {
            let principal = match named {
                Named::TheRole => json!({ "AWS": role_arn() }),
                Named::AnotherRole => json!({ "AWS": another_principal.clone() }),
                Named::Everyone => json!("*"),
            };
            key_policy(effect, principal, actions)
        });
        let (key_id, key_arn) = emulator.create_key(case, policy.as_ref()).await;
        emulator.encrypt_stream(case, case, &key_id).await;
        given_role_policy(
            &emulator.engine,
            Some(&role_document(row.role_actions, &key_arn)),
        );

        let payload = format!("{case}-record");
        let (status, response) = emulator
            .call_as(SESSION_KEY_ID, "PutRecord", &write_of(case, &payload))
            .await;
        match row.refusal {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case}: expected the key's policy to serve the write, got {status} \
                     with body {response}"
                );
                assert_eq!(
                    emulator.stored(case, case).await,
                    vec![payload.clone()],
                    "case {case}: expected the served write to be on the shard"
                );
            }
            Some(sentence) => {
                assert_eq!(
                    (status, error_code(&response).as_str()),
                    (KMS_ACCESS_DENIED_STATUS, KMS_ACCESS_DENIED_EXCEPTION),
                    "case {case}: expected the modelled refusal of this use of the stream's \
                     key, got {status} with body {response}"
                );
                assert_eq!(
                    error_message(&response),
                    sentence(&session_arn(), DATA_KEY_ACTION, &key_arn),
                    "case {case}: expected KMS's sentence for the document that withheld the \
                     action, got {response}"
                );
                assert_eq!(
                    emulator.stored(case, case).await,
                    Vec::<String>::new(),
                    "case {case}: expected a refused write to leave the shard empty"
                );
            }
        }
    }
}

/// RULE, the same decision on the PUSH reader: an enhanced fan-out subscription opens the data
/// key of every record it delivers, so a consumer the stream's key refuses delivers none of
/// them. `KMSAccessDeniedException` is a member of the `SubscribeToShardEventStream` union and
/// not one of that operation's own errors
/// (`smithy_query(query="shape",shape="SubscribeToShardEventStream")`), so the refusal travels
/// as an in-band exception frame of the established stream — exactly as the key's STATE does —
/// and the pull reader's identical refusal is the table above.
#[tokio::test]
async fn a_subscription_the_streams_key_refuses_delivers_no_record() {
    let emulator = Authorities::new();
    given_session(&emulator.engine);
    let case = "cmk-subscription-key-use";
    emulator.create_stream(case, case).await;
    let (key_id, key_arn) = emulator.create_key(case, None).await;
    emulator.encrypt_stream(case, case, key_id.as_str()).await;

    // The role may read the stream and may use the key, so a record of its own reaches the
    // shard and nothing of Kinesis's own gate withholds the subscription below.
    given_role_policy(
        &emulator.engine,
        Some(&role_document(&[DATA_KEY_ACTION, DECRYPT_ACTION], &key_arn)),
    );
    let (status, response) = emulator
        .call_as(SESSION_KEY_ID, "PutRecord", &write_of(case, "to-be-pushed"))
        .await;
    assert_eq!(
        status, 200,
        "case {case}: expected the permitted write to be served, got {status} with body \
         {response}"
    );
    let consumer = emulator
        .admin(
            case,
            "RegisterStreamConsumer",
            &json!({ "StreamARN": stream_arn(REGION, case), "ConsumerName": case }),
        )
        .await;
    let consumer_arn = consumer["Consumer"]["ConsumerARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a registration answers a ConsumerARN"))
        .to_string();
    poll_until(case, "the consumer reports it can read", || async {
        let (status, response) = emulator
            .call_as(
                ACCOUNT_KEY_ID,
                "DescribeStreamConsumer",
                &json!({ "ConsumerARN": consumer_arn }),
            )
            .await;
        status == 200
            && response["ConsumerDescription"]["ConsumerStatus"].as_str() == Some(CONSUMER_ACTIVE)
    })
    .await;

    // Now the role keeps the Kinesis actions and loses the key: the subscription is
    // established and delivers the refusal instead of the record.
    given_role_policy(&emulator.engine, Some(&role_document(&[], &key_arn)));
    let (status, media_type, body) = emulator
        .dispatch(
            KINESIS_TARGET_PREFIX,
            SESSION_KEY_ID,
            "SubscribeToShard",
            &json!({
                "ConsumerARN": consumer_arn,
                "ShardId": shard_id(0),
                "StartingPosition": { "Type": "TRIM_HORIZON" },
            }),
        )
        .await;
    assert_eq!(
        (status, media_type.as_deref()),
        (200, Some(EVENT_STREAM)),
        "case {case}: an in-band failure is a SERVED event stream, got {status} with {:?}",
        String::from_utf8_lossy(&body)
    );
    let frames = decode_frames(case, &body);
    let framed: Vec<(&str, &str)> = frames
        .iter()
        .map(|frame| (frame.message_type.as_str(), frame.event_type.as_str()))
        .collect();
    assert_eq!(
        framed,
        vec![
            ("event", INITIAL_RESPONSE),
            ("exception", KMS_ACCESS_DENIED_EXCEPTION),
        ],
        "case {case}: expected the stream to open and then carry the key's refusal in band, \
         got {framed:?}"
    );
    let stated = frames
        .last()
        .and_then(|frame| frame.payload.get("message").or_else(|| frame.payload.get("Message")))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        stated,
        no_identity_policy_sentence(&session_arn(), DECRYPT_ACTION, &key_arn),
        "case {case}: expected KMS's sentence for the refused decrypt, got {stated:?}"
    );
    assert!(
        !framed.iter().any(|(_, event)| *event == DATA_EVENT),
        "case {case}: expected no record to be delivered, got {framed:?}"
    );
}
