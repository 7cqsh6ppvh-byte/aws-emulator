// SPDX-License-Identifier: CC0-1.0

//! Whether a CHANNEL's service execution role may use the KMS key its create names, end to
//! end over the wire, with Kinesis, KMS and IAM mounted on ONE engine — the shape
//! `core/router/src/lib.rs` mounts them in — so every document the decision reads is one
//! KMS's or IAM's own handlers wrote.
//!
//! RULE: a channel delivers under its `ServiceExecutionRoleARN` and wraps what it delivers
//! under the key its `EncryptionConfiguration.KeyId` names, so `CreateChannel` checks the two
//! TOGETHER before it provisions anything — which is why it models the whole KMS error family
//! beside `ValidationException`. The role needs `kms:GenerateDataKey` and `kms:Decrypt` on
//! that key, and KMS weighs the two authorities over such a use the way it always does: the
//! key's own policy grants them outright when it names the role, and delegates to the role's
//! identity-based policies when it names the account instead, while an explicit deny in
//! either refuses. A configuration the documents do not allow is refused HTTP 400
//! `ValidationException` with the fixed sentence the service publishes for it, and NO channel
//! exists afterwards — `ListChannels` does not show the name.
//!
//! The key's KIND is weighed FIRST, before either document over it: a delivery wraps the
//! records it writes under a data key it asks KMS for and decrypts that data key to read them
//! back, which only a symmetric encryption customer managed key answers, so a create naming a
//! key of any other spec or usage — an asymmetric key pair, a MAC key — is refused HTTP 400
//! `ValidationException` with the fixed sentence the service publishes for it, whatever the
//! documents over that key grant, and leaves no channel behind.
//!
//! Both halves are about the KEY the identifier RESOLVES to, in every form a KMS key
//! identifier takes — a key id, a key ARN, an alias name, an alias ARN — so the form a create
//! names its key by decides nothing: an alias is judged as the key it points at.
//!
//! The recorded flows this was derived from create a channel under a key whose policy denies
//! the data-key actions, and one under a role whose policy omits them, which are rows of the
//! table below. The rows differ along what the rule generalises over: which document carries
//! the grant (the key policy naming the role, the key policy naming the account with the
//! role's own policy allowing the actions), which document refuses it (an explicit deny, a
//! key policy naming another principal only, a role policy granting neither action or only
//! one of the two), and the form the create names the key by (key id, key ARN).
//!
//! Every Kinesis case drives the real awsJson1_1 request path (`POST /` with `X-Amz-Target:
//! Kinesis_20131202.<Operation>`), IAM its awsQuery one, through
//! `MultiServiceRouter::dispatch`, so the statuses, bodies and modelled errors asserted here
//! are the ones a client sees.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    CHANNEL_ACTIVE, ROLE_NOT_AUTHORIZED_FOR_KEY_MESSAGE, STREAM_ACTIVE, STREAM_MODE_ON_DEMAND,
    UNSUPPORTED_ENCRYPTION_KEY_KIND_MESSAGE,
};
use service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::channel_lifecycle::{description, member, storage_configuration, stream_configuration};
use crate::request_authorization::allow_on;
use crate::stream_tags::{error_code, error_message, poll_until, stream_arn, REGION};

/// The `X-Amz-Target` prefix of each JSON service a case drives.
const KINESIS_TARGET_PREFIX: &str = "Kinesis_20131202";
const KMS_TARGET_PREFIX: &str = "TrentService";

/// The one kind of key a channel's delivery can be encrypted under: a symmetric encryption
/// customer managed key. Source: the KMS model's own catalogs,
/// `smithy_query(query="shape",shape="KeySpec,KeyUsageType",
/// model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`,
/// whose `SYMMETRIC_DEFAULT` spec is the "symmetric encryption KMS key" and whose
/// `ENCRYPT_DECRYPT` usage is the one covering `GenerateDataKey` and `Decrypt`.
const SYMMETRIC_ENCRYPTION_KEY_SPEC: &str = "SYMMETRIC_DEFAULT";
const SYMMETRIC_ENCRYPTION_KEY_USAGE: &str = "ENCRYPT_DECRYPT";

