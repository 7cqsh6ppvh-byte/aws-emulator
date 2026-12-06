// SPDX-License-Identifier: CC0-1.0

//! What an EVENT-MODE Glue crawl does with a message on its event queue that no object change
//! can be read out of, when the queue's OWN `RedrivePolicy` names the dead-letter queue the
//! crawler's Amazon S3 target does.
//!
//! RULE: an event-mode crawl CONSUMES the queue its Amazon S3 target names — every message
//! waiting there is received and deleted by the receive that read it, whether or not a change
//! could be read out of its body — and it publishes NOTHING to the dead-letter queue that target
//! names beside it: a body the crawl could read no object change out of is discarded, so it
//! neither stays on the event queue as a message the next crawl is told about again nor reaches
//! the dead-letter queue. Because the message is deleted by its FIRST delivery, the event queue's
//! own `RedrivePolicy` never counts a second one either, so a dead-letter queue named by that
//! policy stays empty as well. The crawl itself is still carried out: the crawler returns to
//! `READY` with `LastCrawl.Status` `SUCCEEDED`, the catalog gains nothing from the unreadable
//! body, and a well-formed notification queued afterwards is consumed by the next crawl and adds
//! exactly the partition for the key it names.
//!
//! Sources: `S3Target$EventQueueArn` ("a valid Amazon SQS ARN"), `S3Target$DlqEventQueueArn` ("a
//! valid Amazon dead-letter SQS ARN"), `RecrawlPolicy$RecrawlBehavior` `CRAWL_EVENT_MODE`
//! ("specifies crawling only the changes identified by Amazon S3 events"), `Crawler$State`,
//! `LastCrawlInfo$Status`, and Amazon SQS's `RedrivePolicy` queue attribute, whose
//! `maxReceiveCount` is "the number of times a message is delivered to the source queue before
//! being moved to the dead-letter queue".
//!
//! WHY the suite lives here: five crates have to agree for the rule to hold — IAM answers for the
//! crawl role, Amazon S3 holds the data the walk reads, Amazon SQS serves both the event queue
//! the crawl drains and the dead-letter queue its redrive policy names, AWS Glue serves the crawl
//! and the catalog, and STS resolves the caller every one of those decisions is taken against. A
//! crate-local suite can only ever see one side of that.
//!
//! WHAT IT ADDS beside `glue_event_mode_crawl_dead_letter_queue.rs`, which pins the same discard
//! contract over the FORMS an unreadable body takes: here the rows differ along the two axes that
//! one holds fixed — the LAYOUT of the crawled data (a table folder above the partition folders,
//! so the include path's candidates are one dataset; and partition folders directly under the
//! include path) and whether the event queue's own `RedrivePolicy` would dead-letter a message
//! after a single delivery. Those are the shapes a client wires when it drives incremental crawls
//! from Amazon S3 event notifications, and that policy is the second route by which a message
//! could reach the dead-letter queue.
//!
//! Nothing here sleeps for a span or asserts on the wall clock: every wait is for the CONDITION it
//! is about — the crawler's own state, what a queue reports — looked at again until it holds or a
//! generous deadline passes.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so the test builds it on a sized
//! thread of its own with a multi-thread runtime: a crawl's own clock pump finishes it from a task
//! of its own.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, form_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is addressed to.
const REGION: &str = "us-west-2";

/// The XML namespace Amazon S3's own model declares, which a client's payload carries.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The service principal a crawler's role has to admit for Glue to act as it, and the action a
/// trust document names for it. Written out here rather than imported from a service crate, so a
/// wrong constant in the implementation cannot make this suite pass.
const GLUE_PRINCIPAL: &str = "glue.amazonaws.com";
/// See [`GLUE_PRINCIPAL`].
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The two Amazon S3 calls a crawl's walk makes, which the crawl role has to be granted.
const S3_ACTIONS: [&str; 2] = ["s3:ListBucket", "s3:GetObject"];

/// The Amazon SQS calls an event-mode crawl makes on the queues its targets name, which the crawl
/// role has to be granted for the crawler to be created at all.
const SQS_ACTIONS: [&str; 6] = [
    "sqs:ReceiveMessage",
    "sqs:DeleteMessage",
    "sqs:GetQueueAttributes",
    "sqs:GetQueueUrl",
    "sqs:SetQueueAttributes",
    "sqs:PurgeQueue",
];

