// SPDX-License-Identifier: CC0-1.0

//! WHEN Chime SDK Messaging is told where to stream an app instance's messaging data, the
//! service that OWNS that destination decides whether the setting is accepted at all.
//!
//! RULE: **a `PutMessagingStreamingConfigurations` resolves every `ResourceArn` it carries
//! against Amazon Kinesis, and stores the setting only while Kinesis reports that data
//! stream as one it holds AND as server-side encrypted — messaging data is streamed to it
//! as it is sent, so a stream Kinesis reports it does not hold, or reports as carrying no
//! encryption, is refused with the modelled `BadRequestException` and NOTHING is stored.**
//! The verdict is read from CURRENT Kinesis state at every put, so the same request is
//! accepted once encryption is started on the stream and refused again once it is stopped,
//! and a refused put leaves the setting the app instance already streamed under in place.
//!
//! This suite needs Chime SDK Messaging and Amazon Kinesis on ONE engine: the messaging
//! service asks the owning service through the in-process callback, so a single-service
//! router has nothing to ask and refuses nothing on it. The messaging crate's own
//! `messaging_streaming_configurations` suite pins everything that does not need Kinesis
//! (the round trip, the replacement, the delete, the input refusals), so neither suite can
//! prove this hand-off alone.
//!
//! The rows differ along what the rule generalises over: how the stream fails to be a
//! destination (never created, never encrypted, encrypted and then stopped), which position
//! in the `StreamingConfigurations` list carries it, how many configurations the list
//! carries (both ends of the modelled `len 1..2`), and which `MessagingDataType` the
//! accepted configuration is for.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{STREAM_ACTIVE, STREAM_MODE_ON_DEMAND};
use smithy_server_runtime::MultiServiceRouter;

// A SigV4 `Authorization` header whose credential scope names the signing name, from the
// router suite that already states that rule — one `Authorization` builder per test binary.
// Every Chime SDK service signs as `chime`.
use crate::rds_docdb_neptune_signing_name_routing::authorization;

// Percent-encoding for one URI path segment, as an AWS SDK encodes an `@httpLabel`:
// `all/cloudfront_key_value_store_handshake.rs` states that codec once for this test
// binary, so this suite shares it rather than carrying another copy.
use crate::cloudfront_key_value_store_handshake::segment as encode;

/// The Region every request here is signed for, which is the Region the credential scope
/// [`authorization`] builds names, and the one every ARN below carries.
const REGION: &str = "us-east-1";

/// The Chime SDK Messaging endpoint host.
const MESSAGING_HOST: &str = "messaging-chime.us-east-1.amazonaws.com";

/// The app instance whose streaming configurations every case sets.
const APP_INSTANCE: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1";

/// The `EncryptionType` `StartStreamEncryption` takes: "The only valid value is KMS".
const ENCRYPTION_TYPE_KMS: &str = "KMS";

/// The KMS key a case encrypts a stream with, in one of the forms
/// `StartStreamEncryptionInput$KeyId` documents ("You can also use a master key owned by
/// Kinesis Data Streams by specifying the alias aws/kinesis"). No KMS service is mounted
/// here, so nothing is established about the key and Kinesis refuses nothing on it.
const KINESIS_MANAGED_KEY: &str = "alias/aws/kinesis";

/// Every value `MessagingDataType` accepts on the wire, from
/// `smithy_query(query="shape", shape="MessagingDataType")`.
const MESSAGING_DATA_TYPES: [&str; 2] = ["Channel", "ChannelMessage"];

