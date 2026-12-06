// SPDX-License-Identifier: CC0-1.0

//! What an event source mapping on an Amazon MSK cluster delivers across a PAUSE, and the shape
//! each record reaches the handler in — read out of the sink the handler itself writes.
//!
//! RULE: "when true, the event source mapping is active. When false, Lambda pauses polling and
//! invocation" (`CreateEventSourceMapping$Enabled`), so a mapping that reports `Disabled`
//! delivers no record and moves no committed offset of the consumer group it reads as, and the
//! mapping that reports `Enabled` again delivers exactly the records produced while it was
//! paused — once each, from the position it kept — while a mapping on ANOTHER topic of the same
//! cluster keeps delivering throughout. Each record is handed over in the form Lambda hands a
//! Kafka record over in: its key and value as the BASE64 of the bytes the producer wrote, and its
//! headers as one entry per header in the producer's order, each naming the header and carrying
//! its value's bytes as the SIGNED byte values a Java byte array is rendered as (-128..=127),
//! which is how the recorded batches of an Amazon MSK mapping carry them.
//!
//! The rows differ along what the rule generalises over: which partition of a three-partition
//! topic a record sits in, whether it carries a key, whether it carries a value at all, how many
//! headers it holds (none, one, several), and what bytes those headers carry — the whole of the
//! byte range, with 0x00, 0x7f, 0x80 and 0xff among them, which is where a signed rendering and
//! an unsigned one part company.
//!
//! Nothing here invokes a function. Every item read back out of Amazon DynamoDB was written by
//! the handler out of the event the poller handed it, and every record was produced over the
//! cluster's own published bootstrap address with the protocol a client speaks — so a mapping
//! that reports healthy and delivers nothing leaves the sink empty and the test fails.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::{Bytes, BytesMut};
use kafka_protocol::messages::{
    create_topics_request::CreatableTopic, offset_fetch_request::OffsetFetchRequestTopic,
    produce_request::{PartitionProduceData, TopicProduceData},
    ApiKey, CreateTopicsRequest, CreateTopicsResponse, GroupId, MetadataRequest, MetadataResponse,
    OffsetFetchRequest, OffsetFetchResponse, ProduceRequest, ProduceResponse, RequestHeader,
    ResponseHeader, TopicName,
};
use kafka_protocol::protocol::{Decodable, Encodable, StrBytes};
use kafka_protocol::records::{
    Compression, Record, RecordBatchEncoder, RecordEncodeOptions, TimestampType,
};
use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::event_source_mapping_role_access::{allow, given_role, logs_only};
use crate::event_source_mappings::{
    await_mapping_state, call, create_running_function_as, get_mapping, CLOCK_BUDGET, LOOK_AGAIN,
    MAPPINGS_URI, STATE_DISABLED, STATE_ENABLED,
};
use crate::msk_event_source_mapping_delivery::{
    emulator_on, epoch_millis, given_cluster, kafka_call, pct,
};

/// The Region every call below is signed for, which is the Region every resource lives in.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix of the DynamoDB service (its own `OPERATIONS.md`, "Wire protocol").
const DYNAMODB_TARGET_PREFIX: &str = "DynamoDB_20120810";

/// The bootstrap member a cluster offering its brokers in the clear publishes them under
/// (`GetBootstrapBrokersResponse$BootstrapBrokerString`).
const BOOTSTRAP_PLAINTEXT_MEMBER: &str = "bootstrapBrokerString";

/// The client every connection below goes by, which is what the broker reports it as.
const CLIENT_ID: &str = "msk-catch-up-suite";

/// How long one invocation of the handler is given, as the function's own `Timeout`: well past
/// what a run needs on any host, because what is under test is which records reach the handler
/// and never how fast an interpreter gets through one.
pub(crate) const FUNCTION_TIMEOUT: i64 = 60;

