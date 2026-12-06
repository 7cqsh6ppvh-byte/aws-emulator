// SPDX-License-Identifier: CC0-1.0

//! What `PutSubscriptionFilter` tells a client apart: a test delivery the destination's own
//! service JUDGED and refused under the configured role, from one no service could judge at all.
//!
//! RULE: the put validates the wiring it is asked to configure by writing one test record to
//! `destinationArn` under `roleArn` ("an IAM role that grants CloudWatch Logs permissions to
//! deliver ingested log events to the destination stream"), and the refusal of a configuration
//! that record could not be delivered for carries THE ANSWER THAT DECIDED IT. Where a document in
//! force judged the write and withheld it, that answer is the authorization answer of the service
//! owning the destination: the session the write is made as (a role is acted as through a session,
//! so `arn:aws:sts::<account>:assumed-role/<role name>/<session>` of the configuration's own
//! role), the action that service authorizes the write under, the destination resource the request
//! named, and which document withheld it. The stream-state wording — the answer a RETRY resolves —
//! is reserved for a configuration whose write nothing judged, a role this service cannot assume
//! at all leaving the destination's service with nothing to answer. Either refusal stores no
//! filter and writes no record. A configuration the write IS allowed for is stored, reported back,
//! and the record reaches the stream.
//!
//! So a client reading one refusal can tell a destination still coming up (retry it) from a grant
//! the delivery role is missing (the policy has to change), and the two never share one sentence.
//!
//! The rows differ along what the rule generalises over: what the role's own permissions state
//! about the write (nothing at all, the write on ANOTHER row's equally usable stream, the batch
//! sibling of the write, the write itself, every action of that service on every resource) and
//! whether the role is one this service may assume for the log group at all — the one dimension
//! that moves the refusal from the authorization answer to the stream-state sentence while
//! everything about stream and grant stays in place. Every row's stream is created and waited for
//! BEFORE any put, so no row's answer can be explained by the state of a stream, and the rows that
//! are served deliver through theirs.
//!
//! This suite needs CloudWatch Logs, IAM and Kinesis on one engine — CloudWatch Logs reaches IAM
//! and the destination through the in-process callback, so a single-service router has neither to
//! ask — which is why it lives here rather than in the CloudWatch Logs crate. The neighbouring
//! `logs_subscription_filter_refusal_names_the_withheld_write.rs` grades which DOCUMENT the
//! authorization answer names; this one grades which of the two sentences a configuration earns,
//! and that a served one delivers.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use service_com_amazonaws_kinesis_kinesis_20131202::state::{
    shard_id, SHARD_ITERATOR_TYPE_TRIM_HORIZON, STREAM_ACTIVE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::form_encode;

/// The Region every request here is signed for, and the one every ARN below names.
const REGION: &str = "us-west-2";

/// The class a put refuses a configuration whose test delivery could not be made with.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The name of the session a write to a subscription destination is made as, which is the identity
/// an authorization refusal of that write is about. Stated here independently of the crate under
/// test.
const DELIVERY_SESSION: &str = "CloudWatchLogsSubscriptionDelivery";

/// The action a Kinesis data stream's own service authorizes the write of one record under, and
/// the sibling that does not cover it: `PutRecord` writes one record, `PutRecords` is the batch
/// operation. Source: `PutDestination$roleArn` — "grants CloudWatch Logs permissions to call the
/// Amazon Kinesis PutRecord operation on the destination stream".
const PUT_RECORD: &str = "kinesis:PutRecord";
const PUT_RECORDS: &str = "kinesis:PutRecords";

