// SPDX-License-Identifier: CC0-1.0

//! Whether the role a `KinesisStreamAsSource` create names may READ the source it names, and
//! what the create answers when it may not.
//!
//! The rule under test: a Firehose stream fed by a Kinesis data stream retrieves its records
//! under the role its source configuration names ("the ARN of the role that provides access to
//! the source stream" — `KinesisStreamSourceConfiguration$RoleARN`), and
//! `CreateDeliveryStream` makes the discovery call on the configured stream under that role
//! BEFORE anything is written. So the create is refused — HTTP 400, `InvalidArgumentException`
//! ("The specified input parameter has a value that is not valid.") and the sentence naming the
//! withheld call, the role and the stream — whenever the permissions in force on that role do
//! not allow THAT call on the configured `KinesisStreamARN`, and nothing is registered under the
//! name the create asked for; a role the permissions DO allow is accepted, whatever they say
//! about the calls the retrieval goes on to make for itself, and the stream it creates delivers
//! what the source holds.
//!
//! What decides that is IAM's evaluation of the policies in force on the role, not the shape of
//! the document a client wrote: the first table below spans the FORMS a grant arrives in — an
//! action wildcard over a whole service namespace, a prefix wildcard covering the create's own
//! call and one that does not reach it, an explicit `Deny` beside an `Allow`, a resource
//! wildcard over every stream of the Region, and a grant carried by an ATTACHED managed policy
//! rather than by an inline one — where the sibling suite `delivery_role_refusal` spans which
//! ACTIONS and which RESOURCE a plain inline `Allow` names.
//!
//! The second case is the pair a client sets up over ONE source stream: the under-permissioned
//! create is refused and leaves no stream and an empty destination, while its
//! correctly-permissioned sibling over that same Kinesis stream is accepted, reaches `ACTIVE`
//! and delivers a record published to the source. Nothing here waits for a fixed time: each
//! step polls for the condition it needs until a generous deadline passes.
//!
//! Four services are mounted on ONE shared engine, exactly as the router mounts them: the roles
//! and their policies are IAM's and the decision is IAM's, the source stream is Kinesis Data
//! Streams' own, and the destination and its delivered objects are Amazon S3's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::delivery_stream_lifecycle::{at, error_code, error_message, REGION};
use crate::destination_delivery_errors::{authorization, form_encode};

/// The endpoint every request here reaches the emulator on.
const HOST: &str = "127.0.0.1:9297";

/// The `DeliveryStreamType` of a stream fed by a Kinesis data stream.
const KINESIS_STREAM_AS_SOURCE: &str = "KinesisStreamAsSource";

/// The modelled error a create refused for its arguments carries.
const INVALID_ARGUMENT: &str = "InvalidArgumentException";

/// The modelled error a describe of a stream that was never created carries.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The Kinesis Data Streams calls the retrieval from a source stream is made of, in the order
/// the retrieval makes them — the read-only set a consumer of a stream is granted with (the
/// `KinesisStreamReadPolicy` of the CloudFormation SAM policy templates). The create makes only
/// the FIRST of them, so that is the call a refused create names; the two after it are resolved
/// by the retrieval itself at each attempt.
const READ_ACTIONS: [&str; 3] = [
    "kinesis:DescribeStream",
    "kinesis:GetShardIterator",
    "kinesis:GetRecords",
];

/// The Amazon S3 write a destination's role is granted, so a row's role can carry a grant that
/// is not about the source at all.
const S3_WRITE: &str = "s3:PutObject";

/// How long a status change or a delivery is waited for before a case fails: far longer than
/// the emulator's own spans, so a loaded machine does not fail a case the clock would serve.
const DEADLINE: Duration = Duration::from_secs(30);

/// How often a status, a listing or an object is read while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Firehose, IAM, Kinesis Data Streams and Amazon S3 on one shared engine.
struct Aws {
    router: MultiServiceRouter,
}

impl Aws {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_firehose_firehose_20150804::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        // What a role may do is IAM's answer, so IAM holds the roles and the policies these
        // cases create and answers the question the create puts to it.
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        // The source of a `KinesisStreamAsSource` stream is a Kinesis data stream, created and
        // published to through that service's own wire.
        router.register_service(
            service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        // The destination is an Amazon S3 location, and the delivered objects are read back
        // through that service's own listing and get.
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        Self { router }
    }