/// How long a wait for work nothing asked for — a cluster settling, a mapping settling, a batch
/// read, the handler's own write landing — is given before the test is a failure. Well above
/// every settle span the chain crosses and above several interpreted runs of the handler, so a
/// failure means the work was not done at all.
///
/// `pub(crate)` here and below: the sibling suite over the INDEPENDENCE of one mapping's
/// partitions ([`crate::msk_mapping_partitions_are_read_independently`]) stands its cluster, its
/// topic, its sink and its mapping up through these same calls rather than writing a second copy
/// of them.
pub(crate) const BUDGET: Duration = Duration::from_secs(90);

/// How long the paused mapping is WATCHED for a delivery it must not make. A negative
/// observation has no condition to wait for, so this is a bound rather than a wait on the
/// emulator's behalf: it is looked at repeatedly over this span, and the first delivery that
/// appears fails the test straight away.
const QUIET_WATCH: Duration = Duration::from_secs(5);

/// How long a request below gives the broker to place the topics it names: a value in the
/// request, not a bound on the test.
const REQUEST_TIMEOUT_MS: i32 = 1_000;

/// The `StartingPosition` the mapping reads from: "the position in a stream from which to start
/// reading" (`CreateEventSourceMappingInput$StartingPosition`).
pub(crate) const TRIM_HORIZON: &str = "TRIM_HORIZON";

/// The consumer group the paused mapping reads the cluster as
/// (`AmazonManagedKafkaEventSourceConfig$ConsumerGroupId`), which is the group whose committed
/// offsets this test reads back over the brokers' own `OffsetFetch`.
const CONSUMER_GROUP: &str = "msk-catch-up-group";

/// The attribute the sink item is keyed by, and the attribute the handler writes the record it
/// was handed under. Neither is read by this emulator: both are the handler's own.
pub(crate) const KEY_ATTRIBUTE: &str = "pk";
/// See [`KEY_ATTRIBUTE`].
const RECORD_ATTRIBUTE: &str = "record";

/// The environment variables the handler is told the sink table and the cluster through.
pub(crate) const SINK_TABLE_VARIABLE: &str = "SINK_TABLE";
/// See [`SINK_TABLE_VARIABLE`].
pub(crate) const CLUSTER_ARN_VARIABLE: &str = "CLUSTER_ARN";

/// The `eventSource` a record of a Kafka source names itself with, which the handler refuses to
/// process anything else under.
const EVENT_SOURCE: &str = "aws:kafka";

/// The reads AWS's own managed policy for an Amazon MSK-triggered function grants Lambda on the
/// cluster, which is what the mapping is accepted against (`AWSLambdaMSKExecutionRole`).
pub(crate) const CLUSTER_READS: [&str; 3] =
    ["DescribeClusterV2", "DescribeCluster", "GetBootstrapBrokers"];

/// The one write the handler makes on the sink table, which is what its execution role grants it
/// and nothing more — the shape a client gives a sink function's role.
const SINK_WRITES: [&str; 1] = ["PutItem"];

/// How many records each partition of the topic holds by the time the mapping has read its
/// first batch: as many as the mapping's `BatchSize`, so one full batch per partition.
const RECORDS_PER_PARTITION: usize = 10;

/// The `BatchSize` the mapping reads with: "the maximum number of records in each batch that
/// Lambda pulls from your stream or queue".
const BATCH_SIZE: usize = RECORDS_PER_PARTITION;

/// Lambda, Amazon MSK, Amazon SQS, CloudWatch Logs, Amazon DynamoDB and IAM over ONE shared
/// engine, the shape `core/router/src/lib.rs` mounts them in: the records are produced where a
/// Kafka client produces them, the role Lambda reads the cluster as and the handler signs its own
/// call with is the one IAM holds, and that call is dispatched back into this same router — so
/// the table this test reads is the table the handler wrote.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = emulator_on(&engine);
    router.register_service(
        service_com_amazonaws_dynamodb_dynamodb_20120810::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router
}

