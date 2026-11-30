// SPDX-License-Identifier: CC0-1.0

//! What an event source mapping on an Amazon MSK cluster delivers when its topic was created
//! by an ADMIN CLIENT over the brokers' own `CreateTopics`, and its records were produced over
//! the SASL/IAM path the cluster published — the one path a SERVERLESS cluster's clients have.
//!
//! The RULE asserted over the rows below is the one the sibling suite
//! (`msk_event_source_mapping_delivery`) asserts over a provisioned cluster's plaintext path:
//! once a mapping whose `EventSourceArn` names an MSK cluster is `Enabled`, Lambda reads each
//! partition of each topic the mapping names and INVOKES the mapped function with the records it
//! read ("Lambda reads items from the event source and invokes the function"). What these rows
//! vary is what the rule must not depend on: WHICH KIND of cluster holds the topic (provisioned
//! and serverless), HOW the topic came to exist (the brokers' own `CreateTopics`, which for a
//! serverless cluster is the only way, since that kind has no control-plane topic management),
//! WHICH access path the producer reached the brokers on (SASL/IAM over TLS, the only path a
//! serverless cluster publishes), how many partitions the topic has, how many records are
//! produced, and whether the mapping names a consumer group of its own
//! (`AmazonManagedKafkaEventSourceConfig$ConsumerGroupId`).
//!
//! Every verdict is computed from what the HANDLER was handed: it refuses an event of any other
//! shape and forwards each record's own decoded value to a sink queue, so a body on that queue is
//! a record that really reached a run of the function. Beside it, the position the mapping
//! committed into the consumer group it consumes the cluster as is read back over the brokers'
//! own `OffsetFetch`, which is where every other client of that cluster sees how far the mapping
//! has got.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use ::aws_sigv4::http_request::{
    sign, SignableBody, SignableRequest, SignatureLocation, SigningSettings,
};
use bytes::{Bytes, BytesMut};
use kafka_protocol::messages::{
    create_topics_request::CreatableTopic,
    offset_fetch_request::OffsetFetchRequestTopic,
    produce_request::{PartitionProduceData, TopicProduceData},
    ApiKey, CreateTopicsRequest, CreateTopicsResponse, GroupId, MetadataRequest, MetadataResponse,
    OffsetFetchRequest, OffsetFetchResponse, ProduceRequest, ProduceResponse, RequestHeader,
    ResponseHeader, SaslAuthenticateRequest, SaslAuthenticateResponse, SaslHandshakeRequest,
    SaslHandshakeResponse, TopicName,
};
use kafka_protocol::protocol::{Decodable, Encodable, StrBytes};
use kafka_protocol::records::{
    Compression, Record, RecordBatchEncoder, RecordEncodeOptions, TimestampType,
};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::event_source_mappings::{
    await_mapping_state, call, create_queue, create_running_function, forwarded_records,
    get_mapping, CLOCK_BUDGET, LOOK_AGAIN, MAPPINGS_URI, RESULTS_QUEUE_URL, STATE_ENABLED,
};
use crate::msk_event_source_mapping_delivery::{epoch_millis, kafka_call, pct};

/// The Region every call below is signed for, which is the Region every resource lives in.
const REGION: &str = "us-east-1";

/// The Apache Kafka version and broker type the provisioned row runs: a version Amazon MSK
/// still takes for a NEW cluster, since each create has to be admitted.
const KAFKA_VERSION: &str = "3.9.x";
/// See [`KAFKA_VERSION`].
const INSTANCE_TYPE: &str = "kafka.m5.large";

/// The client-broker encryption the provisioned row offers, so its clients reach the brokers
/// over TLS alone — the scheme a serverless cluster's single path also runs over
/// (`smithy_query(query="shape", shape="ClientBroker")`, kafka).
const TLS: &str = "TLS";

/// The bootstrap member a cluster admitting SASL/IAM clients publishes its brokers under
/// (`GetBootstrapBrokersResponse$BootstrapBrokerStringSaslIam`).
const BOOTSTRAP_SASL_IAM_MEMBER: &str = "bootstrapBrokerStringSaslIam";

/// The SASL mechanism Amazon MSK's IAM access control is offered under, as a Java client names
/// it (Amazon MSK IAM access control).
const AWS_MSK_IAM: &str = "AWS_MSK_IAM";