/// Kinesis, KMS and IAM over ONE engine, so the key and the role a create names are the
/// records those services' own handlers hold.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, so requests are unauthenticated; the
        // router still routes by the SigV4 credential scope, which is where the request's
        // region comes from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// Call `operation` of the JSON service `target_prefix` names, signed for `REGION`.
    async fn send(&self, target_prefix: &str, operation: &str, body: &Value) -> (u16, Value) {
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
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                     aws4_request, SignedHeaders=host;x-amz-target, Signature=deadbeef"
                ),
            )
            .body(Bytes::from(body.to_string()))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One Kinesis call.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.send(KINESIS_TARGET_PREFIX, operation, body).await
    }

    /// One Kinesis call that must be answered 200.
    async fn ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, response) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case}: expected {operation} to answer 200, got {status} with body {response}"
        );
        response
    }

    /// One KMS call that must be answered 200.
    async fn kms(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, response) = self.send(KMS_TARGET_PREFIX, operation, body).await;
        assert_eq!(
            status, 200,
            "case {case}: expected KMS {operation} to answer 200, got {status} with body \
             {response}"
        );
        response
    }

    /// One awsQuery call to IAM, answering the XML body it served.
    async fn iam(&self, case: &str, action: &str, params: &[(&str, String)]) -> String {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", "iam.amazonaws.com")
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iam/aws4_request, \
                     SignedHeaders=host, Signature=deadbeef"
                ),
            )
            .body(Bytes::from(body))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let text = String::from_utf8_lossy(&response.into_body()).to_string();
        assert_eq!(
            status, 200,
            "case {case}: expected 200 from IAM {action}, got {status} with {text}"
        );
        text
    }

    /// A role of this account carrying `policy` as its inline policy, as its ARN.
    async fn role(&self, case: &str, name: &str, policy: &Value) -> String {
        let created = self
            .iam(
                case,
                "CreateRole",
                &[
                    ("RoleName", name.to_string()),
                    (
                        "AssumeRolePolicyDocument",
                        trusted_by_kinesis().to_string(),
                    ),
                ],
            )
            .await;
        let arn = xml_element(&created, "Arn")
            .unwrap_or_else(|| panic!("case {case}: CreateRole answers the role Arn, got {created}"));
        self.iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name.to_string()),
                ("PolicyName", "inline".to_string()),
                ("PolicyDocument", policy.to_string()),
            ],
        )
        .await;
        arn
    }

    /// A symmetric encryption key of this account carrying `policy`, as its `(KeyId, Arn)` —
    /// the only kind of key a channel can be encrypted under.
    async fn key(&self, case: &str, policy: Option<&Value>) -> (String, String) {
        self.key_of_kind(
            case,
            SYMMETRIC_ENCRYPTION_KEY_SPEC,
            SYMMETRIC_ENCRYPTION_KEY_USAGE,
            policy,
        )
        .await
    }

    /// A key of this account of `key_spec` under `key_usage` carrying `policy`, as its
    /// `(KeyId, Arn)`.
    async fn key_of_kind(
        &self,
        case: &str,
        key_spec: &str,
        key_usage: &str,
        policy: Option<&Value>,
    ) -> (String, String) {
        let mut body = json!({ "KeySpec": key_spec, "KeyUsage": key_usage });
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

    /// An `ACTIVE` on-demand stream named `name`, which is the only capacity mode a channel
    /// supports. Answers its ARN.
    async fn on_demand_stream(&self, case: &str, name: &str) -> String {
        self.ok(
            case,
            "CreateStream",
            &json!({
                "StreamName": name,
                "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
            }),
        )
        .await;
        poll_until(case, &format!("the stream {name} reports {STREAM_ACTIVE}"), || async {
            let (status, response) = self
                .call("DescribeStreamSummary", &json!({ "StreamName": name }))
                .await;
            status == 200
                && response["StreamDescriptionSummary"]["StreamStatus"].as_str()
                    == Some(STREAM_ACTIVE)
        })
        .await;
        stream_arn(REGION, name)
    }

    /// `count` `ACTIVE` on-demand streams named `<prefix>-<index>`, answering their ARNs in
    /// that order: a source stream carries ONE channel of a given destination type, so a case
    /// that creates several channels needs a source each. Every stream is created first and
    /// waited for afterwards, so the case waits for the one activation span they all reach
    /// `ACTIVE` in.
    async fn on_demand_streams(&self, case: &str, prefix: &str, count: usize) -> Vec<String> {
        let names: Vec<String> = (0..count).map(|index| format!("{prefix}-{index}")).collect();
        for name in &names {
            self.ok(
                case,
                "CreateStream",
                &json!({
                    "StreamName": name,
                    "StreamModeDetails": { "StreamMode": STREAM_MODE_ON_DEMAND },
                }),
            )
            .await;
        }
        for name in &names {
            poll_until(
                case,
                &format!("the stream {name} reports {STREAM_ACTIVE}"),
                || async {
                    let (status, response) = self
                        .call("DescribeStreamSummary", &json!({ "StreamName": name }))
                        .await;
                    status == 200
                        && response["StreamDescriptionSummary"]["StreamStatus"].as_str()
                            == Some(STREAM_ACTIVE)
                },
            )
            .await;
        }
        names
            .iter()
            .map(|name| stream_arn(REGION, name))
            .collect()
    }

    /// Whether `ListChannels` shows a channel named `name`.
    async fn lists_channel(&self, case: &str, name: &str) -> bool {
        let listed = self.ok(case, "ListChannels", &json!({})).await;
        listed["ChannelSummaries"]
            .as_array()
            .map(|summaries| {
                summaries
                    .iter()
                    .any(|summary| summary["ChannelName"].as_str() == Some(name))
            })
            .unwrap_or(false)
    }
}

/// `value` as an `application/x-www-form-urlencoded` field: everything but the unreserved
/// characters percent-encoded, which is how an awsQuery client writes a policy document into
/// a form body.
fn form_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// The text of the first `<name>…</name>` element of an awsQuery response.
fn xml_element(body: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].to_string())
}

/// The trust policy a role this service delivers under carries.
fn trusted_by_kinesis() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "kinesis.amazonaws.com" },
            "Action": "sts:AssumeRole",
        }]
    })
}

/// An identity policy allowing `actions` on every resource.
fn allowing(actions: &[&str]) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }]
    })
}

/// A key policy whose one statement under test names `principal`, beside the statement every
/// key policy has to carry: KMS refuses a document that would lock the account out of
/// `kms:PutKeyPolicy` ("The new key policy will not allow you to update the key policy in the
/// future"), and that statement grants the account nothing else — so what decides the
/// delivery actions is the statement under test alone.
fn key_policy(effect: &str, principal: Value, actions: &[&str]) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "KeepTheAccountAbleToUpdateThisPolicy",
                "Effect": "Allow",
                "Principal": account_root(),
                "Action": ["kms:PutKeyPolicy", "kms:GetKeyPolicy", "kms:DescribeKey"],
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