/// The state a crawler at rest reports, and the status its finished crawl reports.
const CRAWLER_READY: &str = "READY";
/// See [`CRAWLER_READY`].
const LAST_CRAWL_SUCCEEDED: &str = "SUCCEEDED";

/// How long a wait for a CONDITION may go on before the suite calls it never: generous, because
/// what is waited for is the emulator's own owed transition and nothing here is timed.
const SETTLE_DEADLINE: Duration = Duration::from_secs(180);
/// How often such a wait looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// How long the dead-letter probe LONG-POLLS for a message to appear on it, which is the shape a
/// client asserting a queue stays empty uses (`ReceiveMessage$WaitTimeSeconds`, "the duration for
/// which the call waits for a message to arrive in the queue before returning").
///
/// The ABSENCE itself is asserted on the queue's own reported depth beside this probe, which is
/// state rather than timing; the window only adds that a long poll hands nothing over either.
/// Nothing in the flow publishes to that queue after the crawl, which is already at rest when the
/// probe runs, so a wider window would only cost wall clock.
const DEAD_LETTER_POLL_SECONDS: i32 = 1;

/// How many times the event queue delivers a message before its `RedrivePolicy` moves it to the
/// dead-letter queue, in the rows that carry one: the smallest value that policy takes, so a
/// message delivered once and NOT deleted would be dead-lettered by the next delivery attempt.
/// It is the policy the recorded client flows wire, and it is what makes the "deleted by the
/// receive that read it" half of the rule observable on the dead-letter queue at all.
const MAX_RECEIVE_COUNT: &str = "1";

/// The include path every crawler here is pointed at.
const INCLUDE_PATH: &str = "data/";

/// The data one partition's object holds.
const ROWS_CSV: &str = "id,name\n1,alice\n2,bob\n";

/// The partition the first (full listing) crawl finds, and the one the well-formed notification
/// after the unreadable body names.
const FIRST_PARTITION: &str = "2024-01-01";
/// See [`FIRST_PARTITION`].
const LATER_PARTITION: &str = "2024-01-02";

/// What one request answered.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    /// The body as JSON, or `Value::Null` for one that is not JSON.
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

