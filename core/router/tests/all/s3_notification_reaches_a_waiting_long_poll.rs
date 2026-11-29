// SPDX-License-Identifier: CC0-1.0

//! A consumer LONG-POLLING a bucket's Amazon SQS notification destination, with the poll
//! already waiting when the object changes.
//!
//! The RULE under test: **`WaitTimeSeconds` is an upper bound on how long a `ReceiveMessage`
//! waits, not a delay before the queue is looked at — "the duration (in seconds) for which the
//! call waits for a message to arrive in the queue before returning"
//! (`ReceiveMessageRequest$WaitTimeSeconds`) — so a message that arrives while the poll is
//! waiting is handed to THAT poll, including the `Records` envelope Amazon S3 publishes for an
//! object mutation from its own delivery task, and the attribute-selection members decide only
//! what a handed-over message REPORTS, never whether it is handed over.** A poll on a
//! destination whose `Events` do not cover the mutation ends empty, with nothing handed to it.
//!
//! Two crates have to agree for that to hold — S3 evaluates the bucket's configuration and
//! publishes asynchronously, after the write it came of was answered, while Amazon SQS holds the
//! queue the publication lands on and decides what a waiting consumer is given — so the suite
//! lives here.
//!
//! What only this suite reaches: every other S3-notification suite polls AFTER the mutation was
//! answered, so a delivery that landed only once the consumer asked again would satisfy them.
//! The consumers of such a destination are long pollers — the standard S3 -> SQS fan-out worker
//! issues a `ReceiveMessage` and waits — and the publication they are waiting for is made on a
//! task that outlives the write, so the hand-over across that boundary is pinned here.
//! [`crate::s3_notification_routes_each_event_type_to_its_own_queue`] pins which entry of a
//! container each mutation is published to, over a table of containers.
//!
//! The rows differ along what the rule generalises over: which call publishes while the poll
//! waits (`PutObject`, `DeleteObject`, a completed multipart upload, and a plain `SendMessage`
//! that no bucket published at all), which event class the destination is scoped to, how long
//! the poll is willing to wait, how many messages it asks for, and which attribute-selection
//! members it carries.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for, and so the Region every queue lives in.
const REGION: &str = "us-east-1";

/// The XML namespace a client puts on an Amazon S3 request payload.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The service principal Amazon S3 publishes a bucket's notifications under — "for Amazon
/// Web Services services, the principal is a domain-style identifier that the service
/// defines, such as s3.amazonaws.com" (`AddPermission$Principal`).
const S3_PRINCIPAL: &str = "s3.amazonaws.com";

/// The action Amazon S3 performs to publish a notification to a queue.
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The condition key a grant narrowed to ONE publishing bucket names it by.
const SOURCE_ARN_KEY: &str = "aws:SourceArn";

/// The `Event` of the validation handshake a queue receives when it is attached as a
/// destination: it carries no `Records` and is not an object event.
const TEST_EVENT: &str = "s3:TestEvent";

/// The selector that asks for every attribute of a message, in both the message-attribute and
/// the system-attribute member (`ReceiveMessageRequest$MessageAttributeNames`,
/// `$MessageSystemAttributeNames`).
const EVERY_ATTRIBUTE: &str = "All";

/// A system attribute every message carries, which a request selecting every one of them is
/// therefore reported: "SentTimestamp — returns the time the message was sent to the queue"
/// (`MessageSystemAttributeName`).
const SENT_TIMESTAMP: &str = "SentTimestamp";

/// The stack the emulator's own boot path gives the thread that assembles the router
/// (`core/router/src/main.rs`).
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// How long a row waits for the validation handshake of a newly attached destination, and how
/// often it looks while waiting. Deliberately generous: this suite shares its host with the rest
/// of the test target, and nothing here tests how fast that host is.
const HANDSHAKE_BUDGET: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// The `Id` each entry of the container is recorded under, which is what the records published
/// to its queue report as `s3.configurationId`.
const CREATED_ID: &str = "created";
const REMOVED_ID: &str = "removed";