/// The account root, which is the principal the DEFAULT key policy names — "the default key
/// policy … gives the Amazon Web Services account that owns the KMS key permission to use
/// it", which delegates the decision to the account's own identity policies.
fn account_root() -> Value {
    json!({ "AWS": format!("arn:aws:iam::{}:root", engine::EMULATOR_ACCOUNT_ID) })
}

/// The two KMS operations a channel's delivery needs the key for.
const DELIVERY_ACTIONS: [&str; 2] = ["kms:GenerateDataKey", "kms:Decrypt"];

/// One row of the table: the documents in force, and whether the create is served.
struct Row {
    case: &'static str,
    /// The key policy the key is created with, `None` for the default policy KMS writes.
    key_policy: Option<Value>,
    /// The role's inline policy.
    role_policy: Value,
    /// Whether the create names the key by its ARN rather than by its key id.
    by_arn: bool,
    /// Whether the documents let the role use the key.
    served: bool,
}

/// The rows the rule is checked over.
fn rows() -> Vec<Row> {
    vec![
        // The default key policy delegates to the account, and the role's own policy allows
        // both actions: the create is served.
        Row {
            case: "channel-key-delegated-and-granted",
            key_policy: None,
            role_policy: allowing(&DELIVERY_ACTIONS),
            by_arn: false,
            served: true,
        },
        // The key policy names the ROLE, which grants the actions outright — the role needs
        // no identity policy of its own for them.
        Row {
            case: "channel-key-policy-names-the-role",
            // Filled in per row below, where the role's ARN is known.
            key_policy: None,
            role_policy: allowing(&["s3:ListAllMyBuckets"]),
            by_arn: true,
            served: true,
        },
        // The key policy denies the data-key actions to EVERYONE: an explicit deny refuses,
        // whatever the role's own policy allows.
        Row {
            case: "channel-key-policy-denies-everyone",
            key_policy: Some(key_policy(
                "Deny",
                json!("*"),
                &["kms:GenerateDataKey*", "kms:Decrypt"],
            )),
            role_policy: allowing(&DELIVERY_ACTIONS),
            by_arn: false,
            served: false,
        },
        // The key policy grants the actions to ANOTHER principal only, so nothing in it
        // reaches this role.
        Row {
            case: "channel-key-policy-names-another-principal",
            key_policy: Some(key_policy(
                "Allow",
                json!({
                    "AWS": format!(
                        "arn:aws:iam::{}:role/another-delivery-role",
                        engine::EMULATOR_ACCOUNT_ID
                    )
                }),
                &DELIVERY_ACTIONS,
            )),
            role_policy: allowing(&DELIVERY_ACTIONS),
            by_arn: true,
            served: false,
        },
        // The key policy delegates to the account and the role's policy grants it nothing of
        // KMS at all.
        Row {
            case: "channel-key-role-granted-nothing",
            key_policy: None,
            role_policy: allowing(&["s3:ListAllMyBuckets"]),
            by_arn: false,
            served: false,
        },
        // The same, with the role granted ONE of the two actions: both are needed.
        Row {
            case: "channel-key-role-granted-one-action",
            key_policy: None,
            role_policy: allowing(&["kms:GenerateDataKey"]),
            by_arn: false,
            served: false,
        },
    ]
}

/// The create is served exactly when the documents in force let the role use the key, and a
/// refused create leaves no channel behind.
#[tokio::test]
async fn a_create_is_served_only_where_the_documents_let_the_role_use_the_key() {
    let emulator = Emulator::new();
    let rows = rows();
    // One source stream per row: a stream carries ONE channel of a given destination type.
    let sources = emulator
        .on_demand_streams("channel-key-source", "channel-key-source", rows.len())
        .await;

    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        let role = emulator.role(case, case, &row.role_policy).await;
        // The row whose key policy names the role can only be written once that role's ARN
        // exists, which is why the policy is built here rather than in the table.
        let policy = match (row.key_policy.as_ref(), case) {
            (None, "channel-key-policy-names-the-role") => Some(key_policy(
                "Allow",
                json!({ "AWS": role.clone() }),
                &DELIVERY_ACTIONS,
            )),
            (policy, _) => policy.cloned(),
        };
        let (key_id, key_arn) = emulator.key(case, policy.as_ref()).await;
        let named_by = if row.by_arn { &key_arn } else { &key_id };

        let body = json!({
            "ChannelName": case,
            "ServiceExecutionRoleARN": role,
            "StreamConfigurationList": [stream_configuration(&sources[index], "JSON", None)],
            "S3DestinationConfiguration": {
                "StorageConfiguration": storage_configuration("channel-key-bucket"),
            },
            "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": named_by },
        });
        let (status, response) = emulator.call("CreateChannel", &body).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case}: expected the create to be served, got {status} with body \
                 {response}"
            );
            assert_eq!(
                member(case, &description(case, &response), "ChannelName"),
                case,
                "case {case}: expected the created channel reported back, got {response}"
            );
            assert!(
                emulator.lists_channel(case, case).await,
                "case {case}: expected the created channel listed"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected the modelled refusal, got {status} with body {response}"
        );
        assert_eq!(
            error_message(&response),
            ROLE_NOT_AUTHORIZED_FOR_KEY_MESSAGE,
            "case {case}: expected the sentence the service publishes for a role that may \
             not use the key, got {response}"
        );
        assert!(
            !emulator.lists_channel(case, case).await,
            "case {case}: a refused create leaves no channel behind"
        );
    }
}