/// The emulator this suite drives: the whole mounted service set over ONE engine, exactly as
/// `core/router/src/lib.rs` assembles it for the binary.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// Build it. Request authentication is off, as in the suites beside this one: each call
    /// carries a credential scope that names the service it is for and no computed signature.
    fn start() -> Self {
        let mut router = aws_emulator_router::build_router(aws_emulator_router::new_engine());
        router.set_request_authentication(false);
        Self { router }
    }

    /// Dispatch one request as it arrives on the wire.
    async fn send(
        &self,
        method: &str,
        host: &str,
        signing_name: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> Answer {
        let mut builder = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDCRAWLDISCARD/20260101/{REGION}/\
                     {signing_name}/aws4_request, SignedHeaders=host, Signature=not-verified"
                ),
            );
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let request = builder
            .body(Bytes::from(body.to_owned()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        Answer {
            status: response.status().as_u16(),
            body: String::from_utf8_lossy(response.body()).into_owned(),
        }
    }

    /// One Amazon S3 REST call, path-style as the emulator serves it.
    async fn s3(&self, method: &str, path: &str, body: &str) -> Answer {
        let host = format!("s3.{REGION}.amazonaws.com");
        self.send(
            method,
            &host,
            "s3",
            path,
            &[("content-type", "application/octet-stream")],
            body,
        )
        .await
    }

    /// One IAM `awsQuery` action, which must be served.
    async fn iam(&self, case: &str, action: &str, members: &[(&str, &str)]) -> String {
        let mut body = format!("Action={action}&Version=2010-05-08");
        for (name, value) in members {
            body.push('&');
            body.push_str(&form_encode(name));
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
            "case {case:?}: IAM {action} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.body
    }

    /// One `X-Amz-Target` RPC call, and what it answered.
    async fn rpc(
        &self,
        signing_name: &str,
        target_prefix: &str,
        json_version: &str,
        operation: &str,
        body: &Value,
    ) -> Answer {
        let host = format!("{signing_name}.{REGION}.amazonaws.com");
        self.send(
            "POST",
            &host,
            signing_name,
            "/",
            &[
                (
                    "content-type",
                    &format!("application/x-amz-json-{json_version}"),
                ),
                ("x-amz-target", &format!("{target_prefix}.{operation}")),
            ],
            &body.to_string(),
        )
        .await
    }

    /// One AWS Glue call (`awsJson1_1`, `AWSGlue.<Operation>`) that must be served.
    async fn glue(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answered = self.rpc("glue", "AWSGlue", "1.1", operation, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: Glue {operation} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.json()
    }

    /// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must be served.
    async fn sqs(&self, case: &str, operation: &str, body: &Value) -> Value {
        let answered = self.rpc("sqs", "AmazonSQS", "1.0", operation, body).await;
        assert_eq!(
            answered.status, 200,
            "case {case:?}: Amazon SQS {operation} must answer 200, got {} with {}",
            answered.status, answered.body
        );
        answered.json()
    }

    /// Create `bucket` through Amazon S3's own `CreateBucket`.
    async fn create_bucket(&self, case: &str, bucket: &str) {
        let created = self
            .s3(
                "PUT",
                &format!("/{bucket}"),
                &format!(
                    "<CreateBucketConfiguration xmlns=\"{S3_XMLNS}\">\
                     <LocationConstraint>{REGION}</LocationConstraint>\
                     </CreateBucketConfiguration>"
                ),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the bucket {bucket} must be created, got {} with {}",
            created.status, created.body
        );
    }

    /// Write `body` at `key` in `bucket`.
    async fn put_object(&self, case: &str, bucket: &str, key: &str, body: &str) {
        let written = self.s3("PUT", &format!("/{bucket}/{key}"), body).await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: {key} must be written, got {} with {}",
            written.status, written.body
        );
    }

    /// Create the queue called `name` and answer its url and the ARN a crawler's target names it
    /// by.
    async fn create_queue(&self, case: &str, name: &str) -> (String, String) {
        let created = self
            .sqs(case, "CreateQueue", &json!({ "QueueName": name }))
            .await;
        let url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateQueue must answer a url, got {created}"))
            .to_string();
        let attributes = self
            .sqs(
                case,
                "GetQueueAttributes",
                &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
            )
            .await;
        let arn = attributes["Attributes"]["QueueArn"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the queue must report its ARN, got {attributes}")
            })
            .to_string();
        (url, arn)
    }

    /// Give the queue at `url` the `RedrivePolicy` that moves a message to `dead_letter_arn` once
    /// it has been delivered [`MAX_RECEIVE_COUNT`] times without being deleted.
    async fn set_redrive_policy(&self, case: &str, url: &str, dead_letter_arn: &str) {
        let policy = json!({
            "deadLetterTargetArn": dead_letter_arn,
            "maxReceiveCount": MAX_RECEIVE_COUNT,
        })
        .to_string();
        self.sqs(
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": url, "Attributes": { "RedrivePolicy": policy } }),
        )
        .await;
    }

    /// Put `body` on the queue at `url`.
    async fn send_message(&self, case: &str, url: &str, body: &str) {
        self.sqs(
            case,
            "SendMessage",
            &json!({ "QueueUrl": url, "MessageBody": body }),
        )
        .await;
    }

    /// What the queue at `url` reports about what it holds: `(pending, in flight)`.
    async fn queue_depth(&self, case: &str, url: &str) -> (String, String) {
        let reported = self
            .sqs(
                case,
                "GetQueueAttributes",
                &json!({
                    "QueueUrl": url,
                    "AttributeNames": [
                        "ApproximateNumberOfMessages",
                        "ApproximateNumberOfMessagesNotVisible",
                    ],
                }),
            )
            .await;
        let read = |name: &str| {
            reported["Attributes"][name]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        (
            read("ApproximateNumberOfMessages"),
            read("ApproximateNumberOfMessagesNotVisible"),
        )
    }

    /// Wait until the queue at `url` reports `pending` messages waiting, looking again until it
    /// does or the deadline passes.
    async fn queue_reaches(&self, case: &str, url: &str, pending: &str) {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (waiting, in_flight) = self.queue_depth(case, url).await;
            if waiting == pending {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected the queue {url} to report {pending} waiting, it reports \
                 {waiting} waiting and {in_flight} in flight"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }

    /// Create `role_name` trusting Glue, with one inline policy granting the walk of `bucket` and
    /// the queue calls on `queues`; answers the ARN IAM minted for it.
    async fn create_crawl_role(
        &self,
        case: &str,
        role_name: &str,
        bucket: &str,
        queues: &[&str],
    ) -> String {
        let trust = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "Service": GLUE_PRINCIPAL },
                "Action": ASSUME_ROLE,
            }],
        });
        let created = self
            .iam(
                case,
                "CreateRole",
                &[
                    ("RoleName", role_name),
                    ("AssumeRolePolicyDocument", &trust.to_string()),
                ],
            )
            .await;
        let arn = element(&created, "Arn");
        assert!(
            !arn.is_empty(),
            "case {case:?}: CreateRole must answer the role's ARN, got {created}"
        );
        let grants = json!({
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": S3_ACTIONS,
                    "Resource": [
                        format!("arn:aws:s3:::{bucket}"),
                        format!("arn:aws:s3:::{bucket}/*"),
                    ],
                },
                {
                    "Effect": "Allow",
                    "Action": SQS_ACTIONS,
                    "Resource": queues,
                },
            ],
        });
        self.iam(
            case,
            "PutRolePolicy",
            &[
                ("RoleName", role_name),
                ("PolicyName", "crawl-access"),
                ("PolicyDocument", &grants.to_string()),
            ],
        )
        .await;
        arn
    }

    /// Create the database a crawl publishes into.
    async fn create_database(&self, case: &str, database: &str) {
        self.glue(
            case,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": database } }),
        )
        .await;
    }

    /// Create the event-mode crawler `wiring` describes: one Amazon S3 target over the include
    /// path of its bucket, naming its event queue as the `EventQueueArn` and its dead-letter queue
    /// as the `DlqEventQueueArn`.
    async fn create_crawler(&self, case: &str, wiring: &CrawlerWiring<'_>) {
        self.glue(
            case,
            "CreateCrawler",
            &json!({
                "Name": wiring.crawler,
                "Role": wiring.role,
                "DatabaseName": wiring.database,
                "Targets": { "S3Targets": [{
                    "Path": format!("s3://{}/{INCLUDE_PATH}", wiring.bucket),
                    "EventQueueArn": wiring.queue_arn,
                    "DlqEventQueueArn": wiring.dead_letter_arn,
                }] },
                "RecrawlPolicy": { "RecrawlBehavior": "CRAWL_EVENT_MODE" },
                "SchemaChangePolicy": {
                    "UpdateBehavior": "UPDATE_IN_DATABASE",
                    "DeleteBehavior": "LOG",
                },
            }),
        )
        .await;
    }

    /// Start the crawl of `crawler` and answer the `Crawler` a read reports once the finish the
    /// clock owes it has been materialised: polled for the CONDITION — the crawler's own state —
    /// rather than for any elapsed time.
    ///
    /// The condition is that THIS crawl has come to rest, not that some crawl has: the record the
    /// crawler carried BEFORE the start is read first, and the wait is for a `LastCrawl` whose own
    /// start instant differs from it. Waiting for `READY` alone would be satisfied by the previous
    /// crawl's record, which is still in force while the new run is being recorded.
    async fn crawl(&self, case: &str, crawler: &str) -> Value {
        let before = self
            .glue(case, "GetCrawler", &json!({ "Name": crawler }))
            .await
            .pointer("/Crawler/LastCrawl/StartTime")
            .cloned();
        let started = self
            .glue(case, "StartCrawler", &json!({ "Name": crawler }))
            .await;
        assert_eq!(
            started,
            json!({}),
            "case {case:?}: StartCrawler reports no member of its own, got {started}"
        );
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let reported = self
                .glue(case, "GetCrawler", &json!({ "Name": crawler }))
                .await;
            let crawler_record = reported["Crawler"].clone();
            let now_started = crawler_record.pointer("/LastCrawl/StartTime").cloned();
            if crawler_record["State"].as_str() == Some(CRAWLER_READY)
                && now_started.is_some()
                && now_started != before
            {
                return crawler_record;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the crawl of {crawler:?} never came to rest; the crawler reports \
                 {crawler_record}"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }

    /// Start the crawl of `crawler`, wait for it to come to rest and assert it SUCCEEDED.
    async fn crawl_succeeds(&self, case: &str, stage: &str, crawler: &str) {
        let record = self.crawl(case, crawler).await;
        assert_eq!(
            record.pointer("/LastCrawl/Status").and_then(Value::as_str),
            Some(LAST_CRAWL_SUCCEEDED),
            "case {case:?}: expected the crawl {stage} to come to rest {LAST_CRAWL_SUCCEEDED}, \
             got {record}"
        );
    }

    /// The tables the crawl published into `database`, by name, in order.
    async fn tables(&self, case: &str, database: &str) -> Vec<String> {
        let reported = self
            .glue(case, "GetTables", &json!({ "DatabaseName": database }))
            .await;
        reported["TableList"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|table| table["Name"].as_str().map(str::to_string))
            .collect()
    }

    /// The partitions the table `table` of `database` holds, as their value lists in order —
    /// which is what a crawl driven by its events adds to.
    async fn partitions(&self, case: &str, database: &str, table: &str) -> Vec<Vec<String>> {
        let reported = self
            .glue(
                case,
                "GetPartitions",
                &json!({ "DatabaseName": database, "TableName": table }),
            )
            .await;
        let mut values: Vec<Vec<String>> = reported["Partitions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|partition| {
                partition["Values"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|value| value.as_str().map(str::to_string))
                    .collect()
            })
            .collect();
        values.sort();
        values
    }

    /// Assert the dead-letter queue at `url` holds NOTHING: neither the depth it reports — the
    /// state a client reads a queue it expects to be empty by — nor a bounded LONG-POLL
    /// `ReceiveMessage` window on it, which is the shape a client probes it with, hands anything
    /// over.
    async fn assert_dead_letter_empty(&self, case: &str, stage: &str, url: &str) {
        let (waiting, in_flight) = self.queue_depth(case, url).await;
        assert_eq!(
            (waiting.as_str(), in_flight.as_str()),
            ("0", "0"),
            "case {case:?}: expected the dead-letter queue to hold nothing {stage}, it reports \
             {waiting} waiting and {in_flight} in flight"
        );
        let received = self
            .sqs(
                case,
                "ReceiveMessage",
                &json!({
                    "QueueUrl": url,
                    "MaxNumberOfMessages": 1,
                    "WaitTimeSeconds": DEAD_LETTER_POLL_SECONDS,
                }),
            )
            .await;
        let served: Vec<String> = received["Messages"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|message| message["Body"].as_str().map(str::to_string))
            .collect();
        assert!(
            served.is_empty(),
            "case {case:?}: expected the dead-letter queue to serve nothing {stage}, it served \
             {served:?}"
        );
    }
}