    /// One `awsJson1_1` call: `service` is the routing key its requests are signed for and
    /// `target` the prefix of its `X-Amz-Target`.
    async fn json_rpc(
        &self,
        service: &str,
        target: &str,
        operation: &str,
        body: Value,
    ) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", HOST)
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{target}.{operation}"))
            .header("authorization", authorization(service))
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One Firehose operation.
    async fn firehose(&self, operation: &str, body: Value) -> (u16, Value) {
        self.json_rpc("firehose", "Firehose_20150804", operation, body)
            .await
    }

    /// One Kinesis Data Streams operation.
    async fn kinesis(&self, operation: &str, body: Value) -> (u16, Value) {
        self.json_rpc("kinesis", "Kinesis_20131202", operation, body)
            .await
    }

    /// One `awsQuery` call to IAM that must succeed, answering the XML it reported.
    async fn iam(&self, action: &str, params: &[(&str, String)]) -> String {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{HOST}/"))
            .header("host", HOST)
            .header("content-type", "application/x-www-form-urlencoded")
            .header("authorization", authorization("iam"))
            .body(bytes::Bytes::from(body))
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let answered = String::from_utf8_lossy(response.body()).into_owned();
        assert_eq!(status, 200, "{action} must succeed, got {status} {answered}");
        answered
    }

