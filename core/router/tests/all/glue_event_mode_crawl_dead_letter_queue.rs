// SPDX-License-Identifier: CC0-1.0

//! What an EVENT-MODE Glue crawl does on the ASSEMBLED emulator with a message on its event
//! queue that is no object-change notification, when its Amazon S3 target also names a
//! dead-letter queue.
//!
//! RULE: an event-mode crawl consumes the `EventQueueArn` of each Amazon S3 target and nothing
//! else — every message waiting there is received and DELETED by the receive that read it,
//! whether or not its body reads as an object-change notification; a body no change could be
//! read out of contributes no folder, so the catalog gains nothing from it; the crawl is still
//! carried out, so the crawler returns to `READY` with `LastCrawl.Status` `SUCCEEDED`; and the
//! `DlqEventQueueArn` queue beside it is NOT a queue the crawl publishes to, so a consumer
//! long-polling it is handed nothing. A well-formed notification queued after such a body is
//! processed exactly as it would be on its own.
//!
//! Sources: `S3Target$EventQueueArn` ("a valid Amazon SQS ARN"), `S3Target$DlqEventQueueArn`
//! ("a valid Amazon dead-letter SQS ARN"), `RecrawlPolicy$RecrawlBehavior` `CRAWL_EVENT_MODE`
//! ("specifies crawling only the changes identified by Amazon S3 events"), `Crawler$State` and
//! `LastCrawlInfo$Status`.
//!
//! WHY the suite lives here: five crates have to agree for the rule to hold — IAM answers for
//! the crawl role (a crawler whose role the account's records do not admit the queue calls on
//! is refused at the create), Amazon S3 holds the data the walk reads, Amazon SQS serves the
//! event queue the crawl drains and the dead-letter queue the client probes, AWS Glue serves
//! the crawl and the catalog, and STS resolves the caller every one of those decisions is taken
//! against. A crate-local suite can only ever see one side of that; what it cannot reach is the
//! axis this one is about — the crawl consuming a real queue as a real role, and a client
//! LONG-POLLING the dead-letter queue afterwards over the wire.
//!
//! The rows differ along what the rule generalises over: WHICH form the unreadable body takes
//! (no JSON at all, a JSON document that is no notification, a `Records` envelope whose record
//! names no object), HOW MANY of them are queued, and WHERE a well-formed change sits among
//! them.
//!
//! Nothing here sleeps for a span or asserts on the wall clock: every wait is for the CONDITION
//! it is about — the crawler's own state, what the queue reports — looked at again until it
//! holds or a generous deadline passes.
//!
//! Assembling the whole router costs stack (see `boot_serve.rs`), so the test builds it on a
//! sized thread of its own with a multi-thread runtime: a crawl's own clock pump finishes it
//! from a task of its own.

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
/// trust document names for it. Written out here rather than imported from a service crate, so
/// a wrong constant in the implementation cannot make this suite pass.
const GLUE_PRINCIPAL: &str = "glue.amazonaws.com";
/// See [`GLUE_PRINCIPAL`].
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The service principal a notifying bucket sends to the event queue as.
const S3_PRINCIPAL: &str = "s3.amazonaws.com";

/// The two Amazon S3 calls a crawl's walk makes, which the crawl role has to be granted.
const S3_ACTIONS: [&str; 2] = ["s3:ListBucket", "s3:GetObject"];

/// The Amazon SQS calls an event-mode crawl makes on the queues its targets name, which the
/// crawl role has to be granted for the crawler to be created at all.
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
/// client asserting a queue stays empty uses (`ReceiveMessage$WaitTimeSeconds` "the duration for
/// which the call waits for a message to arrive in the queue before returning").
///
/// The ABSENCE itself is asserted on the queue's own reported depth beside this probe
/// ([`Emulator::assert_dlq_empty`]), which is state rather than timing, so what this window adds
/// is that a long poll — the call the recorded flows probe the dead-letter queue with — hands
/// nothing over either. A wider window would only cost wall clock: nothing in the flow publishes
/// to that queue after the crawl that could arrive later, since the crawl is already at rest when
/// the probe runs.
const DLQ_POLL_SECONDS: i32 = 1;

/// The include path every crawler here is pointed at, and the child prefix of it the data the
/// rows change sits under — which is the table the crawl catalogues that data as.
const INCLUDE_PATH: &str = "data/";
/// See [`INCLUDE_PATH`].
const TABLE: &str = "tablea";