/// The payload version Amazon MSK's IAM exchange requires of a client's signed payload.
const IAM_PAYLOAD_VERSION: &str = "2020_10_22";

/// The action the signed payload names, and that action as it travels in the signed request's
/// query string (its `:` percent-encoded, which is the one form the signer is handed).
const IAM_CONNECT_ACTION: &str = "kafka-cluster:Connect";
/// See [`IAM_CONNECT_ACTION`].
const IAM_CONNECT_ACTION_ENCODED: &str = "kafka-cluster%3AConnect";

/// The signing name an Amazon MSK IAM credential is scoped to, which is the service segment of
/// the credential scope the payload carries (Amazon MSK IAM access control).
const IAM_SIGNING_NAME: &str = "kafka-cluster";

/// How long the presigned `kafka-cluster:Connect` request this client signs is valid for, as the
/// `X-Amz-Expires` it carries: the span the MSK auth-token signer presigns for.
const TOKEN_LIFETIME: Duration = Duration::from_secs(15 * 60);

/// The credential this client signs its payload with: the account's own published credential,
/// which every call of this harness presents, under a provider name that says where it came from.
const ACCESS_KEY_ID: &str = "emulator-test-key";
/// See [`ACCESS_KEY_ID`]. A secret no store holds, used only to compute a signature here.
const SECRET_ACCESS_KEY: &str = "emulator-test-secret";
/// See [`ACCESS_KEY_ID`].
const SIGNING_PROVIDER: &str = "aws-emulator-test";

/// The client every connection below goes by, which is what the broker reports it as.
const CLIENT_ID: &str = "msk-sasl-iam-esm-suite";

/// How long each function below is given to run one batch. Generous: what is under test is
/// which records reach the handler, never how fast an interpreter gets through one.
const FUNCTION_TIMEOUT: i64 = 60;

/// How long a wait for work a mapping has to do is given before the row is a failure. Well
/// above every settle span the chain crosses — the cluster's, the topic's, the function's, the
/// mapping's and the poller's interval — so a row fails only when the work was not done at all.
const DELIVERY_BUDGET: Duration = Duration::from_secs(90);

/// The `eventSource` a record of a Kafka source names itself with, which the handler refuses to
/// process anything else under.
const EVENT_SOURCE: &str = "aws:kafka";

/// What `LastProcessingResult` reports for an attempt that processed the batch
/// (`EventSourceMappingConfiguration$LastProcessingResult`).
const RESULT_OK: &str = "OK";

/// The `StartingPosition` every row reads from: "the position in a stream from which to start
/// reading" (`CreateEventSourceMappingInput$StartingPosition`).
const TRIM_HORIZON: &str = "TRIM_HORIZON";

/// The environment variable the handler reads the cluster it must be told about from.
const CLUSTER_ARN_VARIABLE: &str = "CLUSTER_ARN";

/// How long a request below gives the broker to place the topics it names: a value in the
/// request, not a bound on the test.
const REQUEST_TIMEOUT_MS: i32 = 1_000;

/// Lambda, Amazon MSK, Amazon SQS and CloudWatch Logs over ONE shared engine, the shape
/// `core/router/src/lib.rs` mounts them in — the same assembly the sibling MSK delivery suite
/// brings up, reached through its one bring-up rather than a second copy of it.
fn emulator() -> MultiServiceRouter {
    crate::msk_event_source_mapping_delivery::emulator_on(&Arc::new(engine::InMemoryEngine::new()))
}

/// Which KIND of cluster a row's topic lives on, which is what decides the create that stands it
/// up: a provisioned cluster admitting SASL/IAM clients over TLS, and a serverless one, whose
/// clients have SASL/IAM alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClusterKind {
    Provisioned,
    Serverless,
}

