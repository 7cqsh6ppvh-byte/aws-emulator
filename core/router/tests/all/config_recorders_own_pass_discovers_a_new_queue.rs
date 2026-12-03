// SPDX-License-Identifier: CC0-1.0

//! What AWS Config discovers BY ITSELF while a customer managed configuration recorder is
//! recording, read through a surface that observes nothing of its own.
//!
//! The rule under test: while a customer managed configuration recorder is RECORDING with a
//! delivery channel in place and a recording group that covers a resource type, Config
//! discovers every resource of that type the owning service holds — including one created
//! after recording started — and writes a configuration item for it with NO further call from
//! the client, so the item's `arn` is the ARN the owning service minted and its
//! `configuration` carries that service's own live configuration.
//!
//! Why `SelectResourceConfig` is what the discovery is waited on: the read paths that report
//! ONE resource key observe that resource for their own answer before they answer, so an item
//! they report could have been recorded by the read itself. `SelectResourceConfig` reads the
//! recorded inventory and observes nothing, so a row it answers for a queue nothing asked
//! Config about is an item the recorder's own pass wrote — which is the capability the suites
//! beside this one (`config_recorded_queue_answered_by_the_first_read`,
//! `config_recorded_queue_is_the_control_for_an_unrecorded_refusal`) read through surfaces
//! that observe, and so cannot distinguish. What those suites already pin — the recorder's
//! own status machine, and the refusal and the omissions a well-formed key the account
//! recorded nothing for is answered with — is theirs and is not restated here.
//!
//! Four crates have to agree for that to hold, which is why the suite lives here: IAM holds
//! the role the recorder runs as, Amazon S3 holds the delivery bucket and the policy in force
//! on it, Amazon SQS owns the queues and is the API the recorder reads them through, and
//! Config records, reads and refuses. Every service is mounted on ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them.
//!
//! The rows differ along what the rule generalises over: how the queue the recorder has to
//! find of itself is CONFIGURED — a visibility timeout, a FIFO queue deduplicating on
//! content, and a queue carrying no attribute at all — because what a configuration item
//! records is the resource's configuration, whatever that configuration is.
//!
//! Nothing here asserts on elapsed time or sleeps for a span: the pass the recorder owes is
//! waited for by polling the CONDITION under a generous deadline, and nothing here calls
//! `PutResourceConfig` — every configuration item asserted on is one the recorder observed by
//! itself.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The credential-scope header builder and the awsQuery helpers this crate already owns: a
// suite that writes its own drifts from the others in what it signs and how it reads XML.
use super::cloudformation_provisions_s3vectors_resources::authorization;
use super::query_wire::{element, form_encode};

/// The Region every request below is signed for, and so the Region every resource belongs to.
const REGION: &str = "us-east-1";

/// Config's `X-Amz-Target` prefix (its model's service shape, `StarlingDoveService`) and the
/// signing name its credential scope carries (`sigv4Name: config`).
const CONFIG_TARGET_PREFIX: &str = "StarlingDoveService";
/// See [`CONFIG_TARGET_PREFIX`].
const CONFIG_SIGNING_NAME: &str = "config";

/// Amazon SQS' `X-Amz-Target` prefix and signing name.
const SQS_TARGET_PREFIX: &str = "AmazonSQS";
/// See [`SQS_TARGET_PREFIX`].
const SQS_SIGNING_NAME: &str = "sqs";

/// IAM's awsQuery API version, from that crate's `OPERATIONS.md` wire-protocol section.
const IAM_VERSION: &str = "2010-05-08";

/// The service principal Config assumes the recorder's role as, which the role's trust policy
/// therefore has to admit and the delivery bucket's policy has to allow.
const CONFIG_PRINCIPAL: &str = "config.amazonaws.com";

/// The resource type Config records an Amazon SQS queue under, a
/// `com.amazonaws.configservice#ResourceType` value
/// (`smithy_query(query="shape", shape="ResourceType")`).
const QUEUE_TYPE: &str = "AWS::SQS::Queue";