/// Granting the role what it was missing lets the identical create through: the decision is
/// read from the documents on every call rather than cached.
#[tokio::test]
async fn the_refusal_lifts_once_the_role_is_granted_the_actions() {
    let emulator = Emulator::new();
    let case = "channel-key-granted-later";
    let source = emulator.on_demand_stream(case, "channel-key-later-source").await;
    let role = emulator
        .role(case, case, &allowing(&["s3:ListAllMyBuckets"]))
        .await;
    let (key_id, _) = emulator.key(case, None).await;
    let body = json!({
        "ChannelName": case,
        "ServiceExecutionRoleARN": role,
        "StreamConfigurationList": [stream_configuration(&source, "JSON", None)],
        "S3DestinationConfiguration": {
            "StorageConfiguration": storage_configuration("channel-key-bucket"),
        },
        "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": key_id },
    });

    let (status, response) = emulator.call("CreateChannel", &body).await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case {case}: expected the create refused while the role lacks the actions, got \
         {status} with body {response}"
    );

    emulator
        .iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", case.to_string()),
                ("PolicyName", "inline".to_string()),
                ("PolicyDocument", allowing(&DELIVERY_ACTIONS).to_string()),
            ],
        )
        .await;

    let created = emulator.ok(case, "CreateChannel", &body).await;
    assert_eq!(
        member(case, &description(case, &created), "ChannelName"),
        case,
        "case {case}: expected the identical create served once the role was granted the \
         actions, got {created}"
    );
    // The channel the second create minted is a real one: it settles and can be read back.
    let arn = channel_arn_of(case, &created);
    poll_until(case, "the channel reports ACTIVE", || async {
        let (status, response) = emulator
            .send(
                KINESIS_TARGET_PREFIX,
                "DescribeChannel",
                &json!({ "ChannelARN": arn }),
            )
            .await;
        status == 200
            && response["ChannelDescription"]["ChannelStatus"].as_str() == Some(CHANNEL_ACTIVE)
    })
    .await;
    assert!(
        emulator.lists_channel(case, case).await,
        "case {case}: expected the created channel listed"
    );
}

/// The `ChannelARN` the create that answered `created` minted: a channel's ARN names it by
/// the `ChannelId` that create derived, so a case addresses the channel it created by the ARN
/// the service gave it rather than by one built from the name.
fn channel_arn_of(case: &str, created: &Value) -> String {
    member(case, &description(case, created), "ChannelARN")
}

/// One row of the KEY KIND table: the kind of key the create names, and whether a channel can
/// be encrypted under it.
struct KindRow {
    case: &'static str,
    /// The `KeySpec` the key is created with.
    key_spec: &'static str,
    /// The `KeyUsage` it is created under.
    key_usage: &'static str,
    /// Whether the create names the key by its ARN rather than by its key id.
    by_arn: bool,
    /// Whether a channel can be encrypted under a key of this kind.
    served: bool,
}

/// The kinds the rule is checked over: the symmetric encryption key both operations a
/// delivery needs are defined for, and around it a MAC key at two digest sizes, an
/// asymmetric key pair carrying the `ENCRYPT_DECRYPT` usage itself, a sign-and-verify pair
/// of each asymmetric family, a key-agreement pair and an encapsulation pair.
///
/// Every spec and usage named here is an entry of the KMS model's own catalogs — see
/// [`SYMMETRIC_ENCRYPTION_KEY_SPEC`] for the `smithy_query` that lists them.
fn kind_rows() -> Vec<KindRow> {
    vec![
        KindRow {
            case: "channel-kind-symmetric-by-id",
            key_spec: SYMMETRIC_ENCRYPTION_KEY_SPEC,
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            by_arn: false,
            served: true,
        },
        // The same kind named by its key ARN: the form the create names the key by decides
        // nothing about its kind.
        KindRow {
            case: "channel-kind-symmetric-by-arn",
            key_spec: SYMMETRIC_ENCRYPTION_KEY_SPEC,
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            by_arn: true,
            served: true,
        },
        KindRow {
            case: "channel-kind-hmac-256",
            key_spec: "HMAC_256",
            key_usage: "GENERATE_VERIFY_MAC",
            by_arn: true,
            served: false,
        },
        KindRow {
            case: "channel-kind-hmac-512",
            key_spec: "HMAC_512",
            key_usage: "GENERATE_VERIFY_MAC",
            by_arn: false,
            served: false,
        },
        // An asymmetric key pair under the very usage a delivery needs: the usage alone is
        // not enough, because no data key can be generated under an asymmetric key.
        KindRow {
            case: "channel-kind-rsa-encrypt-decrypt",
            key_spec: "RSA_2048",
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            by_arn: false,
            served: false,
        },
        KindRow {
            case: "channel-kind-rsa-sign-verify",
            key_spec: "RSA_4096",
            key_usage: "SIGN_VERIFY",
            by_arn: true,
            served: false,
        },
        KindRow {
            case: "channel-kind-ecc-sign-verify",
            key_spec: "ECC_NIST_P384",
            key_usage: "SIGN_VERIFY",
            by_arn: false,
            served: false,
        },
        KindRow {
            case: "channel-kind-ecc-key-agreement",
            key_spec: "ECC_NIST_P256",
            key_usage: "KEY_AGREEMENT",
            by_arn: false,
            served: false,
        },
        KindRow {
            case: "channel-kind-ml-kem-encapsulation",
            key_spec: "ML_KEM_512",
            key_usage: "ENCAPSULATE_DECAPSULATE",
            by_arn: true,
            served: false,
        },
    ]
}