/// Run `body` to completion on a thread with [`BOOT_STACK_SIZE`], on the current-thread
/// runtime the deliveries are made on: a notification delivery is a task of its own, so it
/// runs on this same thread and needs the same depth.
fn driven<Body>(name: &'static str, body: Body)
where
    Body: FnOnce() -> ::std::pin::Pin<Box<dyn ::std::future::Future<Output = ()>>>
        + Send
        + 'static,
{
    ::std::thread::Builder::new()
        .name(name.to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(move || {
            let runtime = ::tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build a current-thread runtime");
            runtime.block_on(body());
        })
        .expect("spawn the sized thread")
        .join()
        .expect("the suite thread runs to completion");
}

/// The emulator as it is ASSEMBLED, on one engine: the publication S3 makes is dispatched
/// back into this same router, so the queue it reaches is the one this suite polls.
fn build_router() -> MultiServiceRouter {
    let engine: std::sync::Arc<engine::InMemoryEngine> =
        std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must be answered 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("sqs.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonSQS.{operation}"))
        .header("authorization", authorization("sqs"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// What one S3 call answered: the status, the body and the `ETag` header a write reports.
struct Answered {
    status: u16,
    body: String,
    etag: Option<String>,
}

/// Dispatch one request against S3's REST surface, path-style.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: &str) -> Answered {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization("s3"))
        .header("content-type", "application/octet-stream")
        .body(Bytes::from(body.to_owned()))
        .expect("a well-formed request");
    let response = Box::pin(router.dispatch(request)).await;
    Answered {
        status: response.status().as_u16(),
        body: String::from_utf8_lossy(response.body()).into_owned(),
        etag: response
            .headers()
            .get("etag")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
    }
}

/// The same call, asserting the status the operation answers a success with.
async fn s3_ok(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: &str,
    expected: u16,
) -> Answered {
    let answered = s3(router, method, path, body).await;
    assert_eq!(
        answered.status, expected,
        "case {case:?}: expected HTTP {expected} from {method} {path}, got {} with {}",
        answered.status, answered.body
    );
    answered
}

/// The text of the first `<name>` element of an XML document, which is how this suite reads the
/// `UploadId` a multipart initiation reports.
fn element(xml: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let from = xml.find(&open).map(|at| at + open.len());
    match from.and_then(|from| xml[from..].find(&close).map(|to| &xml[from..from + to])) {
        Some(text) => text.to_string(),
        None => panic!("expected a <{name}> element in {xml}"),
    }
}

/// One statement allowing the Amazon S3 service principal to send `bucket`'s notifications to
/// the queue `resource` names, narrowed by `aws:SourceArn` to that one publishing bucket. An
/// S3 bucket's ARN carries no Region and no account, because a bucket name is globally unique.
fn grant(resource: &str, bucket: &str) -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowS3SendMessage",
            "Effect": "Allow",
            "Principal": { "Service": S3_PRINCIPAL },
            "Action": SEND_MESSAGE_ACTION,
            "Resource": resource,
            "Condition": { "ArnEquals": { SOURCE_ARN_KEY: format!("arn:aws:s3:::{bucket}") } },
        }],
    })
    .to_string()
}

/// A queue called `name`: its url and the ARN Amazon SQS reports for it.
async fn queue(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueUrl, got {created}"))
        .to_string();
    let reported = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let arn = reported["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a QueueArn, got {reported}"))
        .to_string();
    (url, arn)
}

/// The same queue, with an access policy letting Amazon S3 publish `bucket`'s notifications to
/// it — which is what makes it usable as a notification destination.
async fn given_queue(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    bucket: &str,
) -> (String, String) {
    let (url, arn) = queue(router, case, name).await;
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": grant(&arn, bucket) } }),
    )
    .await;
    (url, arn)
}

/// `PUT /<bucket>?notification` with one entry per `(id, events, queue)`. The elements are the
/// ones S3's own model binds the list to
/// (`smithy_query(query="shape",shape="NotificationConfiguration")`: `QueueConfigurations` ->
/// `QueueConfiguration`, whose `QueueArn` is `Queue` and whose `Events` is `Event`).
async fn put_notification(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    entries: &[(&str, &[&str], &String)],
) {
    let mut body = format!("<NotificationConfiguration xmlns=\"{S3_XMLNS}\">");
    for (id, events, arn) in entries {
        body.push_str("<QueueConfiguration>");
        body.push_str(&format!("<Id>{id}</Id><Queue>{arn}</Queue>"));
        for event in *events {
            body.push_str(&format!("<Event>{event}</Event>"));
        }
        body.push_str("</QueueConfiguration>");
    }
    body.push_str("</NotificationConfiguration>");
    s3_ok(
        router,
        case,
        "PUT",
        &format!("/{bucket}?notification"),
        &body,
        200,
    )
    .await;
}

