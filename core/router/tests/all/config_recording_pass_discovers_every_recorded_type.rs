// SPDX-License-Identifier: CC0-1.0

//! What a RECORDING customer managed configuration recorder discovers, read across the
//! resource TYPES its recording group covers rather than for one type alone.
//!
//! The rule under test: while a customer managed configuration recorder is RECORDING and
//! its recording group covers a resource type, Config records a configuration item for
//! every resource of that type the owning service holds — whatever the type is — so each
//! such resource's `GetResourceConfigHistory` answers HTTP 200 with at least one item
//! whose `arn` is that resource's own ARN, and `BatchGetResourceConfig` and
//! `SelectResourceConfig` answer from that same inventory, reporting a key it holds
//! nothing for by OMISSION at HTTP 200 and never by an error. Once a recording event has
//! been processed the recorder reports it: `lastStatus` `Success` with a
//! `lastStatusChangeTime`, not the transient `Pending` the start left behind.
//!
//! The existing Config suites read that rule for ONE recorded type (an Amazon SQS queue).
//! The rows here differ along the resource TYPE instead — the two types whose owning
//! service this emulator serves and whose configuration that service's own API reports,
//! `AWS::SQS::Queue` and `AWS::S3::Bucket` — because the rule is about the recording group
//! covering a type, not about any one of them, and it has to hold for each. A second test
//! reads the same inventory through the WHOLE-TYPE read, over a type the account holds
//! several resources of, and a third reads the batch surface over a SET of keys rather than
//! one: the rows differ along how many recorded and absent keys one request carries and in
//! which order, because that read answers per key.
//!
//! Four crates have to agree for that to hold, which is why the suite lives here: IAM holds
//! the role the recorder runs as, Amazon S3 holds the delivery bucket, the policy in force
//! on it and the recorded buckets, Amazon SQS owns the queues, and Config records, reads
//! and refuses. Every service is mounted on ONE engine, exactly as `core/router/src/lib.rs`
//! mounts them.
//!
//! Nothing here asserts on elapsed time or sleeps for a span: the recording the clock owes
//! is waited for by polling the CONDITION under a generous deadline, and nothing here calls
//! `PutResourceConfig` — every configuration item asserted on is one the recorder observed
//! by itself.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The credential-scope header builder and the awsQuery helpers this crate already owns: a
// suite that writes its own drifts from the others in what it signs and how it reads XML.
use super::cloudformation_provisions_s3vectors_resources::authorization;
use super::query_wire::{element, form_encode};

/// The Region every request below is signed for, and so the Region every resource belongs
/// to.
const REGION: &str = "us-east-1";

/// Config's `X-Amz-Target` prefix (its model's service shape, `StarlingDoveService`) and
/// the signing name its credential scope carries (`sigv4Name: config`).
const CONFIG_TARGET_PREFIX: &str = "StarlingDoveService";
/// See [`CONFIG_TARGET_PREFIX`].
const CONFIG_SIGNING_NAME: &str = "config";

/// Amazon SQS' `X-Amz-Target` prefix and signing name.
const SQS_TARGET_PREFIX: &str = "AmazonSQS";
/// See [`SQS_TARGET_PREFIX`].
const SQS_SIGNING_NAME: &str = "sqs";

/// IAM's awsQuery API version, from that crate's `OPERATIONS.md` wire-protocol section.
const IAM_VERSION: &str = "2010-05-08";

/// The service principal Config assumes the recorder's role as, which the role's trust
/// policy therefore has to admit and the delivery bucket's policy has to allow.
const CONFIG_PRINCIPAL: &str = "config.amazonaws.com";

/// The two resource types this suite's rows name, both
/// `com.amazonaws.configservice#ResourceType` values
/// (`smithy_query(query="shape", shape="ResourceType")`).
const QUEUE_TYPE: &str = "AWS::SQS::Queue";
/// See [`QUEUE_TYPE`].
const BUCKET_TYPE: &str = "AWS::S3::Bucket";

