// SPDX-License-Identifier: CC0-1.0

//! WHICH document grants the S3 calls a delivery channel needs, when both the delivery
//! bucket and the configuration recorder's IAM role state permissions.
//!
//! The rule under test: **the document in force on the delivery bucket is the one that
//! grants. A bucket that CARRIES a policy is delivered into only while that policy allows
//! the Config service principal each call Config makes before it will take the channel —
//! the bucket's ACL read, then the write of its writability-check object — so a grant the
//! recorder's role states does not stand in for a statement that policy withholds; only a
//! bucket carrying NO policy at all is delivered into on the strength of that role's own
//! identity-based grant. A call the document in force does not allow earns HTTP 400
//! `InsufficientDeliveryPolicyException`, worded after that call, with nothing persisted.**
//!
//! Config, Amazon S3 and IAM are mounted on ONE engine, because all three documents are
//! read from the services that hold them over the emulator's own in-process callback: the
//! bucket's policy from S3's `GetBucketPolicy`, and what the role is allowed from IAM's own
//! simulation of its attached and inline policies. A suite that mounts Config alone can see
//! neither, which is why the rows here provision the bucket through `CreateBucket` /
//! `PutBucketPolicy` and the role through `CreateRole` / `PutRolePolicy` /
//! `AttachRolePolicy`.
//!
//! The rows differ along what the rule generalises over: whether the bucket carries a policy
//! at all, which of the documented policy's statements it withholds, whether it DENIES a
//! call outright, what the role is granted beside it (nothing, the ACL read alone, the
//! delivery write alone, both, the managed policy AWS publishes for a recorder's role, and
//! that policy beside an inline grant), and whether the channel delivers under a key prefix.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_configservice_starlingdoveservice::EmulatedService;
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The Config service principal a delivery bucket's policy has to name, and the one a
/// recorder's role has to admit.
const CONFIG_PRINCIPAL: &str = "config.amazonaws.com";

/// The error code a delivery the document in force withholds is refused with.
const INSUFFICIENT_POLICY: &str = "InsufficientDeliveryPolicyException";

/// The error code every existence read answers for a channel this account does not hold.
const NO_SUCH_CHANNEL: &str = "NoSuchDeliveryChannelException";

/// The recorder every case puts, which the channel is delivered for.
const RECORDER_NAME: &str = "the-recorder";

/// The name the rows embed their inline role policy under.
const INLINE_POLICY_NAME: &str = "config-delivery";

/// The managed policy AWS publishes for a configuration recorder's role, which a client
/// ATTACHES instead of writing the bucket-level grants itself. It grants `s3:GetBucketAcl`
/// on every resource, so it is what a row attaches to show that an identity grant admits a
/// delivery into a bucket carrying NO policy and does not stand in for the statement a
/// bucket that carries one has to make itself.
const CONFIG_ROLE_MANAGED_POLICY: &str = "arn:aws:iam::aws:policy/service-role/AWS_ConfigRole";

/// The canned ACL Config writes a delivered object with, which the delivery grant AWS
/// documents conditions on (`s3:x-amz-acl`).
const DELIVERY_OBJECT_ACL: &str = "bucket-owner-full-control";

/// The three actions the documented delivery bucket policy grants: the permissions check,
/// the existence check and the delivery itself (AWS Config Developer Guide, *Permissions for
/// the Amazon S3 bucket*).
const GET_BUCKET_ACL: &str = "s3:GetBucketAcl";
/// See [`GET_BUCKET_ACL`].
const LIST_BUCKET: &str = "s3:ListBucket";
/// See [`GET_BUCKET_ACL`].
const PUT_OBJECT: &str = "s3:PutObject";