/// Wait for the validation handshake a newly attached destination is published, taking every
/// message off the queue as it arrives: that handshake is the first thing such a queue is
/// handed, so draining it is what leaves the queue holding nothing but what a mutation then
/// publishes.
async fn drain_handshake(router: &MultiServiceRouter, case: &str, named: &str, url: &str) {
    let deadline = Instant::now() + HANDSHAKE_BUDGET;
    let mut handshakes = 0_usize;
    loop {
        let answered = sqs(
            router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        for message in answered["Messages"].as_array().cloned().unwrap_or_default() {
            let text = message["Body"].as_str().unwrap_or_default();
            let body: Value = serde_json::from_str(text).unwrap_or_else(|error| {
                panic!("case {case:?}: a delivered body is not JSON ({error}): {text}")
            });
            assert!(
                body["Event"].as_str() == Some(TEST_EVENT) && body.get("Records").is_none(),
                "case {case:?}: the first message the {named:?} destination receives must be \
                 the {TEST_EVENT} handshake, which carries no Records, got {body}"
            );
            handshakes += 1;
            if let Some(receipt) = message["ReceiptHandle"].as_str() {
                sqs(
                    router,
                    case,
                    "DeleteMessage",
                    &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
                )
                .await;
            }
        }
        // Read AFTER the look, so a look that finally finds the handshake is not reported as a
        // missing one because the clock passed the deadline during it.
        if handshakes > 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: attaching the {named:?} destination must publish one {TEST_EVENT} \
             to it, got nothing inside {HANDSHAKE_BUDGET:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// What publishes to the polled queue while the consumer's `ReceiveMessage` is waiting.
#[derive(Debug, Clone, Copy)]
enum Published {
    /// `PutObject` — `s3:ObjectCreated:Put`.
    Put(&'static str),
    /// `DeleteObject` of an object in a bucket carrying no versioning —
    /// `s3:ObjectRemoved:Delete`.
    Delete(&'static str),
    /// The multipart loop ended by `CompleteMultipartUpload` —
    /// `s3:ObjectCreated:CompleteMultipartUpload`.
    Multipart(&'static str),
    /// A plain `SendMessage` straight to the queue: the same hand-over, with no bucket and no
    /// notification configuration in it at all.
    Message(&'static str),
}

impl Published {
    /// Publish, against `bucket` for an object mutation and against `url` for a plain send.
    async fn publish(self, router: &MultiServiceRouter, case: &str, bucket: &str, url: &str) {
        match self {
            Self::Put(key) => {
                s3_ok(
                    router,
                    case,
                    "PUT",
                    &format!("/{bucket}/{key}"),
                    "the object the notification is published for",
                    200,
                )
                .await;
            }
            Self::Delete(key) => {
                s3_ok(router, case, "DELETE", &format!("/{bucket}/{key}"), "", 204).await;
            }
            // One part, which is the upload's LAST part and so carries no minimum size ("there
            // is no minimum size limit on the last part of your multipart upload", Amazon S3
            // User Guide, *Amazon S3 multipart upload limits*).
            Self::Multipart(key) => {
                let initiated =
                    s3_ok(router, case, "POST", &format!("/{bucket}/{key}?uploads"), "", 200)
                        .await;
                let upload_id = element(&initiated.body, "UploadId");
                let uploaded = s3_ok(
                    router,
                    case,
                    "PUT",
                    &format!("/{bucket}/{key}?partNumber=1&uploadId={upload_id}"),
                    "the part the completed upload assembles",
                    200,
                )
                .await;
                let etag = uploaded.etag.unwrap_or_else(|| {
                    panic!("case {case:?}: a part upload must report an ETag header")
                });
                let payload = format!(
                    "<CompleteMultipartUpload><Part><PartNumber>1</PartNumber>\
                     <ETag>{etag}</ETag></Part></CompleteMultipartUpload>"
                );
                s3_ok(
                    router,
                    case,
                    "POST",
                    &format!("/{bucket}/{key}?uploadId={upload_id}"),
                    &payload,
                    200,
                )
                .await;
            }
            Self::Message(text) => {
                sqs(
                    router,
                    case,
                    "SendMessage",
                    &json!({ "QueueUrl": url, "MessageBody": text }),
                )
                .await;
            }
        }
    }
}

/// What the waiting poll must be handed.
#[derive(Debug, Clone, Copy)]
enum Handed {
    /// One `Records` envelope, carrying one record of this `eventName` for the key the mutation
    /// was made on.
    Record(&'static str, &'static str),
    /// One message whose body is exactly this text.
    Body(&'static str),
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// Which queue the consumer polls: the created-class destination, the removed-class one, or
    /// the queue outside the configuration.
    on: Destination,
    published: Published,
    /// "The duration (in seconds) for which the call waits for a message to arrive in the queue
    /// before returning" (`ReceiveMessageRequest$WaitTimeSeconds`).
    wait_time_seconds: u32,
    /// "The maximum number of messages to return" (`$MaxNumberOfMessages`).
    max_number_of_messages: u32,
    /// Whether the poll asks for every message attribute and every system attribute.
    every_attribute: bool,
    handed: Handed,
}

/// Which queue a row polls: one of the bucket's two destinations, or a queue no notification
/// configuration names at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Destination {
    Created,
    Removed,
    /// A queue outside the bucket's configuration, where the row publishing with a plain
    /// `SendMessage` polls: no destination grant and no notification wiring are in it.
    Unwired,
}

impl Destination {
    /// The `Id` of the entry this destination is configured by, which is what a record
    /// published to it reports as `s3.configurationId`. A queue outside the configuration is
    /// named by no entry.
    fn id(self) -> &'static str {
        match self {
            Self::Created => CREATED_ID,
            Self::Removed => REMOVED_ID,
            Self::Unwired => "",
        }
    }
}

/// The table: one row per shape of "the message arrives while the poll is waiting".
///
/// The rows run in order against ONE bucket wired to two destinations, so each row's mutation is
/// made on the state the rows before it left — the delete removes the key the first row wrote.
const ROWS: &[Row] = &[
    Row {
        case: "a put's record reaches a poll waiting for every attribute",
        on: Destination::Created,
        published: Published::Put("waiting/one.txt"),
        wait_time_seconds: 20,
        max_number_of_messages: 10,
        every_attribute: true,
        handed: Handed::Record("ObjectCreated:Put", "waiting/one.txt"),
    },
    Row {
        case: "a delete's record reaches a poll asking for one message at a time",
        on: Destination::Removed,
        published: Published::Delete("waiting/one.txt"),
        wait_time_seconds: 20,
        max_number_of_messages: 1,
        every_attribute: false,
        handed: Handed::Record("ObjectRemoved:Delete", "waiting/one.txt"),
    },
    Row {
        case: "a completed multipart upload's record reaches the waiting poll",
        on: Destination::Created,
        published: Published::Multipart("waiting/assembled.bin"),
        wait_time_seconds: 15,
        max_number_of_messages: 10,
        every_attribute: true,
        handed: Handed::Record(
            "ObjectCreated:CompleteMultipartUpload",
            "waiting/assembled.bin",
        ),
    },
    Row {
        case: "a plain send reaches the waiting poll the same way",
        on: Destination::Unwired,
        published: Published::Message("a message no bucket published"),
        wait_time_seconds: 20,
        max_number_of_messages: 1,
        every_attribute: false,
        handed: Handed::Body("a message no bucket published"),
    },
];

/// The `ReceiveMessage` a row's consumer has in flight.
fn receive_request(row: &Row, url: &str) -> Value {
    let mut request = json!({
        "QueueUrl": url,
        "MaxNumberOfMessages": row.max_number_of_messages,
        "WaitTimeSeconds": row.wait_time_seconds,
    });
    if row.every_attribute {
        request["MessageAttributeNames"] = json!([EVERY_ATTRIBUTE]);
        request["MessageSystemAttributeNames"] = json!([EVERY_ATTRIBUTE]);
    }
    request
}

/// RULE: a message that arrives while a `ReceiveMessage` long poll is waiting is handed to that
/// poll — including the `Records` envelope S3 publishes for an object mutation on its own
/// delivery task — and the attribute-selection members decide only what it reports.
#[test]
fn a_notification_published_during_a_long_poll_is_handed_to_that_poll() {
    driven("s3-notification-waiting-long-poll", || {
        Box::pin(async {
            let router = build_router();
            let bucket = "waiting-long-poll-notifications";
            let setup = "one bucket wired to a created-class and a removed-class queue";
            s3_ok(&router, setup, "PUT", &format!("/{bucket}"), "", 200).await;
            let (created_url, created_arn) =
                given_queue(&router, setup, "waiting-long-poll-created", bucket).await;
            let (removed_url, removed_arn) =
                given_queue(&router, setup, "waiting-long-poll-removed", bucket).await;
            // A queue no configuration names, which is where the plain-send row polls.
            let (unwired_url, _) = queue(&router, setup, "waiting-long-poll-unwired").await;
            put_notification(
                &router,
                setup,
                bucket,
                &[
                    (CREATED_ID, &["s3:ObjectCreated:*"], &created_arn),
                    (REMOVED_ID, &["s3:ObjectRemoved:*"], &removed_arn),
                ],
            )
            .await;
            // The handshake each newly attached destination is published, taken off the queue
            // first: what every row below asserts is a message that arrived DURING its poll, so
            // nothing may be waiting on the queue when that poll starts.
            drain_handshake(&router, setup, CREATED_ID, &created_url).await;
            drain_handshake(&router, setup, REMOVED_ID, &removed_url).await;

            for row in ROWS {
                let case = row.case;
                let url = match row.on {
                    Destination::Created => &created_url,
                    Destination::Removed => &removed_url,
                    Destination::Unwired => &unwired_url,
                };
                // The publishing side YIELDS before it acts, so the poll beside it is in flight
                // by then: a yield hands the runtime back, the poll runs until it finds the
                // queue empty and starts waiting, and only then is the publication made. What
                // the poll is handed is therefore a message that arrived while it was waiting,
                // not one that was already on the queue.
                let request = receive_request(row, url);
                let (answered, ()) = tokio::join!(
                    sqs(&router, case, "ReceiveMessage", &request),
                    async {
                        tokio::task::yield_now().await;
                        row.published.publish(&router, case, bucket, url).await;
                    },
                );
                let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
                assert_eq!(
                    messages.len(),
                    1,
                    "case {case:?}: the waiting poll must be handed the one message published \
                     while it waited, got {answered}"
                );
                let message = &messages[0];
                let text = message["Body"].as_str().unwrap_or_default();
                match row.handed {
                    Handed::Body(expected) => assert_eq!(
                        text, expected,
                        "case {case:?}: expected the body {expected:?}, got {text:?}"
                    ),
                    Handed::Record(event_name, key) => {
                        let body: Value = serde_json::from_str(text).unwrap_or_else(|error| {
                            panic!("case {case:?}: a delivered body is not JSON ({error}): {text}")
                        });
                        let records = body["Records"].as_array().cloned().unwrap_or_default();
                        assert_eq!(
                            records.len(),
                            1,
                            "case {case:?}: expected one record of {event_name:?}, got {body}"
                        );
                        let record = &records[0];
                        assert_eq!(
                            (
                                record["eventName"].as_str(),
                                record["s3"]["configurationId"].as_str(),
                                record["s3"]["object"]["key"].as_str(),
                            ),
                            (Some(event_name), Some(row.on.id()), Some(key)),
                            "case {case:?}: expected the record of {event_name:?} for {key:?} \
                             under the entry {:?}, got {record}",
                            row.on.id()
                        );
                    }
                }
                // What the selection members decide is what the hand-over REPORTS. A
                // notification carries no message attributes of its own, so a poll asking for
                // every one of them is reported none — and no digest of none
                // (`MD5OfMessageAttributes` is omitted for a message with no attributes) —
                // while the system attributes it asked for are there.
                assert_eq!(
                    message.get("MessageAttributes"),
                    None,
                    "case {case:?}: a published notification carries no message attributes, got \
                     {message}"
                );
                assert_eq!(
                    message.get("MD5OfMessageAttributes"),
                    None,
                    "case {case:?}: a message with no attributes reports no digest of them, got \
                     {message}"
                );
                let reported = message["Attributes"][SENT_TIMESTAMP].as_str();
                assert_eq!(
                    reported.is_some(),
                    row.every_attribute,
                    "case {case:?}: {SENT_TIMESTAMP} is reported exactly when the poll selects \
                     it, got {message}"
                );
                if let Some(receipt) = message["ReceiptHandle"].as_str() {
                    sqs(
                        &router,
                        case,
                        "DeleteMessage",
                        &json!({ "QueueUrl": url, "ReceiptHandle": receipt }),
                    )
                    .await;
                }
            }
        })
    });
}

/// How long the poll of the destination the mutation is NOT published to is willing to wait.
/// This is the window the case itself is about — nothing may be handed over inside it — and the
/// delivery it is read against is made on the same runtime, in the same instant, to the OTHER
/// destination.
const UNMATCHED_WAIT_SECONDS: u32 = 3;

/// RULE: a poll waiting on a destination whose `Events` do not cover the mutation is handed
/// nothing by it, while the destination whose `Events` do cover it is published its one record.
#[test]
fn a_poll_on_a_destination_the_mutation_is_not_published_to_ends_empty() {
    driven("s3-notification-unmatched-long-poll", || {
        Box::pin(async {
            let router = build_router();
            let case = "a put, polled on the removed-class destination";
            let bucket = "unmatched-long-poll-notifications";
            s3_ok(&router, case, "PUT", &format!("/{bucket}"), "", 200).await;
            let (created_url, created_arn) =
                given_queue(&router, case, "unmatched-long-poll-created", bucket).await;
            let (removed_url, removed_arn) =
                given_queue(&router, case, "unmatched-long-poll-removed", bucket).await;
            put_notification(
                &router,
                case,
                bucket,
                &[
                    (CREATED_ID, &["s3:ObjectCreated:*"], &created_arn),
                    (REMOVED_ID, &["s3:ObjectRemoved:*"], &removed_arn),
                ],
            )
            .await;
            drain_handshake(&router, case, CREATED_ID, &created_url).await;
            drain_handshake(&router, case, REMOVED_ID, &removed_url).await;

            let key = "unmatched/one.txt";
            let request = json!({
                "QueueUrl": &removed_url,
                "MaxNumberOfMessages": 10,
                "WaitTimeSeconds": UNMATCHED_WAIT_SECONDS,
            });
            let (answered, ()) = tokio::join!(
                sqs(&router, case, "ReceiveMessage", &request),
                async {
                    tokio::task::yield_now().await;
                    Published::Put(key).publish(&router, case, bucket, &removed_url).await;
                },
            );
            assert_eq!(
                answered.get("Messages"),
                None,
                "case {case:?}: the removed-class destination's poll must be handed nothing by a \
                 creation, got {answered}"
            );

            // Read against a pipeline known to be LIVE: the same creation owed the created-class
            // destination its one record, so an empty poll above is isolation and not a fan-out
            // that published nothing at all.
            let deadline = Instant::now() + HANDSHAKE_BUDGET;
            let mut records: Vec<(String, String)> = Vec::new();
            loop {
                let served = sqs(
                    &router,
                    case,
                    "ReceiveMessage",
                    &json!({ "QueueUrl": &created_url, "MaxNumberOfMessages": 10 }),
                )
                .await;
                for message in served["Messages"].as_array().cloned().unwrap_or_default() {
                    let text = message["Body"].as_str().unwrap_or_default();
                    let body: Value = serde_json::from_str(text).unwrap_or_else(|error| {
                        panic!("case {case:?}: a delivered body is not JSON ({error}): {text}")
                    });
                    for record in body["Records"].as_array().cloned().unwrap_or_default() {
                        records.push((
                            record["eventName"].as_str().unwrap_or_default().to_string(),
                            record["s3"]["object"]["key"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                        ));
                    }
                }
                if !records.is_empty() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: the created-class destination must be published the record \
                     of the creation, got nothing inside {HANDSHAKE_BUDGET:?}"
                );
                tokio::time::sleep(LOOK_INTERVAL).await;
            }
            assert_eq!(
                records,
                vec![("ObjectCreated:Put".to_string(), key.to_string())],
                "case {case:?}: the created-class destination owes exactly the creation's one \
                 record"
            );
        })
    });
}
