// SPDX-License-Identifier: CC0-1.0

//! A Kinesis-sourced Firehose stream's retrieval, authorized as the role its source names, on
//! the ASSEMBLED emulator with request authentication ON.
//!
//! The rule under test: **a Firehose stream fed by a Kinesis data stream retrieves its records
//! under the role its source configuration names ("the ARN of the role that provides access to
//! the source Kinesis data stream" — `KinesisStreamSourceConfiguration$RoleARN`), so each
//! attempt is authorized against the permissions in force on that role at that moment; an
//! attempt the role may not make delivers none of the source's records and is reported as ONE
//! event carrying `errorCode` `Kinesis.AccessDenied` in the log group and log stream the
//! destination's `CloudWatchLoggingOptions` name, and a grant added in place makes the next
//! attempt deliver.**
//!
//! What only this suite reaches is the whole-router, authentication-ON axis: the retrieval's
//! authorization question is put to IAM over the emulator's own in-process callback from a task
//! that outlives the request which created the stream, and on the served emulator that call is
//! SIGNED and VERIFIED like any other. The service crate's own
//! `kinesis_source_read_refusal.rs` tables the same rule with authentication off.
//!
//! Assembling the router costs stack, so it runs on an explicitly sized thread for the same
//! reason `boot_serve.rs` does.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_emulator_router::{build_router, InMemoryEngine};
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The XML namespace Amazon S3's own model declares, which a client's payload carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The destination bucket.
const BUCKET: &str = "xsvc-firehose-source-refusal";

/// The source Kinesis data stream both streams below read.
const SOURCE: &str = "xsvc-firehose-source-refusal";

/// The log group both destinations report into.
const LOG_GROUP: &str = "/aws/kinesisfirehose/xsvc-firehose-source-refusal";

/// The `errorCode` a source read the stream's role may not make is reported under.
const REFUSED_ERROR_CODE: &str = "Kinesis.AccessDenied";

/// The three Kinesis Data Streams calls the retrieval is made of, in the order it makes them.
const READ_ACTIONS: [&str; 3] = [
    "kinesis:DescribeStream",
    "kinesis:GetShardIterator",
    "kinesis:GetRecords",
];

/// How long a status, a delivery or a report is waited for: far longer than the emulator's own
/// spans, so a loaded host delays a case instead of failing it.
const DEADLINE: Duration = Duration::from_secs(60);

/// How often a status, a listing or a log stream is read while waiting.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The record published while one role is short of the records read.
const FIRST_RECORD: &str = "source-refusal-first";

/// The record published once that grant is in place.
const AFTER_GRANT: &str = "source-refusal-after-grant";

/// What one call answered.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for one that is not.
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// The emulator this suite drives, and the credential every call it makes is signed with.
struct Emulator {
    router: MultiServiceRouter,
    key_id: String,
    secret: String,
}

impl Emulator {
    /// The whole emulator over one engine, serving as it serves traffic — with request
    /// authentication ON, so every call below, and every call the retrieval itself makes over
    /// the in-process callback, is verified.
    fn start() -> Self {
        let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
        let mut router = build_router(engine);
        router.set_request_authentication(true);
        let published = ::emulator_server::SigV4Authenticator::minted_credentials()
            .expect("turning authentication on publishes this process's keys");
        Self {
            router,
            key_id: published.access_key_id.clone(),
            secret: published.secret_access_key.clone(),
        }
    }