/// How one row's crawler is WIRED: the names and ARNs its `CreateCrawler` carries.
struct CrawlerWiring<'a> {
    crawler: &'a str,
    role: &'a str,
    database: &'a str,
    /// The bucket whose include path the one Amazon S3 target covers.
    bucket: &'a str,
    /// The queue that target names as its `EventQueueArn`.
    queue_arn: &'a str,
    /// The queue it names as its `DlqEventQueueArn`.
    dead_letter_arn: &'a str,
}

/// How a row's data is LAID OUT under the include path, which is what decides the table the crawl
/// publishes and the partition values a change lands on.
#[derive(Debug, Clone, Copy)]
enum Layout {
    /// A table folder above the partition folders: `data/<table>/dt=<value>/data.csv`, the layout
    /// a client that keeps several datasets under one include path writes.
    TableFolder(&'static str),
    /// The partition folders directly under the include path: `data/dt=<value>/data.csv`.
    PartitionFolders,
}

impl Layout {
    /// The key, relative to the bucket, of the object the partition `partition` sits in.
    fn object_key(self, partition: &str) -> String {
        match self {
            Self::TableFolder(table) => {
                format!("{INCLUDE_PATH}{table}/dt={partition}/data.csv")
            }
            Self::PartitionFolders => format!("{INCLUDE_PATH}dt={partition}/data.csv"),
        }
    }

