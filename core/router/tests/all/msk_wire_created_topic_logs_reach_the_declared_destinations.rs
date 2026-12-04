// SPDX-License-Identifier: CC0-1.0

//! WHICH CALL hands a cluster's broker log lines to the destinations
//! `LoggingInfo.BrokerLogs` names — and the answer the emulator has to give: any of them.
//!
//! RULE under test: every Apache Kafka log line a provisioned cluster's brokers write is
//! delivered to EXACTLY the destinations that cluster's own `LoggingInfo.BrokerLogs` enables
//! and names, by the call that made those lines due — so which call a client made is not what
//! decides whether the lines are there. Two halves of that one rule:
//!
//! * every operation that REPORTS a cluster hands over what that cluster holds before it
//!   answers, so a client that polls any of the service's cluster reads until the cluster is
//!   up and then reads the destinations finds the lines its brokers wrote on coming up —
//!   whichever of those reads it polled with;
//! * a topic created by a client that speaks the Kafka protocol at the address
//!   `GetBootstrapBrokers` published is logged by the broker that served that frame, one line
//!   per partition log it created, and those lines are at the destinations by the time that
//!   same client's next read of either answers — with no control-plane call in between.
//!
//! A destination whose own `Enabled` is false receives nothing, and a log group `BrokerLogs`
//! never names stays empty.
//!
//! Only a cross-service suite can pin this: the flow spans three services over ONE engine
//! exactly as `core/router/src/lib.rs` mounts them — Amazon MSK for the cluster that declares
//! the destinations, serves the wire protocol and writes the lines, CloudWatch Logs for the
//! group the events are read out of, and Amazon S3 for the object a reader fetches — and the
//! client that drives the broker is a real socket to the published address, framing the
//! request by hand.
//!
//! The rows differ along what the rule generalises over: WHICH cluster read the client polls
//! the cluster's bring-up with (the two describes, the two listings and the node listing), how
//! many partition logs one wire create makes the broker write (one, the recorded three, and
//! sixteen), whether the bucket destination declares a prefix, and whether the destinations
//! are enabled at all.
//!
//! The sibling suite `msk_broker_logs_reach_the_declared_destinations.rs` pins which
//! destinations receive the lines, for a client that polls `DescribeClusterV2` and creates its
//! topic through the control plane; this one pins that the delivery does not depend on that
//! choice of call.
//!
//! Every wait LOOKS AGAIN until its condition holds on a generous deadline, and every
//! assertion that something stays ABSENT looks repeatedly: nothing here is asserted about
//! elapsed time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::elements;

/// The Region every call below is signed for, and the one every ARN here names.
const REGION: &str = "us-west-2";

/// The canonical emulator account id every delivered key carries
/// (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The `X-Amz-Target` prefix CloudWatch Logs' awsJson wire carries.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The Apache Kafka version and broker type every cluster here is created with: a version
/// Amazon MSK still takes for a new cluster, since the create has to be admitted.
const KAFKA_VERSION: &str = "3.9.x";
const INSTANCE_TYPE: &str = "kafka.m5.large";

/// The two client subnets every cluster's brokers are placed in, one broker each.
const SUBNETS: [&str; 2] = ["subnet-0a1b2c3d", "subnet-1b2c3d4e"];

/// The root segment every delivered log file of an AWS service sits under in a bucket.
const DELIVERED_LOGS_SEGMENT: &str = "AWSLogs";

/// Amazon MSK's own segment under that root, which a delivered broker-log object sits in.
const BROKER_LOGS_SEGMENT: &str = "KafkaBrokerLogs";

/// The first two bytes of a gzip stream (RFC 1952's identification fields), which is what a
/// delivered log file IS.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// How long a wait for something the emulator's clock owes is given before a row fails, and
/// how often it looks again. Generous rather than tight: a row whose work is done spends
/// none of it.
const DEADLINE: Duration = Duration::from_secs(60);
/// See [`DEADLINE`].
const PROBE: Duration = Duration::from_millis(50);

/// How many times an assertion that something stays ABSENT looks, with [`PROBE`] between
/// looks: the span is spent only by the rows that assert an absence.
const QUIET_LOOKS: usize = 8;

/// Amazon MSK, plus the two services its declared destinations belong to. One engine, as
/// `core/router/src/lib.rs` mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_kafka_kafka::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router
}

/// The `Authorization` header every call carries. Its signature is never checked: this
/// router runs with authentication off, and the header is there so the Region and the route
/// key resolve.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One request to the service `signing_name`; answers its status and body bytes.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> (u16, Vec<u8>) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization(signing_name));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, response.body().to_vec())
}