/// The service principal a delivery role has to admit for CloudWatch Logs to assume it, and one
/// that admits another service instead.
const LOGS_PRINCIPAL: &str = "logs.amazonaws.com";
const OTHER_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The filter every row configures, the pattern it carries (the empty pattern selects every event
/// of a batch), and the log stream a served row's events are ingested into.
const FILTER: &str = "to-stream";
const PATTERN: &str = "";
const LOG_STREAM: &str = "instance-one";

/// The line a served row ingests, which the filter above selects.
const LINE: &str = "ERROR disk full";

/// How long a wait for a stream to report itself usable is given, and how often it looks again.
/// Generous on purpose: what a row needs is the CONDITION that the stream can take a record, never
/// how fast the host reaches it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The three services this rule spans, on ONE shared engine, with request authentication off: each
/// call carries a credential scope (which is what names the Region) without a computed signature.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_kinesis_kinesis_20131202::EmulatedService::new(engine),
        );
        Self { router }
    }

    /// Send one request to the service `signing_name` serves, answering its status and body text.
    async fn send(
        &self,
        signing_name: &str,
        content_type: &str,
        target: Option<&str>,
        body: String,
    ) -> (u16, String) {
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
            .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/\
                     aws4_request, SignedHeaders=host;x-amz-date, Signature=deadbeef"
                ),
            )
            .header("content-type", content_type);
        if let Some(target) = target {
            request = request.header("x-amz-target", target);
        }
        let request = request
            .body(bytes::Bytes::from(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        (status, String::from_utf8_lossy(response.body()).to_string())
    }

    /// One `awsJson1_1` operation, answering its status and parsed body.
    async fn json(
        &self,
        signing_name: &str,
        prefix: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let (status, text) = self
            .send(
                signing_name,
                "application/x-amz-json-1.1",
                Some(&format!("{prefix}.{operation}")),
                body.to_string(),
            )
            .await;
        let parsed = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One CloudWatch Logs operation.
    async fn logs(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.json("logs", "Logs_20140328", operation, body).await
    }

    /// One CloudWatch Logs operation that must succeed.
    async fn logs_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.logs(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: logs {operation} must succeed, got {status} {parsed}"
        );
        parsed
    }

    /// One Kinesis operation that must succeed.
    async fn kinesis_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self
            .json("kinesis", "Kinesis_20131202", operation, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: kinesis {operation} must succeed, got {status} {parsed}"
        );
        parsed
    }

    /// One `awsQuery` IAM action that must succeed, its parameters percent-encoded so a policy
    /// document's braces and quotes survive the form body.
    async fn iam_ok(&self, case: &str, action: &str, parameters: &[(&str, String)]) {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in parameters {
            body.push('&');
            body.push_str(name);
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let (status, answered) = self
            .send("iam", "application/x-www-form-urlencoded", None, body)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: IAM {action} must succeed, got {status} {answered}"
        );
    }

    /// Ask Kinesis for a one-shard data stream named `name`.
    async fn create_stream(&self, case: &str, name: &str) {
        self.kinesis_ok(
            case,
            "CreateStream",
            &json!({"StreamName": name, "ShardCount": 1}),
        )
        .await;
    }

    /// Wait until the stream `name` reports itself usable, answering the `StreamARN` Kinesis itself
    /// reports for it. The CONDITION is what is waited for rather than a span of the clock: a
    /// create arms a transition the emulator's clock owes, and this looks again until the stream
    /// reports it has been made or [`SETTLE_DEADLINE`] has passed.
    async fn active_stream(&self, case: &str, name: &str) -> String {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let summary = self
                .kinesis_ok(case, "DescribeStreamSummary", &json!({"StreamName": name}))
                .await;
            let reported = &summary["StreamDescriptionSummary"];
            if reported["StreamStatus"].as_str() == Some(STREAM_ACTIVE) {
                return reported["StreamARN"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: an ACTIVE stream reports its ARN, got {summary}")
                    })
                    .to_string();
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected stream {name:?} to reach {STREAM_ACTIVE}, last reported \
                 {summary}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// The subscription filters the log group `group` holds.
    async fn held_filters(&self, case: &str, group: &str) -> Vec<Value> {
        self.logs_ok(
            case,
            "DescribeSubscriptionFilters",
            &json!({"logGroupName": group}),
        )
        .await["subscriptionFilters"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    /// The PARTITION KEY of every record the one-shard stream `name` holds, from its oldest
    /// retained one.
    ///
    /// The key is what tells the two writes of one row apart without decompressing anything: the
    /// test message a put validates a destination with is keyed on the log group it validates the
    /// filter for, and an envelope of log data grouped by log stream on the log stream it came from
    /// ("By default, log data is grouped by log stream").
    async fn delivered_keys(&self, case: &str, name: &str) -> Vec<String> {
        let iterator = self
            .kinesis_ok(
                case,
                "GetShardIterator",
                &json!({
                    "StreamName": name,
                    "ShardId": shard_id(0),
                    "ShardIteratorType": SHARD_ITERATOR_TYPE_TRIM_HORIZON,
                }),
            )
            .await["ShardIterator"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: GetShardIterator reports an iterator"))
            .to_string();
        self.kinesis_ok(
            case,
            "GetRecords",
            &json!({"ShardIterator": iterator, "Limit": 100}),
        )
        .await["Records"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|record| {
                record["PartitionKey"]
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: a record carries a PartitionKey"))
                    .to_string()
            })
            .collect()
    }
}

/// The wire error code of an `awsJson` error body (`__type`, which may carry a namespace).
fn error_code(body: &Value) -> String {
    let raw = body["__type"].as_str().unwrap_or_default();
    raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string()
}

/// A trust document admitting `principal` to assume the role.
fn trust(principal: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": {"Service": principal},
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// One identity-based document with a single statement over one action and one resource.
fn identity_policy(effect: &str, action: &str, resource: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{"Effect": effect, "Action": action, "Resource": resource}],
    })
    .to_string()
}

/// The ARN of the Kinesis data stream `name`, in the Region every call here is signed for.
fn stream_arn(name: &str) -> String {
    format!(
        "arn:aws:kinesis:{REGION}:{}:stream/{name}",
        engine::emulator_account_id()
    )
}

/// The IAM role ARN of this account that `name` names. An IAM ARN carries no Region.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// The ARN of the session that role is acted as: the role's own name and the session this service
/// opens to write a subscription destination.
fn session_arn(name: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{name}/{DELIVERY_SESSION}",
        engine::emulator_account_id()
    )
}

