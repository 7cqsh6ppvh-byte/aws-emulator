// SPDX-License-Identifier: CC0-1.0

//! What a RETRIEVAL from a stream's Kinesis source that the source role may not make delivers,
//! and what it reports.
//!
//! The rule under test: a Firehose stream fed by a Kinesis data stream RETRIEVES its records
//! under the role its source configuration names ("the ARN of the role that provides access to
//! the source Kinesis data stream" — `KinesisStreamSourceConfiguration$RoleARN`), so every
//! attempt is authorized against the permissions in force on that role at that moment. An
//! attempt the role may not make takes nothing out of the source — the destination receives
//! none of those records — and, because no client call is made for a source-fed stream at all,
//! it is reported through the one channel the destination opens for it: ONE event in the
//! `LogGroupName`/`LogStreamName` the destination's `CloudWatchLoggingOptions` name, carrying
//! `errorCode` `Kinesis.AccessDenied` and a message naming the withheld call, the source stream
//! and the role. The permissions are re-read at each attempt, so a grant added IN PLACE — same
//! role, same stream, nothing recreated — makes the next attempt deliver.
//!
//! The rows span what the rule generalises over: WHICH of the retrieval's calls the role
//! withholds (the records read, the shard iterator), HOW the permissions withhold it (an
//! `Allow` that stops short of it, a grant scoped to another stream, an explicit `Deny` beside
//! a grant of everything), and the row either side of them — the role that allows the whole
//! read set, which retrieves and reports nothing.
//!
//! Five services are mounted on ONE shared engine, exactly as the router mounts them: the roles
//! and their policies are IAM's and the decision is IAM's, the source stream and the records
//! published to it are Kinesis Data Streams', the destination objects are Amazon S3's, and the
//! reports are read back through CloudWatch Logs' own `GetLogEvents`.
//!
//! Nothing here waits for a fixed time: each beat polls for the condition it needs until a
//! generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::delivery_stream_lifecycle::REGION;
use crate::destination_delivery_errors::{authorization, form_encode};

/// The endpoint every request here reaches the emulator on.
const HOST: &str = "127.0.0.1:9297";

/// The `DeliveryStreamType` of a stream fed by a Kinesis data stream.
const KINESIS_STREAM_AS_SOURCE: &str = "KinesisStreamAsSource";

/// How long a status change, a delivery or a report is waited for before a row fails: far
/// longer than the emulator's own spans, so a loaded machine does not fail a row the clock
/// would have served.
const DEADLINE: Duration = Duration::from_secs(30);

/// How often a status, a listing or a log stream is read while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The bucket every row's destination delivers into.
const BUCKET: &str = "firehose-source-read-refusal";

/// Another Kinesis data stream, so a row can grant the read set on a stream that is NOT the one
/// it configures as its source.
const OTHER_SOURCE: &str = "source-read-refusal-other";

/// The Kinesis data stream every row configures as its source.
const SOURCE: &str = "source-read-refusal";

/// The log group every row's `CloudWatchLoggingOptions` name.
const LOG_GROUP: &str = "/aws/kinesisfirehose/source-read-refusal";

/// The `errorCode` a retrieval the source role may not make is reported under.
const SOURCE_ACCESS_DENIED: &str = "Kinesis.AccessDenied";

/// The Kinesis Data Streams calls a retrieval from a source stream is made of, in the order the
/// retrieval makes them: the read-only set access to a data stream is stated with (the
/// `KinesisStreamReadPolicy` of the CloudFormation SAM policy templates). The create makes only
/// the first of them, so a row withholding one of the two after it is created and reports.
const READ_ACTIONS: [&str; 3] = [
    "kinesis:DescribeStream",
    "kinesis:GetShardIterator",
    "kinesis:GetRecords",
];

/// The Amazon S3 calls a destination's own write is made of, which every row's role allows so
/// that nothing but the SOURCE read is in question.
const S3_ACTIONS: [&str; 2] = ["s3:PutObject", "s3:GetBucketLocation"];