/// A create is served exactly where the key it names is a symmetric encryption customer
/// managed key, whatever the documents over that key grant — and a create refused on the
/// key's kind leaves no channel behind.
#[tokio::test]
async fn a_create_is_served_only_where_its_key_is_a_symmetric_encryption_key() {
    let emulator = Emulator::new();
    let rows = kind_rows();
    // One source stream per row: a stream carries ONE channel of a given destination type.
    let sources = emulator
        .on_demand_streams("channel-kind-source", "channel-kind-source", rows.len())
        .await;
    // ONE role for every row, granted both delivery actions on every key: the only thing a
    // row varies is the KIND of the key, so an authorization refusal cannot stand in for the
    // one under test.
    let role = emulator
        .role(
            "channel-kind-role",
            "channel-kind-role",
            &allowing(&DELIVERY_ACTIONS),
        )
        .await;

    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        let (key_id, key_arn) = emulator
            .key_of_kind(case, row.key_spec, row.key_usage, None)
            .await;
        let named_by = if row.by_arn { &key_arn } else { &key_id };

        let body = json!({
            "ChannelName": case,
            "ServiceExecutionRoleARN": role,
            "StreamConfigurationList": [stream_configuration(&sources[index], "JSON", None)],
            "S3DestinationConfiguration": {
                "StorageConfiguration": storage_configuration("channel-kind-bucket"),
            },
            "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": named_by },
        });
        let (status, response) = emulator.call("CreateChannel", &body).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case}: expected a create naming a {} {} key to be served, got {status} \
                 with body {response}",
                row.key_spec, row.key_usage
            );
            let created = description(case, &response);
            assert_eq!(
                member(case, &created, "ChannelName"),
                case,
                "case {case}: expected the created channel reported back, got {response}"
            );
            assert_eq!(
                created["EncryptionConfiguration"]["KeyId"].as_str(),
                Some(named_by.as_str()),
                "case {case}: expected the key the create named echoed back, got {response}"
            );
            // The channel is a real one: it settles and reports the same key on a read back.
            let arn = channel_arn_of(case, &response);
            poll_until(case, "the channel reports ACTIVE", || async {
                let (status, response) = emulator
                    .send(
                        KINESIS_TARGET_PREFIX,
                        "DescribeChannel",
                        &json!({ "ChannelARN": arn }),
                    )
                    .await;
                status == 200
                    && response["ChannelDescription"]["ChannelStatus"].as_str()
                        == Some(CHANNEL_ACTIVE)
            })
            .await;
            let read = emulator
                .ok(
                    case,
                    "DescribeChannel",
                    &json!({ "ChannelARN": arn }),
                )
                .await;
            assert_eq!(
                description(case, &read)["EncryptionConfiguration"]["KeyId"].as_str(),
                Some(named_by.as_str()),
                "case {case}: expected the stored channel to report the key it was created \
                 under, got {read}"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected a create naming a {} {} key refused with the modelled \
             error, got {status} with body {response}",
            row.key_spec,
            row.key_usage
        );
        assert_eq!(
            error_message(&response),
            UNSUPPORTED_ENCRYPTION_KEY_KIND_MESSAGE,
            "case {case}: expected the sentence the service publishes for a key that is no \
             symmetric encryption key, got {response}"
        );
        assert!(
            !emulator.lists_channel(case, case).await,
            "case {case}: a create refused on its key's kind leaves no channel behind"
        );
    }
}

impl Emulator {
    /// A KMS alias `alias/<name>` pointing at the key `target_key_id`, as the
    /// `(alias name, alias ARN)` pair KMS reports for it. The ARN is READ from KMS rather than
    /// written here, so what a create names the key by is the alias KMS holds.
    async fn alias(&self, case: &str, name: &str, target_key_id: &str) -> (String, String) {
        let alias_name = format!("alias/{name}");
        self.kms(
            case,
            "CreateAlias",
            &json!({ "AliasName": alias_name, "TargetKeyId": target_key_id }),
        )
        .await;
        let listed = self
            .kms(case, "ListAliases", &json!({ "KeyId": target_key_id }))
            .await;
        let arn = listed["Aliases"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|entry| entry["AliasName"].as_str() == Some(alias_name.as_str()))
            .and_then(|entry| entry["AliasArn"].as_str())
            .unwrap_or_else(|| {
                panic!("case {case}: ListAliases must report {alias_name}, got {listed}")
            })
            .to_string();
        (alias_name, arn)
    }
}

/// The forms a KMS key identifier takes, every one of which KMS resolves to the same key.
///
/// Source: the forms this service documents for one — "a globally unique identifier, a fully
/// specified Amazon Resource Name (ARN) to either an alias or a key, or an alias name prefixed
/// by `alias/`" (`smithy_query(query="doc",shape="StartStreamEncryptionInput",member="KeyId")`,
/// the member of this service that spells them out).
#[derive(Clone, Copy, Debug)]
enum NamedBy {
    KeyId,
    KeyArn,
    AliasName,
    AliasArn,
}