/// The attribute Amazon SQS reports a queue's own ARN under
/// (`com.amazonaws.sqs#QueueAttributeName`), which is what the queue's configuration item
/// carries as its `arn`.
const QUEUE_ARN_ATTRIBUTE: &str = "QueueArn";

/// The attribute a row is created with and the one a row CHANGES
/// (`com.amazonaws.sqs#QueueAttributeName`).
const VISIBILITY_TIMEOUT_ATTRIBUTE: &str = "VisibilityTimeout";

/// The names this suite provisions the account under: one recorder, one delivery bucket and
/// one role.
const RECORDER: &str = "sim2real-own-pass-recorder";
/// See [`RECORDER`].
const DELIVERY_BUCKET: &str = "sim2real-own-pass-delivery";
/// See [`RECORDER`].
const RECORDER_ROLE: &str = "sim2real-own-pass-role";

/// The error a configuration-item history read answers for a well-formed resource key the
/// account has recorded no configuration item for, and the status it carries
/// (`smithy_query(query="operation", operation="GetResourceConfigHistory")`).
const NOT_DISCOVERED: &str = "ResourceNotDiscoveredException";
/// See [`NOT_DISCOVERED`].
const CLIENT_ERROR: u16 = 400;

/// How long a poll waits for the recording pass the recorder owes. A pass falls due a
/// fraction of a second after the call that makes it due and each pass takes one recorded
/// type in turn, so this is many passes' worth of slack and not a span any assertion depends
/// on: every wait ends on its CONDITION, and the budget is there only so a wedged emulator
/// fails instead of hanging.
const DISCOVERY_DEADLINE: Duration = Duration::from_secs(180);

/// How long a poll waits between two reads: short enough that the wait is the condition's
/// own, long enough not to spin.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// This emulator's account, which is the account every resource below belongs to.
fn account() -> String {
    engine::emulator_account_id().to_string()
}