/// Config, Amazon S3 and IAM over one shared engine.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// One Config call (`awsJson1_1`), answering the HTTP status and the parsed body.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/config/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=deadbeef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("config.{REGION}.amazonaws.com"))
            .header("authorization", authorization)
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("StarlingDoveService.{operation}"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// A Config call that must answer 200.
    async fn ok(&self, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "{operation}: expected HTTP 200, got {status} with {parsed}"
        );
        parsed
    }

    /// An S3 client over the in-process callback, the way Config's own read of the delivery
    /// bucket's policy is made.
    fn s3(&self) -> aws_sdk_s3::Client {
        let config = aws_sdk_s3::Config::builder()
            .behavior_version(aws_sdk_s3::config::BehaviorVersion::latest())
            .region(aws_sdk_s3::config::Region::new(REGION.to_string()))
            .endpoint_url(format!("https://s3.{REGION}.amazonaws.com"))
            .force_path_style(true)
            .credentials_provider(self.callback.aws_credentials_provider())
            .http_client(self.callback.http_client())
            .retry_config(aws_sdk_s3::config::retry::RetryConfig::disabled())
            .timeout_config(aws_sdk_s3::config::timeout::TimeoutConfig::disabled())
            .identity_cache(aws_sdk_s3::config::IdentityCache::no_cache())
            .stalled_stream_protection(
                aws_sdk_s3::config::StalledStreamProtectionConfig::disabled(),
            )
            .build();
        aws_sdk_s3::Client::from_conf(config)
    }

    /// An IAM client over the same callback, so a role is provisioned through IAM's OWN API.
    fn iam(&self) -> aws_sdk_iam::Client {
        service_common::iam_client::iam_client_through(&self.callback, REGION)
    }

    /// Create `bucket`, carrying no policy at all.
    async fn create_bucket(&self, bucket: &str) {
        self.s3()
            .create_bucket()
            .bucket(bucket)
            .send()
            .await
            .unwrap_or_else(|error| panic!("creating {bucket} must succeed, got {error:?}"));
    }

    /// Put `document` as `bucket`'s own policy.
    async fn put_bucket_policy(&self, bucket: &str, document: String) {
        self.s3()
            .put_bucket_policy()
            .bucket(bucket)
            .policy(document)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("writing {bucket}'s policy must succeed, got {error:?}")
            });
    }

    /// Create `role_name` trusting the Config service principal, and answer its ARN.
    async fn create_config_role(&self, role_name: &str) -> String {
        self.iam()
            .create_role()
            .role_name(role_name)
            .assume_role_policy_document(config_trust())
            .send()
            .await
            .unwrap_or_else(|error| panic!("creating {role_name} must succeed, got {error:?}"))
            .role
            .expect("CreateRole answers the role")
            .arn
    }

    /// Embed `document` in `role_name` as its inline role policy.
    async fn put_role_policy(&self, role_name: &str, document: String) {
        self.iam()
            .put_role_policy()
            .role_name(role_name)
            .policy_name(INLINE_POLICY_NAME)
            .policy_document(document)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("embedding a policy in {role_name} must succeed, got {error:?}")
            });
    }

    /// Attach the managed policy `policy_arn` to `role_name`.
    async fn attach_role_policy(&self, role_name: &str, policy_arn: &str) {
        self.iam()
            .attach_role_policy()
            .role_name(role_name)
            .policy_arn(policy_arn)
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("attaching {policy_arn} to {role_name} must succeed, got {error:?}")
            });
    }
}

/// The account every bucket, role and delivery path below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// The ARN of `bucket`, which a statement's `Resource` names.
fn bucket_arn(bucket: &str) -> String {
    format!("arn:aws:s3:::{bucket}")
}

/// The delivery path Config writes this account's objects under, behind `prefix` where a
/// channel configures one.
fn delivery_path(prefix: Option<&str>) -> String {
    let root = format!("AWSLogs/{}", account());
    match prefix {
        Some(prefix) => format!("{prefix}/{root}"),
        None => root,
    }
}