/// Create the cluster `name` of `kind` through Amazon MSK's own API, answering the ARN that
/// service minted for it.
async fn given_cluster(
    router: &MultiServiceRouter,
    case: &str,
    kind: ClusterKind,
    name: &str,
) -> String {
    let (uri, body) = match kind {
        ClusterKind::Provisioned => (
            "/v1/clusters",
            json!({
                "clusterName": name,
                "kafkaVersion": KAFKA_VERSION,
                "numberOfBrokerNodes": 2,
                "brokerNodeGroupInfo": {
                    "instanceType": INSTANCE_TYPE,
                    "clientSubnets": ["subnet-a", "subnet-b"],
                },
                "clientAuthentication": { "sasl": { "iam": { "enabled": true } } },
                "encryptionInfo": { "encryptionInTransit": { "clientBroker": TLS } },
            }),
        ),
        ClusterKind::Serverless => (
            "/api/v2/clusters",
            json!({
                "clusterName": name,
                "serverless": {
                    "vpcConfigs": [{ "subnetIds": ["subnet-a", "subnet-b"] }],
                    "clientAuthentication": { "sasl": { "iam": { "enabled": true } } },
                },
            }),
        ),
    };
    let (status, created) = kafka_call(router, "POST", uri, Some(&body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating the {kind:?} cluster {name:?} answered {status} {created}"
    );
    created["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no clusterArn in {created}"))
        .to_string()
}