/// The stream the row `name` delivers to, and the log group its filter is put on.
fn stream_of(name: &str) -> String {
    format!("probe-{name}")
}
fn group_of(name: &str) -> String {
    format!("/aws/emulator/{name}")
}

/// The whole refusal of a configuration whose test delivery a document in force JUDGED and
/// withheld, nothing readable granting the write: the delivery this service could not make, then
/// the authorization answer of the service owning the destination — the session the write is made
/// as for the role NAMED `role`, the action that service authorizes it under, the destination the
/// request named, and IAM's default deny, which names the action nothing granted.
fn withheld_write_refusal(role: &str, action: &str, destination: &str) -> String {
    format!(
        "Could not deliver test message to specified Kinesis stream. User: {} is not authorized \
         to perform: {action} on resource: {destination} because no identity-based policy allows \
         the {action} action",
        session_arn(role)
    )
}

/// The whole refusal of a configuration whose test delivery NOTHING judged — fixed text, naming no
/// value of the request: the state of the stream is what a client is sent to check, which is the
/// one answer a retry resolves.
const STREAM_STATE_REFUSAL: &str = "Could not deliver test message to specified Kinesis stream. \
                                    Check if the given Kinesis stream is in ACTIVE state.";

/// One in-window event timestamp: the ingestion window reaches 14 days back, so an hour ago is
/// comfortably inside it.
fn an_hour_ago() -> i64 {
    let now = i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_millis(),
    )
    .expect("the epoch milliseconds fit in an i64");
    now - 60 * 60 * 1_000
}