    /// The same key AS A NOTIFICATION SPELLS IT in the records envelope, where "the object key
    /// name … is URL encoded" (Amazon S3 User Guide, *Event message structure*).
    fn notified_key(self, partition: &str) -> String {
        self.object_key(partition).replace("dt=", "dt%3D")
    }

    /// How many partition KEYS the table the crawl publishes carries: one per folder level below
    /// the include path, so a value list of one of its partitions is this long.
    fn partition_key_count(self) -> usize {
        match self {
            Self::TableFolder(_) => 2,
            Self::PartitionFolders => 1,
        }
    }
}

/// One FORM an unreadable body takes. Each is a body a caller really can put on the queue, and
/// none of them names an object: the crawl has to take it off the queue, read no change out of it
/// and publish it nowhere.
#[derive(Debug, Clone, Copy)]
enum Unreadable {
    /// A JSON document that is no notification — the shape a recorded client flow queues.
    NotANotification,
    /// Text that is no JSON document at all.
    NotJson,
    /// The `Records` envelope with a record whose `s3` names no bucket and no object.
    RecordWithoutObject,
}

impl Unreadable {
    /// The body this form is queued as.
    fn body(self) -> String {
        match self {
            Self::NotANotification => {
                json!({ "not_an_s3_event": true, "marker": "unreadable-probe" }).to_string()
            }
            Self::NotJson => "this is not an object change notification".to_string(),
            Self::RecordWithoutObject => json!({ "Records": [{ "s3": {} }] }).to_string(),
        }
    }
}

/// One ROW: a shape the rule has to hold in.
struct Row {
    case: &'static str,
    /// The suffix the row's own bucket, database, crawler and queues are named with.
    label: &'static str,
    /// How the row's data sits under the include path.
    layout: Layout,
    /// Whether the event queue's OWN `RedrivePolicy` names the dead-letter queue, which is the
    /// second route by which a message could reach it.
    redrive_policy: bool,
    /// The body queued ahead of the row's second crawl.
    queued: Unreadable,
}

/// The rows: the layouts a client wires, with and without the queue's own redrive policy.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a table folder above the partitions, the queue redriving after one delivery",
            label: "nested",
            layout: Layout::TableFolder("table1"),
            redrive_policy: true,
            queued: Unreadable::NotANotification,
        },
        Row {
            case: "partition folders under the include path, the queue redriving after one \
                   delivery",
            label: "flat",
            layout: Layout::PartitionFolders,
            redrive_policy: true,
            queued: Unreadable::NotJson,
        },
        Row {
            case: "a table folder above the partitions, the queue redriving nothing",
            label: "noredrive",
            layout: Layout::TableFolder("orders"),
            redrive_policy: false,
            queued: Unreadable::RecordWithoutObject,
        },
    ]
}