    /// One path-style Amazon S3 request.
    async fn s3(&self, method: &str, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{HOST}{path}"))
            .header("host", HOST)
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::copy_from_slice(body))
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        (response.status().as_u16(), response.body().to_vec())
    }

    /// `PUT /<bucket>` — Amazon S3's `CreateBucket`, naming the Region this suite signs for.
    async fn create_bucket(&self, bucket: &str) {
        let payload = format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
        );
        let (status, body) = self.s3("PUT", &format!("/{bucket}"), payload.as_bytes()).await;
        assert_eq!(
            status,
            200,
            "create bucket {bucket}: got {status} {}",
            String::from_utf8_lossy(&body)
        );
    }

    /// Every key `bucket` holds, read through Amazon S3's own `ListObjectsV2`.
    async fn keys(&self, bucket: &str) -> Vec<String> {
        let (status, body) = self.s3("GET", &format!("/{bucket}?list-type=2"), b"").await;
        assert_eq!(
            status,
            200,
            "list {bucket}: got {status} {}",
            String::from_utf8_lossy(&body)
        );
        xml_texts(&body, "Key")
    }

    /// The bytes of one object, read through Amazon S3's own get.
    async fn object(&self, bucket: &str, key: &str) -> Vec<u8> {
        let (status, body) = self.s3("GET", &format!("/{bucket}/{key}"), b"").await;
        assert_eq!(
            status,
            200,
            "get {bucket}/{key}: got {status} {}",
            String::from_utf8_lossy(&body)
        );
        body
    }

    /// Create the Kinesis data stream `name` with one shard and answer the `StreamARN` it
    /// reports once it is `ACTIVE` — the value a client binds a source-fed Firehose stream to.
    async fn create_active_source(&self, name: &str) -> String {
        let (status, answered) = self
            .kinesis("CreateStream", json!({ "StreamName": name, "ShardCount": 1 }))
            .await;
        assert_eq!(status, 200, "create source {name}: got {status} {answered}");
        let deadline = Instant::now() + DEADLINE;
        loop {
            let (status, answered) = self
                .kinesis("DescribeStreamSummary", json!({ "StreamName": name }))
                .await;
            assert_eq!(status, 200, "describe source {name}: got {answered}");
            let summary = &answered["StreamDescriptionSummary"];
            if summary["StreamStatus"] == json!("ACTIVE") {
                return summary["StreamARN"]
                    .as_str()
                    .unwrap_or_else(|| panic!("the source reports its ARN, got {answered}"))
                    .to_string();
            }
            assert!(
                Instant::now() < deadline,
                "the source stream {name} must reach ACTIVE within {DEADLINE:?}, got {answered}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Create the role `name`, trusted by the Firehose service principal, carrying `grant`, and
    /// answer its ARN.
    async fn create_role(&self, name: &str, grant: &Grant) -> String {
        let trust = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": "firehose.amazonaws.com"},
                "Action": "sts:AssumeRole",
            }],
        })
        .to_string();
        self.iam(
            "CreateRole",
            &[
                ("RoleName", name.to_string()),
                ("AssumeRolePolicyDocument", trust),
            ],
        )
        .await;
        match grant {
            Grant::None => {}
            Grant::Inline(document) => {
                self.iam(
                    "PutRolePolicy",
                    &[
                        ("RoleName", name.to_string()),
                        ("PolicyName", format!("{name}-inline")),
                        ("PolicyDocument", document.to_string()),
                    ],
                )
                .await;
            }
            Grant::Attached(document) => {
                let created = self
                    .iam(
                        "CreatePolicy",
                        &[
                            ("PolicyName", format!("{name}-managed")),
                            ("PolicyDocument", document.to_string()),
                        ],
                    )
                    .await;
                let policy_arn = xml_texts(created.as_bytes(), "Arn")
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| panic!("CreatePolicy answers the policy ARN: {created}"));
                self.iam(
                    "AttachRolePolicy",
                    &[
                        ("RoleName", name.to_string()),
                        ("PolicyArn", policy_arn),
                    ],
                )
                .await;
            }
        }
        format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
    }

    /// `CreateDeliveryStream` for a `KinesisStreamAsSource` stream reading `source_arn` under
    /// `role_arn` and delivering to `bucket` under the same role.
    async fn create_source_fed_stream(
        &self,
        name: &str,
        source_arn: &str,
        role_arn: &str,
        bucket: &str,
    ) -> (u16, Value) {
        self.firehose(
            "CreateDeliveryStream",
            json!({
                "DeliveryStreamName": name,
                "DeliveryStreamType": KINESIS_STREAM_AS_SOURCE,
                "KinesisStreamSourceConfiguration": {
                    "KinesisStreamARN": source_arn,
                    "RoleARN": role_arn,
                },
                "S3DestinationConfiguration": {
                    "RoleARN": role_arn,
                    "BucketARN": bucket_arn(bucket),
                    "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
                },
            }),
        )
        .await
    }

    /// `DescribeDeliveryStream` of `name`, whatever it answers.
    async fn describe(&self, name: &str) -> (u16, Value) {
        self.firehose(
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": name }),
        )
        .await
    }

    /// Wait for the Firehose stream `name` to report `ACTIVE`, polling its own describe rather
    /// than waiting out the clock-owed span.
    async fn await_active(&self, case: &str, name: &str) -> Value {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let (status, answered) = self.describe(name).await;
            assert_eq!(
                status, 200,
                "case {case:?}: describe {name} must succeed, got {status} with {answered}"
            );
            let description = answered["DeliveryStreamDescription"].clone();
            if description["DeliveryStreamStatus"] == json!("ACTIVE") {
                return description;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {name} must reach ACTIVE within {DEADLINE:?}, got {answered}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Publish one record to the source stream `name`.
    async fn put_to_source(&self, name: &str, payload: &[u8]) {
        let (status, answered) = self
            .kinesis(
                "PutRecord",
                json!({
                    "StreamName": name,
                    "PartitionKey": "one",
                    "Data": aws_smithy_types::base64::encode(payload),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "publish to the source stream {name}: got {status} with {answered}"
        );
    }

    /// Wait until `bucket` holds an object carrying `payload`, polling the destination rather
    /// than waiting out a buffering window.
    async fn await_delivered(&self, case: &str, bucket: &str, payload: &[u8]) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let keys = self.keys(bucket).await;
            for key in &keys {
                let body = self.object(bucket, key).await;
                if holds(&body, payload) {
                    return;
                }
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: {bucket} must hold the published record within {DEADLINE:?}, \
                 got the objects {keys:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// `bucket` as the `BucketARN` a destination names it by.
fn bucket_arn(bucket: &str) -> String {
    format!("arn:aws:s3:::{bucket}")
}

/// Whether `haystack` carries `needle` anywhere in it.
fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

/// The text of every `<element>` of an XML document, read with an XML reader rather than by
/// slicing the body.
fn xml_texts(body: &[u8], element: &str) -> Vec<String> {
    let document = String::from_utf8_lossy(body).into_owned();
    let mut reader = Reader::from_str(&document);
    let mut found = Vec::new();
    let mut inside = false;
    let mut current = String::new();
    loop {
        match reader
            .read_event()
            .unwrap_or_else(|error| panic!("the body must be well-formed XML: {error}"))
        {
            Event::Start(start) => {
                inside = start.name().as_ref() == element.as_bytes();
                current.clear();
            }
            Event::Text(text) if inside => {
                current.push_str(&text.xml10_content().unwrap_or_default());
            }
            Event::End(end) => {
                if inside && end.name().as_ref() == element.as_bytes() {
                    found.push(current.clone());
                }
                inside = false;
                current.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    found
}

/// One statement of an identity-based policy document.
fn statement(effect: &str, actions: &[&str], resource: &str) -> Value {
    json!({ "Effect": effect, "Action": actions, "Resource": resource })
}

/// An identity-based policy document over `statements`.
fn document(statements: Vec<Value>) -> Value {
    json!({ "Version": "2012-10-17", "Statement": statements })
}

/// How the permissions a row's role carries are written down.
enum Grant {
    /// A role carrying no policy of its own at all.
    None,
    /// One inline policy on the role.
    Inline(Value),
    /// One managed policy, created and then ATTACHED to the role — the other way the same
    /// permissions reach it.
    Attached(Value),
}

/// One row of the grant-form table: how the source role's permissions are written, and the
/// call the create must refuse, or `None` where it must be accepted.
struct GrantRow {
    case: &'static str,
    /// The role the row creates, so each row's grant stands alone.
    role: &'static str,
    /// The Firehose stream the row asks for.
    stream: &'static str,
    /// Built from `(the source stream's ARN, the destination bucket's ARN)` — every one of
    /// them a value this run really minted.
    grant: fn(&str, &str) -> Grant,
    refused: Option<&'static str>,
}

/// The grant-form rows.
///
/// They differ along the FORM the permissions arrive in rather than along which calls a plain
/// `Allow` names: an action wildcard over a service namespace or over everything, a prefix
/// wildcard that covers the call the create itself makes and one that stops short of it, an
/// explicit `Deny` of a call after that one and an explicit `Deny` of that one, a resource
/// wildcard over every stream of the Region, and a grant carried by an attached managed policy
/// instead of an inline one — plus the two bare cases either side of them: no policy at all and
/// a managed policy about Amazon S3 alone.
///
/// What a row owes the create is decided by the ONE call the create makes on the source — the
/// stream's description ([`READ_ACTIONS[0]`](READ_ACTIONS)) — because the calls after it belong
/// to the RETRIEVAL, which puts its own question at each attempt and reports a refusal through
/// the stream's logging (`all/delivery_role_refusal.rs` walks that split).
fn grant_rows() -> Vec<GrantRow> {
    vec![
        GrantRow {
            case: "a role carrying no policy at all",
            role: "grant-form-none",
            stream: "grant-form-none",
            grant: |_source, _bucket| Grant::None,
            refused: Some(READ_ACTIONS[0]),
        },
        GrantRow {
            case: "an inline action wildcard over the whole Kinesis namespace",
            role: "grant-form-service-wildcard",
            stream: "grant-form-service-wildcard",
            grant: |source, _bucket| {
                Grant::Inline(document(vec![statement("Allow", &["kinesis:*"], source)]))
            },
            refused: None,
        },
        GrantRow {
            case: "an inline grant of every action on every resource",
            role: "grant-form-everything",
            stream: "grant-form-everything",
            grant: |_source, _bucket| {
                Grant::Inline(document(vec![statement("Allow", &["*"], "*")]))
            },
            refused: None,
        },
        GrantRow {
            case: "an inline prefix wildcard that does not reach the discovery call",
            role: "grant-form-get-prefix-wildcard",
            stream: "grant-form-get-prefix-wildcard",
            grant: |source, _bucket| {
                Grant::Inline(document(vec![statement("Allow", &["kinesis:Get*"], source)]))
            },
            refused: Some(READ_ACTIONS[0]),
        },
        GrantRow {
            case: "an inline prefix wildcard covering the discovery call the create makes",
            role: "grant-form-prefix-wildcard",
            stream: "grant-form-prefix-wildcard",
            grant: |source, _bucket| {
                Grant::Inline(document(vec![statement(
                    "Allow",
                    &["kinesis:Describe*"],
                    source,
                )]))
            },
            // The prefix covers the describe the create itself makes, so the create is
            // accepted; the iterator and the records read it does not cover belong to the
            // retrieval, which resolves them for itself at each attempt.
            refused: None,
        },
        GrantRow {
            case: "an inline grant of the read set with an explicit deny of the records read",
            role: "grant-form-deny-records",
            stream: "grant-form-deny-records",
            grant: |source, _bucket| {
                Grant::Inline(document(vec![
                    statement("Allow", &READ_ACTIONS, source),
                    statement("Deny", &[READ_ACTIONS[2]], source),
                ]))
            },
            // The deny is about a call of the retrieval, not about the one the create makes.
            refused: None,
        },
        GrantRow {
            case: "an inline grant of every Kinesis action with an explicit deny of the \
                   discovery call",
            role: "grant-form-deny-discovery",
            stream: "grant-form-deny-discovery",
            grant: |source, _bucket| {
                Grant::Inline(document(vec![
                    statement("Allow", &["kinesis:*"], "*"),
                    statement("Deny", &[READ_ACTIONS[0]], source),
                ]))
            },
            refused: Some(READ_ACTIONS[0]),
        },
        GrantRow {
            case: "an inline grant of the read set on every stream of the Region",
            role: "grant-form-region-wildcard",
            stream: "grant-form-region-wildcard",
            grant: |_source, _bucket| {
                Grant::Inline(document(vec![statement(
                    "Allow",
                    &READ_ACTIONS,
                    &format!(
                        "arn:aws:kinesis:{REGION}:{}:stream/*",
                        engine::emulator_account_id()
                    ),
                )]))
            },
            refused: None,
        },
        GrantRow {
            case: "the read set carried by an attached managed policy",
            role: "grant-form-attached-read-set",
            stream: "grant-form-attached-read-set",
            grant: |source, _bucket| {
                Grant::Attached(document(vec![statement("Allow", &READ_ACTIONS, source)]))
            },
            refused: None,
        },
        GrantRow {
            case: "an attached managed policy granting only the destination's Amazon S3 write",
            role: "grant-form-attached-s3-only",
            stream: "grant-form-attached-s3-only",
            grant: |_source, bucket| {
                Grant::Attached(document(vec![statement(
                    "Allow",
                    &[S3_WRITE],
                    &format!("{bucket}/*"),
                )]))
            },
            refused: Some(READ_ACTIONS[0]),
        },
    ]
}

/// The bucket the grant-form rows deliver to.
const GRANT_FORM_BUCKET: &str = "firehose-source-grant-forms";

/// The source stream the grant-form rows read.
const GRANT_FORM_SOURCE: &str = "source-grant-forms";

/// RULE: a `KinesisStreamAsSource` create resolves the call it MAKES on the configured
/// `KinesisStreamARN` — the stream's description — under the configured `RoleARN` against IAM's
/// evaluation of the policies in force on that role, however the grant is written: a role whose
/// permissions withhold that call is refused with the sentence naming the call, the role and the
/// stream, and nothing is registered, while a role that may make it is accepted and reads back
/// the source it configured, whatever the role may do about the calls the retrieval makes later.
#[tokio::test]
async fn the_source_role_is_read_as_iam_evaluates_the_policies_in_force_on_it() {
    let aws = Aws::new();
    aws.create_bucket(GRANT_FORM_BUCKET).await;
    let source_arn = aws.create_active_source(GRANT_FORM_SOURCE).await;
    let bucket = bucket_arn(GRANT_FORM_BUCKET);

    for row in grant_rows() {
        let case = row.case;
        let grant = (row.grant)(&source_arn, &bucket);
        let role_arn = aws.create_role(row.role, &grant).await;

        let (status, answered) = aws
            .create_source_fed_stream(row.stream, &source_arn, &role_arn, GRANT_FORM_BUCKET)
            .await;
        // Whatever the create answered, what the account HOLDS under that name is read back
        // through the service's own describe.
        let (described_status, described) = aws.describe(row.stream).await;

        match row.refused {
            Some(action) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected HTTP 400, got {status} with {answered}"
                );
                let code = error_code(&answered);
                assert_eq!(
                    code, INVALID_ARGUMENT,
                    "case {case:?}: expected {INVALID_ARGUMENT}, got {code} with {answered}"
                );
                let expected = refusal_message(&role_arn, action, &source_arn);
                let message = error_message(&answered);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
                let code = error_code(&described);
                assert_eq!(
                    code, NOT_FOUND,
                    "case {case:?}: expected no stream under {:?}, got {described_status} with \
                     {described}",
                    row.stream
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected HTTP 200, got {status} with {answered}"
                );
                assert_eq!(
                    described_status, 200,
                    "case {case:?}: expected the created stream to be described, got \
                     {described_status} with {described}"
                );
                let source = at(
                    &described,
                    "DeliveryStreamDescription/Source/KinesisStreamSourceDescription",
                );
                assert_eq!(
                    source["KinesisStreamARN"].as_str(),
                    Some(source_arn.as_str()),
                    "case {case:?}: expected the configured source stream, got {source}"
                );
                assert_eq!(
                    source["RoleARN"].as_str(),
                    Some(role_arn.as_str()),
                    "case {case:?}: expected the configured source role, got {source}"
                );
            }
        }
    }
}

/// The sentence a create refused for its source read carries: the role, the call its
/// permissions withhold and the stream the call was to be made on — fixed text around three
/// values the request itself carried, built here rather than taken from the crate under test.
fn refusal_message(role_arn: &str, action: &str, source_arn: &str) -> String {
    format!("Role {role_arn} is not authorized to perform: {action} on resource {source_arn}.")
}

/// The source stream both halves of the sibling case read.
const SIBLING_SOURCE: &str = "source-sibling-control";

/// The bucket the refused create named, which must stay empty.
const WITHHELD_BUCKET: &str = "firehose-source-sibling-withheld";

/// The bucket the accepted sibling delivers to.
const ALLOWED_BUCKET: &str = "firehose-source-sibling-allowed";

/// RULE: over ONE Kinesis data stream, the create whose source role withholds the retrieval's
/// calls is refused and leaves no stream and an empty destination, while the sibling create
/// whose role allows them is accepted, reaches `ACTIVE` and delivers what the source holds — so
/// a refusal costs the caller nothing but the stream it asked for.
#[tokio::test]
async fn the_refused_create_leaves_nothing_while_its_permissioned_sibling_delivers() {
    let case = "two creates over one source stream";
    let aws = Aws::new();
    aws.create_bucket(WITHHELD_BUCKET).await;
    aws.create_bucket(ALLOWED_BUCKET).await;
    let source_arn = aws.create_active_source(SIBLING_SOURCE).await;

    // The role that may write the destination and read nothing of the source.
    let withheld = aws
        .create_role(
            "sibling-withheld",
            &Grant::Inline(document(vec![statement(
                "Allow",
                &[S3_WRITE],
                &format!("{}/*", bucket_arn(WITHHELD_BUCKET)),
            )])),
        )
        .await;
    // And the role that may do both, which is what a working source-fed stream is set up with.
    let allowed = aws
        .create_role(
            "sibling-allowed",
            &Grant::Inline(document(vec![
                statement("Allow", &READ_ACTIONS, &source_arn),
                statement(
                    "Allow",
                    &[S3_WRITE],
                    &format!("{}/*", bucket_arn(ALLOWED_BUCKET)),
                ),
            ])),
        )
        .await;

    let (status, answered) = aws
        .create_source_fed_stream("sibling-withheld", &source_arn, &withheld, WITHHELD_BUCKET)
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected the under-permissioned create to be refused with HTTP 400, \
         got {status} with {answered}"
    );
    let code = error_code(&answered);
    assert_eq!(
        code, INVALID_ARGUMENT,
        "case {case:?}: expected {INVALID_ARGUMENT}, got {code} with {answered}"
    );
    let expected = refusal_message(&withheld, READ_ACTIONS[0], &source_arn);
    let message = error_message(&answered);
    assert_eq!(
        message, expected,
        "case {case:?}: expected {expected:?}, got {message:?}"
    );

    let (status, answered) = aws
        .create_source_fed_stream("sibling-allowed", &source_arn, &allowed, ALLOWED_BUCKET)
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the permissioned sibling to be accepted, got {status} with \
         {answered}"
    );
    let description = aws.await_active(case, "sibling-allowed").await;
    let source = at(&description, "Source/KinesisStreamSourceDescription");
    assert_eq!(
        source["KinesisStreamARN"].as_str(),
        Some(source_arn.as_str()),
        "case {case:?}: expected the sibling to read the same source stream, got {source}"
    );

    let payload = b"sibling-control-record";
    aws.put_to_source(SIBLING_SOURCE, payload).await;
    aws.await_delivered(case, ALLOWED_BUCKET, payload).await;

    // The refused name holds nothing, so there is no stream to deliver anything, and its
    // destination stays empty however long the sibling's own delivery took.
    let (described_status, described) = aws.describe("sibling-withheld").await;
    let code = error_code(&described);
    assert_eq!(
        code, NOT_FOUND,
        "case {case:?}: expected no stream under the refused name, got {described_status} with \
         {described}"
    );
    let withheld_keys = aws.keys(WITHHELD_BUCKET).await;
    assert!(
        withheld_keys.is_empty(),
        "case {case:?}: expected the refused create's destination to stay empty, got \
         {withheld_keys:?}"
    );
}

/// The source stream both halves of the retrieval-boundary case read.
const BOUNDARY_SOURCE: &str = "source-retrieval-boundary";

/// The destination of the stream whose role stops short of the records read.
const BOUNDARY_WITHHELD_BUCKET: &str = "firehose-retrieval-withheld";

/// The destination of the stream whose role carries the whole read set.
const BOUNDARY_ALLOWED_BUCKET: &str = "firehose-retrieval-allowed";

/// RULE: the calls the create does NOT make are resolved by the retrieval that makes them, so a
/// role allowing the create's own call and stopping short of the records read configures a
/// stream that IS created and reaches `ACTIVE`, whose retrieval then takes nothing — while its
/// sibling over the SAME source stream, under a role carrying the whole read set, delivers the
/// record published to it.
///
/// This is the other side of the table above: it pins that a create-time acceptance is not a
/// statement that the retrieval is permitted, and that the permission the retrieval needs is
/// read where that call is made.
#[tokio::test]
async fn a_grant_short_of_the_records_read_creates_a_stream_whose_retrieval_takes_nothing() {
    let case = "a role allowing the create's own call and not the records read";
    let aws = Aws::new();
    aws.create_bucket(BOUNDARY_WITHHELD_BUCKET).await;
    aws.create_bucket(BOUNDARY_ALLOWED_BUCKET).await;
    let source_arn = aws.create_active_source(BOUNDARY_SOURCE).await;

    // The role allowing the stream's description and the position taken in its shards, and not
    // the read of the records.
    let withheld = aws
        .create_role(
            "retrieval-withheld",
            &Grant::Inline(document(vec![
                statement("Allow", &READ_ACTIONS[..2], &source_arn),
                statement(
                    "Allow",
                    &[S3_WRITE],
                    &format!("{}/*", bucket_arn(BOUNDARY_WITHHELD_BUCKET)),
                ),
            ])),
        )
        .await;
    // And the role carrying the whole read set, which is what a working retrieval needs.
    let allowed = aws
        .create_role(
            "retrieval-allowed",
            &Grant::Inline(document(vec![
                statement("Allow", &READ_ACTIONS, &source_arn),
                statement(
                    "Allow",
                    &[S3_WRITE],
                    &format!("{}/*", bucket_arn(BOUNDARY_ALLOWED_BUCKET)),
                ),
            ])),
        )
        .await;

    for (name, role, bucket) in [
        ("retrieval-withheld", &withheld, BOUNDARY_WITHHELD_BUCKET),
        ("retrieval-allowed", &allowed, BOUNDARY_ALLOWED_BUCKET),
    ] {
        let (status, answered) = aws
            .create_source_fed_stream(name, &source_arn, role, bucket)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {name} to be created, got {status} with {answered}"
        );
        let description = aws.await_active(case, name).await;
        let source = at(&description, "Source/KinesisStreamSourceDescription");
        assert_eq!(
            source["KinesisStreamARN"].as_str(),
            Some(source_arn.as_str()),
            "case {case:?}: expected {name} to read the configured source, got {source}"
        );
    }

    let payload = b"retrieval-boundary-record";
    aws.put_to_source(BOUNDARY_SOURCE, payload).await;
    // The sibling carrying the whole read set retrieves the record and delivers it, which is
    // what bounds the other half: by the time that object is there, the stream whose role stops
    // short of the records read has had the same chances to retrieve the same record.
    aws.await_delivered(case, BOUNDARY_ALLOWED_BUCKET, payload)
        .await;

    let withheld_keys = aws.keys(BOUNDARY_WITHHELD_BUCKET).await;
    assert!(
        withheld_keys.is_empty(),
        "case {case:?}: expected the destination of the stream whose role withholds {} to stay \
         empty, got {withheld_keys:?}",
        READ_ACTIONS[2]
    );
}