/// What a row's configuration earns, and so which sentence — or which stored filter — it is graded
/// by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// A document in force judged the write and withheld it, so the refusal carries that
    /// authorization answer.
    WithheldWrite,
    /// Nothing judged the write — the role is not one this service may assume — so the refusal is
    /// the stream-state sentence.
    Unjudged,
    /// The write is allowed: the filter is stored and the record reaches the stream.
    Served,
}

/// One row: what IAM holds for the row's delivery role, and what the put that names it earns.
struct Row {
    case: &'static str,
    /// The row's own suffix: its role, stream and log group are named from it, so no row collides
    /// with another.
    name: &'static str,
    /// The service principal the role's trust document admits.
    trusted: &'static str,
    /// The role's own inline permissions document, if it carries one.
    inline: Option<String>,
    outcome: Outcome,
}

fn rows() -> Vec<Row> {
    let own = |name: &str| stream_arn(&stream_of(name));
    vec![
        // The recorded case: a role created moments earlier, trusted by this service, holding no
        // permissions document at all, against a stream that is demonstrably usable.
        Row {
            case: "a delivery role carrying no permissions document at all",
            name: "granted-nothing",
            trusted: LOGS_PRINCIPAL,
            inline: None,
            outcome: Outcome::WithheldWrite,
        },
        // The grant is in force and names ANOTHER row's equally usable stream, so what the refusal
        // names has to be the destination THIS request carried.
        Row {
            case: "a delivery role allowed the write on another row's usable stream",
            name: "other-stream",
            trusted: LOGS_PRINCIPAL,
            inline: Some(identity_policy("Allow", PUT_RECORD, &own("granted-nothing"))),
            outcome: Outcome::WithheldWrite,
        },
        // The batch sibling is not the action one delivered record is authorized under, so the
        // refusal names the action that is.
        Row {
            case: "a delivery role allowed only the batch sibling of the write",
            name: "batch-only",
            trusted: LOGS_PRINCIPAL,
            inline: Some(identity_policy("Allow", PUT_RECORDS, &own("batch-only"))),
            outcome: Outcome::WithheldWrite,
        },
        // Everything about stream and grant is in place and only the ASSUME is not, so no service
        // answered anything about the write: this is the one row answered with the stream-state
        // sentence.
        Row {
            case: "a delivery role allowed the write but assumable by another service only",
            name: "unassumable",
            trusted: OTHER_PRINCIPAL,
            inline: Some(identity_policy("Allow", PUT_RECORD, &own("unassumable"))),
            outcome: Outcome::Unjudged,
        },
        // The positive controls: the write is allowed, so the stream state was never what decided
        // any row above.
        Row {
            case: "a delivery role allowed the write on the stream it delivers to",
            name: "granted-the-write",
            trusted: LOGS_PRINCIPAL,
            inline: Some(identity_policy(
                "Allow",
                PUT_RECORD,
                &own("granted-the-write"),
            )),
            outcome: Outcome::Served,
        },
        Row {
            case: "a delivery role allowed every action of that service on every resource",
            name: "granted-everything",
            trusted: LOGS_PRINCIPAL,
            inline: Some(identity_policy("Allow", "kinesis:*", "*")),
            outcome: Outcome::Served,
        },
    ]
}