    /// Sign `request` for `signing_name` in [`REGION`], in the `Authorization` header an SDK
    /// request carries.
    fn signed(
        &self,
        mut request: http::Request<Vec<u8>>,
        signing_name: &str,
    ) -> http::Request<Vec<u8>> {
        let identity = Credentials::new(&self.key_id, &self.secret, None, None, "test").into();
        let params = SigningParams::builder()
            .identity(&identity)
            .region(REGION)
            .name(signing_name)
            .time(SystemTime::now())
            .settings(SigningSettings::default())
            .build()
            .expect("the signing parameters are complete")
            .into();
        let (method, uri) = (request.method().to_string(), request.uri().to_string());
        let headers: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value.to_str().expect("a text header").to_string(),
                )
            })
            .collect();
        let signable = SignableRequest::new(
            &method,
            &uri,
            headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str())),
            SignableBody::Bytes(request.body()),
        )
        .expect("the request is signable");
        let (instructions, _) = sign(signable, &params)
            .expect("the request signs")
            .into_parts();
        instructions.apply_to_request_http1x(&mut request);
        request
    }

    /// Dispatch one signed request as it arrives on the wire.
    async fn send(
        &self,
        method: &str,
        host: &str,
        signing: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Answer {
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host);
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let built = builder
            .body(body.as_bytes().to_vec())
            .expect("a well-formed request");
        let (parts, payload) = self.signed(built, signing).into_parts();
        let response = self
            .router
            .dispatch(http::Request::from_parts(
                parts,
                bytes::Bytes::from(payload),
            ))
            .await;
        Answer {
            status: response.status().as_u16(),
            body: String::from_utf8_lossy(response.body()).into_owned(),
        }
    }

    /// One Amazon S3 REST call, path-style as the emulator serves it.
    async fn s3(&self, method: &str, path: &str, body: &str) -> Answer {
        let host = format!("s3.{REGION}.amazonaws.com");
        self.send(method, &host, "s3", path, &[], body).await
    }

    /// One `awsJson1_1` call to `signing`, whose `X-Amz-Target` carries `target`.
    async fn json_rpc(&self, signing: &str, target: &str, body: &Value) -> Answer {
        let host = format!("{signing}.{REGION}.amazonaws.com");
        self.send(
            "POST",
            &host,
            signing,
            "/",
            &[
                ("content-type", "application/x-amz-json-1.1"),
                ("x-amz-target", target),
            ],
            &body.to_string(),
        )
        .await
    }

    /// One Amazon Kinesis Data Streams call that must answer 200.
    async fn kinesis(&self, operation: &str, body: &Value) -> Value {
        let answered = self
            .json_rpc("kinesis", &format!("Kinesis_20131202.{operation}"), body)
            .await;
        assert_eq!(
            answered.status, 200,
            "Kinesis {operation} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.json()
    }

    /// One Firehose call.
    async fn firehose(&self, operation: &str, body: &Value) -> Answer {
        self.json_rpc("firehose", &format!("Firehose_20150804.{operation}"), body)
            .await
    }

    /// One CloudWatch Logs call.
    async fn logs(&self, operation: &str, body: &Value) -> Answer {
        self.json_rpc("logs", &format!("Logs_20140328.{operation}"), body)
            .await
    }

    /// One IAM `awsQuery` call that must answer 200.
    async fn iam(&self, action: &str, params: &[(&str, &str)]) -> String {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in params {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let answered = self
            .send(
                "POST",
                "iam.amazonaws.com",
                "iam",
                "/",
                &[("content-type", "application/x-www-form-urlencoded")],
                &body,
            )
            .await;
        assert_eq!(
            answered.status, 200,
            "IAM {action} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.body
    }

    /// Create the role `name`, trusted by the Firehose service principal and carrying
    /// `document` as its one inline policy, and answer the ARN IAM reports for it.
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
        let created = self
            .iam(
                "CreateRole",
                &[("RoleName", name), ("AssumeRolePolicyDocument", &trust)],
            )
            .await;
        self.put_role_policy(name, document).await;
        let arn = element(&created, "Arn");
        assert!(
            arn.starts_with("arn:"),
            "CreateRole must report the role's ARN, got {created}"
        );
        arn
    }

    /// `PutRolePolicy` of the one inline policy the role `name` carries — how a grant is
    /// written, and how it is changed IN PLACE once the stream exists.
    async fn put_role_policy(&self, name: &str, document: &Value) {
        let policy = format!("{name}-inline");
        self.iam(
            "PutRolePolicy",
            &[
                ("RoleName", name),
                ("PolicyName", &policy),
                ("PolicyDocument", &document.to_string()),
            ],
        )
        .await;
    }

    /// Wait for the Firehose stream `name` to report `ACTIVE`.
    async fn await_active(&self, name: &str) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            let described = self
                .firehose(
                    "DescribeDeliveryStream",
                    &json!({ "DeliveryStreamName": name }),
                )
                .await;
            assert_eq!(
                described.status, 200,
                "describe {name} must answer 200, got {} with {}",
                described.status, described.body
            );
            let answered = described.json();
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

    /// Every event document of the log stream `log_stream` of [`LOG_GROUP`] that names an
    /// `errorCode`, read back through CloudWatch Logs' own reader.
    async fn reported_events(&self, log_stream: &str) -> Vec<Value> {
        let answered = self
            .logs(
                "GetLogEvents",
                &json!({
                    "logGroupName": LOG_GROUP,
                    "logStreamName": log_stream,
                    "startFromHead": true,
                }),
            )
            .await;
        if answered.status != 200 {
            return Vec::new();
        }
        answered.json()["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|event| event["message"].as_str())
            .filter_map(|message| serde_json::from_str::<Value>(message).ok())
            .filter(|document| document.get("errorCode").is_some())
            .collect()
    }

    /// Whether the destination holds an object under `prefix` carrying `payload`.
    async fn delivered_under(&self, prefix: &str, payload: &str) -> bool {
        let listed = self
            .s3("GET", &format!("/{BUCKET}?list-type=2&prefix={prefix}"), "")
            .await;
        if listed.status != 200 {
            return false;
        }
        let keys: Vec<String> = listed
            .body
            .split("<Key>")
            .skip(1)
            .filter_map(|tail| tail.split_once("</Key>"))
            .map(|(key, _)| key.to_string())
            .collect();
        for key in keys {
            let object = self.s3("GET", &format!("/{BUCKET}/{key}"), "").await;
            if object.status == 200 && object.body.contains(payload) {
                return true;
            }
        }
        false
    }
}

/// An identity-based policy document over `statements`, with the destination's own Amazon S3
/// write always granted so that nothing but the source read is in question.
fn document(statements: Vec<Value>) -> Value {
    let mut all = vec![json!({
        "Effect": "Allow",
        "Action": ["s3:PutObject", "s3:GetBucketLocation"],
        "Resource": format!("arn:aws:s3:::{BUCKET}/*"),
    })];
    all.extend(statements);
    json!({ "Version": "2012-10-17", "Statement": all })
}

/// A grant of `actions` on `resource`.
fn allow(actions: &[&str], resource: &str) -> Value {
    json!({ "Effect": "Allow", "Action": actions, "Resource": resource })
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

#[test]
fn a_denied_source_read_is_reported_on_an_authenticating_router() {
    std::thread::Builder::new()
        .name("xsvc-firehose-source-refusal".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let emulator = Emulator::start();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()
                .expect("a multi-thread runtime");

            runtime.block_on(async {
                // The destination, and the source every stream below reads.
                let created = emulator
                    .s3(
                        "PUT",
                        &format!("/{BUCKET}"),
                        &format!(
                            "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
                             <LocationConstraint>{REGION}</LocationConstraint>\
                             </CreateBucketConfiguration>"
                        ),
                    )
                    .await;
                assert_eq!(
                    created.status, 200,
                    "the destination bucket must be created, got {} with {}",
                    created.status, created.body
                );
                emulator
                    .kinesis(
                        "CreateStream",
                        &json!({ "StreamName": SOURCE, "ShardCount": 1 }),
                    )
                    .await;
                let source_arn = {
                    let deadline = Instant::now() + DEADLINE;
                    loop {
                        let summary = emulator
                            .kinesis(
                                "DescribeStreamSummary",
                                &json!({ "StreamName": SOURCE }),
                            )
                            .await;
                        let described = summary["StreamDescriptionSummary"].clone();
                        if described["StreamStatus"] == json!("ACTIVE") {
                            break described["StreamARN"]
                                .as_str()
                                .expect("the source reports its ARN")
                                .to_string();
                        }
                        assert!(
                            Instant::now() < deadline,
                            "the source must reach ACTIVE within {DEADLINE:?}, got {described}"
                        );
                        tokio::time::sleep(POLL_INTERVAL).await;
                    }
                };

                // Two streams over that one source: one role allowed the whole read, one short
                // of the records read.
                let good_role = emulator
                    .create_role(
                        "xsvc-firehose-source-good",
                        &document(vec![allow(&READ_ACTIONS, &source_arn)]),
                    )
                    .await;
                let bad_role_name = "xsvc-firehose-source-bad";
                let bad_role = emulator
                    .create_role(
                        bad_role_name,
                        &document(vec![allow(&READ_ACTIONS[..2], &source_arn)]),
                    )
                    .await;

                for (stream, role, prefix, log_stream) in [
                    ("xsvc-good-stream", &good_role, "good/", "GoodDelivery"),
                    ("xsvc-bad-stream", &bad_role, "bad/", "BadDelivery"),
                ] {
                    let answered = emulator
                        .firehose(
                            "CreateDeliveryStream",
                            &json!({
                                "DeliveryStreamName": stream,
                                "DeliveryStreamType": "KinesisStreamAsSource",
                                "KinesisStreamSourceConfiguration": {
                                    "KinesisStreamARN": source_arn,
                                    "RoleARN": role,
                                },
                                "ExtendedS3DestinationConfiguration": {
                                    "RoleARN": role,
                                    "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
                                    "Prefix": prefix,
                                    "BufferingHints": {
                                        "SizeInMBs": 1,
                                        "IntervalInSeconds": 0,
                                    },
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
                        answered.status, 200,
                        "create {stream} must answer 200, got {} with {}",
                        answered.status, answered.body
                    );
                }
                emulator.await_active("xsvc-good-stream").await;
                emulator.await_active("xsvc-bad-stream").await;

                emulator
                    .kinesis(
                        "PutRecord",
                        &json!({
                            "StreamName": SOURCE,
                            "PartitionKey": "one",
                            "Data": aws_smithy_types::base64::encode(FIRST_RECORD),
                        }),
                    )
                    .await;

                // The role that may read delivers what the source held.
                let case = "the role allowed the whole read";
                wait_until(case, "the published record must be delivered", || async {
                    emulator.delivered_under("good/", FIRST_RECORD).await
                })
                .await;
                let reported = emulator.reported_events("GoodDelivery").await;
                assert!(
                    reported.is_empty(),
                    "case {case:?}: a retrieval the role may make reports no error, got \
                     {reported:?}"
                );

                // The role short of the records read reports the denied read, naming the
                // withheld call, the source and the role, and delivers nothing.
                let case = "the role short of the records read";
                wait_until(case, "the denied read must be reported", || async {
                    !emulator.reported_events("BadDelivery").await.is_empty()
                })
                .await;
                for event in emulator.reported_events("BadDelivery").await {
                    let code = event["errorCode"].as_str().unwrap_or_default();
                    assert_eq!(
                        code, REFUSED_ERROR_CODE,
                        "case {case:?}: expected the reported errorCode \
                         {REFUSED_ERROR_CODE:?}, got {code:?} in {event}"
                    );
                    let message = event["message"].as_str().unwrap_or_default();
                    for named in [READ_ACTIONS[2], source_arn.as_str(), bad_role.as_str()] {
                        assert!(
                            message.contains(named),
                            "case {case:?}: expected the message to name {named:?}, got \
                             {message:?}"
                        );
                    }
                }
                assert!(
                    !emulator.delivered_under("bad/", FIRST_RECORD).await,
                    "case {case:?}: a record the role may not read reaches no object under \
                     the stream's prefix"
                );

                // The grant is added IN PLACE: the same role, the same stream, no Firehose
                // call at all — and the next retrieval delivers.
                emulator
                    .put_role_policy(
                        bad_role_name,
                        &document(vec![allow(&READ_ACTIONS, &source_arn)]),
                    )
                    .await;
                emulator
                    .kinesis(
                        "PutRecord",
                        &json!({
                            "StreamName": SOURCE,
                            "PartitionKey": "one",
                            "Data": aws_smithy_types::base64::encode(AFTER_GRANT),
                        }),
                    )
                    .await;
                wait_until(
                    case,
                    "the record published after the grant must be delivered",
                    || async { emulator.delivered_under("bad/", AFTER_GRANT).await },
                )
                .await;
            });
        })
        .expect("the probe thread starts")
        .join()
        .expect("the probe thread runs to completion");
}