/// How long a wait for a stream to reach a status of its own is given. Generous on purpose:
/// what is under test is the status the stream settles in, never how fast the host gets
/// there.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often such a wait looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// This emulator: the two services the rule spans, on ONE shared engine, with request
/// authentication off — each call carries a credential scope (which is what names the
/// Region) without a computed signature.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_chimesdkmessaging_chimemessagingservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// One `awsJson1_1` Amazon Kinesis operation, answering its status and parsed body.
    async fn kinesis(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://kinesis.{REGION}.amazonaws.com/"))
            .header("host", format!("kinesis.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("Kinesis_20131202.{operation}"))
            .header("authorization", authorization("kinesis"))
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One Amazon Kinesis operation that must succeed.
    async fn kinesis_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.kinesis(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: kinesis {operation} must succeed, got {status} {parsed}"
        );
        parsed
    }

    /// Create every data stream in `names` and wait for each to report `ACTIVE`, answering
    /// the `StreamARN` Kinesis itself reports for it — never one this suite assembles.
    ///
    /// The creates are started together and the statuses polled afterwards, so the waits
    /// overlap. Each wait looks again until the status holds or a generous deadline passes;
    /// it bounds nothing by how long the transition took.
    async fn active_streams(&self, case: &str, names: &[&str]) -> Vec<String> {
        for name in names {
            self.kinesis_ok(
                case,
                "CreateStream",
                &json!({
                    "StreamName": name,
                    "StreamModeDetails": {"StreamMode": STREAM_MODE_ON_DEMAND},
                }),
            )
            .await;
        }
        let mut arns = Vec::new();
        for name in names {
            let deadline = Instant::now() + SETTLE_DEADLINE;
            loop {
                let summary = self
                    .kinesis_ok(case, "DescribeStreamSummary", &json!({"StreamName": name}))
                    .await;
                let reported = &summary["StreamDescriptionSummary"];
                if reported["StreamStatus"].as_str() == Some(STREAM_ACTIVE) {
                    arns.push(
                        reported["StreamARN"]
                            .as_str()
                            .unwrap_or_else(|| {
                                panic!("case {case:?}: an ACTIVE stream reports its ARN, got {summary}")
                            })
                            .to_string(),
                    );
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: the stream {name} never reported {STREAM_ACTIVE}, last \
                     {summary}"
                );
                tokio::time::sleep(LOOK_AGAIN).await;
            }
        }
        arns
    }

    /// Turn server-side encryption on for the data stream `name`.
    async fn encrypt_stream(&self, case: &str, name: &str) {
        self.kinesis_ok(
            case,
            "StartStreamEncryption",
            &json!({
                "StreamName": name,
                "EncryptionType": ENCRYPTION_TYPE_KMS,
                "KeyId": KINESIS_MANAGED_KEY,
            }),
        )
        .await;
    }

    /// Turn it off again.
    async fn decrypt_stream(&self, case: &str, name: &str) {
        self.kinesis_ok(
            case,
            "StopStreamEncryption",
            &json!({
                "StreamName": name,
                "EncryptionType": ENCRYPTION_TYPE_KMS,
                "KeyId": KINESIS_MANAGED_KEY,
            }),
        )
        .await;
    }

    /// One Chime SDK Messaging request against the streaming configurations of
    /// [`APP_INSTANCE`].
    async fn messaging(&self, method: &str, body: Option<Value>) -> (u16, Value) {
        let payload = match body {
            Some(value) => bytes::Bytes::from(value.to_string()),
            None => bytes::Bytes::new(),
        };
        let path = format!(
            "/app-instances/{}/streaming-configurations",
            encode(APP_INSTANCE)
        );
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{MESSAGING_HOST}{path}"))
            .header("host", MESSAGING_HOST)
            .header("content-type", "application/json")
            .header("authorization", authorization("chime"))
            .body(payload)
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// `PutMessagingStreamingConfigurations` with the configurations `rows` declares.
    async fn put(&self, rows: &[(&str, &str)]) -> (u16, Value) {
        let declared: Vec<Value> = rows
            .iter()
            .map(|(data_type, resource_arn)| {
                json!({ "DataType": data_type, "ResourceArn": resource_arn })
            })
            .collect();
        self.messaging("PUT", Some(json!({"StreamingConfigurations": declared})))
            .await
    }

    /// What `GetMessagingStreamingConfigurations` reports the app instance streams under,
    /// as `(DataType, ResourceArn)` pairs.
    async fn configurations(&self, case: &str) -> Vec<(String, String)> {
        let (status, body) = self.messaging("GET", None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the read must answer 200, got {status} {body}"
        );
        body["StreamingConfigurations"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the read reports a StreamingConfigurations list, got {body}")
            })
            .iter()
            .map(|configuration| {
                (
                    configuration["DataType"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    configuration["ResourceArn"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect()
    }
}

/// The `Message` an answered refusal states.
fn message_of(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The sentence the refusal of a stream carrying no server-side encryption states, as AWS
/// words it: fixed text around the NAME of the stream the request named.
fn unencrypted_sentence(stream: &str) -> String {
    format!("Kinesis stream {stream} does not have SSE enabled.")
}

/// The sentence the refusal of a stream Kinesis holds none of states, naming the same
/// value.
fn absent_sentence(stream: &str) -> String {
    format!("Kinesis stream {stream} does not exist.")
}

/// A Kinesis data stream ARN of this account and Region, for a stream that was never
/// created — the one place a case names a stream Kinesis never reported, because there is
/// no owning read to take it from.
fn uncreated_stream_arn(name: &str) -> String {
    format!("arn:aws:kinesis:{REGION}:000000000000:stream/{name}")
}

#[tokio::test]
async fn a_put_is_refused_unless_kinesis_reports_every_stream_encrypted() {
    // (case, the streams to create, the streams to encrypt, the streams to encrypt and
    // then stop, how the configurations are declared, the stream the refusal must name and
    // whether that stream is absent rather than unencrypted)
    struct Row {
        case: &'static str,
        create: Vec<&'static str>,
        encrypt: Vec<&'static str>,
        then_stop: Vec<&'static str>,
        /// `(DataType, stream name, whether the ARN is the created stream's)`
        declare: Vec<(&'static str, &'static str, bool)>,
        refused_stream: &'static str,
        absent: bool,
    }

    let rows = vec![
        Row {
            case: "one configuration naming a stream that was never encrypted",
            create: vec!["plain-stream"],
            encrypt: vec![],
            then_stop: vec![],
            declare: vec![("Channel", "plain-stream", true)],
            refused_stream: "plain-stream",
            absent: false,
        },
        Row {
            case: "one configuration naming a stream whose encryption was stopped again",
            create: vec!["was-encrypted"],
            encrypt: vec![],
            then_stop: vec!["was-encrypted"],
            declare: vec![("ChannelMessage", "was-encrypted", true)],
            refused_stream: "was-encrypted",
            absent: false,
        },
        Row {
            case: "one configuration naming a stream Kinesis holds none of",
            create: vec![],
            encrypt: vec![],
            then_stop: vec![],
            declare: vec![("Channel", "never-created", false)],
            refused_stream: "never-created",
            absent: true,
        },
        Row {
            case: "two configurations, the SECOND naming an unencrypted stream",
            create: vec!["encrypted-one", "plain-two"],
            encrypt: vec!["encrypted-one"],
            then_stop: vec![],
            declare: vec![
                ("Channel", "encrypted-one", true),
                ("ChannelMessage", "plain-two", true),
            ],
            refused_stream: "plain-two",
            absent: false,
        },
        Row {
            case: "two configurations, the FIRST naming a stream Kinesis holds none of",
            create: vec!["encrypted-two"],
            encrypt: vec!["encrypted-two"],
            then_stop: vec![],
            declare: vec![
                ("Channel", "never-created-either", false),
                ("ChannelMessage", "encrypted-two", true),
            ],
            refused_stream: "never-created-either",
            absent: true,
        },
    ];

    for row in rows {
        let case = row.case;
        let emulator = Emulator::new();
        let created = emulator.active_streams(case, &row.create).await;
        let arn_of = |name: &str| {
            row.create
                .iter()
                .position(|held| *held == name)
                .map(|at| created[at].clone())
                .unwrap_or_else(|| panic!("case {case:?}: {name} is one of the created streams"))
        };
        for name in &row.encrypt {
            emulator.encrypt_stream(case, name).await;
        }
        for name in &row.then_stop {
            emulator.encrypt_stream(case, name).await;
            emulator.decrypt_stream(case, name).await;
        }

        let declared: Vec<(String, String)> = row
            .declare
            .iter()
            .map(|(data_type, name, created)| {
                let arn = if *created {
                    arn_of(name)
                } else {
                    uncreated_stream_arn(name)
                };
                ((*data_type).to_string(), arn)
            })
            .collect();
        let rows_for_put: Vec<(&str, &str)> = declared
            .iter()
            .map(|(data_type, arn)| (data_type.as_str(), arn.as_str()))
            .collect();

        let (status, body) = emulator.put(&rows_for_put).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the Put must be refused with 400, got {status} {body}"
        );
        assert_eq!(
            body["Code"],
            json!("BadRequest"),
            "case {case:?}: the refusal must carry the modelled Code BadRequest, got {body}"
        );
        let wanted = if row.absent {
            absent_sentence(row.refused_stream)
        } else {
            unencrypted_sentence(row.refused_stream)
        };
        assert_eq!(
            message_of(&body),
            wanted,
            "case {case:?}: expected the refusal {wanted:?}, got {:?}",
            message_of(&body)
        );

        let stored = emulator.configurations(case).await;
        assert!(
            stored.is_empty(),
            "case {case:?}: the refused Put must store nothing, got {stored:?}"
        );
    }
}

#[tokio::test]
async fn an_encrypted_stream_is_stored_and_the_verdict_follows_kinesis_afterwards() {
    // One row per `MessagingDataType`: the data type is not what the rule turns on, so
    // every value of it has to reach the same outcome.
    for data_type in MESSAGING_DATA_TYPES {
        let case = data_type;
        let emulator = Emulator::new();
        let streams = emulator.active_streams(case, &["chime-destination"]).await;
        let arn = streams[0].clone();

        // Unencrypted, the same request is refused and stores nothing (the control).
        let (status, body) = emulator.put(&[(data_type, arn.as_str())]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the Put must be refused while the stream carries no encryption, \
             got {status} {body}"
        );

        // Encrypted, it is accepted, and the read reports exactly what was stored.
        emulator.encrypt_stream(case, "chime-destination").await;
        let (status, body) = emulator.put(&[(data_type, arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the Put must be accepted once the stream is encrypted, got \
             {status} {body}"
        );
        let wanted = vec![(data_type.to_string(), arn.clone())];
        let reported = emulator.configurations(case).await;
        assert_eq!(
            reported, wanted,
            "case {case:?}: the read must report the stored configuration, expected {wanted:?}, \
             got {reported:?}"
        );

        // Encryption stopped, the SAME request is refused again — the verdict is read from
        // current Kinesis state, not from the earlier accepted put — and the setting the
        // app instance already streams under is left in place.
        emulator.decrypt_stream(case, "chime-destination").await;
        let (status, body) = emulator.put(&[(data_type, arn.as_str())]).await;
        assert_eq!(
            status, 400,
            "case {case:?}: the Put must be refused again once encryption is stopped, got \
             {status} {body}"
        );
        assert_eq!(
            message_of(&body),
            unencrypted_sentence("chime-destination"),
            "case {case:?}: expected the refusal to name the stream, got {:?}",
            message_of(&body)
        );
        let reported = emulator.configurations(case).await;
        assert_eq!(
            reported, wanted,
            "case {case:?}: the refused Put must leave the stored setting in place, expected \
             {wanted:?}, got {reported:?}"
        );

        // And encrypted again, it is accepted again.
        emulator.encrypt_stream(case, "chime-destination").await;
        let (status, body) = emulator.put(&[(data_type, arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the Put must be accepted once encryption is started again, got \
             {status} {body}"
        );
    }
}