/// One Amazon MSK call, over the `restJson1` wire that service serves.
async fn kafka(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Vec::new, |value| value.to_string().into_bytes());
    let (status, answered) = send(
        router,
        "kafka",
        method,
        path,
        &[("content-type", "application/json")],
        payload,
    )
    .await;
    let parsed = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    (status, parsed)
}

/// One CloudWatch Logs call, over the `awsJson` wire that service serves.
async fn logs(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let (status, answered) = send(
        router,
        "logs",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("{LOGS_TARGET_PREFIX}.{operation}")),
        ],
        body.to_string().into_bytes(),
    )
    .await;
    let parsed = serde_json::from_slice(&answered).unwrap_or(Value::Null);
    (status, parsed)
}

/// One ARN as a single non-greedy `@httpLabel` path segment, as an SDK sends it.
fn label(value: &str) -> String {
    value
        .replace('%', "%25")
        .replace(':', "%3A")
        .replace('/', "%2F")
}

/// One row: how many partition logs the wire create makes the broker write, whether the
/// bucket destination declares a prefix, and whether the destinations are enabled at all.
struct Row {
    case: &'static str,
    /// What this row's cluster, bucket and log groups are named after.
    name: &'static str,
    /// The `numPartitions` the client's `CreateTopics` frame asks for, and therefore how
    /// many partition-log lines the broker writes.
    partitions: i32,
    /// The `prefix` the `s3` destination declares, if any.
    prefix: Option<&'static str>,
    /// Whether both destinations' own `Enabled` is true.
    enabled: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a topic of one partition, the bucket destination naming no prefix",
            name: "one",
            partitions: 1,
            prefix: None,
            enabled: true,
        },
        Row {
            // The recorded shape: a topic of three partitions under a declared prefix.
            case: "a topic of three partitions under a declared prefix",
            name: "three",
            partitions: 3,
            prefix: Some("msk/wire-broker-logs"),
            enabled: true,
        },
        Row {
            case: "a topic of sixteen partitions, one line per partition log",
            name: "sixteen",
            partitions: 16,
            prefix: Some("deep/nested/prefix"),
            enabled: true,
        },
        Row {
            case: "the same create on a cluster whose destinations are both disabled",
            name: "disabled",
            partitions: 3,
            prefix: Some("never-written"),
            enabled: false,
        },
    ]
}

impl Row {
    /// The group this row's cluster's `cloudWatchLogs` destination names.
    fn wired_group(&self) -> String {
        format!("msk-wire-logs-{}-wired", self.name)
    }

    /// A second group of the account's, deliberately left out of every `LoggingInfo`: it
    /// must receive nothing.
    fn unwired_group(&self) -> String {
        format!("msk-wire-logs-{}-unwired", self.name)
    }

    fn bucket(&self) -> String {
        format!("msk-wire-logs-{}", self.name)
    }

    fn cluster(&self) -> String {
        format!("msk-wire-logs-{}", self.name)
    }

    /// The topic this row's client creates over the wire.
    fn topic(&self) -> String {
        format!("wire-topic-{}", self.name)
    }

    /// The `loggingInfo` this row's `CreateCluster` carries: both destination kinds named,
    /// each gated by this row's own `enabled`, with Firehose explicitly off.
    fn logging_info(&self) -> Value {
        let mut s3 = json!({ "enabled": self.enabled, "bucket": self.bucket() });
        if let Some(prefix) = self.prefix {
            s3["prefix"] = json!(prefix);
        }
        json!({
            "brokerLogs": {
                "cloudWatchLogs": { "enabled": self.enabled, "logGroup": self.wired_group() },
                "s3": s3,
                "firehose": { "enabled": false },
            }
        })
    }

    /// The key prefix a delivered object of this row must sit under: the destination's own
    /// prefix, then the layout every delivered log file shares.
    fn delivered_prefix(&self) -> String {
        let declared = match self.prefix {
            Some(prefix) => format!("{prefix}/"),
            None => String::new(),
        };
        format!("{declared}{DELIVERED_LOGS_SEGMENT}/{ACCOUNT}/{BROKER_LOGS_SEGMENT}/{REGION}/")
    }

    /// The line Apache Kafka's log subsystem writes about the log of one partition of this
    /// row's topic, as far as a reader can match it: the partition it names.
    fn partition_log(&self, index: i32) -> String {
        format!("Created log for partition {}-{index} ", self.topic())
    }
}