/// The identifier a create names the key by in the form `form`, minting an alias for the two
/// alias forms. `name` is the alias name used, which has to be free in this account and Region.
async fn named_by(
    emulator: &Emulator,
    case: &str,
    form: NamedBy,
    name: &str,
    key_id: &str,
    key_arn: &str,
) -> String {
    match form {
        NamedBy::KeyId => key_id.to_string(),
        NamedBy::KeyArn => key_arn.to_string(),
        NamedBy::AliasName => emulator.alias(case, name, key_id).await.0,
        NamedBy::AliasArn => emulator.alias(case, name, key_id).await.1,
    }
}

/// One row of the FORM table: the kind of key the create's identifier resolves to, the form it
/// names it in, and whether a channel can be encrypted under it.
struct FormRow {
    case: &'static str,
    form: NamedBy,
    /// The `KeySpec` the key is created with.
    key_spec: &'static str,
    /// The `KeyUsage` it is created under.
    key_usage: &'static str,
    /// Whether a channel can be encrypted under a key of this kind.
    served: bool,
}

/// Each form over both answers of the rule: the symmetric encryption key a delivery can run
/// under, and a key of a kind it cannot — a different unsupported spec per form, so no one row
/// decides a form.
fn form_rows() -> Vec<FormRow> {
    vec![
        FormRow {
            case: "channel-form-key-id-symmetric",
            form: NamedBy::KeyId,
            key_spec: SYMMETRIC_ENCRYPTION_KEY_SPEC,
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            served: true,
        },
        FormRow {
            case: "channel-form-key-id-rsa",
            form: NamedBy::KeyId,
            key_spec: "RSA_2048",
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            served: false,
        },
        FormRow {
            case: "channel-form-key-arn-symmetric",
            form: NamedBy::KeyArn,
            key_spec: SYMMETRIC_ENCRYPTION_KEY_SPEC,
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            served: true,
        },
        FormRow {
            case: "channel-form-key-arn-hmac",
            form: NamedBy::KeyArn,
            key_spec: "HMAC_384",
            key_usage: "GENERATE_VERIFY_MAC",
            served: false,
        },
        FormRow {
            case: "channel-form-alias-name-symmetric",
            form: NamedBy::AliasName,
            key_spec: SYMMETRIC_ENCRYPTION_KEY_SPEC,
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            served: true,
        },
        FormRow {
            case: "channel-form-alias-name-ecc",
            form: NamedBy::AliasName,
            key_spec: "ECC_NIST_P521",
            key_usage: "SIGN_VERIFY",
            served: false,
        },
        FormRow {
            case: "channel-form-alias-arn-symmetric",
            form: NamedBy::AliasArn,
            key_spec: SYMMETRIC_ENCRYPTION_KEY_SPEC,
            key_usage: SYMMETRIC_ENCRYPTION_KEY_USAGE,
            served: true,
        },
        FormRow {
            case: "channel-form-alias-arn-ml-kem",
            form: NamedBy::AliasArn,
            key_spec: "ML_KEM_1024",
            key_usage: "ENCAPSULATE_DECAPSULATE",
            served: false,
        },
    ]
}

/// The kind that decides a create is the kind of the key the identifier RESOLVES to, in every
/// form a KMS key identifier takes — so an alias pointing at a key no delivery could run under
/// is refused exactly as the key itself is, and one pointing at a symmetric encryption key is
/// served exactly as the key itself is.
#[tokio::test]
async fn the_kind_of_the_key_an_identifier_resolves_to_decides_the_create() {
    let emulator = Emulator::new();
    let rows = form_rows();
    // One source stream per row: a stream carries ONE channel of a given destination type.
    let sources = emulator
        .on_demand_streams("channel-form-source", "channel-form-source", rows.len())
        .await;
    // ONE role for every row, granted both delivery actions on every key: a row varies only
    // the KIND of the key and the FORM it is named in, so no authorization refusal can stand
    // in for the one under test.
    let role = emulator
        .role(
            "channel-form-role",
            "channel-form-role",
            &allowing(&DELIVERY_ACTIONS),
        )
        .await;

    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        let (key_id, key_arn) = emulator
            .key_of_kind(case, row.key_spec, row.key_usage, None)
            .await;
        let identifier = named_by(&emulator, case, row.form, case, &key_id, &key_arn).await;

        let body = json!({
            "ChannelName": case,
            "ServiceExecutionRoleARN": role,
            "StreamConfigurationList": [stream_configuration(&sources[index], "JSON", None)],
            "S3DestinationConfiguration": {
                "StorageConfiguration": storage_configuration("channel-form-bucket"),
            },
            "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": identifier },
        });
        let (status, response) = emulator.call("CreateChannel", &body).await;

        if row.served {
            assert_eq!(
                status, 200,
                "case {case}: expected a create naming a {} {} key as {:?} to be served, got \
                 {status} with body {response}",
                row.key_spec, row.key_usage, row.form
            );
            assert_eq!(
                description(case, &response)["EncryptionConfiguration"]["KeyId"].as_str(),
                Some(identifier.as_str()),
                "case {case}: expected the identifier the create named echoed back, got \
                 {response}"
            );
            // The channel is a real one: it settles and reports the identifier on a read back.
            let arn = channel_arn_of(case, &response);
            poll_until(case, "the channel reports ACTIVE", || async {
                let (status, response) = emulator
                    .send(
                        KINESIS_TARGET_PREFIX,
                        "DescribeChannel",
                        &json!({ "ChannelARN": arn }),
                    )
                    .await;
                status == 200
                    && response["ChannelDescription"]["ChannelStatus"].as_str()
                        == Some(CHANNEL_ACTIVE)
            })
            .await;
            let read = emulator
                .ok(
                    case,
                    "DescribeChannel",
                    &json!({ "ChannelARN": arn }),
                )
                .await;
            assert_eq!(
                description(case, &read)["EncryptionConfiguration"]["KeyId"].as_str(),
                Some(identifier.as_str()),
                "case {case}: expected the stored channel to report the identifier it was \
                 created under, got {read}"
            );
            continue;
        }

        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected a create naming a {} {} key as {:?} refused with the \
             modelled error, got {status} with body {response}",
            row.key_spec,
            row.key_usage,
            row.form
        );
        assert_eq!(
            error_message(&response),
            UNSUPPORTED_ENCRYPTION_KEY_KIND_MESSAGE,
            "case {case}: expected the sentence the service publishes for a key that is no \
             symmetric encryption key, got {response}"
        );
        assert!(
            !emulator.lists_channel(case, case).await,
            "case {case}: a create refused on its key's kind leaves no channel behind"
        );
    }
}