/// The attribute Amazon SQS reports a queue's own ARN under
/// (`com.amazonaws.sqs#QueueAttributeName`), which is what the queue's configuration item
/// carries as its `arn`.
const QUEUE_ARN_ATTRIBUTE: &str = "QueueArn";

/// The names this suite provisions the account under: one recorder, one delivery bucket and
/// one role.
const RECORDER: &str = "sim2real-types-recorder";
/// See [`RECORDER`].
const DELIVERY_BUCKET: &str = "sim2real-types-delivery";
/// See [`RECORDER`].
const RECORDER_ROLE: &str = "sim2real-types-recorder-role";

/// The `RecorderStatus` a recorder reports once it has processed a recording event, and the
/// one it reports while it is still awaiting its first
/// (`smithy_query(query="shape", shape="RecorderStatus")`, whose values are `Pending`,
/// `Success`, `Failure` and `NotApplicable`).
const STATUS_SUCCESS: &str = "Success";

/// The error a configuration-item history read answers for a well-formed resource key the
/// account has recorded no configuration item for, and the status it carries
/// (`smithy_query(query="operation", operation="GetResourceConfigHistory")`).
const NOT_DISCOVERED: &str = "ResourceNotDiscoveredException";
/// See [`NOT_DISCOVERED`].
const CLIENT_ERROR: u16 = 400;