/// A SECOND child prefix of the same include path, whose data shares no field with [`ROWS_CSV`]
/// — so the include path carries two datasets and each child prefix is a table of its own, which
/// is the shape the recorded flows crawl. Nothing any row queues names it.
const OTHER_TABLE: &str = "tableb";
/// See [`OTHER_TABLE`].
const OTHER_ROWS_CSV: &str = "sku,price,qty\nx-1,1.5,2\n";

/// The data one partition's object holds, and the partition values the rows use: the first one
/// the full crawl finds, the second the one a row's own change names, and the third the one the
/// crawl after it is told about.
const ROWS_CSV: &str = "id,name\n1,alice\n2,bob\n";
/// See [`ROWS_CSV`].
const FIRST_PARTITION: &str = "2024-01-01";
/// See [`ROWS_CSV`].
const CHANGED_PARTITION: &str = "2024-01-02";
/// See [`ROWS_CSV`].
const LATER_PARTITION: &str = "2024-01-03";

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
                    "AWS4-HMAC-SHA256 Credential=AKIDCRAWLDLQ/20260101/{REGION}/\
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

    /// Create the queue called `name`, give it the policy a notifying bucket sends through, and
    /// answer its url and the ARN a crawler's target names it by.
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
        let policy = json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Sid": "AllowS3Notification",
                "Effect": "Allow",
                "Principal": { "Service": S3_PRINCIPAL },
                "Action": "sqs:SendMessage",
                "Resource": &arn,
            }],
        })
        .to_string();
        self.sqs(
            case,
            "SetQueueAttributes",
            &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
        )
        .await;
        (url, arn)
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

    /// Create `role_name` trusting Glue, with one inline policy granting the walk of `bucket`
    /// and the queue calls on `queues`; answers the ARN IAM minted for it.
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
    /// path of its bucket, naming its event queue as the `EventQueueArn` and its dead-letter
    /// queue as the `DlqEventQueueArn`.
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
                    "DlqEventQueueArn": wiring.dlq_arn,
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
        let started = self.glue(case, "StartCrawler", &json!({ "Name": crawler })).await;
        assert_eq!(
            started,
            json!({}),
            "case {case:?}: StartCrawler reports no member of its own, got {started}"
        );
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let reported = self.glue(case, "GetCrawler", &json!({ "Name": crawler })).await;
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

    /// The partition values the table `table` of `database` holds, in order.
    async fn partitions(&self, case: &str, database: &str, table: &str) -> Vec<String> {
        let reported = self
            .glue(
                case,
                "GetPartitions",
                &json!({ "DatabaseName": database, "TableName": table }),
            )
            .await;
        let mut values: Vec<String> = reported["Partitions"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|partition| {
                partition["Values"]
                    .as_array()?
                    .first()?
                    .as_str()
                    .map(str::to_string)
            })
            .collect();
        values.sort();
        values
    }

    /// Assert the dead-letter queue at `url` holds NOTHING: neither the depth it reports — the
    /// state a client reads a queue it expects to be empty by — nor a bounded LONG-POLL
    /// `ReceiveMessage` window on it, which is the shape the recorded flows probe it with, hands
    /// anything over.
    async fn assert_dlq_empty(&self, case: &str, stage: &str, url: &str) {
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
                    "WaitTimeSeconds": DLQ_POLL_SECONDS,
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
    dlq_arn: &'a str,
}

/// One FORM an unreadable body takes. Each is a body a caller really can put on the queue, and
/// none of them names an object: the crawl has to drain it and read no change out of it.
#[derive(Debug, Clone, Copy)]
enum Unreadable {
    /// Text that is no JSON document at all.
    NotJson,
    /// A JSON document that is no notification — the shape the recorded flow queues.
    NotANotification,
    /// The `Records` envelope with a record whose `s3` names no bucket and no object.
    RecordWithoutObject,
}

impl Unreadable {
    /// The body this form is queued as.
    fn body(self) -> String {
        match self {
            Self::NotJson => "this is not an object change notification".to_string(),
            Self::NotANotification => {
                json!({ "not_an_s3_event": true, "marker": "dlq-malformed-probe" }).to_string()
            }
            Self::RecordWithoutObject => json!({
                "Records": [{ "eventSource": "aws:s3", "s3": { "configurationId": "one" } }],
            })
            .to_string(),
        }
    }
}