/// The first `host:port` pair the cluster publishes its SASL/IAM brokers at, once it publishes
/// one: `GetBootstrapBrokers` refuses while the cluster is still being provisioned, so this
/// looks again rather than waiting a span out.
async fn published_sasl_iam(router: &MultiServiceRouter, case: &str, cluster: &str) -> String {
    let uri = format!("/v1/clusters/{}/bootstrap-brokers", pct(cluster));
    let deadline = Instant::now() + CLOCK_BUDGET;
    loop {
        let (status, read) = kafka_call(router, "GET", &uri, None).await;
        if let Some(published) = read[BOOTSTRAP_SASL_IAM_MEMBER].as_str() {
            return published
                .split(',')
                .next()
                .unwrap_or(published)
                .trim()
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster must publish {BOOTSTRAP_SASL_IAM_MEMBER}, last read \
             {status} {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One Apache Kafka client on a published SASL/IAM address: a real TLS socket to the address the
/// control plane announced, authenticated with the payload Amazon MSK's IAM access control
/// requires, framed with the same protocol implementation the cluster's own endpoint is served
/// with — so every topic created and every record produced below travels the way a client's does.
struct Client {
    stream: tokio_rustls::client::TlsStream<TcpStream>,
    correlation: i32,
}

impl Client {
    /// Dial `authority` over TLS, after asserting it names this emulator's own interface, and
    /// complete the `AWS_MSK_IAM` exchange on it.
    async fn connect(case: &str, authority: &str) -> Self {
        let (host, port) = authority
            .rsplit_once(':')
            .unwrap_or_else(|| panic!("case {case:?}: {authority:?} is not a host:port pair"));
        assert!(
            service_common::data_plane_addressing::names_the_loopback_interface(host),
            "case {case:?}: a published bootstrap address must name this emulator's own \
             interface, got {authority:?}"
        );
        let port: u16 = port
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: {port:?} is not a port"));
        // The loopback literal is named on the line that opens the connection, so the address
        // this client goes to is readable there.
        let tcp = TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the published address {authority} must accept a connection, \
                     got {error}"
                )
            });
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .expect("the provider supports the default protocol versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptTheEmulatorsCertificate(provider)))
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let server_name =
            rustls::pki_types::ServerName::try_from("localhost").expect("localhost is a name");
        let stream = connector
            .connect(server_name, tcp)
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the cluster's socket must complete a TLS handshake, got {error}"
                )
            });
        let mut client = Self {
            stream,
            correlation: 0,
        };
        client.authenticate(case, authority).await;
        client
    }

    /// The `AWS_MSK_IAM` exchange: the handshake that selects the mechanism, then the signed
    /// `kafka-cluster:Connect` payload a Java client sends.
    async fn authenticate(&mut self, case: &str, host: &str) {
        let handshake: SaslHandshakeResponse = self
            .call(
                case,
                ApiKey::SaslHandshake,
                1,
                &SaslHandshakeRequest::default()
                    .with_mechanism(StrBytes::from_static_str(AWS_MSK_IAM)),
            )
            .await;
        assert_eq!(
            handshake.error_code, 0,
            "case {case:?}: the brokers must offer {AWS_MSK_IAM}, got error {}",
            handshake.error_code
        );
        let payload = iam_connect_payload(host);
        let answered: SaslAuthenticateResponse = self
            .call(
                case,
                ApiKey::SaslAuthenticate,
                1,
                &SaslAuthenticateRequest::default()
                    .with_auth_bytes(Bytes::from(payload.to_string().into_bytes())),
            )
            .await;
        assert_eq!(
            answered.error_code, 0,
            "case {case:?}: the IAM exchange must authenticate the connection, got error {} {:?}",
            answered.error_code, answered.error_message
        );
    }

    /// `CreateTopics` for one topic with `partitions` partitions, asserting the broker created
    /// it — the one way a serverless cluster's topics come to exist.
    async fn create_topic(&mut self, case: &str, topic: &str, partitions: i32) {
        let answered: CreateTopicsResponse = self
            .call(
                case,
                ApiKey::CreateTopics,
                5,
                &CreateTopicsRequest::default()
                    .with_timeout_ms(REQUEST_TIMEOUT_MS)
                    .with_topics(vec![CreatableTopic::default()
                        .with_name(TopicName(StrBytes::from_string(topic.to_string())))
                        .with_num_partitions(partitions)
                        .with_replication_factor(1)]),
            )
            .await;
        let reported = answered
            .topics
            .iter()
            .find(|result| result.name.0.as_str() == topic)
            .unwrap_or_else(|| panic!("case {case:?}: CreateTopics reported nothing about {topic}"));
        assert_eq!(
            reported.error_code,
            0,
            "case {case:?}: CreateTopics({topic:?}) must be served, got error {} {:?}",
            reported.error_code,
            reported.error_message.as_ref().map(ToString::to_string)
        );
    }

    /// Wait until the brokers report `topic` with `partitions` partitions in their `Metadata`,
    /// which is what a client waits for before it produces.
    async fn await_topic(&mut self, case: &str, topic: &str, partitions: usize) {
        let deadline = Instant::now() + CLOCK_BUDGET;
        loop {
            let answered: MetadataResponse = self
                .call(
                    case,
                    ApiKey::Metadata,
                    9,
                    &MetadataRequest::default().with_topics(None),
                )
                .await;
            let held = answered
                .topics
                .iter()
                .find(|reported| {
                    reported
                        .name
                        .as_ref()
                        .is_some_and(|name| name.0.as_str() == topic)
                })
                .map(|reported| reported.partitions.len())
                .unwrap_or_default();
            if held >= partitions {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the brokers must report {partitions} partition(s) of {topic:?}, \
                 got {held}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// `Produce` one record batch to one partition, asserting the broker took it.
    async fn produce(
        &mut self,
        case: &str,
        topic: &str,
        partition: i32,
        records: &[(Option<&str>, Option<&str>)],
    ) {
        let stamped = epoch_millis();
        let batch: Vec<Record> = records
            .iter()
            .enumerate()
            .map(|(index, (key, value))| Record {
                transactional: false,
                control: false,
                partition_leader_epoch: 0,
                producer_id: -1,
                producer_epoch: -1,
                timestamp_type: TimestampType::Creation,
                offset: index as i64,
                sequence: index as i32,
                timestamp: stamped,
                key: key.map(|key| Bytes::from(key.as_bytes().to_vec())),
                value: value.map(|value| Bytes::from(value.as_bytes().to_vec())),
                headers: Default::default(),
                delete_horizon: false,
            })
            .collect();
        let mut encoded = BytesMut::new();
        RecordBatchEncoder::encode(
            &mut encoded,
            batch.iter(),
            &RecordEncodeOptions {
                version: 2,
                compression: Compression::None,
            },
        )
        .unwrap_or_else(|error| panic!("case {case:?}: the batch must encode: {error}"));
        let answered: ProduceResponse = self
            .call(
                case,
                ApiKey::Produce,
                9,
                &ProduceRequest::default()
                    .with_acks(1)
                    .with_timeout_ms(5_000)
                    .with_topic_data(vec![TopicProduceData::default()
                        .with_name(TopicName(StrBytes::from_string(topic.to_string())))
                        .with_partition_data(vec![PartitionProduceData::default()
                            .with_index(partition)
                            .with_records(Some(encoded.freeze()))])]),
            )
            .await;
        let reported = answered
            .responses
            .first()
            .and_then(|topic| topic.partition_responses.first())
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: Produce reported no partition"));
        assert_eq!(
            reported.error_code, 0,
            "case {case:?}: the produce to {topic}-{partition} must be accepted, got error {}",
            reported.error_code
        );
    }

    /// The offset the consumer group `group` has COMMITTED for one partition, as the group
    /// coordinator answers an `OffsetFetch` — the reading every other consumer of that group
    /// resumes from, and `None` for a partition the group has committed nothing for.
    async fn committed_offset(
        &mut self,
        case: &str,
        group: &str,
        topic: &str,
        partition: i32,
    ) -> Option<i64> {
        let answered: OffsetFetchResponse = self
            .call(
                case,
                ApiKey::OffsetFetch,
                5,
                &OffsetFetchRequest::default()
                    .with_group_id(GroupId(StrBytes::from_string(group.to_string())))
                    .with_topics(Some(vec![OffsetFetchRequestTopic::default()
                        .with_name(TopicName(StrBytes::from_string(topic.to_string())))
                        .with_partition_indexes(vec![partition])])),
            )
            .await;
        answered
            .topics
            .iter()
            .find(|reported| reported.name.0.as_str() == topic)
            .and_then(|reported| {
                reported
                    .partitions
                    .iter()
                    .find(|held| held.partition_index == partition)
            })
            .map(|held| held.committed_offset)
            .filter(|offset| *offset >= 0)
    }

    /// Send one request and read its response, framed exactly as the protocol frames them: a
    /// length, the request header for this API and version, and the body.
    async fn call<Request: Encodable, Response: Decodable>(
        &mut self,
        case: &str,
        key: ApiKey,
        version: i16,
        request: &Request,
    ) -> Response {
        self.correlation += 1;
        let mut frame = BytesMut::new();
        RequestHeader::default()
            .with_request_api_key(key as i16)
            .with_request_api_version(version)
            .with_correlation_id(self.correlation)
            .with_client_id(Some(StrBytes::from_static_str(CLIENT_ID)))
            .encode(&mut frame, key.request_header_version(version))
            .unwrap_or_else(|error| panic!("case {case:?}: the header must encode: {error}"));
        request
            .encode(&mut frame, version)
            .unwrap_or_else(|error| panic!("case {case:?}: the request must encode: {error}"));
        let length = u32::try_from(frame.len()).expect("a request frame fits in a u32");
        self.stream
            .write_all(&length.to_be_bytes())
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the frame must be written: {error}"));
        self.stream
            .write_all(&frame)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the frame must be written: {error}"));
        let mut answered = self.read_frame(case).await;
        ResponseHeader::decode(&mut answered, key.response_header_version(version)).unwrap_or_else(
            |error| panic!("case {case:?}: the response header must decode: {error}"),
        );
        Response::decode(&mut answered, version)
            .unwrap_or_else(|error| panic!("case {case:?}: the response must decode: {error}"))
    }

    /// The next response frame the broker writes.
    async fn read_frame(&mut self, case: &str) -> Bytes {
        let mut length = [0u8; 4];
        self.stream
            .read_exact(&mut length)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the broker must answer: {error}"));
        let length = u32::from_be_bytes(length) as usize;
        assert!(
            length > 0 && length < 8 * 1024 * 1024,
            "case {case:?}: the broker answered a frame of {length} bytes"
        );
        let mut frame = vec![0u8; length];
        self.stream
            .read_exact(&mut frame)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the frame must be read: {error}"));
        Bytes::from(frame)
    }
}

/// The instant a produced record is stamped with comes from the sibling suite's one reader of
/// that clock; what is here is the IAM payload a client of this path presents.
///
/// The payload Amazon MSK's IAM access control requires is the SIGNING VALUES of a
/// SigV4-presigned `kafka-cluster:Connect` request — which is what the MSK auth-token signer
/// builds — so they are computed here by the SDK's own signer (`aws-sigv4`, in the presigned
/// form, the same signer this crate mints a database authentication token with) over that one
/// request, rather than written out as a shape. `host` is the address this client dialled, which
/// is the address the request is signed for.
fn iam_connect_payload(host: &str) -> Value {
    let credentials = ::aws_credential_types::Credentials::builder()
        .provider_name(SIGNING_PROVIDER)
        .access_key_id(ACCESS_KEY_ID)
        .secret_access_key(SECRET_ACCESS_KEY)
        .build();
    let identity: ::aws_smithy_runtime_api::client::identity::Identity = credentials.into();
    // The presigned form: the signing values travel in the query string, which is where this
    // payload's own members are then read from.
    let mut settings = SigningSettings::default();
    settings.signature_location = SignatureLocation::QueryParams;
    settings.expires_in = Some(TOKEN_LIFETIME);
    let params = ::aws_sigv4::sign::v4::SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(IAM_SIGNING_NAME)
        .settings(settings)
        .time(SystemTime::now())
        .build()
        .expect("the signing parameters of a presigned request must build");
    let uri = format!("https://{host}/?Action={IAM_CONNECT_ACTION_ENCODED}");
    let signable = SignableRequest::new(
        "GET",
        &uri,
        std::iter::once(("host", host)),
        SignableBody::Bytes(&[]),
    )
    .expect("the request to sign must build");
    let (instructions, _signature) = sign(signable, &params.into())
        .expect("the signer must sign the request")
        .into_parts();
    let mut request = ::http::Request::builder()
        .method("GET")
        .uri(&uri)
        .header("host", host)
        .body(Vec::<u8>::new())
        .expect("the signed request must build");
    instructions.apply_to_request_http1x(&mut request);
    let query = request.uri().query().unwrap_or_default().to_string();
    let value = |name: &str| {
        query
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| ::smithy_server_runtime::percent_decode(value))
            .unwrap_or_else(|| panic!("the signed request must carry {name}"))
    };
    json!({
        "version": IAM_PAYLOAD_VERSION,
        "host": host,
        "user-agent": CLIENT_ID,
        "action": IAM_CONNECT_ACTION,
        "x-amz-algorithm": value("X-Amz-Algorithm"),
        "x-amz-credential": value("X-Amz-Credential"),
        "x-amz-date": value("X-Amz-Date"),
        "x-amz-expires": value("X-Amz-Expires"),
        "x-amz-signedheaders": value("X-Amz-SignedHeaders"),
        "x-amz-signature": value("X-Amz-Signature"),
    })
}

/// The handler every function below runs: it refuses an event that is not the one Lambda gives a
/// Kafka source, and forwards each record of the batch it was handed to the sink queue its
/// environment names — so a body on that queue is a record that really reached a run.
fn forwarding_handler() -> String {
    format!(
        r#"
import base64
import json
import os

import boto3

EVENT_SOURCE = "{EVENT_SOURCE}"
CLUSTER_ARN = os.environ["{CLUSTER_ARN_VARIABLE}"]


def lambda_handler(event, context):
    if event["eventSource"] != EVENT_SOURCE:
        raise ValueError("eventSource is " + repr(event["eventSource"]))
    if event["eventSourceArn"] != CLUSTER_ARN:
        raise ValueError("eventSourceArn is " + repr(event["eventSourceArn"]))
    if not event.get("bootstrapServers"):
        raise ValueError("the event carries no bootstrapServers")
    client = boto3.client("sqs")
    url = os.environ["{RESULTS_QUEUE_URL}"]
    forwarded = 0
    for partition_key, records in event["records"].items():
        if not records:
            raise ValueError("no record was handed over for " + partition_key)
        for record in records:
            named = record["topic"] + "-" + str(record["partition"])
            if named != partition_key:
                raise ValueError("the records of " + partition_key + " came from " + named)
            body = base64.b64decode(record["value"]).decode("utf-8")
            client.send_message(QueueUrl=url, MessageBody=json.dumps({{
                "body": body,
                "partitionKey": partition_key,
                "offset": record["offset"],
            }}))
            forwarded += 1
    return {{"forwarded": forwarded}}
"#
    )
}

/// One row of the table below: which kind of cluster holds the topic, how the topic is shaped,
/// and whether the mapping names a consumer group of its own.
struct Row {
    case: &'static str,
    slug: &'static str,
    kind: ClusterKind,
    /// How many partitions the wire-created topic has.
    partitions: i32,
    /// Whether the mapping states `AmazonManagedKafkaEventSourceConfig.ConsumerGroupId`.
    consumer_group: Option<&'static str>,
}

/// The rows: the two cluster kinds, a single- and a two-partition topic, and a mapping that names
/// its consumer group beside one that leaves it to Lambda.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a serverless cluster's topic, created over SASL/IAM, one partition",
            slug: "msk-iam-serverless",
            kind: ClusterKind::Serverless,
            partitions: 1,
            consumer_group: Some("orders-consumer-group"),
        },
        Row {
            case: "a provisioned cluster's topic, created over SASL/IAM, two partitions",
            slug: "msk-iam-provisioned",
            kind: ClusterKind::Provisioned,
            partitions: 2,
            consumer_group: None,
        },
    ]
}