/// The documents over the key are weighed about the key the identifier RESOLVES to as well:
/// one key whose policy denies the delivery actions refuses the create in every form the
/// create can name that key by, and leaves no channel behind in any of them.
#[tokio::test]
async fn the_documents_over_the_key_decide_in_every_form_the_create_names_it_by() {
    let emulator = Emulator::new();
    let source = emulator
        .on_demand_stream("channel-denied-source", "channel-denied-source")
        .await;
    let role = emulator
        .role(
            "channel-denied-role",
            "channel-denied-role",
            &allowing(&DELIVERY_ACTIONS),
        )
        .await;
    // ONE symmetric encryption key, so the kind decides nothing here, whose policy denies the
    // data-key actions to every principal.
    let denied = key_policy(
        "Deny",
        json!("*"),
        &["kms:GenerateDataKey*", "kms:Decrypt"],
    );
    let (key_id, key_arn) = emulator.key("channel-denied-key", Some(&denied)).await;
    let (alias_name, alias_arn) = emulator
        .alias("channel-denied-key", "channel-denied-key", &key_id)
        .await;

    for (label, identifier) in [
        ("key-id", &key_id),
        ("key-arn", &key_arn),
        ("alias-name", &alias_name),
        ("alias-arn", &alias_arn),
    ] {
        let case = format!("channel-denied-by-{label}");
        let case = case.as_str();
        let body = json!({
            "ChannelName": case,
            "ServiceExecutionRoleARN": role,
            "StreamConfigurationList": [stream_configuration(&source, "JSON", None)],
            "S3DestinationConfiguration": {
                "StorageConfiguration": storage_configuration("channel-denied-bucket"),
            },
            "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": identifier },
        });
        let (status, response) = emulator.call("CreateChannel", &body).await;

        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected the create naming the denied key as {identifier} refused \
             with the modelled error, got {status} with body {response}"
        );
        assert_eq!(
            error_message(&response),
            ROLE_NOT_AUTHORIZED_FOR_KEY_MESSAGE,
            "case {case}: expected the sentence the service publishes for a role that may not \
             use the key, got {response}"
        );
        assert!(
            !emulator.lists_channel(case, case).await,
            "case {case}: a refused create leaves no channel behind"
        );
    }
}

/// The key's KIND is read BEFORE the documents over it: two creates whose documents forbid the
/// delivery actions just the same are refused on different grounds — the one naming a key no
/// delivery could run under on its kind, its symmetric twin on the documents — so the sentence
/// a client reads names the fault it can act on.
#[tokio::test]
async fn the_kind_is_read_before_the_documents_over_the_key() {
    let emulator = Emulator::new();
    let source = emulator
        .on_demand_stream("channel-order-source", "channel-order-source")
        .await;
    // A role granted nothing of KMS, over a key policy that denies the delivery actions
    // outright: both halves of the access decision refuse every row below.
    let role = emulator
        .role(
            "channel-order-role",
            "channel-order-role",
            &allowing(&["s3:ListAllMyBuckets"]),
        )
        .await;
    let denied = key_policy(
        "Deny",
        json!("*"),
        &["kms:GenerateDataKey*", "kms:Decrypt"],
    );

    // The case, the kind of key it names, the form it names it in, and the sentence it earns.
    let rows = [
        (
            "channel-order-asymmetric",
            "RSA_3072",
            SYMMETRIC_ENCRYPTION_KEY_USAGE,
            NamedBy::AliasName,
            UNSUPPORTED_ENCRYPTION_KEY_KIND_MESSAGE,
        ),
        (
            "channel-order-symmetric-twin",
            SYMMETRIC_ENCRYPTION_KEY_SPEC,
            SYMMETRIC_ENCRYPTION_KEY_USAGE,
            NamedBy::KeyId,
            ROLE_NOT_AUTHORIZED_FOR_KEY_MESSAGE,
        ),
    ];

    for (case, key_spec, key_usage, form, expected) in rows {
        let (key_id, key_arn) = emulator
            .key_of_kind(case, key_spec, key_usage, Some(&denied))
            .await;
        let identifier = named_by(&emulator, case, form, case, &key_id, &key_arn).await;

        let body = json!({
            "ChannelName": case,
            "ServiceExecutionRoleARN": role,
            "StreamConfigurationList": [stream_configuration(&source, "JSON", None)],
            "S3DestinationConfiguration": {
                "StorageConfiguration": storage_configuration("channel-order-bucket"),
            },
            "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": identifier },
        });
        let (status, response) = emulator.call("CreateChannel", &body).await;

        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected the create refused with the modelled error, got {status} \
             with body {response}"
        );
        assert_eq!(
            error_message(&response),
            expected,
            "case {case}: expected the sentence the service publishes for a {key_spec} \
             {key_usage} key under documents that grant the role nothing, got {response}"
        );
        assert!(
            !emulator.lists_channel(case, case).await,
            "case {case}: a refused create leaves no channel behind"
        );
    }
}