/// One message a row queues ahead of its crawl.
#[derive(Debug, Clone, Copy)]
enum Queued {
    /// A body the crawl cannot read.
    Unreadable(Unreadable),
    /// A well-formed notification of the object written under this partition.
    Change(&'static str),
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The label the row's bucket, queues, role, database and crawler are named after.
    label: &'static str,
    /// The bodies queued on the event queue, in the order they are sent.
    queued: &'static [Queued],
    /// The partition values the table must hold after the crawl that consumed them.
    partitions: &'static [&'static str],
}

/// The rows: one per shape the rule has to hold in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a JSON document that is no notification, alone on the queue",
            label: "alone",
            queued: &[Queued::Unreadable(Unreadable::NotANotification)],
            partitions: &[FIRST_PARTITION],
        },
        Row {
            case: "a body that is no JSON at all, with a change queued after it",
            label: "before",
            queued: &[
                Queued::Unreadable(Unreadable::NotJson),
                Queued::Change(CHANGED_PARTITION),
            ],
            partitions: &[FIRST_PARTITION, CHANGED_PARTITION],
        },
        Row {
            case: "a change between two unreadable envelopes",
            label: "between",
            queued: &[
                Queued::Unreadable(Unreadable::RecordWithoutObject),
                Queued::Change(CHANGED_PARTITION),
                Queued::Unreadable(Unreadable::NotANotification),
            ],
            partitions: &[FIRST_PARTITION, CHANGED_PARTITION],
        },
    ]
}

/// The key, relative to the bucket, of the object one partition's data sits in.
fn object_key(partition: &str) -> String {
    format!("{INCLUDE_PATH}{TABLE}/dt={partition}/data.csv")
}

/// The same, under the second child prefix.
fn other_object_key(partition: &str) -> String {
    format!("{INCLUDE_PATH}{OTHER_TABLE}/dt={partition}/data.csv")
}