/// The records produced to `partition`: one document-valued record per partition, told apart by
/// the partition it was produced to.
fn produced(slug: &str, partition: i32) -> Vec<(Option<String>, String)> {
    vec![
        (
            Some(format!("key-{partition}")),
            format!(r#"{{"slug":"{slug}","partition":{partition},"index":0}}"#),
        ),
        (
            None,
            format!(r#"{{"slug":"{slug}","partition":{partition},"index":1}}"#),
        ),
    ]
}

/// RULE: once the mapping is `Enabled`, every record of every partition of the topic it names
/// reaches the function — whichever KIND of cluster holds that topic, whichever way the topic was
/// created, and over whichever access path its producer reached the brokers.
#[tokio::test]
async fn an_enabled_mapping_delivers_the_records_of_a_topic_created_over_sasl_iam() {
    for row in rows() {
        delivers(&row).await;
    }
}

/// One row of [`an_enabled_mapping_delivers_the_records_of_a_topic_created_over_sasl_iam`].
async fn delivers(row: &Row) {
    let case = row.case;
    let slug = row.slug;
    let router = emulator();
    let cluster = given_cluster(&router, case, row.kind, &format!("{slug}-cluster")).await;
    let address = published_sasl_iam(&router, case, &cluster).await;
    let mut client = Client::connect(case, &address).await;
    let topic = format!("{slug}-topic");
    client.create_topic(case, &topic, row.partitions).await;
    client
        .await_topic(case, &topic, usize::try_from(row.partitions).unwrap_or(1))
        .await;
    let (sink, _arn) = create_queue(&router, case, &format!("{slug}-sink"), &json!({})).await;
    let function = format!("{slug}-fn");
    create_running_function(
        &router,
        case,
        &function,
        &forwarding_handler(),
        FUNCTION_TIMEOUT,
        &json!({
            RESULTS_QUEUE_URL: sink.clone(),
            CLUSTER_ARN_VARIABLE: cluster.clone(),
        }),
    )
    .await;
    // The records are in the log before the mapping is created, so a mapping reading from
    // TRIM_HORIZON has the whole of them to read.
    let mut expected: Vec<String> = Vec::new();
    for partition in 0..row.partitions {
        let records = produced(slug, partition);
        let batch: Vec<(Option<&str>, Option<&str>)> = records
            .iter()
            .map(|(key, value)| (key.as_deref(), Some(value.as_str())))
            .collect();
        client.produce(case, &topic, partition, &batch).await;
        expected.extend(records.into_iter().map(|(_key, value)| value));
    }
    let mut body = json!({
        "FunctionName": function,
        "EventSourceArn": cluster,
        "Topics": [topic],
        "StartingPosition": TRIM_HORIZON,
        "BatchSize": 10,
        "Enabled": true,
    });
    if let Some(group) = row.consumer_group {
        body["AmazonManagedKafkaEventSourceConfig"] = json!({ "ConsumerGroupId": group });
    }
    let created = call(&router, "POST", MAPPINGS_URI, &body).await;
    assert_eq!(
        created.status,
        202,
        "case {case:?}: CreateEventSourceMapping answered {} {}",
        created.status,
        created.text()
    );
    let uuid = created
        .string("UUID")
        .unwrap_or_else(|| panic!("case {case:?}: the mapping carries no UUID: {}", created.text()));
    await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
    let held: BTreeMap<String, Value> =
        forwarded_records(&router, &sink, expected.len(), DELIVERY_BUDGET).await;
    for value in &expected {
        assert!(
            held.contains_key(value),
            "case {case:?}: the record {value:?} of {topic} must be delivered, got {:?}",
            held.keys().collect::<Vec<&String>>()
        );
    }
}

/// RULE: the position a mapping has handled is COMMITTED into the consumer group it consumes
/// the cluster as, so a reader of that group — any other client of the cluster — sees how far
/// the mapping has got; and the records a mapping reads are the ones produced while it is
/// polling, not only the ones the log already held.
///
/// The records differ along what the rule generalises over: one carrying a key and one carrying
/// none, both produced after the mapping was `Enabled`.
#[tokio::test]
async fn a_mapping_commits_the_position_it_handled_into_its_consumer_group() {
    let case = "the position a mapping commits into its own consumer group";
    let slug = "msk-iam-committed";
    let group = "committed-position-group";
    let router = emulator();
    let cluster = given_cluster(&router, case, ClusterKind::Serverless, &format!("{slug}-cl")).await;
    let address = published_sasl_iam(&router, case, &cluster).await;
    let mut client = Client::connect(case, &address).await;
    let topic = format!("{slug}-topic");
    client.create_topic(case, &topic, 1).await;
    client.await_topic(case, &topic, 1).await;
    let (sink, _arn) = create_queue(&router, case, &format!("{slug}-sink"), &json!({})).await;
    let function = format!("{slug}-fn");
    create_running_function(
        &router,
        case,
        &function,
        &forwarding_handler(),
        FUNCTION_TIMEOUT,
        &json!({
            RESULTS_QUEUE_URL: sink.clone(),
            CLUSTER_ARN_VARIABLE: cluster.clone(),
        }),
    )
    .await;
    let created = call(
        &router,
        "POST",
        MAPPINGS_URI,
        &json!({
            "FunctionName": function,
            "EventSourceArn": cluster,
            "Topics": [topic],
            "StartingPosition": TRIM_HORIZON,
            "BatchSize": 10,
            "Enabled": true,
            "AmazonManagedKafkaEventSourceConfig": { "ConsumerGroupId": group },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        202,
        "case {case:?}: CreateEventSourceMapping answered {} {}",
        created.status,
        created.text()
    );
    let uuid = created.string("UUID").unwrap_or_else(|| {
        panic!("case {case:?}: the mapping carries no UUID: {}", created.text())
    });
    await_mapping_state(&router, case, &uuid, STATE_ENABLED).await;
    // Produced while the mapping is already polling, which is what the records of a client that
    // wires a trigger up and then starts producing are.
    let keyed = r#"{"slug":"committed","index":0}"#;
    let keyless = r#"{"slug":"committed","index":1}"#;
    let produced: Vec<(Option<&str>, Option<&str>)> =
        vec![(Some("key-0"), Some(keyed)), (None, Some(keyless))];
    client.produce(case, &topic, 0, &produced).await;
    let held: BTreeMap<String, Value> =
        forwarded_records(&router, &sink, produced.len(), DELIVERY_BUDGET).await;
    for value in [keyed, keyless] {
        assert!(
            held.contains_key(value),
            "case {case:?}: the record {value:?} must be delivered, got {:?}",
            held.keys().collect::<Vec<&String>>()
        );
    }
    // A committed offset is the one a consumer reads FROM next, so the group's position has to
    // pass every record the mapping handled: the records produced here sat at offsets 0 onwards,
    // so the position is the count of them.
    let past_them = i64::try_from(produced.len()).unwrap_or_default();
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let committed = client.committed_offset(case, group, &topic, 0).await;
        if committed == Some(past_them) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {group:?} must report a committed offset of {past_them} \
             for {topic}-0, got {committed:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    // And the mapping reports the attempt that handed that batch over, which is the reading a
    // client has of the poller's own work ("the result of the event source mapping's last
    // processing attempt").
    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let read = get_mapping(&router, &uuid).await;
        if read.string("LastProcessingResult").as_deref() == Some(RESULT_OK) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping must report {RESULT_OK:?} as its LastProcessingResult, \
             got {}",
            read.text()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The emulator's own certificate, accepted by the client above: the core presents a self-signed
/// certificate on every TLS plane it serves, and what is under test is the Apache Kafka
/// conversation on top of it rather than a chain of trust.
#[derive(Debug)]
struct AcceptTheEmulatorsCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptTheEmulatorsCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}