/// The Amazon S3 event message structure notifying the write of `key` in `bucket`.
fn notification(bucket: &str, key: &str) -> String {
    json!({
        "Records": [{
            "eventSource": "aws:s3",
            "eventName": "ObjectCreated:Put",
            "s3": {
                "bucket": { "name": bucket },
                "object": { "key": key },
            },
        }],
    })
    .to_string()
}

/// Run `body` on a thread sized for the router assembly, and carry a failure out of it.
fn on_the_emulator<Body>(name: &'static str, body: Body)
where
    Body: FnOnce(&Emulator, &tokio::runtime::Runtime) + Send + 'static,
{
    let joined = std::thread::Builder::new()
        .name(name.to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            let emulator = Emulator::start();
            body(&emulator, &runtime);
        })
        .expect("a sized thread");
    if let Err(panic) = joined.join() {
        std::panic::resume_unwind(panic);
    }
}

/// RULE: an event-mode crawl deletes the message it received whether or not a change could be read
/// out of it, publishes nothing to the dead-letter queue its target names — not even where the
/// event queue's own `RedrivePolicy` would move an undeleted message there after one delivery —
/// comes to rest SUCCEEDED, adds no partition for the unreadable body, and still consumes the
/// well-formed notification queued after it.
#[test]
fn an_unreadable_event_queue_message_is_discarded_rather_than_dead_lettered() {
    on_the_emulator("xsvc-crawl-discard", |emulator, runtime| {
        runtime.block_on(async {
            for row in rows() {
                let case = row.case;
                let label = row.label;
                let bucket = format!("glue-discard-{label}");
                let database = format!("glue_discard_{label}_db");
                let crawler = format!("glue-discard-{label}");

                emulator.create_bucket(case, &bucket).await;
                emulator
                    .put_object(
                        case,
                        &bucket,
                        &row.layout.object_key(FIRST_PARTITION),
                        ROWS_CSV,
                    )
                    .await;
                let (queue_url, queue_arn) = emulator
                    .create_queue(case, &format!("glue-discard-events-{label}"))
                    .await;
                let (dead_letter_url, dead_letter_arn) = emulator
                    .create_queue(case, &format!("glue-discard-dead-{label}"))
                    .await;
                if row.redrive_policy {
                    emulator
                        .set_redrive_policy(case, &queue_url, &dead_letter_arn)
                        .await;
                }
                let role = emulator
                    .create_crawl_role(
                        case,
                        &format!("glue-discard-{label}"),
                        &bucket,
                        &[queue_arn.as_str(), dead_letter_arn.as_str()],
                    )
                    .await;
                emulator.create_database(case, &database).await;
                emulator
                    .create_crawler(
                        case,
                        &CrawlerWiring {
                            crawler: &crawler,
                            role: &role,
                            database: &database,
                            bucket: &bucket,
                            queue_arn: &queue_arn,
                            dead_letter_arn: &dead_letter_arn,
                        },
                    )
                    .await;

                // The FIRST crawl of an event-mode crawler lists its whole target.
                emulator
                    .crawl_succeeds(case, "that lists the whole target", &crawler)
                    .await;
                let published = emulator.tables(case, &database).await;
                assert_eq!(
                    published.len(),
                    1,
                    "case {case:?}: expected the full crawl to publish one table, got \
                     {published:?}"
                );
                let table = published[0].clone();
                let found = emulator.partitions(case, &database, &table).await;
                assert_eq!(
                    found.len(),
                    1,
                    "case {case:?}: expected the full crawl to publish one partition of \
                     {table:?}, got {found:?}"
                );
                assert_eq!(
                    found[0].len(),
                    row.layout.partition_key_count(),
                    "case {case:?}: expected a partition value per folder level below the include \
                     path, got {found:?}"
                );
                emulator
                    .assert_dead_letter_empty(case, "after the full crawl", &dead_letter_url)
                    .await;

                // A body no object change can be read out of, waiting for the next crawl.
                let body = row.queued.body();
                emulator.send_message(case, &queue_url, &body).await;
                emulator.queue_reaches(case, &queue_url, "1").await;

                emulator
                    .crawl_succeeds(case, "that met the unreadable body", &crawler)
                    .await;
                emulator.queue_reaches(case, &queue_url, "0").await;
                let (waiting, in_flight) = emulator.queue_depth(case, &queue_url).await;
                assert_eq!(
                    (waiting.as_str(), in_flight.as_str()),
                    ("0", "0"),
                    "case {case:?}: expected the crawl to delete what it received, the event \
                     queue reports {waiting} waiting and {in_flight} in flight"
                );
                emulator
                    .assert_dead_letter_empty(
                        case,
                        "after the crawl that met the unreadable body",
                        &dead_letter_url,
                    )
                    .await;
                let after = emulator.partitions(case, &database, &table).await;
                assert_eq!(
                    after, found,
                    "case {case:?}: expected the unreadable body to add no partition, the table \
                     holds {after:?} where it held {found:?}"
                );

                // ...and the crawl AFTER it still consumes a well-formed change: the body the
                // crawl could read nothing out of is gone rather than read again.
                emulator
                    .put_object(
                        case,
                        &bucket,
                        &row.layout.object_key(LATER_PARTITION),
                        ROWS_CSV,
                    )
                    .await;
                emulator
                    .send_message(
                        case,
                        &queue_url,
                        &notification(&bucket, &row.layout.notified_key(LATER_PARTITION)),
                    )
                    .await;
                emulator
                    .crawl_succeeds(case, "that was told about the new key", &crawler)
                    .await;
                let later = emulator.partitions(case, &database, &table).await;
                assert_eq!(
                    later.len(),
                    found.len() + 1,
                    "case {case:?}: expected the well-formed notification to add exactly one \
                     partition to {table:?}, the table holds {later:?} where it held {found:?}"
                );
                assert!(
                    later
                        .iter()
                        .any(|values| values.iter().any(|value| value == LATER_PARTITION)),
                    "case {case:?}: expected the added partition to be the one the notification \
                     named ({LATER_PARTITION}), got {later:?}"
                );
                emulator.queue_reaches(case, &queue_url, "0").await;
                emulator
                    .assert_dead_letter_empty(case, "after the later crawl", &dead_letter_url)
                    .await;
            }
        });
    });
}