/// A policy document carrying `statements`.
fn document(statements: Vec<Value>) -> String {
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// The trust document a role Config can assume carries.
fn config_trust() -> String {
    document(vec![json!({
        "Effect": "Allow",
        "Principal": { "Service": CONFIG_PRINCIPAL },
        "Action": "sts:AssumeRole",
    })])
}

/// The documented delivery bucket policy, less the statements granting `without`: each
/// statement an `Allow` for the Config service principal, conditioned on the delivering
/// account the way the documented policy conditions it.
fn bucket_policy_without(bucket: &str, without: &[&str]) -> String {
    let arn = bucket_arn(bucket);
    let statements = [
        ("AWSConfigBucketPermissionsCheck", GET_BUCKET_ACL, arn.clone()),
        ("AWSConfigBucketExistenceCheck", LIST_BUCKET, arn.clone()),
        ("AWSConfigBucketDelivery", PUT_OBJECT, format!("{arn}/*")),
    ]
    .into_iter()
    .filter(|(_, action, _)| !without.contains(action))
    .map(|(sid, action, resource)| {
        json!({
            "Sid": sid,
            "Effect": "Allow",
            "Principal": { "Service": CONFIG_PRINCIPAL },
            "Action": action,
            "Resource": resource,
            "Condition": { "StringEquals": { "AWS:SourceAccount": account() } },
        })
    })
    .collect();
    document(statements)
}

/// The documented delivery bucket policy, in full.
fn documented_bucket_policy(bucket: &str) -> String {
    bucket_policy_without(bucket, &[])
}

/// The documented policy without its permissions check — the one grant of `s3:GetBucketAcl`
/// to the Config service principal.
fn bucket_policy_without_the_acl_read(bucket: &str) -> String {
    bucket_policy_without(bucket, &[GET_BUCKET_ACL])
}

/// The documented policy without its delivery statement.
fn bucket_policy_without_the_delivery(bucket: &str) -> String {
    bucket_policy_without(bucket, &[PUT_OBJECT])
}

/// A bucket policy that DENIES the Config service principal the ACL read outright.
fn bucket_policy_denying_the_acl_read(bucket: &str) -> String {
    document(vec![json!({
        "Effect": "Deny",
        "Principal": { "Service": CONFIG_PRINCIPAL },
        "Action": GET_BUCKET_ACL,
        "Resource": bucket_arn(bucket),
    })])
}

/// The identity grant of the ACL read on the bucket itself.
fn role_acl_read(bucket: &str, _prefix: Option<&str>) -> String {
    document(vec![json!({
        "Effect": "Allow",
        "Action": GET_BUCKET_ACL,
        "Resource": bucket_arn(bucket),
    })])
}

/// The identity grant of the delivery write on this account's delivery path under the
/// channel's prefix, conditioned on the canned ACL Config writes with.
fn role_object_write(bucket: &str, prefix: Option<&str>) -> String {
    document(vec![delivery_write_statement(bucket, prefix)])
}

/// The inline role policy AWS's own same-account Config setup embeds in the recorder's role:
/// the ACL read and the delivery write together.
fn role_both_calls(bucket: &str, prefix: Option<&str>) -> String {
    document(vec![
        json!({
            "Effect": "Allow",
            "Action": GET_BUCKET_ACL,
            "Resource": bucket_arn(bucket),
        }),
        delivery_write_statement(bucket, prefix),
    ])
}

/// The identity statement granting the delivery write under the channel's own path.
fn delivery_write_statement(bucket: &str, prefix: Option<&str>) -> Value {
    json!({
        "Effect": "Allow",
        "Action": ["s3:PutObject", "s3:PutObjectAcl"],
        "Resource": format!("{}/{}/*", bucket_arn(bucket), delivery_path(prefix)),
        "Condition": { "StringLike": { "s3:x-amz-acl": DELIVERY_OBJECT_ACL } },
    })
}

/// Which S3 call a refusal names, and the `unable to …` clause it carries for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Denied {
    /// The ACL read Config makes on the bucket.
    BucketAcl,
    /// The write of the object Config puts in the bucket to check it can deliver there.
    ObjectWrite,
}