/// IAM, Amazon S3, Amazon SQS and Config over ONE shared engine.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so signatures are not verified; the credential
        // scope is still carried, because it is what names the Region and routes the call.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
            Arc::clone(&engine),
        ));
        router.register_service(
            service_com_amazonaws_configservice_starlingdoveservice::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// One awsQuery call to IAM, every component percent-encoded so a policy document travels
    /// verbatim.
    async fn iam_ok(&self, case: &str, action: &str, members: &[(&str, &str)]) -> String {
        let mut body = format!("Action={action}&Version={IAM_VERSION}");
        for (name, value) in members {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("iam.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", authorization("iam", REGION))
            .body(Bytes::from(body))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = String::from_utf8_lossy(response.body()).to_string();
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from IAM {action}, got {status} with {body}"
        );
        body
    }

    /// One S3 call on the path-style address, which must be served.
    async fn s3_ok(&self, case: &str, path: &str, body: &str) {
        let request = http::Request::builder()
            .method("PUT")
            .uri(path)
            .header("host", format!("s3.{REGION}.amazonaws.com"))
            .header("content-type", "application/xml")
            .header("authorization", authorization("s3", REGION))
            .body(Bytes::from(body.to_string()))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let answered = String::from_utf8_lossy(response.body()).to_string();
        assert!(
            (200..300).contains(&status),
            "case {case:?}: expected S3 PUT {path} to be served, got {status} with {answered}"
        );
    }

    /// One `awsJson` RPC call, answering the HTTP status and the parsed body.
    async fn rpc(
        &self,
        signing_name: &str,
        target_prefix: &str,
        json_version: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header(
                "content-type",
                format!("application/x-amz-json-{json_version}"),
            )
            .header("x-amz-target", format!("{target_prefix}.{operation}"))
            .header("authorization", authorization(signing_name, REGION))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request serializes"),
            ))
            .expect("the test request is well formed");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One Config call (`awsJson1_1`).
    async fn config(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.rpc(
            CONFIG_SIGNING_NAME,
            CONFIG_TARGET_PREFIX,
            "1.1",
            operation,
            body,
        )
        .await
    }

    /// A Config call that must answer 200.
    async fn config_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.config(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {parsed}"
        );
        parsed
    }

    /// An Amazon SQS call (`awsJson1_0`) that must answer 200.
    async fn sqs_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .rpc(SQS_SIGNING_NAME, SQS_TARGET_PREFIX, "1.0", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {operation}, got {status} with {parsed}"
        );
        parsed
    }

    /// Provision the account the way AWS documents it and START the recorder: the role Config
    /// assumes, the delivery bucket and the policy that admits the delivery, the recorder
    /// recording every supported resource type but the global ones, and its delivery channel.
    async fn given_recording(&self, case: &str) {
        let created = self
            .iam_ok(
                case,
                "CreateRole",
                &[
                    ("RoleName", RECORDER_ROLE),
                    ("AssumeRolePolicyDocument", &trust_policy()),
                ],
            )
            .await;
        let role_arn = element(&created, "Arn");
        self.s3_ok(case, &format!("/{DELIVERY_BUCKET}"), "").await;
        self.s3_ok(
            case,
            &format!("/{DELIVERY_BUCKET}?policy"),
            &delivery_bucket_policy(),
        )
        .await;
        self.config_ok(
            case,
            "PutConfigurationRecorder",
            &json!({
                "ConfigurationRecorder": {
                    "name": RECORDER,
                    "roleARN": role_arn,
                    "recordingGroup": {
                        "allSupported": true,
                        "includeGlobalResourceTypes": false,
                    },
                }
            }),
        )
        .await;
        self.config_ok(
            case,
            "PutDeliveryChannel",
            &json!({ "DeliveryChannel": { "s3BucketName": DELIVERY_BUCKET } }),
        )
        .await;
        self.config_ok(
            case,
            "StartConfigurationRecorder",
            &json!({ "ConfigurationRecorderName": RECORDER }),
        )
        .await;
        let status = self.recorder_status(case).await;
        assert_eq!(
            status["recording"].as_bool(),
            Some(true),
            "case {case:?}: expected the started recorder to report that it is recording, got \
             {status}"
        );
    }

    /// Create the queue called `name` with `attributes` through Amazon SQS itself, and answer
    /// its url and the ARN Amazon SQS minted for it.
    async fn queue(&self, case: &str, name: &str, attributes: &[(&str, &str)]) -> (String, String) {
        let mut request = json!({ "QueueName": name });
        if !attributes.is_empty() {
            request["Attributes"] = attributes
                .iter()
                .map(|(attribute, value)| ((*attribute).to_string(), json!(value)))
                .collect();
        }
        let created = self.sqs_ok(case, "CreateQueue", &request).await;
        let url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
            .to_string();
        let arn = self.queue_arn(case, &url).await;
        (url, arn)
    }

    /// The ARN Amazon SQS reports for the queue `url`, which is the ARN its configuration item
    /// has to carry.
    async fn queue_arn(&self, case: &str, url: &str) -> String {
        let read = self
            .sqs_ok(
                case,
                "GetQueueAttributes",
                &json!({ "QueueUrl": url, "AttributeNames": ["All"] }),
            )
            .await;
        read["Attributes"][QUEUE_ARN_ATTRIBUTE]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a {QUEUE_ARN_ATTRIBUTE}, got {read}"))
            .to_string()
    }

    /// The configuration items `GetResourceConfigHistory` reports for one resource key, or
    /// `None` for a key Config refuses as undiscovered — which is how that read answers a key
    /// the account recorded nothing for.
    async fn history(
        &self,
        case: &str,
        resource_type: &str,
        resource_id: &str,
    ) -> Option<Vec<Value>> {
        let (status, body) = self
            .config(
                "GetResourceConfigHistory",
                &json!({ "resourceType": resource_type, "resourceId": resource_id }),
            )
            .await;
        if status == CLIENT_ERROR && error_code(&body) == NOT_DISCOVERED {
            return None;
        }
        assert_eq!(
            status, 200,
            "case {case:?}: the history of {resource_id:?} must be served or refused as \
             undiscovered, got {status} with {body}"
        );
        Some(
            body["configurationItems"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        )
    }

    /// What `BatchGetResourceConfig` answers for ONE resource key: its base configuration
    /// items and the keys it could not process.
    async fn batch(
        &self,
        case: &str,
        resource_type: &str,
        resource_id: &str,
    ) -> (Vec<Value>, Vec<Value>) {
        let answered = self
            .config_ok(
                case,
                "BatchGetResourceConfig",
                &json!({
                    "resourceKeys": [
                        { "resourceType": resource_type, "resourceId": resource_id },
                    ],
                }),
            )
            .await;
        (
            answered["baseConfigurationItems"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            answered["unprocessedResourceKeys"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
        )
    }

    /// The rows `SelectResourceConfig` answers for one resource key, read through the query a
    /// client asks that question with. This surface observes nothing of its own, so what it
    /// answers is what Config has RECORDED.
    async fn selected(&self, case: &str, resource_type: &str, resource_id: &str) -> Vec<Value> {
        let answered = self
            .config_ok(
                case,
                "SelectResourceConfig",
                &json!({
                    "Expression": format!(
                        "SELECT resourceId WHERE resourceId = '{resource_id}' AND resourceType \
                         = '{resource_type}'"
                    ),
                }),
            )
            .await;
        answered["Results"].as_array().cloned().unwrap_or_default()
    }

    /// Wait until Config has RECORDED the resource `resource_id` of itself, which the query
    /// surface is what reports: it answers out of the recorded inventory and observes nothing,
    /// so a row here is an item the recorder's own pass wrote.
    ///
    /// Polls the CONDITION rather than sleeping a span, and fails only when the inventory
    /// still holds nothing for the key at [`DISCOVERY_DEADLINE`], naming what it last
    /// answered.
    async fn await_recorded_by_the_recorder(
        &self,
        case: &str,
        resource_type: &str,
        resource_id: &str,
    ) {
        let deadline = Instant::now() + DISCOVERY_DEADLINE;
        loop {
            let rows = self.selected(case, resource_type, resource_id).await;
            if !rows.is_empty() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the recording recorder to discover {resource_type} \
                 {resource_id:?} by itself and record a configuration item for it, last read \
                 {rows:?}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// The status Config reports for this account's recorder.
    async fn recorder_status(&self, case: &str) -> Value {
        let answered = self
            .config_ok(
                case,
                "DescribeConfigurationRecorderStatus",
                &json!({ "ConfigurationRecorderNames": [RECORDER] }),
            )
            .await;
        answered["ConfigurationRecordersStatus"][0].clone()
    }
}

/// The wire error code of a Config refusal: awsJson1_1 carries it as the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The trust policy that lets Config assume the recorder's role: one `Allow` of
/// `sts:AssumeRole` to the Config service principal.
fn trust_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": CONFIG_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// The bucket policy AWS documents for a Config delivery channel's bucket: one `Allow` for
/// the Config service principal per S3 call a delivery performs, each conditioned on the
/// account the delivery is made for.
fn delivery_bucket_policy() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "AWSConfigBucketPermissionsCheck",
                "Effect": "Allow",
                "Principal": { "Service": CONFIG_PRINCIPAL },
                "Action": ["s3:GetBucketAcl", "s3:ListBucket"],
                "Resource": format!("arn:aws:s3:::{DELIVERY_BUCKET}"),
                "Condition": { "StringEquals": { "AWS:SourceAccount": account() } },
            },
            {
                "Sid": "AWSConfigBucketDelivery",
                "Effect": "Allow",
                "Principal": { "Service": CONFIG_PRINCIPAL },
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{DELIVERY_BUCKET}/*"),
                "Condition": {
                    "StringEquals": {
                        "s3:x-amz-acl": "bucket-owner-full-control",
                        "AWS:SourceAccount": account(),
                    },
                },
            },
        ],
    })
    .to_string()
}

/// The `configuration` document of one configuration item, parsed out of the JSON string the
/// item carries it as.
fn configuration(case: &str, item: &Value) -> Value {
    let document = item["configuration"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a configuration document, got {item}"));
    serde_json::from_str(document).unwrap_or_else(|error| {
        panic!("case {case:?}: the configuration document must be JSON, got {document:?}: {error}")
    })
}

/// Read the control queue back through both item surfaces and assert each one answers the
/// resource the owning service minted: the history read with at least one item whose `arn` is
/// that ARN, newest first, and the batch read with exactly one base configuration item whose
/// own `configuration` document carries it.
///
/// Answers the history items, newest first, for a row that goes on to assert what the latest
/// one recorded.
async fn reads_report_the_recorded_queue(
    emulator: &Emulator,
    case: &str,
    url: &str,
    arn: &str,
) -> Vec<Value> {
    let answered = emulator.history(case, QUEUE_TYPE, url).await;
    let items = answered.clone().unwrap_or_default();
    assert!(
        answered.is_some() && !items.is_empty(),
        "case {case:?}: expected the history of the recorded queue {url:?} to be served with \
         the items the recorder wrote, got {answered:?}"
    );
    let latest = &items[0];
    assert_eq!(
        (
            latest["resourceType"].as_str(),
            latest["resourceId"].as_str(),
            latest["arn"].as_str(),
        ),
        (Some(QUEUE_TYPE), Some(url), Some(arn)),
        "case {case:?}: expected the newest item to record the queue Amazon SQS minted, got \
         {latest}"
    );

    let (held, unprocessed) = emulator.batch(case, QUEUE_TYPE, url).await;
    assert_eq!(
        (held.len(), unprocessed.len()),
        (1, 0),
        "case {case:?}: expected the batch read to answer exactly one base configuration item \
         and leave nothing unprocessed, got {held:?} and {unprocessed:?}"
    );
    let document = configuration(case, &held[0]);
    assert_eq!(
        document[QUEUE_ARN_ATTRIBUTE].as_str(),
        Some(arn),
        "case {case:?}: expected the base configuration item's document to carry the queue's \
         own ARN, got {document}"
    );

    items
}

/// One queue of the discovered leg: how it is named and how it is CONFIGURED.
struct Discovered {
    case: &'static str,
    name: &'static str,
    attributes: &'static [(&'static str, &'static str)],
}

/// The queues created while the recorder is already recording. The rows differ along the
/// queue's own configuration — which attributes it carries, a FIFO queue among them, and a
/// queue configured with nothing at all — because what a configuration item records is the
/// resource's configuration, whatever that configuration is.
const CREATED_WHILE_RECORDING: [Discovered; 3] = [
    Discovered {
        case: "a queue whose visibility timeout is configured",
        name: "sim2real-own-pass-visibility",
        attributes: &[(VISIBILITY_TIMEOUT_ATTRIBUTE, "137")],
    },
    Discovered {
        case: "a FIFO queue deduplicating on content",
        name: "sim2real-own-pass-ordered.fifo",
        attributes: &[("FifoQueue", "true"), ("ContentBasedDeduplication", "true")],
    },
    Discovered {
        case: "a queue created with no attributes at all",
        name: "sim2real-own-pass-plain",
        attributes: &[],
    },
];

#[tokio::test]
async fn the_recorders_own_pass_discovers_a_queue_created_while_it_is_recording() {
    let emulator = Emulator::new();
    emulator.given_recording("the discovered leg").await;

    for row in &CREATED_WHILE_RECORDING {
        let case = row.case;
        let (url, arn) = emulator.queue(case, row.name, row.attributes).await;

        // Nothing has asked Config about this queue, so the only thing that can have
        // recorded it is the recorder's own pass.
        emulator
            .await_recorded_by_the_recorder(case, QUEUE_TYPE, &url)
            .await;

        let items = reads_report_the_recorded_queue(&emulator, case, &url, &arn).await;
        let document = configuration(case, &items[0]);
        for (attribute, value) in row.attributes {
            assert_eq!(
                document[*attribute].as_str(),
                Some(*value),
                "case {case:?}: expected the item to record {attribute}={value:?} as Amazon \
                 SQS reports it, got {document}"
            );
        }
    }
}