/// How long a poll waits for the recording the clock owes. A recording pass falls due a
/// fraction of a second after the call that makes it due, so this is many passes' worth of
/// slack and not a span any assertion here depends on: every wait ends on its CONDITION,
/// and the budget is there only so a wedged emulator fails instead of hanging.
const RECORDED_DEADLINE: Duration = Duration::from_secs(180);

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

    /// One awsQuery call to IAM, every component percent-encoded so a policy document
    /// travels verbatim.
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

    /// One S3 PUT on the path-style address, which must be served.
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

    /// Provision the account the way AWS documents it and START the recorder: the role
    /// Config assumes, the delivery bucket and the policy that admits the delivery, a
    /// recorder recording every supported resource type but the global ones, and its
    /// delivery channel.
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
        let status = self
            .config_ok(
                case,
                "DescribeConfigurationRecorderStatus",
                &json!({ "ConfigurationRecorderNames": [RECORDER] }),
            )
            .await;
        assert_eq!(
            status["ConfigurationRecordersStatus"][0]["recording"].as_bool(),
            Some(true),
            "case {case:?}: expected the started recorder to report that it is recording, got \
             {status}"
        );
    }

    /// Create the queue called `name` through Amazon SQS itself, and answer the id its
    /// configuration item is keyed by (its url) and the ARN Amazon SQS minted for it.
    async fn queue(&self, case: &str, name: &str) -> (String, String) {
        let created = self
            .sqs_ok(
                case,
                "CreateQueue",
                &json!({
                    "QueueName": name,
                    "Attributes": { "VisibilityTimeout": "137" },
                }),
            )
            .await;
        let url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
            .to_string();
        let read = self
            .sqs_ok(
                case,
                "GetQueueAttributes",
                &json!({ "QueueUrl": &url, "AttributeNames": ["All"] }),
            )
            .await;
        let arn = read["Attributes"][QUEUE_ARN_ATTRIBUTE]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a {QUEUE_ARN_ATTRIBUTE}, got {read}"))
            .to_string();
        (url, arn)
    }

    /// Create the bucket called `name` through Amazon S3 itself, and answer the id its
    /// configuration item is keyed by (its name) and the ARN an S3 bucket has
    /// (`arn:aws:s3:::<bucket>`, whose fields name neither account nor Region).
    async fn bucket(&self, case: &str, name: &str) -> (String, String) {
        self.s3_ok(case, &format!("/{name}"), "").await;
        (name.to_string(), format!("arn:aws:s3:::{name}"))
    }

    /// The configuration items `GetResourceConfigHistory` reports for one resource key, or
    /// `None` for a key Config refuses as undiscovered — which is how the read answers a
    /// key the account recorded nothing for.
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

    /// The configuration items of one resource key, waited for until the recording the clock
    /// owes has produced at least one.
    ///
    /// Polls the CONDITION rather than sleeping a span, and fails only when the key still
    /// has no item at [`RECORDED_DEADLINE`], naming what the read last answered.
    async fn recorded_items(
        &self,
        case: &str,
        resource_type: &str,
        resource_id: &str,
    ) -> Vec<Value> {
        let deadline = Instant::now() + RECORDED_DEADLINE;
        loop {
            match self.history(case, resource_type, resource_id).await {
                Some(items) if !items.is_empty() => return items,
                // `None` is the refusal, an empty list a key with no item yet.
                reported => assert!(
                    Instant::now() < deadline,
                    "case {case:?}: expected the running recorder to record a {resource_type} \
                     configuration item for {resource_id:?}, last read {reported:?}"
                ),
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// What `BatchGetResourceConfig` answers for `keys`: its base configuration items and
    /// the keys it could not process.
    async fn batch(&self, case: &str, keys: &[(String, String)]) -> (Vec<Value>, Vec<Value>) {
        let requested: Vec<Value> = keys
            .iter()
            .map(|(resource_type, resource_id)| {
                json!({ "resourceType": resource_type, "resourceId": resource_id })
            })
            .collect();
        let answered = self
            .config_ok(
                case,
                "BatchGetResourceConfig",
                &json!({ "resourceKeys": requested }),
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

    /// The rows `SelectResourceConfig` answers for one resource key, read through the query
    /// a client asks that question with.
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

    /// The resource ids `ListDiscoveredResources` reports for one resource type — the read
    /// that reports the resources of a TYPE rather than one named resource, so what it
    /// answers is what the recorder's observation of the whole type found.
    async fn discovered(&self, case: &str, resource_type: &str) -> Vec<String> {
        let answered = self
            .config_ok(
                case,
                "ListDiscoveredResources",
                &json!({ "resourceType": resource_type }),
            )
            .await;
        answered["resourceIdentifiers"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|identifier| identifier["resourceId"].as_str().map(str::to_string))
            .collect()
    }

    /// The resource ids of one type, waited for until `wanted` is among them.
    ///
    /// Polls the CONDITION rather than sleeping a span, and fails only when the listing
    /// still omits it at [`RECORDED_DEADLINE`], naming what the read last answered.
    async fn discovered_including(
        &self,
        case: &str,
        resource_type: &str,
        wanted: &str,
    ) -> Vec<String> {
        let deadline = Instant::now() + RECORDED_DEADLINE;
        loop {
            let reported = self.discovered(case, resource_type).await;
            if reported.iter().any(|resource_id| resource_id == wanted) {
                return reported;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the discovered {resource_type} resources to include \
                 {wanted:?}, last read {reported:?}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// The status of this account's recorder, waited for until it reports the recording
    /// event it processed.
    async fn settled_status(&self, case: &str) -> Value {
        let deadline = Instant::now() + RECORDED_DEADLINE;
        loop {
            let answered = self
                .config_ok(
                    case,
                    "DescribeConfigurationRecorderStatus",
                    &json!({ "ConfigurationRecorderNames": [RECORDER] }),
                )
                .await;
            let reported = answered["ConfigurationRecordersStatus"][0].clone();
            if reported["lastStatus"].as_str() == Some(STATUS_SUCCESS) {
                return reported;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the recorder to report the recording event it \
                 processed, last read {reported}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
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

/// Which owning service holds the resource of one row, and so which API creates it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// Amazon SQS, which holds the queues the recorder reads through `ListQueues` and
    /// `GetQueueAttributes`.
    Sqs,
    /// Amazon S3, which holds the buckets the recorder reads through `ListBuckets` and the
    /// bucket-configuration reads.
    S3,
}

/// One row of the recorded leg: a resource of one recorded TYPE, created through the
/// service that owns it.
struct Recorded {
    case: &'static str,
    resource_type: &'static str,
    owner: Owner,
    /// The name the resource is created under, which is what its id is built from.
    name: &'static str,
}

/// The resources the recorded leg creates under the running recorder. The rows differ along
/// the resource TYPE — and so along the owning service the recorder has to read the resource
/// through and the form the recorded id takes (a queue url, a bucket name) — because the
/// rule is about a recording group covering a type, not about any one type.
///
/// Both types are `com.amazonaws.configservice#ResourceType` values and both are types this
/// emulator's recorder can observe, the non-global ones a group of `allSupported` covers.
const RECORDED: [Recorded; 2] = [
    Recorded {
        case: "a queue Amazon SQS holds",
        resource_type: QUEUE_TYPE,
        owner: Owner::Sqs,
        name: "sim2real-types-queue",
    },
    Recorded {
        case: "a bucket Amazon S3 holds",
        resource_type: BUCKET_TYPE,
        owner: Owner::S3,
        name: "sim2real-types-bucket",
    },
];

#[tokio::test]
async fn every_resource_type_the_recording_group_covers_acquires_its_configuration_item() {
    let emulator = Emulator::new();
    emulator.given_recording("the recorded leg").await;

    // Every resource is created AFTER the recorder started recording, so each item asserted
    // on is one the recorder observed by itself.
    for row in &RECORDED {
        let case = row.case;
        let (resource_id, arn) = match row.owner {
            Owner::Sqs => emulator.queue(case, row.name).await,
            Owner::S3 => emulator.bucket(case, row.name).await,
        };

        let items = emulator
            .recorded_items(case, row.resource_type, &resource_id)
            .await;
        let latest = &items[0];
        assert_eq!(
            (
                latest["resourceId"].as_str(),
                latest["resourceType"].as_str(),
                latest["arn"].as_str(),
            ),
            (
                Some(resource_id.as_str()),
                Some(row.resource_type),
                Some(arn.as_str()),
            ),
            "case {case:?}: expected the item to record the resource the owning service \
             holds, got {latest}"
        );
        assert!(
            latest["configuration"]
                .as_str()
                .is_some_and(|configuration| serde_json::from_str::<Value>(configuration).is_ok()),
            "case {case:?}: expected the item to carry the resource's own configuration \
             document, got {latest}"
        );

        // The same inventory through the batch surface: one base configuration item for the
        // key, carrying the same ARN, and nothing left unprocessed.
        let key = vec![(row.resource_type.to_string(), resource_id.clone())];
        let (held, unprocessed) = emulator.batch(case, &key).await;
        assert_eq!(
            (
                held.len(),
                held.first().and_then(|item| item["resourceId"].as_str()),
                held.first().and_then(|item| item["arn"].as_str()),
                unprocessed.len(),
            ),
            (1, Some(resource_id.as_str()), Some(arn.as_str()), 0),
            "case {case:?}: expected one base configuration item for the recorded key and \
             nothing unprocessed, got {held:?} and {unprocessed:?}"
        );

        // And through the query surface, which answers a row per recorded resource matched.
        let rows = emulator
            .selected(case, row.resource_type, &resource_id)
            .await;
        assert_eq!(
            rows.len(),
            1,
            "case {case:?}: expected the query to answer one row for the recorded resource, \
             got {rows:?}"
        );
    }
}

#[tokio::test]
async fn the_whole_type_read_reports_every_resource_of_that_type_the_account_holds() {
    let case = "the whole-type read";
    let emulator = Emulator::new();
    emulator.given_recording(case).await;

    // Two resources of each recorded type, so the read is about a TYPE the account holds
    // several of rather than about one named resource.
    let (first_queue, _) = emulator.queue(case, "sim2real-types-queue-a").await;
    let second_queue = emulator
        .sqs_ok(case, "CreateQueue", &json!({ "QueueName": "sim2real-types-queue-b" }))
        .await["QueueUrl"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let first_bucket = "sim2real-types-bucket-a";
    let second_bucket = "sim2real-types-bucket-b";
    emulator.s3_ok(case, &format!("/{first_bucket}"), "").await;
    emulator.s3_ok(case, &format!("/{second_bucket}"), "").await;

    // What the recorder observed of the WHOLE type, read through the listing that reports a
    // type's resources rather than one named resource: every resource the owning service
    // holds is there, the delivery bucket the account was provisioned with included.
    let queues = emulator
        .discovered_including(case, QUEUE_TYPE, &second_queue)
        .await;
    for wanted in [&first_queue, &second_queue] {
        assert!(
            queues.iter().any(|resource_id| resource_id == wanted),
            "case {case:?}: expected the discovered {QUEUE_TYPE} resources to hold {wanted:?}, \
             got {queues:?}"
        );
    }
    let buckets = emulator
        .discovered_including(case, BUCKET_TYPE, second_bucket)
        .await;
    for wanted in [first_bucket, second_bucket, DELIVERY_BUCKET] {
        assert!(
            buckets.iter().any(|resource_id| resource_id == wanted),
            "case {case:?}: expected the discovered {BUCKET_TYPE} resources to hold \
             {wanted:?}, got {buckets:?}"
        );
    }
}

/// One row of the batch leg: which of the account's recorded keys and which keys it holds
/// nothing for one request carries, in the order it carries them.
struct Batch {
    case: &'static str,
    /// The indices into [`RECORDED`] whose keys this request carries, in order.
    recorded: &'static [usize],
    /// The names of the absent keys this request carries, each paired with the resource type
    /// it is asked about, in order.
    absent: &'static [(&'static str, &'static str)],
}

/// How the batch leg asks. The rows differ along how many recorded keys and how many absent
/// keys one request carries and in which order they are interleaved, because
/// `BatchGetResourceConfig` answers PER KEY: "the response contains an empty
/// unprocessedResourceKeys list", and a key the inventory holds nothing for is reported by
/// omission at HTTP 200 rather than by an error
/// (`smithy_query(query="operation", operation="BatchGetResourceConfig")`, which declares
/// only `NoAvailableConfigurationRecorderException` and `ValidationException`).
const BATCHES: [Batch; 5] = [
    Batch {
        case: "one recorded key alone",
        recorded: &[0],
        absent: &[],
    },
    Batch {
        case: "one absent key alone",
        recorded: &[],
        absent: &[(QUEUE_TYPE, "sim2real-types-never-created")],
    },
    Batch {
        case: "a recorded key followed by an absent one",
        recorded: &[0],
        absent: &[(QUEUE_TYPE, "sim2real-types-never-created")],
    },
    Batch {
        case: "an absent key followed by two recorded ones of different types",
        recorded: &[0, 1],
        absent: &[(BUCKET_TYPE, "sim2real-types-never-created-bucket")],
    },
    Batch {
        case: "every recorded key with an absent key of each type",
        recorded: &[0, 1],
        absent: &[
            (QUEUE_TYPE, "sim2real-types-never-created"),
            (BUCKET_TYPE, "sim2real-types-never-created-bucket"),
        ],
    },
];

#[tokio::test]
async fn one_batch_read_answers_every_recorded_key_and_omits_every_absent_one() {
    let case = "the batch leg";
    let emulator = Emulator::new();
    emulator.given_recording(case).await;

    // The account's recorded resources, one per type, each waited for so the batch rows
    // below are read against an inventory that really holds them.
    let mut recorded_keys: Vec<(String, String)> = Vec::new();
    for row in &RECORDED {
        let (resource_id, _) = match row.owner {
            Owner::Sqs => emulator.queue(row.case, row.name).await,
            Owner::S3 => emulator.bucket(row.case, row.name).await,
        };
        emulator
            .recorded_items(row.case, row.resource_type, &resource_id)
            .await;
        recorded_keys.push((row.resource_type.to_string(), resource_id));
    }

    for batch in &BATCHES {
        let case = batch.case;
        // The absent keys come first where the row asks for it, so the answer cannot depend
        // on a recorded key leading the request.
        let mut keys: Vec<(String, String)> = Vec::new();
        if batch.recorded.is_empty() || batch.absent.len() > batch.recorded.len() {
            keys.extend(
                batch
                    .absent
                    .iter()
                    .map(|(resource_type, name)| ((*resource_type).to_string(), (*name).to_string())),
            );
            keys.extend(batch.recorded.iter().map(|index| recorded_keys[*index].clone()));
        } else {
            keys.extend(batch.recorded.iter().map(|index| recorded_keys[*index].clone()));
            keys.extend(
                batch
                    .absent
                    .iter()
                    .map(|(resource_type, name)| ((*resource_type).to_string(), (*name).to_string())),
            );
        }

        let (held, unprocessed) = emulator.batch(case, &keys).await;
        assert_eq!(
            held.len(),
            batch.recorded.len(),
            "case {case:?}: expected one base configuration item per recorded key of \
             {keys:?}, got {held:?}"
        );
        assert!(
            unprocessed.is_empty(),
            "case {case:?}: expected every key of {keys:?} to be processed, got {unprocessed:?}"
        );
        // Every item answered is one of the keys the request carried, and no absent key is
        // among them: absence is reported by omission.
        for item in &held {
            let answered = item["resourceId"].as_str().unwrap_or_default().to_string();
            assert!(
                keys.iter().any(|(_, resource_id)| resource_id == &answered),
                "case {case:?}: expected every answered item to be one of {keys:?}, got {item}"
            );
            assert!(
                !batch.absent.iter().any(|(_, name)| *name == answered),
                "case {case:?}: expected no item for a key the account holds nothing for, \
                 got {item}"
            );
        }
        // The history read answers the same absence as a refusal, and the query read answers
        // it as no row at all.
        for (resource_type, name) in batch.absent {
            let reported = emulator.history(case, resource_type, name).await;
            assert!(
                reported.is_none(),
                "case {case:?}: expected the history of the absent key {name:?} to be refused \
                 as undiscovered, got {reported:?}"
            );
            let rows = emulator.selected(case, resource_type, name).await;
            assert!(
                rows.is_empty(),
                "case {case:?}: expected the query to answer no row for the absent key \
                 {name:?}, got {rows:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_recorder_that_has_recorded_reports_the_recording_event_it_processed() {
    let case = "the recorder's own status";
    let emulator = Emulator::new();
    emulator.given_recording(case).await;

    // A resource of each recorded type, each one waited for, so the status below is read
    // against a recorder that really has recorded.
    for row in &RECORDED {
        let (resource_id, _) = match row.owner {
            Owner::Sqs => emulator.queue(row.case, row.name).await,
            Owner::S3 => emulator.bucket(row.case, row.name).await,
        };
        emulator
            .recorded_items(row.case, row.resource_type, &resource_id)
            .await;
    }

    let reported = emulator.settled_status(case).await;
    assert_eq!(
        (
            reported["name"].as_str(),
            reported["recording"].as_bool(),
            reported["lastStatus"].as_str(),
            reported["lastErrorCode"].as_str(),
            reported["lastErrorMessage"].as_str(),
        ),
        (Some(RECORDER), Some(true), Some(STATUS_SUCCESS), None, None),
        "case {case:?}: expected a recorder that has recorded to report the event it \
         processed and no error, got {reported}"
    );
    // "The time of the latest change in status of an recording event processed by the
    // recorder" (`ConfigurationRecorderStatus$lastStatusChangeTime`): the status a recorder
    // reports an event at carries the instant it reached it, which is not before recording
    // was turned on.
    assert!(
        reported["lastStatusChangeTime"].is_number()
            && reported["lastStartTime"].is_number()
            && reported["lastStatusChangeTime"].as_f64() >= reported["lastStartTime"].as_f64(),
        "case {case:?}: expected the reported status change to carry an instant at or after \
         the start, got {reported}"
    );
}