impl Denied {
    /// The sentence the refusal carries: the fixed text, the bucket the request named, and
    /// the call that was denied — the write naming the key prefix the channel asked for.
    fn message(self, bucket: &str, prefix: Option<&str>) -> String {
        let clause = match self {
            Self::BucketAcl => "get s3 bucket acl".to_string(),
            Self::ObjectWrite => format!(
                "write to bucket, provided s3 key prefix is '{}'",
                prefix.unwrap_or("null")
            ),
        };
        format!("Insufficient delivery policy to s3 bucket: {bucket}, unable to {clause}.")
    }
}

/// How a row builds the document the delivery bucket carries, from the row's bucket.
type BucketPolicy = fn(&str) -> String;

/// How a row builds the inline document the recorder's role carries, from the row's bucket
/// and the prefix its channel configures.
type RolePolicy = fn(&str, Option<&str>) -> String;

/// One row: what each document states, and what the rule says of the put.
struct Row {
    case: &'static str,
    /// The policy in force on the delivery bucket, or `None` for a bucket carrying none.
    bucket_policy: Option<BucketPolicy>,
    /// The inline policy embedded in the recorder's role, or `None` for a role carrying
    /// none.
    inline: Option<RolePolicy>,
    /// Whether the row attaches the managed policy AWS publishes for the role.
    managed: bool,
    /// The `s3KeyPrefix` the channel configures.
    prefix: Option<&'static str>,
    /// The call the refusal has to name, or `None` for a put the rule says must be taken.
    denied: Option<Denied>,
}

/// The `PutDeliveryChannel` body for `channel` delivering into `bucket` under `prefix`.
fn channel_request(channel: &str, bucket: &str, prefix: Option<&str>) -> Value {
    let mut channel = json!({ "name": channel, "s3BucketName": bucket });
    if let Some(prefix) = prefix {
        channel["s3KeyPrefix"] = json!(prefix);
    }
    json!({ "DeliveryChannel": channel })
}

/// `body`'s error code, as the awsJson envelope carries it.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        .unwrap_or_else(|| format!("<no __type in {body}>"))
}

/// Put the customer managed configuration recorder a delivery channel needs, running as
/// `role`.
async fn with_recorder(emulator: &Emulator, role: &str) {
    emulator
        .ok(
            "PutConfigurationRecorder",
            &json!({
                "ConfigurationRecorder": {
                    "name": RECORDER_NAME,
                    "roleARN": role,
                    "recordingGroup": { "allSupported": true },
                }
            }),
        )
        .await;
}