/// The DELEGATED half of the decision — the role's own identity policies, which a key policy
/// naming the ACCOUNT hands the decision to — is weighed about the key the identifier RESOLVES
/// to as well: a role granted the delivery actions on that key's ARN alone is allowed in every
/// form the create can name the key by, and a role granted them on ANOTHER key's ARN is refused
/// in every one of them.
#[tokio::test]
async fn the_delegated_half_is_weighed_about_the_key_the_identifier_resolves_to() {
    let emulator = Emulator::new();
    // One source stream per form: each form creates a channel that is SERVED, and a stream
    // carries ONE channel of a given destination type.
    let sources = emulator
        .on_demand_streams("channel-scope-source", "channel-scope-source", 4)
        .await;
    // Two symmetric encryption keys, both under the default key policy KMS writes, which
    // delegates to the account — so what decides each create below is the role's own document
    // alone, and the only thing that varies is which key that document is written about.
    let (key_id, key_arn) = emulator.key("channel-scope-key", None).await;
    let (_, other_key_arn) = emulator.key("channel-scope-other-key", None).await;
    let granted = emulator
        .role(
            "channel-scope-granted",
            "channel-scope-granted",
            // An identity policy granting the delivery actions on THIS key alone, built by
            // the helper this crate's test binary already has for one
            // ([`crate::request_authorization::allow_on`]).
            &allow_on(json!(DELIVERY_ACTIONS), json!(key_arn)),
        )
        .await;
    let elsewhere = emulator
        .role(
            "channel-scope-elsewhere",
            "channel-scope-elsewhere",
            &allow_on(json!(DELIVERY_ACTIONS), json!(other_key_arn)),
        )
        .await;

    for (index, (form, label)) in [
        (NamedBy::KeyId, "key-id"),
        (NamedBy::KeyArn, "key-arn"),
        (NamedBy::AliasName, "alias-name"),
        (NamedBy::AliasArn, "alias-arn"),
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("channel-scope-{label}");
        let case = case.as_str();
        let identifier = named_by(&emulator, case, form, case, &key_id, &key_arn).await;
        let source = &sources[index];
        let request = |channel: &str, role: &str| {
            json!({
                "ChannelName": channel,
                "ServiceExecutionRoleARN": role,
                "StreamConfigurationList": [stream_configuration(source, "JSON", None)],
                "S3DestinationConfiguration": {
                    "StorageConfiguration": storage_configuration("channel-scope-bucket"),
                },
                "EncryptionConfiguration": { "EncryptionType": "KMS", "KeyId": identifier },
            })
        };

        // The role whose document is about THIS key: the create is served, and the channel it
        // mints settles and reports the identifier it was created under.
        let allowed = format!("{case}-granted");
        let (status, response) = emulator
            .call("CreateChannel", &request(&allowed, &granted))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected the create naming the key as {identifier} served for a role \
             granted the delivery actions on that key's ARN, got {status} with body {response}"
        );
        let arn = channel_arn_of(case, &response);
        poll_until(case, "the channel reports ACTIVE", || async {
            let (status, response) = emulator
                .send(
                    KINESIS_TARGET_PREFIX,
                    "DescribeChannel",
                    &json!({ "ChannelARN": arn }),
                )
                .await;
            status == 200
                && response["ChannelDescription"]["ChannelStatus"].as_str() == Some(CHANNEL_ACTIVE)
        })
        .await;
        let read = emulator
            .ok(
                case,
                "DescribeChannel",
                &json!({ "ChannelARN": arn }),
            )
            .await;
        assert_eq!(
            description(case, &read)["EncryptionConfiguration"]["KeyId"].as_str(),
            Some(identifier.as_str()),
            "case {case}: expected the stored channel to report the identifier it was created \
             under, got {read}"
        );

        // The role whose document is about ANOTHER key: the delegated half grants nothing
        // about the key this create names, in this form as in every other.
        let refused = format!("{case}-elsewhere");
        let (status, response) = emulator
            .call("CreateChannel", &request(&refused, &elsewhere))
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case}: expected the create naming the key as {identifier} refused for a role \
             granted the delivery actions on another key's ARN, got {status} with body {response}"
        );
        assert_eq!(
            error_message(&response),
            ROLE_NOT_AUTHORIZED_FOR_KEY_MESSAGE,
            "case {case}: expected the sentence the service publishes for a role that may not \
             use the key, got {response}"
        );
        assert!(
            !emulator.lists_channel(case, &refused).await,
            "case {case}: a refused create leaves no channel behind"
        );
    }
}