/// Create the CloudWatch Logs group `name`.
async fn given_log_group(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, answered) = logs(router, "CreateLogGroup", &json!({ "logGroupName": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the log group {name:?} must be created, got {status} {answered}"
    );
}

/// Create the destination bucket `name`.
async fn given_bucket(router: &MultiServiceRouter, case: &str, name: &str) {
    let (status, body) = send(
        router,
        "s3",
        "PUT",
        &format!("/{name}"),
        &[],
        format!(
            "<CreateBucketConfiguration><LocationConstraint>{REGION}\
             </LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: the bucket {name:?} must be created, got {status} {}",
        String::from_utf8_lossy(&body)
    );
}

/// Every log event the group `name` holds, as `FilterLogEvents` reports them: the message of
/// each, with the stream it is in.
async fn events_in(router: &MultiServiceRouter, name: &str) -> Vec<(String, String)> {
    let (status, answered) = logs(router, "FilterLogEvents", &json!({ "logGroupName": name })).await;
    if status != 200 {
        return Vec::new();
    }
    answered
        .get("events")
        .and_then(Value::as_array)
        .map(|events| {
            events
                .iter()
                .map(|event| {
                    (
                        event
                            .get("logStreamName")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        event
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The log streams the group `name` holds, as `DescribeLogStreams` reports them.
async fn streams_in(router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let (status, answered) = logs(
        router,
        "DescribeLogStreams",
        &json!({ "logGroupName": name }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    answered
        .get("logStreams")
        .and_then(Value::as_array)
        .map(|streams| {
            streams
                .iter()
                .filter_map(|stream| stream.get("logStreamName").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every key the bucket `bucket` holds, read through `ListObjectsV2`.
async fn keys_in(router: &MultiServiceRouter, bucket: &str) -> Vec<String> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!("/{bucket}?list-type=2"),
        &[],
        Vec::new(),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    let mut keys = elements(&String::from_utf8_lossy(&body), "Key");
    keys.sort();
    keys
}

/// The bytes of the object `key` of `bucket`.
async fn object(router: &MultiServiceRouter, case: &str, bucket: &str, key: &str) -> Vec<u8> {
    let (status, body) = send(
        router,
        "s3",
        "GET",
        &format!("/{bucket}/{key}"),
        &[],
        Vec::new(),
    )
    .await;
    assert_eq!(
        status,
        200,
        "case {case:?}: the delivered object {key:?} must be readable, got {status} {}",
        String::from_utf8_lossy(&body)
    );
    body
}

/// Whether `line` is one of the broker's own log lines: Apache Kafka's log4j layout, with a
/// level token and the `kafka.…` logger that wrote it.
fn is_broker_log_line(line: &str) -> bool {
    let levels = ["TRACE", "DEBUG", "INFO", "WARN", "ERROR", "FATAL"];
    line.starts_with('[')
        && levels.iter().any(|level| line.contains(level))
        && line.contains("(kafka.")
        && line.trim_end().ends_with(')')
}

/// The loopback interface the core binds every data-plane socket on, and therefore the only
/// host a published broker address names.
const LOOPBACK_HOST: &str = "127.0.0.1";

/// The api key and version of the `CreateTopics` request framed below, as the Apache Kafka
/// protocol numbers and versions it: version 1 is the oldest one that carries an error
/// message back, and every 3.x broker answers it.
const CREATE_TOPICS_KEY: i16 = 19;
const CREATE_TOPICS_VERSION: i16 = 1;

/// The `ClientId` the framed request carries, and the `TimeoutMs` it asks for.
const CLIENT_ID: &str = "msk-wire-broker-log-probe";
const CREATE_TIMEOUT_MS: i32 = 1_000;

/// The PORT of the published `host:port` `address`, with the host asserted to name this
/// machine's own loopback interface — the only interface this emulator opens a broker socket
/// on, so a published pair naming anything else is one no client could reach.
///
/// A published host is the broker NODE's own DNS name under the zone RFC 6761 reserves for that
/// interface, so the reading is the one the sibling suite that reads these same addresses states
/// ([`crate::msk_broker_logs_reach_the_declared_destinations::names_the_loopback_interface`]) —
/// one reading, so the two suites cannot drift on which hosts name this machine.
fn loopback_port(case: &str, address: &str) -> u16 {
    let (host, port) = address.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {case:?}: a published broker address is a host:port pair, got {address:?}")
    });
    assert!(
        crate::msk_broker_logs_reach_the_declared_destinations::names_the_loopback_interface(host),
        "case {case:?}: a published broker address names this emulator's own loopback \
         interface, got {address:?}"
    );
    port.parse().unwrap_or_else(|error| {
        panic!("case {case:?}: {address:?} must name the port the core assigned, got {error}")
    })
}

/// One pre-flexible `STRING`: an `INT16` length and that many bytes of UTF-8.
fn put_string(into: &mut Vec<u8>, value: &str) {
    let length = i16::try_from(value.len()).expect("a short string");
    into.extend_from_slice(&length.to_be_bytes());
    into.extend_from_slice(value.as_bytes());
}

/// Read one `INT16` at `at`, advancing it.
fn int16(case: &str, frame: &[u8], at: &mut usize) -> i16 {
    let taken = frame.get(*at..*at + 2).unwrap_or_else(|| {
        panic!("case {case:?}: the answer ended inside an INT16 at byte {at} of {frame:?}")
    });
    *at += 2;
    i16::from_be_bytes([taken[0], taken[1]])
}

/// Read one `INT32` at `at`, advancing it.
fn int32(case: &str, frame: &[u8], at: &mut usize) -> i32 {
    let taken = frame.get(*at..*at + 4).unwrap_or_else(|| {
        panic!("case {case:?}: the answer ended inside an INT32 at byte {at} of {frame:?}")
    });
    *at += 4;
    i32::from_be_bytes([taken[0], taken[1], taken[2], taken[3]])
}

/// What one `CreateTopics` exchange on a published bootstrap address answered for its topic.
struct Created {
    error_code: i16,
    error_message: Option<String>,
}

/// Open a connection to `address` — a `host:port` the control plane published — and create
/// `topic` with `partitions` partitions over the Apache Kafka wire protocol, framing the
/// request and reading the answer by hand, as a client that speaks that protocol does.
///
/// Nothing leaves this machine: the port comes from the address the control plane published
/// and the host is this emulator's own loopback interface ([`loopback_port`]).
///
/// The exchange is BLOCKING and runs on the blocking pool, so the runtime thread serving the
/// broker's own end of the connection stays free to answer it.
async fn created_over_the_wire(
    case: &str,
    address: &str,
    topic: &str,
    partitions: i32,
    replication: i16,
) -> Created {
    let port = loopback_port(case, address);
    let case = case.to_string();
    let topic = topic.to_string();
    tokio::task::spawn_blocking(move || {
        use std::io::{Read, Write};

        // The port is the one the control plane published and the host is this machine's own
        // loopback interface, asserted as such by [`loopback_port`]: nothing here leaves this
        // process.
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap_or_else(
            |error| {
                panic!("case {case:?}: {LOOPBACK_HOST}:{port} must accept a connection, got {error}")
            },
        );
        // The request header (version 1: the api key, the version, the correlation id and the
        // client id), then the version 1 `CreateTopics` body: one topic with no assignment and
        // no configuration of its own, a timeout, and `ValidateOnly` false so the topic is
        // really created.
        let mut body: Vec<u8> = Vec::new();
        body.extend_from_slice(&CREATE_TOPICS_KEY.to_be_bytes());
        body.extend_from_slice(&CREATE_TOPICS_VERSION.to_be_bytes());
        body.extend_from_slice(&1i32.to_be_bytes());
        put_string(&mut body, CLIENT_ID);
        body.extend_from_slice(&1i32.to_be_bytes());
        put_string(&mut body, &topic);
        body.extend_from_slice(&partitions.to_be_bytes());
        body.extend_from_slice(&replication.to_be_bytes());
        body.extend_from_slice(&0i32.to_be_bytes());
        body.extend_from_slice(&0i32.to_be_bytes());
        body.extend_from_slice(&CREATE_TIMEOUT_MS.to_be_bytes());
        body.push(0);
        let framed = i32::try_from(body.len()).expect("a short frame");
        let mut request: Vec<u8> = Vec::with_capacity(body.len() + 4);
        request.extend_from_slice(&framed.to_be_bytes());
        request.extend_from_slice(&body);
        stream
            .write_all(&request)
            .unwrap_or_else(|error| panic!("case {case:?}: the request must be sent, got {error}"));

        let read_exact = |count: usize, stream: &mut std::net::TcpStream| -> Vec<u8> {
            let mut taken = vec![0u8; count];
            stream.read_exact(&mut taken).unwrap_or_else(|error| {
                panic!("case {case:?}: the broker must answer {count} bytes, got {error}")
            });
            taken
        };
        let length = read_exact(4, &mut stream);
        let length = i32::from_be_bytes([length[0], length[1], length[2], length[3]]);
        let frame = read_exact(usize::try_from(length).unwrap_or(0), &mut stream);
        // The version 1 answer: the correlation id of the response header, then one result per
        // topic — its name, its error code and the message that goes with it.
        let mut at = 4usize;
        let results = int32(&case, &frame, &mut at);
        assert_eq!(
            results, 1,
            "case {case:?}: one requested topic must be answered once, got {results}"
        );
        let name = usize::try_from(int16(&case, &frame, &mut at)).unwrap_or(0);
        at += name;
        let error_code = int16(&case, &frame, &mut at);
        let message = int16(&case, &frame, &mut at);
        let error_message = usize::try_from(message).ok().map(|length| {
            let taken = frame.get(at..at + length).unwrap_or_default();
            String::from_utf8_lossy(taken).to_string()
        });
        Created {
            error_code,
            error_message,
        }
    })
    .await
    .expect("the exchange runs to completion")
}

/// Poll the group `name` until it holds at least `count` events, and answer them.
async fn until_at_least(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    count: usize,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let events = events_in(router, name).await;
        if events.len() >= count {
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {name:?} must hold at least {count} broker log events, it \
             holds {events:?}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// Which of the service's cluster reads a client polls its cluster's bring-up with.
///
/// Source: the operations whose answer reports a cluster — the two describes
/// (`DescribeCluster`, `DescribeClusterV2`), the two listings (`ListClusters`,
/// `ListClustersV2`) and the node listing (`ListNodes`), with the `http` binding of each as
/// `smithy_query(query="operation", operation="…")` states it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    DescribeCluster,
    DescribeClusterV2,
    ListClusters,
    ListClustersV2,
    ListNodes,
}

impl Reader {
    /// What this read answers, and whether it reports the cluster as up: the state the two
    /// describes and the two listings carry, and — for the node listing, whose answer carries
    /// no state — a page of the broker nodes a cluster has only once it is `ACTIVE`.
    async fn reports_up(self, router: &MultiServiceRouter, cluster_arn: &str) -> (bool, Value) {
        let uri = match self {
            Self::DescribeCluster => format!("/v1/clusters/{}", label(cluster_arn)),
            Self::DescribeClusterV2 => format!("/api/v2/clusters/{}", label(cluster_arn)),
            Self::ListClusters => "/v1/clusters".to_string(),
            Self::ListClustersV2 => "/api/v2/clusters".to_string(),
            Self::ListNodes => format!("/v1/clusters/{}/nodes", label(cluster_arn)),
        };
        let (_status, answered) = kafka(router, "GET", &uri, None).await;
        let up = match self {
            Self::DescribeCluster | Self::DescribeClusterV2 => {
                answered.pointer("/clusterInfo/state").and_then(Value::as_str) == Some("ACTIVE")
            }
            Self::ListClusters | Self::ListClustersV2 => answered
                .get("clusterInfoList")
                .and_then(Value::as_array)
                .is_some_and(|clusters| {
                    clusters.iter().any(|cluster| {
                        cluster.get("clusterArn").and_then(Value::as_str) == Some(cluster_arn)
                            && cluster.get("state").and_then(Value::as_str) == Some("ACTIVE")
                    })
                }),
            Self::ListNodes => answered
                .get("nodeInfoList")
                .and_then(Value::as_array)
                .is_some_and(|nodes| !nodes.is_empty()),
        };
        (up, answered)
    }
}

/// Poll `reader` until it reports the cluster as up, and answer what it last read.
async fn until_reported_up(
    router: &MultiServiceRouter,
    case: &str,
    reader: Reader,
    cluster_arn: &str,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (up, answered) = reader.reports_up(router, cluster_arn).await;
        if up {
            return answered;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {reader:?} must report the cluster up, last read {answered}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// Poll `DescribeClusterV2` until the cluster reports `ACTIVE`, and answer that answer.
async fn until_active(router: &MultiServiceRouter, case: &str, cluster_arn: &str) -> Value {
    let uri = format!("/api/v2/clusters/{}", label(cluster_arn));
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, described) = kafka(router, "GET", &uri, None).await;
        if described.pointer("/clusterInfo/state").and_then(Value::as_str) == Some("ACTIVE") {
            return described;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the cluster must reach ACTIVE, last read {status} {described}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// Poll the group `name` until every one of `wanted` is in a broker log line it holds, and
/// answer the events it then holds.
async fn until_lines(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    wanted: &[String],
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let events = events_in(router, name).await;
        let held = |line: &String| {
            events
                .iter()
                .any(|(_, message)| message.contains(line.as_str()))
        };
        if wanted.iter().all(held) {
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the group {name:?} must hold a broker log line for each of \
             {wanted:?}, it holds {events:?}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// Poll the bucket `bucket` until it holds a key `before` did not, and answer that key.
async fn until_new_key(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    before: &[String],
) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let keys = keys_in(router, bucket).await;
        if let Some(fresh) = keys.iter().find(|key| !before.contains(key)) {
            return fresh.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the bucket {bucket:?} must hold an object the wire create \
             delivered, it holds {keys:?} and held {before:?}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// Assert the group `name` holds no event and no stream, looked at repeatedly so a delivery
/// that merely arrives later would still be caught.
async fn assert_stays_empty(router: &MultiServiceRouter, case: &str, name: &str, what: &str) {
    for look in 0..QUIET_LOOKS {
        let events = events_in(router, name).await;
        let streams = streams_in(router, name).await;
        assert!(
            events.is_empty() && streams.is_empty(),
            "case {case:?}: {what} {name:?} must hold no event and no stream (look {look}), \
             it holds {events:?} and {streams:?}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// Assert the bucket `bucket` holds no key `before` did not, looked at repeatedly.
async fn assert_no_new_key(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    before: &[String],
) {
    for look in 0..QUIET_LOOKS {
        let keys = keys_in(router, bucket).await;
        let fresh: Vec<&String> = keys.iter().filter(|key| !before.contains(key)).collect();
        assert!(
            fresh.is_empty(),
            "case {case:?}: the bucket {bucket:?} must receive nothing (look {look}), it gained \
             {fresh:?}"
        );
        tokio::time::sleep(PROBE).await;
    }
}

/// RULE: a topic created over the Apache Kafka wire protocol at the published bootstrap
/// address makes the broker that served the frame write one line per partition log it
/// created, and those lines reach exactly the destinations the cluster's own
/// `LoggingInfo.BrokerLogs` enables and names — read back with no control-plane call in
/// between.
#[tokio::test]
async fn a_wire_created_topic_is_logged_to_exactly_the_declared_destinations() {
    let router = emulator();
    let rows = rows();

    // Every row's destinations first, so each cluster is created with the groups and the
    // bucket it declares already there — which is the position a client is in.
    for row in &rows {
        given_log_group(&router, row.case, &row.wired_group()).await;
        given_log_group(&router, row.case, &row.unwired_group()).await;
        given_bucket(&router, row.case, &row.bucket()).await;
    }

    // Then every row's cluster, created together so one wait covers the spans the creates
    // armed.
    let mut created: Vec<String> = Vec::new();
    for row in &rows {
        let body = json!({
            "clusterName": row.cluster(),
            "kafkaVersion": KAFKA_VERSION,
            "numberOfBrokerNodes": SUBNETS.len(),
            "brokerNodeGroupInfo": {
                "instanceType": INSTANCE_TYPE,
                "clientSubnets": SUBNETS,
            },
            // Clients reach these brokers in the clear, unauthenticated, so the client below
            // dials one socket and speaks the protocol without a credential.
            "encryptionInfo": {
                "encryptionInTransit": { "clientBroker": "PLAINTEXT", "inCluster": true },
            },
            "clientAuthentication": { "unauthenticated": { "enabled": true } },
            "loggingInfo": row.logging_info(),
        });
        let (status, answered) = kafka(&router, "POST", "/v1/clusters", Some(body)).await;
        assert_eq!(
            status, 200,
            "case {:?}: CreateCluster must be accepted, got {status} {answered}",
            row.case
        );
        let arn = answered
            .get("clusterArn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the create must report a clusterArn, got {answered}",
                    row.case
                )
            })
            .to_string();
        created.push(arn);
    }

    for (row, cluster_arn) in rows.iter().zip(&created) {
        let case = row.case;

        // The cluster reaches ACTIVE and reports back exactly the LoggingInfo it was created
        // with: the destinations a reader sees are the ones the delivery uses.
        let described = until_active(&router, case, cluster_arn).await;
        assert_eq!(
            described
                .pointer("/clusterInfo/provisioned/loggingInfo")
                .cloned(),
            Some(row.logging_info()),
            "case {case:?}: DescribeClusterV2 must report the declared LoggingInfo, got \
             {described}"
        );

        // The address the control plane publishes for the plaintext access method, one pair
        // per broker node.
        let (status, published) = kafka(
            &router,
            "GET",
            &format!("/v1/clusters/{}/bootstrap-brokers", label(cluster_arn)),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetBootstrapBrokers must succeed, got {status} {published}"
        );
        let bootstrap = published
            .get("bootstrapBrokerString")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: a PLAINTEXT cluster must publish a bootstrap string, got \
                     {published}"
                )
            })
            .to_string();
        let pairs: Vec<&str> = bootstrap.split(',').map(str::trim).collect();
        assert_eq!(
            pairs.len(),
            SUBNETS.len(),
            "case {case:?}: expected one host:port pair per broker node, got {bootstrap:?}"
        );

        // What the bring-up already delivered, so what the WIRE create delivers is told apart
        // from it: the lines the brokers wrote as they came up reached their destinations on
        // the reads above.
        let wired = row.wired_group();
        let bucket = row.bucket();
        let before_keys = keys_in(&router, &bucket).await;

        // The client dials the first published pair and creates its topic over the protocol.
        // Nothing of this emulator's control plane is called again until the destinations are
        // read below, so what delivers the lines is the broker that answered this frame.
        let answered = created_over_the_wire(
            case,
            pairs[0],
            &row.topic(),
            row.partitions,
            i16::try_from(SUBNETS.len()).expect("a small replication factor"),
        )
        .await;
        assert_eq!(
            answered.error_code,
            0,
            "case {case:?}: the broker must create the topic, got error code {} {:?}",
            answered.error_code,
            answered.error_message
        );

        let wanted: Vec<String> = (0..row.partitions).map(|at| row.partition_log(at)).collect();
        if !row.enabled {
            // A destination whose own `Enabled` is false receives nothing, however the
            // broker was driven.
            assert_stays_empty(&router, case, &wired, "the named but disabled log group").await;
            assert_no_new_key(&router, case, &bucket, &before_keys).await;
            assert_stays_empty(&router, case, &row.unwired_group(), "the unwired log group").await;
            continue;
        }

        // THE GROUP LEG: one line per partition log the create made, each the broker's own
        // log4j line, all in one stream of the wired group.
        let events = until_lines(&router, case, &wired, &wanted).await;
        for line in &wanted {
            let held = events
                .iter()
                .find(|(_, message)| message.contains(line.as_str()))
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the wired group must hold {line:?}, it holds {events:?}")
                });
            assert!(
                is_broker_log_line(&held.1),
                "case {case:?}: a delivered event must be an Apache Kafka broker log line, got \
                 {:?}",
                held.1
            );
        }
        let streams: Vec<&String> = events.iter().map(|(stream, _)| stream).collect();
        assert!(
            streams.iter().all(|stream| stream.contains(&row.cluster())),
            "case {case:?}: every delivered stream must name the cluster its lines came from, \
             got {streams:?}"
        );

        // THE BUCKET LEG: the same create delivered an object under the declared prefix, and
        // it is a gzip stream carrying bytes rather than an empty file.
        let key = until_new_key(&router, case, &bucket, &before_keys).await;
        assert!(
            key.starts_with(&row.delivered_prefix()),
            "case {case:?}: a delivered object must sit under {:?}, got {key:?}",
            row.delivered_prefix()
        );
        let body = object(&router, case, &bucket, &key).await;
        assert!(
            body.len() > GZIP_MAGIC.len() + 8 && body[..2] == GZIP_MAGIC,
            "case {case:?}: the delivered object {key:?} must be a gzip stream, got {} bytes \
             starting {:?}",
            body.len(),
            body.get(..2)
        );
        // RFC 1952's trailer: the last four bytes are the uncompressed size, little-endian.
        // A non-zero one is a file that really carries the broker's lines.
        let trailer = &body[body.len() - 4..];
        let uncompressed = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
        assert!(
            uncompressed > 0,
            "case {case:?}: the delivered object {key:?} must carry the lines it was written \
             for, its gzip trailer states {uncompressed} uncompressed bytes"
        );

        // And the group nothing named receives neither an event nor a stream.
        assert_stays_empty(&router, case, &row.unwired_group(), "the unwired log group").await;
    }
}

/// RULE: every operation that REPORTS a cluster hands over the lines its brokers wrote before
/// it answers, so a client that polls ANY of the service's cluster reads until the cluster is
/// up and then reads the destinations finds those lines there — the delivery does not wait for
/// one particular later call.
///
/// Each row polls with a different read and makes NO other call to this service afterwards:
/// what delivers the lines is the read the row polled with. Each row gets an engine of its own,
/// because a listing settles every cluster of the Region and one row must not be the call that
/// hands over another row's lines.
#[tokio::test]
async fn the_lines_are_delivered_by_whichever_cluster_read_a_client_polls_with() {
    // The rows span the operations whose answer reports a cluster; the recorded case polls
    // with `DescribeClusterV2`.
    let rows: &[(&str, &str, Reader)] = &[
        ("polled with DescribeCluster", "v1", Reader::DescribeCluster),
        (
            "polled with DescribeClusterV2",
            "v2",
            Reader::DescribeClusterV2,
        ),
        ("polled with ListClusters", "list", Reader::ListClusters),
        (
            "polled with ListClustersV2",
            "list-v2",
            Reader::ListClustersV2,
        ),
        ("polled with ListNodes", "nodes", Reader::ListNodes),
    ];

    for (case, name, reader) in rows {
        let router = emulator();
        let wired = format!("msk-polled-logs-{name}-wired");
        let unwired = format!("msk-polled-logs-{name}-unwired");
        let bucket = format!("msk-polled-logs-{name}");
        let prefix = format!("{name}/broker-logs");
        given_log_group(&router, case, &wired).await;
        given_log_group(&router, case, &unwired).await;
        given_bucket(&router, case, &bucket).await;

        let logging = json!({
            "brokerLogs": {
                "cloudWatchLogs": { "enabled": true, "logGroup": wired },
                "s3": { "enabled": true, "bucket": bucket, "prefix": prefix },
                "firehose": { "enabled": false },
            }
        });
        let (status, answered) = kafka(
            &router,
            "POST",
            "/v1/clusters",
            Some(json!({
                "clusterName": format!("msk-polled-logs-{name}"),
                "kafkaVersion": KAFKA_VERSION,
                "numberOfBrokerNodes": SUBNETS.len(),
                "brokerNodeGroupInfo": {
                    "instanceType": INSTANCE_TYPE,
                    "clientSubnets": SUBNETS,
                },
                "encryptionInfo": {
                    "encryptionInTransit": { "clientBroker": "PLAINTEXT", "inCluster": true },
                },
                "clientAuthentication": { "unauthenticated": { "enabled": true } },
                "loggingInfo": logging,
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateCluster must be accepted, got {status} {answered}"
        );
        let cluster_arn = answered
            .get("clusterArn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the create must report a clusterArn, got {answered}")
            })
            .to_string();

        // The client polls with THIS read until the cluster is up, and then calls nothing of
        // this service again: every assertion below reads a destination.
        until_reported_up(&router, case, *reader, &cluster_arn).await;

        // THE GROUP LEG: the lines the cluster's brokers wrote as they came up, one stream per
        // broker node, every event an Apache Kafka broker log line.
        let events = until_at_least(&router, case, &wired, SUBNETS.len()).await;
        for (stream, message) in &events {
            assert!(
                is_broker_log_line(message),
                "case {case:?}: a delivered event must be an Apache Kafka broker log line, got \
                 {message:?} in {stream:?}"
            );
            assert!(
                stream.contains(&format!("msk-polled-logs-{name}")),
                "case {case:?}: a delivered stream must name the cluster its lines came from, \
                 got {stream:?}"
            );
        }
        let mut streams: Vec<&String> = events.iter().map(|(stream, _)| stream).collect();
        streams.sort_unstable();
        streams.dedup();
        assert_eq!(
            streams.len(),
            SUBNETS.len(),
            "case {case:?}: each broker node of the cluster must have written its own lines, \
             got {streams:?}"
        );
        assert!(
            events
                .iter()
                .any(|(_, message)| message.contains("KafkaServer")),
            "case {case:?}: the brokers' own lifecycle lines must be among the delivered \
             events, got {events:?}"
        );

        // THE BUCKET LEG: the same read delivered them as an object under the declared prefix.
        let key = until_new_key(&router, case, &bucket, &[]).await;
        let expected = format!(
            "{prefix}/{DELIVERED_LOGS_SEGMENT}/{ACCOUNT}/{BROKER_LOGS_SEGMENT}/{REGION}/"
        );
        assert!(
            key.starts_with(&expected),
            "case {case:?}: a delivered object must sit under {expected:?}, got {key:?}"
        );
        let body = object(&router, case, &bucket, &key).await;
        assert!(
            body.len() > GZIP_MAGIC.len() + 8 && body[..2] == GZIP_MAGIC,
            "case {case:?}: the delivered object {key:?} must be a gzip stream, got {} bytes \
             starting {:?}",
            body.len(),
            body.get(..2)
        );
        // RFC 1952's trailer: the last four bytes are the uncompressed size, little-endian.
        let trailer = &body[body.len() - 4..];
        let uncompressed = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
        assert!(
            uncompressed > 0,
            "case {case:?}: the delivered object {key:?} must carry the lines it was written \
             for, its gzip trailer states {uncompressed} uncompressed bytes"
        );

        // And the group nothing named receives neither an event nor a stream.
        assert_stays_empty(&router, case, &unwired, "the unwired log group").await;
    }
}