/// The record every row's source holds once the streams are serving.
const FIRST_RECORD: &[u8] = b"source-read-first\n";

/// The record published once the withheld permission has been granted in place.
const AFTER_GRANT: &[u8] = b"source-read-after-grant\n";

/// Firehose, Kinesis Data Streams, Amazon S3, IAM and CloudWatch Logs on one shared engine.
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
        // What the source role may do is IAM's answer, so IAM holds these roles and their
        // policies and answers the question each retrieval puts to it.
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        // The source is a Kinesis data stream, created and published to through that service's
        // own wire.
        router.register_service(
            service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        // The destination is an Amazon S3 location, read back through that service's own
        // listing.
        router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
            Arc::clone(&engine),
        ));
        // The reports are CloudWatch Logs': the stream's logging writes them there and this
        // suite reads them back through that service's own reader.
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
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

    /// One CloudWatch Logs operation.
    async fn logs(&self, operation: &str, body: Value) -> (u16, Value) {
        self.json_rpc("logs", "Logs_20140328", operation, body).await
    }

    /// One `awsQuery` call to IAM that must succeed.
    async fn iam(&self, action: &str, params: &[(&str, String)]) {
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
        assert_eq!(
            status,
            200,
            "{action} must succeed, got {status} with {}",
            String::from_utf8_lossy(response.body())
        );
    }

    /// `PUT /<bucket>` — Amazon S3's `CreateBucket`, naming the Region this suite signs for.
    async fn create_bucket(&self, bucket: &str) {
        let payload = format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
        );
        let request = http::Request::builder()
            .method("PUT")
            .uri(format!("https://{HOST}/{bucket}"))
            .header("host", HOST)
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::from(payload))
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "create bucket {bucket}: got {}",
            String::from_utf8_lossy(response.body())
        );
    }

    /// Every key the destination bucket holds under `prefix`, read through Amazon S3's own
    /// `ListObjectsV2`.
    async fn keys_under(&self, prefix: &str) -> Vec<String> {
        let request = http::Request::builder()
            .method("GET")
            .uri(format!(
                "https://{HOST}/{BUCKET}?list-type=2&prefix={prefix}"
            ))
            .header("host", HOST)
            .header("authorization", authorization("s3"))
            .body(bytes::Bytes::new())
            .expect("the request builds");
        let response = self.router.dispatch(request).await;
        let body = String::from_utf8_lossy(response.body()).into_owned();
        assert_eq!(
            response.status().as_u16(),
            200,
            "list {BUCKET} under {prefix}: got {body}"
        );
        body.split("<Key>")
            .skip(1)
            .filter_map(|tail| tail.split_once("</Key>"))
            .map(|(key, _)| key.to_string())
            .collect()
    }

    /// The bytes of every object the destination holds under `prefix`.
    async fn objects_under(&self, prefix: &str) -> Vec<Vec<u8>> {
        let mut bodies = Vec::new();
        for key in self.keys_under(prefix).await {
            let request = http::Request::builder()
                .method("GET")
                .uri(format!("https://{HOST}/{BUCKET}/{key}"))
                .header("host", HOST)
                .header("authorization", authorization("s3"))
                .body(bytes::Bytes::new())
                .expect("the request builds");
            let response = self.router.dispatch(request).await;
            assert_eq!(
                response.status().as_u16(),
                200,
                "get {BUCKET}/{key}: got {}",
                String::from_utf8_lossy(response.body())
            );
            bodies.push(response.body().to_vec());
        }
        bodies
    }

    /// Whether the destination holds an object under `prefix` carrying `payload`.
    async fn delivered_under(&self, prefix: &str, payload: &[u8]) -> bool {
        self.objects_under(prefix)
            .await
            .iter()
            .any(|body| holds(body, payload))
    }

    /// Every event document the log stream `log_stream` of [`LOG_GROUP`] carries that names an
    /// `errorCode`, read back through CloudWatch Logs' own reader.
    async fn reported_events(&self, log_stream: &str) -> Vec<Value> {
        let (status, answered) = self
            .logs(
                "GetLogEvents",
                json!({
                    "logGroupName": LOG_GROUP,
                    "logStreamName": log_stream,
                    "startFromHead": true,
                }),
            )
            .await;
        if status != 200 {
            return Vec::new();
        }
        answered["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|event| event["message"].as_str())
            .filter_map(|message| serde_json::from_str::<Value>(message).ok())
            .filter(|document| document.get("errorCode").is_some())
            .collect()
    }

    /// Create the Kinesis data stream `name` with one shard and answer the `StreamARN` it
    /// reports once it is serving.
    async fn create_source(&self, name: &str) -> String {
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
                "the source {name} must reach ACTIVE within {DEADLINE:?}, got {answered}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Create the role `name`, trusted by the Firehose service principal and carrying
    /// `document` as its one inline policy, and answer its ARN.
    async fn create_role(&self, name: &str, document: &Value) -> String {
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
        self.put_role_policy(name, document).await;
        format!(
            "arn:aws:iam::{}:role/{name}",
            engine::emulator_account_id()
        )
    }

    /// `PutRolePolicy` of the one inline policy the role `name` carries — how a row's grant is
    /// written, and how it is changed IN PLACE once the stream exists.
    async fn put_role_policy(&self, name: &str, document: &Value) {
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

    /// `CreateDeliveryStream` of a `KinesisStreamAsSource` stream reading `source_arn` under
    /// `role_arn`, delivering under `prefix` and reporting into `log_stream`.
    async fn create_source_fed_stream(
        &self,
        name: &str,
        source_arn: &str,
        role_arn: &str,
        prefix: &str,
        log_stream: &str,
    ) {
        let (status, answered) = self
            .firehose(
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
                        "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
                        "Prefix": prefix,
                        "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
                        "CloudWatchLoggingOptions": {
                            "Enabled": true,
                            "LogGroupName": LOG_GROUP,
                            "LogStreamName": log_stream,
                        },
                    },
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "create {name}: expected HTTP 200, got {status} with {answered}"
        );
    }

    /// Wait for the Firehose stream `name` to report `ACTIVE`, polling its own describe rather
    /// than waiting out the clock-owed span.
    async fn await_active(&self, name: &str) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let (status, answered) = self
                .firehose(
                    "DescribeDeliveryStream",
                    json!({ "DeliveryStreamName": name }),
                )
                .await;
            assert_eq!(status, 200, "describe {name}: got {status} with {answered}");
            if answered["DeliveryStreamDescription"]["DeliveryStreamStatus"] == json!("ACTIVE") {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{name} must reach ACTIVE within {DEADLINE:?}, got {answered}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Publish one record to the source stream.
    async fn put_to_source(&self, payload: &[u8]) {
        let (status, answered) = self
            .kinesis(
                "PutRecord",
                json!({
                    "StreamName": SOURCE,
                    "PartitionKey": "one",
                    "Data": aws_smithy_types::base64::encode(payload),
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "publish to the source: got {status} with {answered}"
        );
    }
}

/// Whether `haystack` carries `needle` anywhere in it.
fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// One statement of an identity-based policy document.
fn statement(effect: &str, actions: &[&str], resource: &str) -> Value {
    json!({ "Effect": effect, "Action": actions, "Resource": resource })
}

/// An identity-based policy document over `statements`, with the destination's own Amazon S3
/// writes always granted so that nothing but the source read is in question.
fn document(statements: Vec<Value>) -> Value {
    let mut all = vec![statement(
        "Allow",
        &S3_ACTIONS,
        &format!("arn:aws:s3:::{BUCKET}/*"),
    )];
    all.extend(statements);
    json!({ "Version": "2012-10-17", "Statement": all })
}

/// The grant a role allowing the WHOLE retrieval carries — what every row's repaired policy is.
fn whole_read_set(source_arn: &str) -> Value {
    document(vec![statement("Allow", &READ_ACTIONS, source_arn)])
}

/// One row: how the source role's permissions stand against the retrieval, and the call a
/// report must name — `None` where the retrieval may be made.
struct Row {
    case: &'static str,
    /// The role the row creates, so each row's grant stands alone.
    role: &'static str,
    /// The Firehose stream the row creates.
    stream: &'static str,
    /// The destination prefix the row's records would be delivered under.
    prefix: &'static str,
    /// The log stream the row's `CloudWatchLoggingOptions` name.
    log_stream: &'static str,
    /// Built from `(the configured source's ARN, the other stream's ARN)` — both values this
    /// run really minted.
    grant: fn(&str, &str) -> Value,
    /// The call the report must name, or `None` where the row must deliver.
    withheld: Option<&'static str>,
}

/// The rows.
///
/// They differ along WHICH of the retrieval's calls the permissions withhold and HOW they
/// withhold it: an `Allow` that stops one call short of the records read, one that stops two
/// short, the whole read set granted on ANOTHER stream, and an explicit `Deny` of the records
/// read beside a grant of everything. The last row is the control: the whole read set on the
/// configured stream, which retrieves and reports nothing.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an allow of every call before the records read",
            role: "source-read-no-get-records",
            stream: "source-read-no-get-records",
            prefix: "no-get-records/",
            log_stream: "NoGetRecords",
            grant: |source, _other| document(vec![statement("Allow", &READ_ACTIONS[..2], source)]),
            withheld: Some(READ_ACTIONS[2]),
        },
        Row {
            case: "an allow of the discovery call alone",
            role: "source-read-no-iterator",
            stream: "source-read-no-iterator",
            prefix: "no-iterator/",
            log_stream: "NoIterator",
            grant: |source, _other| document(vec![statement("Allow", &READ_ACTIONS[..1], source)]),
            withheld: Some(READ_ACTIONS[1]),
        },
        Row {
            case: "the whole read set granted on another stream",
            role: "source-read-other-stream",
            stream: "source-read-other-stream",
            prefix: "other-stream/",
            log_stream: "OtherStream",
            grant: |source, other| {
                document(vec![
                    statement("Allow", &READ_ACTIONS[..1], source),
                    statement("Allow", &READ_ACTIONS, other),
                ])
            },
            withheld: Some(READ_ACTIONS[1]),
        },
        Row {
            case: "an explicit deny of the records read beside a grant of everything",
            role: "source-read-denied-records",
            stream: "source-read-denied-records",
            prefix: "denied-records/",
            log_stream: "DeniedRecords",
            grant: |_source, _other| {
                document(vec![
                    statement("Allow", &["*"], "*"),
                    statement("Deny", &READ_ACTIONS[2..], "*"),
                ])
            },
            withheld: Some(READ_ACTIONS[2]),
        },
        Row {
            case: "the whole read set granted on the configured stream",
            role: "source-read-whole-set",
            stream: "source-read-whole-set",
            prefix: "whole-set/",
            log_stream: "WholeSet",
            grant: |source, _other| whole_read_set(source),
            withheld: None,
        },
    ]
}

/// Poll `condition` until it holds, failing the case named by `case` and `what` once
/// [`DEADLINE`] has passed.
async fn wait_until<Condition, Fut>(case: &str, what: &str, mut condition: Condition)
where
    Condition: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + DEADLINE;
    loop {
        if condition().await {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {what} within {DEADLINE:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a retrieval from a stream's Kinesis source is authorized against the permissions in
/// force on the role the source configuration names at the moment of the attempt; one the role
/// may not make delivers none of the source's records and is reported as ONE event carrying
/// `errorCode` `Kinesis.AccessDenied`, naming the withheld call, the source stream and the
/// role, in the log group and stream the destination's `CloudWatchLoggingOptions` name.
#[tokio::test]
async fn a_retrieval_the_source_role_may_not_make_delivers_nothing_and_reports_the_denied_read() {
    let aws = Aws::new();
    aws.create_bucket(BUCKET).await;
    let source_arn = aws.create_source(SOURCE).await;
    let other_arn = aws.create_source(OTHER_SOURCE).await;

    let rows = rows();
    let mut role_arns = Vec::with_capacity(rows.len());
    for row in &rows {
        let grant = (row.grant)(&source_arn, &other_arn);
        let role_arn = aws.create_role(row.role, &grant).await;
        aws.create_source_fed_stream(
            row.stream,
            &source_arn,
            &role_arn,
            row.prefix,
            row.log_stream,
        )
        .await;
        role_arns.push(role_arn);
    }
    // Every stream is serving before anything is published, so the record is inside each
    // stream's own retrieval window rather than before it.
    for row in &rows {
        aws.await_active(row.stream).await;
    }
    aws.put_to_source(FIRST_RECORD).await;

    for (row, role_arn) in rows.iter().zip(&role_arns) {
        let case = row.case;
        match row.withheld {
            Some(action) => {
                wait_until(case, "the denied read must be reported", || async {
                    !aws.reported_events(row.log_stream).await.is_empty()
                })
                .await;
                let events = aws.reported_events(row.log_stream).await;
                for event in &events {
                    let code = event["errorCode"].as_str().unwrap_or_default();
                    assert_eq!(
                        code, SOURCE_ACCESS_DENIED,
                        "case {case:?}: expected the reported errorCode \
                         {SOURCE_ACCESS_DENIED:?}, got {code:?} in {event}"
                    );
                    let message = event["message"].as_str().unwrap_or_default();
                    for named in [action, source_arn.as_str(), role_arn.as_str()] {
                        assert!(
                            message.contains(named),
                            "case {case:?}: expected the message to name {named:?}, got \
                             {message:?}"
                        );
                    }
                }
                // The read took nothing out of the source, so the destination holds none of
                // its records — asserted once the refusal has been reported rather than after
                // a wait, so the window is the one the report closes.
                let delivered = aws.delivered_under(row.prefix, FIRST_RECORD).await;
                assert!(
                    !delivered,
                    "case {case:?}: a record the role may not read reaches no object under \
                     {:?}, got the keys {:?}",
                    row.prefix,
                    aws.keys_under(row.prefix).await
                );
            }
            None => {
                wait_until(case, "the published record must be delivered", || async {
                    aws.delivered_under(row.prefix, FIRST_RECORD).await
                })
                .await;
                let events = aws.reported_events(row.log_stream).await;
                assert!(
                    events.is_empty(),
                    "case {case:?}: a retrieval the role may make reports no error, got \
                     {events:?}"
                );
            }
        }
    }
}

/// RULE: the permissions are re-read at every attempt, so granting the withheld call IN PLACE —
/// the same role, the same stream, nothing recreated — makes the next retrieval deliver.
#[tokio::test]
async fn a_grant_added_in_place_restores_the_retrieval_without_recreating_the_stream() {
    let case = "the records read granted in place";
    let aws = Aws::new();
    aws.create_bucket(BUCKET).await;
    let source_arn = aws.create_source(SOURCE).await;

    // The role allows every call of the retrieval EXCEPT the records read, so the stream is
    // created and reports the refusal instead of delivering.
    let role = "source-read-granted-in-place";
    let withholding = document(vec![statement("Allow", &READ_ACTIONS[..2], &source_arn)]);
    let role_arn = aws.create_role(role, &withholding).await;
    let stream = "source-read-granted-in-place";
    let prefix = "granted-in-place/";
    let log_stream = "GrantedInPlace";
    aws.create_source_fed_stream(stream, &source_arn, &role_arn, prefix, log_stream)
        .await;
    aws.await_active(stream).await;

    aws.put_to_source(FIRST_RECORD).await;
    wait_until(case, "the denied read must be reported", || async {
        !aws.reported_events(log_stream).await.is_empty()
    })
    .await;

    // The permission is granted in place: the same role under the same name, the same stream,
    // and no Firehose call at all.
    aws.put_role_policy(role, &whole_read_set(&source_arn)).await;
    aws.put_to_source(AFTER_GRANT).await;
    wait_until(
        case,
        "the record published after the grant must be delivered",
        || async { aws.delivered_under(prefix, AFTER_GRANT).await },
    )
    .await;
}