/// RULE: the refusal states the answer that decided the test delivery — the authorization answer
/// where a document in force withheld the write, the stream state where nothing judged it — and a
/// configuration the write is allowed for is stored and delivers.
#[tokio::test]
async fn a_refusal_tells_a_withheld_write_from_a_stream_to_check() {
    let aws = Emulator::new();
    let rows = rows();

    // Every row's destination exists and can take a record before any put is made, so nothing a
    // row is answered with can be explained by the state of its stream. The creates are made
    // together and then waited for, so one pass covers the transitions they armed.
    for row in &rows {
        aws.create_stream(row.case, &stream_of(row.name)).await;
    }
    for row in &rows {
        let reported = aws.active_stream(row.case, &stream_of(row.name)).await;
        assert_eq!(
            reported,
            stream_arn(&stream_of(row.name)),
            "case {:?}: the stream's own ARN is derived from its name, got {reported}",
            row.case
        );
    }

    for row in &rows {
        let case = row.case;
        let group = group_of(row.name);
        let destination = stream_arn(&stream_of(row.name));
        let role = role_arn(row.name);

        aws.iam_ok(
            case,
            "CreateRole",
            &[
                ("RoleName", row.name.to_string()),
                ("AssumeRolePolicyDocument", trust(row.trusted)),
            ],
        )
        .await;
        if let Some(document) = &row.inline {
            aws.iam_ok(
                case,
                "PutRolePolicy",
                &[
                    ("RoleName", row.name.to_string()),
                    ("PolicyName", "delivery".to_string()),
                    ("PolicyDocument", document.clone()),
                ],
            )
            .await;
        }
        aws.logs_ok(case, "CreateLogGroup", &json!({"logGroupName": &group}))
            .await;
        aws.logs_ok(
            case,
            "CreateLogStream",
            &json!({"logGroupName": &group, "logStreamName": LOG_STREAM}),
        )
        .await;

        let (status, body) = aws
            .logs(
                "PutSubscriptionFilter",
                &json!({
                    "logGroupName": &group,
                    "filterName": FILTER,
                    "filterPattern": PATTERN,
                    "destinationArn": &destination,
                    "roleArn": &role,
                }),
            )
            .await;

        if row.outcome == Outcome::Served {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the put to be served, got {status} {body}"
            );
            // The stored filter, read back through the group's own reader: the configuration the
            // put was handed is what the group holds.
            let held = aws.held_filters(case, &group).await;
            let names: Vec<String> = held
                .iter()
                .map(|filter| {
                    filter["filterName"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .collect();
            assert_eq!(
                names,
                vec![FILTER.to_string()],
                "case {case:?}: expected the group to hold {FILTER:?}, got {names:?}"
            );
            assert_eq!(
                (
                    held[0]["destinationArn"].as_str(),
                    held[0]["roleArn"].as_str()
                ),
                (Some(destination.as_str()), Some(role.as_str())),
                "case {case:?}: expected the stored filter to carry {destination} under {role}, \
                 got {}",
                held[0]
            );

            // One batch through the configured filter: the stream holds the test message the put
            // validated it with, keyed on the log group, and then the batch's envelope, keyed on
            // the log stream it came from.
            aws.logs_ok(
                case,
                "PutLogEvents",
                &json!({
                    "logGroupName": &group,
                    "logStreamName": LOG_STREAM,
                    "logEvents": [{"timestamp": an_hour_ago(), "message": LINE}],
                }),
            )
            .await;
            let keys = aws.delivered_keys(case, &stream_of(row.name)).await;
            assert_eq!(
                keys,
                vec![group.clone(), LOG_STREAM.to_string()],
                "case {case:?}: expected the stream to hold the test message and the envelope \
                 keyed {:?}, got {keys:?}",
                vec![group.clone(), LOG_STREAM.to_string()]
            );
            continue;
        }

        let expected = match row.outcome {
            Outcome::WithheldWrite => withheld_write_refusal(row.name, PUT_RECORD, &destination),
            _ => STREAM_STATE_REFUSAL.to_string(),
        };
        assert_eq!(
            status, 400,
            "case {case:?}: expected the put to be refused, got {status} {body}"
        );
        assert_eq!(
            (error_code(&body).as_str(), body["message"].as_str()),
            (INVALID_PARAMETER, Some(expected.as_str())),
            "case {case:?}: expected {INVALID_PARAMETER} {expected:?}, got {body}"
        );
        let held = aws.held_filters(case, &group).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a refused put stores no filter, got {held:?}"
        );
        let keys = aws.delivered_keys(case, &stream_of(row.name)).await;
        assert!(
            keys.is_empty(),
            "case {case:?}: a refused put writes no record to the destination, got {keys:?}"
        );
    }
}