/// The delivery channels this account holds.
async fn held_channels(emulator: &Emulator) -> Vec<Value> {
    let answered = emulator.ok("DescribeDeliveryChannels", &json!({})).await;
    answered["DeliveryChannels"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// Provision the row's bucket and role, and the recorder that runs as it.
async fn provision(emulator: &Emulator, row: &Row, bucket: &str, role_name: &str) {
    emulator.create_bucket(bucket).await;
    if let Some(bucket_policy) = row.bucket_policy {
        emulator
            .put_bucket_policy(bucket, bucket_policy(bucket))
            .await;
    }
    let role = emulator.create_config_role(role_name).await;
    if let Some(inline) = row.inline {
        emulator
            .put_role_policy(role_name, inline(bucket, row.prefix))
            .await;
    }
    if row.managed {
        emulator
            .attach_role_policy(role_name, CONFIG_ROLE_MANAGED_POLICY)
            .await;
    }
    with_recorder(emulator, &role).await;
}

#[tokio::test]
async fn the_buckets_own_policy_decides_for_a_bucket_that_carries_one() {
    let rows: [Row; 10] = [
        Row {
            case: "the documented bucket policy, the role granted nothing",
            bucket_policy: Some(documented_bucket_policy),
            inline: None,
            managed: false,
            prefix: None,
            denied: None,
        },
        Row {
            case: "no bucket policy at all, the role granted both calls",
            bucket_policy: None,
            inline: Some(role_both_calls),
            managed: false,
            prefix: None,
            denied: None,
        },
        Row {
            case: "no bucket policy at all, the role granted both calls and the managed \
                   policy attached",
            bucket_policy: None,
            inline: Some(role_both_calls),
            managed: true,
            prefix: None,
            denied: None,
        },
        Row {
            case: "no bucket policy at all, the role granted nothing",
            bucket_policy: None,
            inline: None,
            managed: false,
            prefix: None,
            denied: Some(Denied::BucketAcl),
        },
        Row {
            case: "no bucket policy at all, the managed policy alone, which grants the ACL \
                   read and not the write",
            bucket_policy: None,
            inline: None,
            managed: true,
            prefix: None,
            denied: Some(Denied::ObjectWrite),
        },
        Row {
            case: "the bucket's policy without its permissions check, the role granted the \
                   ACL read by the managed policy",
            bucket_policy: Some(bucket_policy_without_the_acl_read),
            inline: None,
            managed: true,
            prefix: None,
            denied: Some(Denied::BucketAcl),
        },
        Row {
            case: "the bucket's policy without its permissions check, the role granted the \
                   ACL read by its own policy and the managed policy beside it",
            bucket_policy: Some(bucket_policy_without_the_acl_read),
            inline: Some(role_acl_read),
            managed: true,
            prefix: None,
            denied: Some(Denied::BucketAcl),
        },
        Row {
            case: "the bucket's policy without its delivery statement, the role granted the \
                   write",
            bucket_policy: Some(bucket_policy_without_the_delivery),
            inline: Some(role_object_write),
            managed: false,
            prefix: None,
            denied: Some(Denied::ObjectWrite),
        },
        Row {
            case: "the same channel under a key prefix, the role granted the write for that \
                   prefix' own path",
            bucket_policy: Some(bucket_policy_without_the_delivery),
            inline: Some(role_object_write),
            managed: false,
            prefix: Some("audit"),
            denied: Some(Denied::ObjectWrite),
        },
        Row {
            case: "the bucket's policy denying the ACL read the role grants",
            bucket_policy: Some(bucket_policy_denying_the_acl_read),
            inline: Some(role_both_calls),
            managed: true,
            prefix: None,
            denied: Some(Denied::BucketAcl),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        // One account per row: an account holds ONE delivery channel per Region, so each row
        // is provisioned from nothing and names its own bucket, role and channel.
        let emulator = Emulator::new();
        let bucket = format!("in-force-bucket-{index}");
        let role_name = format!("in-force-role-{index}");
        let channel = format!("in-force-channel-{index}");
        provision(&emulator, row, &bucket, &role_name).await;

        let (status, body) = emulator
            .call(
                "PutDeliveryChannel",
                &channel_request(&channel, &bucket, row.prefix),
            )
            .await;

        let Some(denied) = row.denied else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the put to be taken, got {status} with {body}"
            );
            // Round trip: the channel the permission admitted is read back, naming the
            // bucket it was put with.
            let held = held_channels(&emulator).await;
            assert_eq!(
                held.len(),
                1,
                "case {case:?}: expected exactly the channel just put, got {held:?}"
            );
            assert_eq!(
                (
                    held[0]["name"].as_str(),
                    held[0]["s3BucketName"].as_str(),
                    held[0]["s3KeyPrefix"].as_str()
                ),
                (Some(channel.as_str()), Some(bucket.as_str()), row.prefix),
                "case {case:?}: expected the held channel to be the one put, got {:?}",
                held[0]
            );
            continue;
        };

        let expected = denied.message(&bucket, row.prefix);
        assert_eq!(
            (status, error_code(&body), body["message"].as_str()),
            (
                400,
                INSUFFICIENT_POLICY.to_string(),
                Some(expected.as_str())
            ),
            "case {case:?}: expected HTTP 400 {INSUFFICIENT_POLICY} and {expected:?}, got \
             {status} with {body}"
        );
        // A refused put persists nothing: the account holds no channel, and the name the
        // refused put named does not resolve.
        let held = held_channels(&emulator).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a refused put persists no channel, got {held:?}"
        );
        let (status, body) = emulator
            .call(
                "DescribeDeliveryChannels",
                &json!({ "DeliveryChannelNames": [&channel] }),
            )
            .await;
        let expected = format!("Cannot find delivery channel with specified name '{channel}'.");
        assert_eq!(
            (status, error_code(&body), body["message"].as_str()),
            (400, NO_SUCH_CHANNEL.to_string(), Some(expected.as_str())),
            "case {case:?}: expected HTTP 400 {NO_SUCH_CHANNEL} and {expected:?}, got {status} \
             with {body}"
        );
    }
}