/// The same key AS A NOTIFICATION SPELLS IT in the records envelope, where "the object key name
/// … is URL encoded" (Amazon S3 User Guide, *Event message structure*).
fn notified_key(partition: &str) -> String {
    format!("{INCLUDE_PATH}{TABLE}/dt%3D{partition}/data.csv")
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
    std::thread::Builder::new()
        .name(name.to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(move || {
            let emulator = Emulator::start();
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(4)
                .build()
                .expect("a multi-thread runtime");
            body(&emulator, &runtime);
        })
        .expect("spawn the suite's thread")
        .join()
        .unwrap_or_else(|_| panic!("{name}"));
}

/// RULE: a body an event-mode crawl cannot read as an object-change notification is drained from
/// the event queue, adds nothing to the catalog, leaves the dead-letter queue the target names
/// empty, and does not stop the crawl — nor the crawl after it — from being carried out.
#[test]
fn an_unreadable_event_queue_message_leaves_the_dead_letter_queue_empty() {
    on_the_emulator("xsvc-crawl-dlq", |emulator, runtime| {
        runtime.block_on(async {
            for row in rows() {
                let case = row.case;
                let label = row.label;
                let bucket = format!("glue-crawl-dlq-{label}");
                let database = format!("glue_crawl_dlq_{label}_db");
                let crawler = format!("glue-crawl-dlq-{label}");

                emulator.create_bucket(case, &bucket).await;
                emulator
                    .put_object(case, &bucket, &object_key(FIRST_PARTITION), ROWS_CSV)
                    .await;
                emulator
                    .put_object(
                        case,
                        &bucket,
                        &other_object_key(FIRST_PARTITION),
                        OTHER_ROWS_CSV,
                    )
                    .await;
                let (queue_url, queue_arn) = emulator
                    .create_queue(case, &format!("glue-dlq-events-{label}"))
                    .await;
                let (dlq_url, dlq_arn) = emulator
                    .create_queue(case, &format!("glue-dlq-dead-{label}"))
                    .await;
                let role = emulator
                    .create_crawl_role(
                        case,
                        &format!("glue-crawl-dlq-{label}"),
                        &bucket,
                        &[queue_arn.as_str(), dlq_arn.as_str()],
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
                            dlq_arn: &dlq_arn,
                        },
                    )
                    .await;

                // The FIRST crawl of an event-mode crawler lists its whole target.
                let first = emulator.crawl(case, &crawler).await;
                assert_eq!(
                    first.pointer("/LastCrawl/Status").and_then(Value::as_str),
                    Some(LAST_CRAWL_SUCCEEDED),
                    "case {case:?}: expected the first crawl to come to rest \
                     {LAST_CRAWL_SUCCEEDED}, got {first}"
                );
                let found = emulator.partitions(case, &database, TABLE).await;
                assert_eq!(
                    found,
                    vec![FIRST_PARTITION.to_string()],
                    "case {case:?}: expected the full crawl to publish one partition, got {found:?}"
                );
                emulator
                    .assert_dlq_empty(case, "after the full crawl", &dlq_url)
                    .await;

                // The row's own messages, with the objects behind the changes written first.
                for message in row.queued {
                    if let Queued::Change(partition) = message {
                        emulator
                            .put_object(case, &bucket, &object_key(partition), ROWS_CSV)
                            .await;
                    }
                }
                for message in row.queued {
                    let body = match message {
                        Queued::Unreadable(form) => form.body(),
                        Queued::Change(partition) => {
                            notification(&bucket, &notified_key(partition))
                        }
                    };
                    emulator.send_message(case, &queue_url, &body).await;
                }
                emulator
                    .queue_reaches(case, &queue_url, &row.queued.len().to_string())
                    .await;

                let second = emulator.crawl(case, &crawler).await;
                assert_eq!(
                    second.pointer("/LastCrawl/Status").and_then(Value::as_str),
                    Some(LAST_CRAWL_SUCCEEDED),
                    "case {case:?}: expected the crawl that met the unreadable body to come to \
                     rest {LAST_CRAWL_SUCCEEDED}, got {second}"
                );
                emulator.queue_reaches(case, &queue_url, "0").await;
                let (_, in_flight) = emulator.queue_depth(case, &queue_url).await;
                assert_eq!(
                    in_flight, "0",
                    "case {case:?}: expected the crawl to delete what it received, the event \
                     queue reports {in_flight} in flight"
                );
                let found = emulator.partitions(case, &database, TABLE).await;
                let expected: Vec<String> = row
                    .partitions
                    .iter()
                    .map(|partition| (*partition).to_string())
                    .collect();
                assert_eq!(
                    found, expected,
                    "case {case:?}: expected the partitions {expected:?} after the crawl, got \
                     {found:?}"
                );
                emulator
                    .assert_dlq_empty(
                        case,
                        "after the crawl that met the unreadable body",
                        &dlq_url,
                    )
                    .await;

                // ...and the crawl AFTER it still processes a well-formed change: a body the
                // crawl could not read is gone rather than read again.
                emulator
                    .put_object(case, &bucket, &object_key(LATER_PARTITION), ROWS_CSV)
                    .await;
                emulator
                    .send_message(
                        case,
                        &queue_url,
                        &notification(&bucket, &notified_key(LATER_PARTITION)),
                    )
                    .await;
                let third = emulator.crawl(case, &crawler).await;
                assert_eq!(
                    third.pointer("/LastCrawl/Status").and_then(Value::as_str),
                    Some(LAST_CRAWL_SUCCEEDED),
                    "case {case:?}: expected the later crawl to come to rest \
                     {LAST_CRAWL_SUCCEEDED}, got {third}"
                );
                // The child prefix no message named is left exactly as the first crawl left it.
                let untouched = emulator.partitions(case, &database, OTHER_TABLE).await;
                assert_eq!(
                    untouched,
                    vec![FIRST_PARTITION.to_string()],
                    "case {case:?}: expected the prefix no message named to keep its one \
                     partition, got {untouched:?}"
                );

                let mut expected = expected;
                expected.push(LATER_PARTITION.to_string());
                expected.sort();
                let found = emulator.partitions(case, &database, TABLE).await;
                assert_eq!(
                    found, expected,
                    "case {case:?}: expected the partitions {expected:?} after the later crawl, \
                     got {found:?}"
                );
                emulator.queue_reaches(case, &queue_url, "0").await;
                emulator
                    .assert_dlq_empty(case, "after the later crawl", &dlq_url)
                    .await;
            }
        });
    });
}