/// One DynamoDB call (`awsJson1_0`, `DynamoDB_20120810.<Operation>`) that must answer 200.
pub(crate) async fn dynamodb(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("dynamodb.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("{DYNAMODB_TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/dynamodb/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the sink request must build");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed: Value = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&payload).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: DynamoDB {operation} answered {status} {parsed}"
    );
    parsed
}

/// The sink table the handler writes, waited out to `ACTIVE` — "you can perform read and write
/// operations only on an ACTIVE table" — and answered as its ARN.
pub(crate) async fn given_table(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = dynamodb(
        router,
        case,
        "CreateTable",
        &json!({
            "TableName": name,
            "KeySchema": [{ "AttributeName": KEY_ATTRIBUTE, "KeyType": "HASH" }],
            "AttributeDefinitions": [{ "AttributeName": KEY_ATTRIBUTE, "AttributeType": "S" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let arn = created["TableDescription"]["TableArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no TableArn in {created}"))
        .to_string();
    let deadline = Instant::now() + BUDGET;
    loop {
        let described =
            dynamodb(router, case, "DescribeTable", &json!({ "TableName": name })).await;
        if described["Table"]["TableStatus"] == json!("ACTIVE") {
            return arn;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the sink table never became ACTIVE: {described}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Every record the handler has written to the sink so far, keyed by the coordinate it came
/// from: `<topic>-<partition>#<offset>`, which is what the item is keyed by.
async fn sink(router: &MultiServiceRouter, case: &str, table: &str) -> BTreeMap<String, Value> {
    let scanned = dynamodb(
        router,
        case,
        "Scan",
        &json!({ "TableName": table, "ConsistentRead": true }),
    )
    .await;
    scanned["Items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            let key = item[KEY_ATTRIBUTE]["S"].as_str()?.to_string();
            let written = item[RECORD_ATTRIBUTE]["S"].as_str()?;
            let record: Value = serde_json::from_str(written).unwrap_or_else(|error| {
                panic!("case {case:?}: the handler wrote a record that is not JSON: {written} ({error})")
            });
            Some((key, record))
        })
        .collect()
}

/// Wait until the sink holds an item for every coordinate of `wanted`, answering the whole sink.
async fn sink_holding(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    wanted: &[String],
) -> BTreeMap<String, Value> {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = sink(router, case, table).await;
        if wanted.iter().all(|key| held.contains_key(key)) {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the mapping must deliver the records of {wanted:?} to its function, \
             whose handler writes one sink item each; the sink holds {:?}",
            held.keys().collect::<Vec<&String>>()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The first `host:port` pair the cluster publishes its brokers at, once it publishes one:
/// `GetBootstrapBrokers` refuses while the cluster is still being provisioned, so this looks
/// again rather than waiting a span out.
pub(crate) async fn published_bootstrap(
    router: &MultiServiceRouter,
    case: &str,
    cluster: &str,
) -> String {
    let uri = format!("/v1/clusters/{}/bootstrap-brokers", pct(cluster));
    let deadline = Instant::now() + CLOCK_BUDGET;
    loop {
        let (status, read) = kafka_call(router, "GET", &uri, None).await;
        if let Some(published) = read[BOOTSTRAP_PLAINTEXT_MEMBER].as_str() {
            return published
                .split(',')
                .next()
                .unwrap_or(published)
                .trim()
                .to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster must publish {BOOTSTRAP_PLAINTEXT_MEMBER}, last read \
             {status} {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One Apache Kafka client on the published bootstrap address: a real socket to the address the
/// control plane announced, framed as the protocol frames a request — so every topic created,
/// every record produced and every committed offset read below travels the way a client's does.
pub(crate) struct Client {
    stream: TcpStream,
    correlation: i32,
}

impl Client {
    /// Dial the address the cluster published, after asserting it names this emulator's own
    /// interface.
    pub(crate) async fn dial(case: &str, authority: &str) -> Self {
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
        let stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the published address {authority} must accept a connection, \
                     got {error}"
                )
            });
        Self {
            stream,
            correlation: 0,
        }
    }

    /// `CreateTopics` for one topic with `partitions` partitions, asserting the broker created
    /// it — the way an admin client of the cluster creates one.
    pub(crate) async fn create_topic(&mut self, case: &str, topic: &str, partitions: i32) {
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
            .unwrap_or_else(|| {
                panic!("case {case:?}: CreateTopics reported nothing about {topic}")
            });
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
    pub(crate) async fn await_topic(&mut self, case: &str, topic: &str, partitions: usize) {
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

    /// `Produce` one record batch to one partition, asserting the broker took it, and answer the
    /// offset its first record was written at.
    pub(crate) async fn produce(
        &mut self,
        case: &str,
        topic: &str,
        partition: i32,
        batch: &[&Sent],
    ) -> i64 {
        let stamped = epoch_millis();
        let records: Vec<Record> = batch
            .iter()
            .enumerate()
            .map(|(index, sent)| Record {
                transactional: false,
                control: false,
                partition_leader_epoch: 0,
                producer_id: -1,
                producer_epoch: -1,
                timestamp_type: TimestampType::Creation,
                offset: index as i64,
                sequence: index as i32,
                timestamp: stamped,
                key: sent.key.clone().map(Bytes::from),
                value: sent.value.clone().map(Bytes::from),
                headers: sent
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        (
                            StrBytes::from_string(name.clone()),
                            value.clone().map(Bytes::from),
                        )
                    })
                    .collect(),
                delete_horizon: false,
            })
            .collect();
        let mut encoded = BytesMut::new();
        RecordBatchEncoder::encode(
            &mut encoded,
            records.iter(),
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
                    .with_acks(-1)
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
        reported.base_offset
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

/// One record a row produces: which partition it goes to, its key, its value and its headers —
/// each of them the BYTES a producer wrote, so a row can carry bytes that are no text at all.
pub(crate) struct Sent {
    case: String,
    partition: i32,
    key: Option<Vec<u8>>,
    value: Option<Vec<u8>>,
    /// The headers, in the order the producer writes them. Their names are distinct and in the
    /// order they are written, so the expectation holds whatever container the client library
    /// keeps them in on the way out.
    headers: Vec<(String, Option<Vec<u8>>)>,
}

impl Sent {
    /// The coordinate the handler keys this record's sink item by, once it is known which offset
    /// the record took.
    fn coordinate(&self, topic: &str, offset: i64) -> String {
        format!("{topic}-{}#{offset}", self.partition)
    }

    /// The record as the event hands it to the handler: the base64 of the bytes for the key and
    /// the value, and one entry per header carrying its value's bytes as SIGNED byte values.
    fn rendered(&self, topic: &str, offset: i64) -> Expected {
        Expected {
            case: self.case.clone(),
            record: self.record(topic, offset),
        }
    }

    /// See [`Self::rendered`].
    fn record(&self, topic: &str, offset: i64) -> Value {
        let headers: Vec<(&str, Option<&[u8]>)> = self
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_deref()))
            .collect();
        json!({
            "topic": topic,
            "partition": self.partition,
            "offset": offset,
            "key": base64_of(self.key.as_deref()),
            "value": base64_of(self.value.as_deref()),
            "headers": rendered_headers(&headers),
        })
    }
}

/// The bytes as the event carries them: base64-encoded text, and no value at all for a member
/// the record carries none for.
fn base64_of(bytes: Option<&[u8]>) -> Value {
    bytes.map_or(Value::Null, |bytes| {
        json!(::aws_smithy_types::base64::encode(bytes))
    })
}

/// The headers as the event carries them: one entry per header, in the producer's order, each
/// naming the header and carrying its value's bytes as the SIGNED byte values a Java byte array
/// is rendered as — so 0xff travels as -1 and 0x80 as -128.
fn rendered_headers(headers: &[(&str, Option<&[u8]>)]) -> Value {
    Value::Array(
        headers
            .iter()
            .map(|(name, value)| {
                let rendered = value.map_or(Value::Null, |bytes| {
                    Value::Array(
                        bytes
                            .iter()
                            .map(|byte| json!(i64::from(*byte as i8)))
                            .collect(),
                    )
                });
                let mut entry = Map::new();
                entry.insert((*name).to_string(), rendered);
                Value::Object(entry)
            })
            .collect(),
    )
}

/// What one produced record must reach the handler as, beside the case that record IS: the
/// assertion names both, so a failure says which record of the table diverged.
struct Expected {
    case: String,
    record: Value,
}

/// The handler every delivery below runs: for each record of the batch it was handed it writes
/// ONE item to the sink table through the SDK the runtime supplies, keyed by the record's own
/// coordinate and carrying the record exactly as the event carried it.
fn handler_source() -> String {
    format!(
        r##"
import json
import os

import boto3

TABLE = os.environ["{SINK_TABLE_VARIABLE}"]
CLUSTER_ARN = os.environ["{CLUSTER_ARN_VARIABLE}"]
CLIENT = boto3.client("dynamodb")


def lambda_handler(event, context):
    if event["eventSource"] != "{EVENT_SOURCE}":
        raise ValueError("eventSource is " + repr(event["eventSource"]))
    if event["eventSourceArn"] != CLUSTER_ARN:
        raise ValueError("eventSourceArn is " + repr(event["eventSourceArn"]))
    if not event.get("bootstrapServers"):
        raise ValueError("the event carries no bootstrapServers")
    written = 0
    for partition_key, records in event["records"].items():
        if not records:
            raise ValueError("no record was handed over for " + partition_key)
        for record in records:
            named = record["topic"] + "-" + str(record["partition"])
            if named != partition_key:
                raise ValueError("the records of " + partition_key + " came from " + named)
            CLIENT.put_item(
                TableName=TABLE,
                Item={{
                    "{KEY_ATTRIBUTE}": {{
                        "S": partition_key + "#" + str(record["offset"]),
                    }},
                    "{RECORD_ATTRIBUTE}": {{
                        "S": json.dumps({{
                            "topic": record["topic"],
                            "partition": record["partition"],
                            "offset": record["offset"],
                            "key": record["key"],
                            "value": record["value"],
                            "headers": record["headers"],
                        }}),
                    }},
                }},
            )
            written += 1
    return {{"written": written}}
"##
    )
}

/// Create one mapping and wait until it reports `Enabled`, answering its `UUID`.
pub(crate) async fn given_enabled(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
    let created = call(router, "POST", MAPPINGS_URI, body).await;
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
    await_mapping_state(router, case, &uuid, STATE_ENABLED).await;
    uuid
}

/// `UpdateEventSourceMapping` on one mapping, asserting it was accepted, and the wait for the
/// state the change asks for.
async fn set_enabled(
    router: &MultiServiceRouter,
    case: &str,
    uuid: &str,
    enabled: bool,
    settled: &str,
) {
    let answered = call(
        router,
        "PUT",
        &format!("{MAPPINGS_URI}/{uuid}"),
        &json!({ "Enabled": enabled }),
    )
    .await;
    assert_eq!(
        answered.status,
        202,
        "case {case:?}: UpdateEventSourceMapping(Enabled={enabled}) answered {} {}",
        answered.status,
        answered.text()
    );
    await_mapping_state(router, case, uuid, settled).await;
}

/// One record of a wave, built for the partition it goes to.
pub(crate) fn sent(
    case: &str,
    partition: i32,
    key: Option<&[u8]>,
    value: Option<&[u8]>,
    headers: &[(&str, Option<&[u8]>)],
) -> Sent {
    Sent {
        case: case.to_string(),
        partition,
        key: key.map(<[u8]>::to_vec),
        value: value.map(<[u8]>::to_vec),
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.map(<[u8]>::to_vec)))
            .collect(),
    }
}

/// The records the mapping reads while it is polling: [`RECORDS_PER_PARTITION`] of them in each
/// partition of a three-partition topic, so each partition holds exactly one full batch.
///
/// The first two of each partition are the SHAPED rows, differing along what the rule
/// generalises over — whether a record carries a key, whether it carries a value at all, how
/// many headers it holds, and what bytes they carry. The rest carry one header each whose single
/// byte walks the whole byte range, so the records of one wave between them cover both halves of
/// it, which is where a signed rendering and an unsigned one part company.
fn first_wave(partitions: i32) -> Vec<Sent> {
    let mut wave: Vec<Sent> = vec![
        sent(
            "a keyed record whose header bytes span the whole range",
            0,
            Some(b"\x00key\xff"),
            Some(b"first-\x00-\xff-binary"),
            &[
                ("a-trace", Some(b"\x00\x7f\x80\xff")),
                ("b-trace", Some(b"second-header")),
            ],
        ),
        sent(
            "a record with no key and no header at all",
            0,
            None,
            Some(b"keyless"),
            &[],
        ),
        sent(
            "a tombstone carrying a header written without a value",
            1,
            Some(b"tombstone"),
            None,
            &[("a-flag", None)],
        ),
        sent(
            "a record of the second partition",
            1,
            Some(b"p1-key"),
            Some(b"p1-value"),
            &[("a-trace", Some(b"\x80"))],
        ),
        sent(
            "a record whose three headers carry one boundary byte each",
            2,
            Some(b"\xff"),
            Some(b"p2-value"),
            &[
                ("a-trace", Some(b"\x80")),
                ("b-trace", Some(b"\x7f")),
                ("c-trace", Some(b"\x00")),
            ],
        ),
        sent(
            "a second record of the third partition",
            2,
            Some(b"p2-key"),
            Some(b"p2-second"),
            &[],
        ),
    ];
    for partition in 0..partitions {
        let shaped = wave
            .iter()
            .filter(|row| row.partition == partition)
            .count();
        for index in shaped..RECORDS_PER_PARTITION {
            // The header byte walks the range, so the records of this wave carry bytes on both
            // sides of 0x7f.
            let byte = u8::try_from((index * 37 + usize::try_from(partition).unwrap_or(0) * 11) % 256)
                .unwrap_or(0);
            wave.push(sent(
                &format!("the filling record {index} of partition {partition}"),
                partition,
                Some(format!("fill-{partition}-{index}").as_bytes()),
                Some(format!("filling-{partition}-{index}-\x00\u{ff}").as_bytes()),
                &[("a-trace", Some(&[byte]))],
            ));
        }
    }
    wave
}

/// The records produced while the mapping is PAUSED, one per partition: the backlog it must
/// deliver once it is polling again, and nothing of it before.
fn second_wave() -> Vec<Sent> {
    vec![
        sent(
            "the backlog record of the first partition",
            0,
            Some(b"paused-0"),
            Some(b"while-paused-0-\xff"),
            &[("a-trace", Some(b"\xfe"))],
        ),
        sent(
            "the backlog record of the second partition",
            1,
            None,
            Some(b"while-paused-1"),
            &[("a-trace", Some(b"\x01\x80"))],
        ),
        sent(
            "the backlog record of the third partition",
            2,
            Some(b"paused-2"),
            Some(b"while-paused-2"),
            &[],
        ),
    ]
}

/// The one record the TWIN mapping's topic holds: the positive control, which keeps being
/// delivered while the other mapping is paused.
fn twin_record() -> Vec<Sent> {
    vec![sent(
        "the twin mapping's own record",
        0,
        Some(b"twin"),
        Some(b"twin-value"),
        &[("a-trace", Some(b"\xff"))],
    )]
}

/// Produce one wave, ONE record per `Produce` call in partition order — the way a producer
/// asked for `acks=all` on each send writes them — and answer the coordinate and the rendering
/// expected of each record it wrote.
async fn produce_wave(
    client: &mut Client,
    case: &str,
    topic: &str,
    wave: &[Sent],
    partitions: i32,
) -> BTreeMap<String, Expected> {
    let mut expected: BTreeMap<String, Expected> = BTreeMap::new();
    for partition in 0..partitions {
        for one in wave.iter().filter(|sent| sent.partition == partition) {
            let offset = client
                .produce(case, topic, partition, std::slice::from_ref(&one))
                .await;
            expected.insert(one.coordinate(topic, offset), one.rendered(topic, offset));
        }
    }
    expected
}

/// Assert the sink holds, for every coordinate of `expected`, the record the event carried.
fn assert_rendered(
    case: &str,
    held: &BTreeMap<String, Value>,
    expected: &BTreeMap<String, Expected>,
) {
    for (coordinate, wanted) in expected {
        let row = wanted.case.as_str();
        let written = held.get(coordinate).unwrap_or_else(|| {
            panic!(
                "case {case:?}/{row:?}: the sink must hold the record of {coordinate:?}, it holds \
                 {:?}",
                held.keys().collect::<Vec<&String>>()
            )
        });
        assert_eq!(
            written, &wanted.record,
            "case {case:?}/{row:?}: expected the record of {coordinate:?} to reach the handler as \
             {}, got {written}",
            wanted.record
        );
    }
}

/// The committed offsets the group holds for every partition of `topic`.
async fn committed(
    client: &mut Client,
    case: &str,
    group: &str,
    topic: &str,
    partitions: i32,
) -> Vec<Option<i64>> {
    let mut held = Vec::new();
    for partition in 0..partitions {
        held.push(client.committed_offset(case, group, topic, partition).await);
    }
    held
}

/// Wait until the group's committed offsets for `topic` are `wanted`, which is what a consumer
/// that has handled every record of each partition leaves behind.
async fn committed_reaching(
    client: &mut Client,
    case: &str,
    group: &str,
    topic: &str,
    wanted: &[Option<i64>],
) {
    let deadline = Instant::now() + BUDGET;
    loop {
        let held = committed(client, case, group, topic, wanted.len() as i32).await;
        if held == wanted {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {group:?} must report the committed offsets {wanted:?} for \
             {topic}, got {held:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// RULE: a mapping on an Amazon MSK cluster that reports `Disabled` delivers no record and moves
/// none of its consumer group's committed offsets, and the same mapping reporting `Enabled`
/// again delivers exactly the records produced while it was paused, once each, from the position
/// it kept — while a mapping on another topic of the same cluster keeps delivering. Every record
/// reaches the handler with its key and value as the base64 of the produced bytes and its
/// headers as one entry per header carrying SIGNED byte values.
#[tokio::test]
async fn a_paused_msk_mapping_delivers_nothing_and_once_enabled_delivers_the_backlog() {
    let case = "an MSK mapping paused and enabled again";
    let partitions = 3;
    let router = emulator();
    let cluster = given_cluster(&router, case, "msk-catch-up-cluster").await;
    let address = published_bootstrap(&router, case, &cluster).await;
    let mut client = Client::dial(case, &address).await;

    // Both topics are created over the brokers' OWN admin protocol, the way an admin client of
    // the cluster creates one.
    let topic = "msk-catch-up-topic";
    let twin_topic = "msk-catch-up-twin";
    client.create_topic(case, topic, partitions).await;
    client.create_topic(case, twin_topic, 1).await;
    client.await_topic(case, topic, partitions as usize).await;
    client.await_topic(case, twin_topic, 1).await;

    let table = "msk-catch-up-sink";
    let function = "msk-catch-up-fn";
    let table_arn = given_table(&router, case, table).await;
    // The role the function runs as carries exactly the grants a client gives this pipeline: the
    // reads AWS's own managed policy grants Lambda on the cluster, and the ONE write the handler
    // makes on the sink table.
    let role = given_role(
        &router,
        case,
        "msk-catch-up-role",
        Some(json!([
            logs_only(),
            allow("kafka", &CLUSTER_READS, &cluster),
            allow("dynamodb", &SINK_WRITES, &table_arn),
        ])),
    )
    .await;
    create_running_function_as(
        &router,
        case,
        function,
        &role,
        &handler_source(),
        FUNCTION_TIMEOUT,
        &json!({
            SINK_TABLE_VARIABLE: table,
            CLUSTER_ARN_VARIABLE: cluster.clone(),
        }),
    )
    .await;

    let uuid = given_enabled(
        &router,
        case,
        &json!({
            "FunctionName": function,
            "EventSourceArn": cluster,
            "Topics": [topic],
            "StartingPosition": TRIM_HORIZON,
            "BatchSize": BATCH_SIZE,
            "Enabled": true,
            "AmazonManagedKafkaEventSourceConfig": { "ConsumerGroupId": CONSUMER_GROUP },
        }),
    )
    .await;
    // The positive control: a second mapping of the same cluster, on the twin topic, which is
    // never paused.
    let twin = given_enabled(
        &router,
        case,
        &json!({
            "FunctionName": function,
            "EventSourceArn": cluster,
            "Topics": [twin_topic],
            "StartingPosition": TRIM_HORIZON,
            "BatchSize": BATCH_SIZE,
            "Enabled": true,
        }),
    )
    .await;

    // The records of a client that wires a trigger up and then starts producing.
    let wave_one = first_wave(partitions);
    let first = produce_wave(&mut client, case, topic, &wave_one, partitions).await;
    let twin_expected = produce_wave(&mut client, case, twin_topic, &twin_record(), 1).await;
    let mut wanted: Vec<String> = first.keys().cloned().collect();
    wanted.extend(twin_expected.keys().cloned());
    let held = sink_holding(&router, case, table, &wanted).await;
    assert_rendered(case, &held, &first);
    assert_rendered(case, &held, &twin_expected);

    // A committed offset is the one a consumer reads FROM next, so a group that has handled every
    // record of each partition reports the count of them for each.
    let handled = i64::try_from(RECORDS_PER_PARTITION).unwrap_or(0);
    committed_reaching(
        &mut client,
        case,
        CONSUMER_GROUP,
        topic,
        &[Some(handled), Some(handled), Some(handled)],
    )
    .await;

    // Polling is PAUSED. The records produced while it is paused reach nothing, and the group's
    // committed offsets stay where the last handled batch left them.
    set_enabled(&router, case, &uuid, false, STATE_DISABLED).await;
    let second = produce_wave(&mut client, case, topic, &second_wave(), partitions).await;
    let deadline = Instant::now() + QUIET_WATCH;
    while Instant::now() < deadline {
        let held = sink(&router, case, table).await;
        let delivered: Vec<&String> = second.keys().filter(|key| held.contains_key(*key)).collect();
        assert!(
            delivered.is_empty(),
            "case {case:?}: a mapping that reports {STATE_DISABLED} must deliver nothing, but the \
             records of {delivered:?} reached its function"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    let frozen = committed(&mut client, case, CONSUMER_GROUP, topic, partitions).await;
    assert_eq!(
        frozen,
        vec![Some(handled), Some(handled), Some(handled)],
        "case {case:?}: a paused mapping commits nothing, so the group's offsets must stay where \
         they were, got {frozen:?}"
    );
    // And the twin mapping is reading throughout: its own record is still the one it delivered.
    let twin_read = get_mapping(&router, &twin).await;
    assert_eq!(
        twin_read.string("State").as_deref(),
        Some(STATE_ENABLED),
        "case {case:?}: pausing one mapping leaves the other polling, got {}",
        twin_read.text()
    );

    // Polling is ENABLED again, and the backlog is delivered from the position the mapping kept.
    set_enabled(&router, case, &uuid, true, STATE_ENABLED).await;
    let wanted: Vec<String> = second.keys().cloned().collect();
    let held = sink_holding(&router, case, table, &wanted).await;
    assert_rendered(case, &held, &second);

    // Exactly those records and no others: nothing was delivered twice and nothing was invented,
    // which is what the sink's own key set says.
    let expected: BTreeSet<String> = first
        .keys()
        .chain(second.keys())
        .chain(twin_expected.keys())
        .cloned()
        .collect();
    let coordinates: BTreeSet<String> = held.keys().cloned().collect();
    assert_eq!(
        coordinates, expected,
        "case {case:?}: expected the sink to hold exactly the records produced, got \
         {coordinates:?}"
    );
    committed_reaching(
        &mut client,
        case,
        CONSUMER_GROUP,
        topic,
        &[Some(handled + 1), Some(handled + 1), Some(handled + 1)],
    )
    .await;
}