/// The SEQUENCE a client performs over the same rule, with the recorder's role granted
/// everything the delivery needs throughout: the identical request is taken while the
/// bucket's policy carries the statement, refused as soon as that ONE statement is dropped
/// from it, and taken again the moment it is restored — so the refusal is attributable to
/// that statement of the BUCKET's policy and to nothing else.
///
/// The rows differ along which of the two named calls the dropped statement grants, since
/// the rule holds for each call Config makes on the bucket and words the refusal after it.
#[tokio::test]
async fn dropping_one_statement_refuses_the_identical_put_while_the_role_grants_everything() {
    let rows: [(&str, BucketPolicy, Denied); 2] = [
        (
            "the permissions check",
            bucket_policy_without_the_acl_read,
            Denied::BucketAcl,
        ),
        (
            "the delivery statement",
            bucket_policy_without_the_delivery,
            Denied::ObjectWrite,
        ),
    ];

    for (index, (case, without, denied)) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let bucket = format!("restored-bucket-{index}");
        let role_name = format!("restored-role-{index}");
        let channel = format!("restored-channel-{index}");
        emulator.create_bucket(&bucket).await;
        emulator
            .put_bucket_policy(&bucket, documented_bucket_policy(&bucket))
            .await;
        let role = emulator.create_config_role(&role_name).await;
        // The role is granted every call the delivery makes, by its own policy and by the
        // managed policy AWS publishes: what each leg below turns on is the BUCKET's policy.
        emulator
            .put_role_policy(&role_name, role_both_calls(&bucket, None))
            .await;
        emulator
            .attach_role_policy(&role_name, CONFIG_ROLE_MANAGED_POLICY)
            .await;
        with_recorder(&emulator, &role).await;

        let request = channel_request(&channel, &bucket, None);

        // The control: the documented policy takes the channel.
        emulator.ok("PutDeliveryChannel", &request).await;
        assert_eq!(
            held_channels(&emulator).await.len(),
            1,
            "case {case:?}: the documented policy must take the channel"
        );
        emulator
            .ok(
                "DeleteDeliveryChannel",
                &json!({ "DeliveryChannelName": &channel }),
            )
            .await;

        // The same request against the same bucket, with that one statement dropped.
        emulator.put_bucket_policy(&bucket, without(&bucket)).await;
        let (status, body) = emulator.call("PutDeliveryChannel", &request).await;
        let expected = denied.message(&bucket, None);
        assert_eq!(
            (status, error_code(&body), body["message"].as_str()),
            (
                400,
                INSUFFICIENT_POLICY.to_string(),
                Some(expected.as_str())
            ),
            "case {case:?}: dropping {case:?} must refuse the identical put with \
             {expected:?}, got {status} with {body}"
        );
        assert!(
            held_channels(&emulator).await.is_empty(),
            "case {case:?}: the refused put must persist no channel"
        );

        // Restoring it takes the identical request again.
        emulator
            .put_bucket_policy(&bucket, documented_bucket_policy(&bucket))
            .await;
        emulator.ok("PutDeliveryChannel", &request).await;
        let held = held_channels(&emulator).await;
        assert_eq!(
            held.len(),
            1,
            "case {case:?}: restoring {case:?} must take the identical put again, got \
             {held:?}"
        );
    }
}
