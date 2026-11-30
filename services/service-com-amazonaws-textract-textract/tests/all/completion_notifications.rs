// SPDX-License-Identifier: CC0-1.0

//! The COMPLETION STATUS an asynchronous job publishes to the Amazon SNS topic its
//! `NotificationChannel` named, driven end to end with Amazon S3, Amazon SNS and Amazon SQS
//! mounted beside textract on ONE engine — the shape `core/router/src/lib.rs` mounts them in
//! — so each status is asserted where a client really sees it: on the queue subscribed to
//! that topic.
//!
//! THE RULE UNDER TEST: an asynchronous job started with a `NotificationChannel` publishes
//! EXACTLY ONE message to the topic that channel named, once the job has left `IN_PROGRESS`,
//! and that message is the job's own completion status — the `JobId` the start answered
//! with, the terminal `Status` the job reached, the `API` that started it, the `JobTag` the
//! request chose when it chose one, and the `DocumentLocation` (`S3Bucket`, `S3ObjectName`)
//! of the object the job read. A job started with NO channel publishes nothing. Grounded in
//! the modelled `NotificationChannel` ("[t]he Amazon Simple Notification Service (Amazon SNS)
//! topic to which Amazon Textract publishes the completion status of an asynchronous document
//! operation", whose `SNSTopicArn` is "[t]he Amazon SNS topic that Amazon Textract posts the
//! completion status to") and in `JobTag` ("[a]n identifier that you specify that's included
//! in the completion notification published to the Amazon SNS topic").
//!
//! The table spans what the rule generalises over: which asynchronous operation started the
//! job (both implemented starts, each with its own `API` value), whether the request chose a
//! `JobTag`, the shape of the document's key and the format it is stored in (each raster the
//! service reads, and a PDF of one page and of several), and the terminal status the job
//! reaches — a document that is read (`SUCCEEDED`) and an object in no document format,
//! which is taken on and then fails (`FAILED`). Every page is rendered or written in the
//! test from known text, so the status is asserted against a job this suite really caused
//! rather than against a recorded answer.
//!
//! Every wait here is on the CONDITION the test is about — a status on the queue, or the
//! absence of one over a window the positive half shows a delivery arrives inside a fraction
//! of — never on how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use image::ImageFormat;
use serde_json::{json, Value};
use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::raster_documents::{encode, render, Paper};
use crate::s3_sourced_documents::{call, given_bucket, given_object, BUCKET};

/// The Region every call below is addressed in: the Region `crate::s3_sourced_documents`
/// signs a textract request for, and so the Region the topics a row names live in.
const REGION: &str = "us-east-1";

/// How long a row looks for its status before giving up. Generous: what is asserted is that
/// the status arrives at all.
const STATUS_WAIT: Duration = Duration::from_secs(60);

/// How often a row looks meanwhile.
const LOOK_INTERVAL: Duration = Duration::from_millis(50);

/// How long an ABSENCE is watched for — a second status for a job that owes one, and any
/// status at all for a job that carries no channel. This is the bound the two negative
/// assertions test, and the positive half of each row shows a delivery that does happen
/// arrives well inside it.
const WITHHELD_WINDOW: Duration = Duration::from_secs(3);

/// The service principal Amazon SNS delivers to a subscribed queue as, which the queue's own
/// policy has to allow the send for.
const SNS_PRINCIPAL: &str = "sns.amazonaws.com";

/// An IAM role ARN shaped as `NotificationChannel$RoleArn` requires
/// (`^arn:([a-z\d-]+):iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$`): the role that would give
/// Amazon Textract publishing permissions to the topic.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/textract-async-notifications",
        ::engine::emulator_account_id()
    )
}

/// One emulator: textract, Amazon S3, Amazon SNS and Amazon SQS on a single shared engine
/// behind the production router.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_textract_textract::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sns_amazonsimplenotificationservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// An Amazon SNS client over the in-process callback into this emulator — the same seam the
/// service itself publishes a status through.
fn sns(router: &MultiServiceRouter) -> ::aws_sdk_sns::Client {
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_sns::Config::builder()
        .behavior_version(::aws_sdk_sns::config::BehaviorVersion::latest())
        .region(::aws_sdk_sns::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://sns.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_sns::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_sns::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_sns::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_sns::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_sns::Client::from_conf(config)
}

/// An Amazon SQS client over the same in-process callback.
fn sqs(router: &MultiServiceRouter) -> ::aws_sdk_sqs::Client {
    let callback = EmbeddedEmulator::from_router(router.clone());
    let config = ::aws_sdk_sqs::Config::builder()
        .behavior_version(::aws_sdk_sqs::config::BehaviorVersion::latest())
        .region(::aws_sdk_sqs::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://sqs.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(::aws_sdk_sqs::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_sqs::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_sqs::config::IdentityCache::no_cache())
        .stalled_stream_protection(::aws_sdk_sqs::config::StalledStreamProtectionConfig::disabled())
        .build();
    ::aws_sdk_sqs::Client::from_conf(config)
}

/// A queue a topic can deliver to: its url, with its own policy allowing Amazon SNS the
/// send, which is what a notification to a subscribed queue needs.
async fn given_queue(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let client = sqs(router);
    let created = client
        .create_queue()
        .queue_name(name)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: CreateQueue({name}) failed: {error:?}"));
    let url = created
        .queue_url()
        .unwrap_or_else(|| panic!("case {case:?}: CreateQueue({name}) answered no QueueUrl"))
        .to_string();
    let arn = queue_arn(router, case, &url).await;
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowTextractStatusDelivery",
            "Effect": "Allow",
            "Principal": {"Service": SNS_PRINCIPAL},
            "Action": "sqs:SendMessage",
            "Resource": &arn,
        }],
    })
    .to_string();
    client
        .set_queue_attributes()
        .queue_url(&url)
        .attributes(::aws_sdk_sqs::types::QueueAttributeName::Policy, policy)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: SetQueueAttributes failed: {error:?}"));
    url
}

/// The topic a job's `NotificationChannel` names, with the queue at `queue_url` subscribed
/// to it, and the ARN Amazon SNS minted for it.
async fn given_topic_delivering_to(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    queue_url: &str,
) -> String {
    let queue_arn = queue_arn(router, case, queue_url).await;
    let client = sns(router);
    let created = client
        .create_topic()
        .name(name)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: CreateTopic({name}) failed: {error:?}"));
    let topic_arn = created
        .topic_arn()
        .unwrap_or_else(|| panic!("case {case:?}: CreateTopic({name}) answered no TopicArn"))
        .to_string();
    client
        .subscribe()
        .topic_arn(&topic_arn)
        .protocol("sqs")
        .endpoint(&queue_arn)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: Subscribe({name}) failed: {error:?}"));
    topic_arn
}

/// The ARN of the queue at `queue_url`, as Amazon SQS reports it.
async fn queue_arn(router: &MultiServiceRouter, case: &str, queue_url: &str) -> String {
    let attributes = sqs(router)
        .get_queue_attributes()
        .queue_url(queue_url)
        .attribute_names(::aws_sdk_sqs::types::QueueAttributeName::QueueArn)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: GetQueueAttributes failed: {error:?}"));
    attributes
        .attributes()
        .and_then(|held| held.get(&::aws_sdk_sqs::types::QueueAttributeName::QueueArn))
        .unwrap_or_else(|| panic!("case {case:?}: the queue reports no QueueArn"))
        .to_string()
}

/// Receive everything waiting on the queue at `url`, delete it, and hand back the completion
/// statuses its messages carried.
///
/// A notification Amazon SNS delivers to a queue arrives inside the notification envelope,
/// whose `Message` is the published body, so the status is read out of that member; a body
/// that is the status itself is taken as it stands.
async fn statuses(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(router)
        .receive_message()
        .queue_url(url)
        .max_number_of_messages(10)
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: ReceiveMessage failed: {error:?}"));
    let messages = received.messages();
    let mut held = Vec::new();
    for message in messages {
        if let Some(handle) = message.receipt_handle() {
            sqs(router)
                .delete_message()
                .queue_url(url)
                .receipt_handle(handle)
                .send()
                .await
                .unwrap_or_else(|error| panic!("case {case:?}: DeleteMessage failed: {error:?}"));
        }
        let body = message.body().unwrap_or_default();
        let parsed = serde_json::from_str::<Value>(body).unwrap_or_else(|error| {
            panic!("case {case:?}: a delivered message is not JSON ({error}): {body:?}")
        });
        match parsed.get("Message").and_then(Value::as_str) {
            Some(enveloped) => held.push(
                serde_json::from_str::<Value>(enveloped).unwrap_or_else(|error| {
                    panic!(
                        "case {case:?}: the notification's Message is not JSON ({error}): \
                         {enveloped:?}"
                    )
                }),
            ),
            None => held.push(parsed),
        }
    }
    held
}

/// Look again at the queue at `url` until a status for `job_id` is there, or the deadline
/// passes. Answers every status seen, the one for `job_id` included.
async fn status_of(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    job_id: &str,
) -> Vec<Value> {
    let deadline = Instant::now() + STATUS_WAIT;
    let mut held: Vec<Value> = Vec::new();
    while !held
        .iter()
        .any(|status| status.get("JobId").and_then(Value::as_str) == Some(job_id))
    {
        assert!(
            Instant::now() < deadline,
            "case {case:?}: no completion status for job {job_id:?} reached {url}, saw {held:?}"
        );
        held.extend(statuses(router, case, url).await);
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
    held
}

/// The document a row stages.
enum Staged {
    /// A page rendered from these lines and encoded in this raster format: a document this
    /// service reads, whose job succeeds.
    Raster(&'static [&'static str], ImageFormat),
    /// Bytes in no document format at all: a document this service takes on and then cannot
    /// read, whose job fails.
    Bytes(&'static [u8]),
    /// A PDF document of these pages, each page written from its own lines: a document whose
    /// characters the document itself states, which the asynchronous path reads whatever its
    /// page count, so its job succeeds.
    Pdf(&'static [&'static [&'static str]]),
}

/// One row: which start, with which members, over which staged document, and the terminal
/// status the job it creates reaches.
struct Row {
    case: &'static str,
    /// The asynchronous operation the row calls, which is also the `API` its status reports.
    start: &'static str,
    /// The read that reports the same job's status, so the published status and a `Get*` of
    /// the job are asserted to agree.
    read: &'static str,
    /// The members this row adds to the start request (`FeatureTypes`).
    extra: Value,
    /// The `JobTag` the request chooses, when it chooses one.
    job_tag: Option<&'static str>,
    /// The key the document is staged under.
    key: &'static str,
    staged: Staged,
    /// The terminal `JobStatus` the job settles into.
    status: &'static str,
}

/// The paper a staged page is drawn on: large enough for the recogniser to read it back.
fn paper() -> Paper {
    Paper {
        scale: 4,
        ..Paper::plain()
    }
}

/// Stage the row's document in the object store, and hand back the `DocumentLocation` naming
/// it.
async fn given_document(router: &MultiServiceRouter, row: &Row) -> Value {
    match &row.staged {
        Staged::Raster(lines, format) => {
            let page = render(lines, paper());
            given_object(router, row.key, &encode(&page, *format)).await;
        }
        Staged::Bytes(bytes) => given_object(router, row.key, bytes).await,
        Staged::Pdf(pages) => {
            given_object(router, row.key, &crate::pdf_documents::pdf_document(pages)).await;
        }
    }
    json!({ "S3Object": { "Bucket": BUCKET, "Name": row.key } })
}

/// The `JobId` a start answers with, requiring the start to be accepted.
async fn started(router: &MultiServiceRouter, case: &str, start: &str, body: &Value) -> String {
    let (status, answer) = call(router, start, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {start} must be accepted, got {status} with {answer}"
    );
    answer["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {start} answered no JobId: {answer}"))
        .to_string()
}

/// The `JobStatus` the row's read reports for `job_id`.
async fn reported_status(
    router: &MultiServiceRouter,
    case: &str,
    read: &str,
    job_id: &str,
) -> String {
    let (status, body) = call(router, read, &json!({ "JobId": job_id })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {read} must answer for job {job_id:?}, got {status} with {body}"
    );
    body["JobStatus"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: {read} reported no JobStatus: {body}"))
        .to_string()
}

/// RULE: a job started with a `NotificationChannel` publishes exactly one completion status
/// to that channel's topic once it has left `IN_PROGRESS`, carrying its `JobId`, its terminal
/// `Status`, the `API` that started it, the `JobTag` the request chose and the
/// `DocumentLocation` of the object it read.
#[tokio::test]
async fn an_asynchronous_job_publishes_its_completion_status_to_its_notification_topic() {
    let rows = [
        Row {
            case: "text detection of a PNG, with a job tag",
            start: "StartDocumentTextDetection",
            read: "GetDocumentTextDetection",
            extra: json!({}),
            job_tag: Some("topic-arn"),
            key: "in/ledger.png",
            staged: Staged::Raster(&["SIMPARITY LEDGER", "Account Number: 48213"], ImageFormat::Png),
            status: "SUCCEEDED",
        },
        Row {
            case: "analysis of a JPEG under a nested prefix, with no job tag",
            start: "StartDocumentAnalysis",
            read: "GetDocumentAnalysis",
            extra: json!({ "FeatureTypes": ["FORMS", "TABLES"] }),
            job_tag: None,
            key: "scans/2026/receipt.jpg",
            staged: Staged::Raster(
                &["VENDOR NAME: ACME", "TOTAL: 1250.00"],
                ImageFormat::Jpeg,
            ),
            status: "SUCCEEDED",
        },
        Row {
            case: "text detection of a TIFF, with a dotted job tag",
            start: "StartDocumentTextDetection",
            read: "GetDocumentTextDetection",
            extra: json!({}),
            job_tag: Some("quarter.close-2026"),
            key: "scans/2026/march/invoice.tiff",
            staged: Staged::Raster(&["INVOICE 7781", "Due Date: 2026-11-01"], ImageFormat::Tiff),
            status: "SUCCEEDED",
        },
        Row {
            case: "text detection of a one-page PDF, with a job tag",
            start: "StartDocumentTextDetection",
            read: "GetDocumentTextDetection",
            extra: json!({}),
            job_tag: Some("topic-arn"),
            key: "in/receipt.pdf",
            staged: Staged::Pdf(&[&["RECEIPT 3307", "Total due 1250.00"]]),
            status: "SUCCEEDED",
        },
        Row {
            case: "analysis of a PDF of two pages, with no job tag",
            start: "StartDocumentAnalysis",
            read: "GetDocumentAnalysis",
            extra: json!({ "FeatureTypes": ["FORMS"] }),
            job_tag: None,
            key: "in/statement.pdf",
            staged: Staged::Pdf(&[
                &["Opening balance 40 USD"],
                &["Closing balance 95 USD"],
            ]),
            status: "SUCCEEDED",
        },
        Row {
            case: "analysis of an object in no document format, which fails",
            start: "StartDocumentAnalysis",
            read: "GetDocumentAnalysis",
            extra: json!({ "FeatureTypes": ["FORMS"] }),
            job_tag: Some("unreadable"),
            key: "in/notes.txt",
            staged: Staged::Bytes(b"these bytes are in no document format at all"),
            status: "FAILED",
        },
    ];

    let router = emulator();
    given_bucket(&router).await;

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let queue_url = given_queue(&router, case, &format!("textract-status-{index}")).await;
        let topic_arn =
            given_topic_delivering_to(&router, case, &format!("textract-jobs-{index}"), &queue_url)
                .await;
        let location = given_document(&router, row).await;

        let mut request = json!({
            "DocumentLocation": location,
            "NotificationChannel": {"SNSTopicArn": &topic_arn, "RoleArn": role_arn()},
        });
        if let Some(job_tag) = row.job_tag {
            request["JobTag"] = json!(job_tag);
        }
        for (member, value) in row.extra.as_object().into_iter().flatten() {
            request[member] = value.clone();
        }
        let job_id = started(&router, case, row.start, &request).await;

        let held = status_of(&router, case, &queue_url, &job_id).await;
        let delivered: Vec<&Value> = held
            .iter()
            .filter(|status| status.get("JobId").and_then(Value::as_str) == Some(job_id.as_str()))
            .collect();
        assert_eq!(
            delivered.len(),
            1,
            "case {case:?}: one status is owed for job {job_id:?}, got {delivered:?}"
        );
        let status = delivered[0];
        for (member, expected) in [
            ("JobId", json!(&job_id)),
            ("Status", json!(row.status)),
            ("API", json!(row.start)),
            (
                "DocumentLocation",
                json!({"S3Bucket": BUCKET, "S3ObjectName": row.key}),
            ),
        ] {
            let actual = status.get(member).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {member} to be {expected}, got {actual} in {status}"
            );
        }
        // The tag is carried only when the request chose one: a tag nobody gave is no member
        // of the status.
        let tag = status.get("JobTag").cloned();
        assert_eq!(
            tag.as_ref().and_then(Value::as_str),
            row.job_tag,
            "case {case:?}: expected JobTag {:?}, got {tag:?} in {status}",
            row.job_tag
        );
        // WHEN the job finished, which a consumer reads off the status.
        let at = status.get("Timestamp").and_then(Value::as_i64);
        assert!(
            at.is_some_and(|millis| millis > 0),
            "case {case:?}: expected a Timestamp in epoch milliseconds, got {at:?} in {status}"
        );
        // The published status is the status the job's own read reports.
        let reported = reported_status(&router, case, row.read, &job_id).await;
        assert_eq!(
            reported, row.status,
            "case {case:?}: the read of job {job_id:?} must report {:?}, got {reported:?}",
            row.status
        );
        // Exactly one per job: nothing more arrives, however long the queue is watched.
        let watching = Instant::now();
        while watching.elapsed() < WITHHELD_WINDOW {
            let again = statuses(&router, case, &queue_url).await;
            assert!(
                again.is_empty(),
                "case {case:?}: a job publishes ONE status, got another {again:?}"
            );
            tokio::time::sleep(LOOK_INTERVAL).await;
        }
    }
}

/// RULE, the other half: a job started with NO `NotificationChannel` publishes nothing, so a
/// queue subscribed to the account's topic receives no status for it.
#[tokio::test]
async fn a_job_started_without_a_notification_channel_publishes_nothing() {
    let case = "a start carrying no NotificationChannel";
    let router = emulator();
    given_bucket(&router).await;
    let queue_url = given_queue(&router, case, "textract-status-unasked").await;
    given_topic_delivering_to(&router, case, "textract-jobs-unasked", &queue_url).await;

    let row = Row {
        case,
        start: "StartDocumentTextDetection",
        read: "GetDocumentTextDetection",
        extra: json!({}),
        job_tag: Some("no-channel"),
        key: "in/unasked.png",
        staged: Staged::Raster(&["SIMPARITY LEDGER", "Account Number: 7781"], ImageFormat::Png),
        status: "SUCCEEDED",
    };
    let location = given_document(&router, &row).await;
    let job_id = started(
        &router,
        case,
        row.start,
        &json!({ "DocumentLocation": location, "JobTag": row.job_tag }),
    )
    .await;

    // The job really does finish — this is a job that owes a status to nobody, not a job
    // that never settled.
    let deadline = Instant::now() + STATUS_WAIT;
    let mut reported = reported_status(&router, case, row.read, &job_id).await;
    while reported == "IN_PROGRESS" {
        assert!(
            Instant::now() < deadline,
            "case {case:?}: job {job_id:?} never left IN_PROGRESS"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
        reported = reported_status(&router, case, row.read, &job_id).await;
    }
    assert_eq!(
        reported, row.status,
        "case {case:?}: expected the job to reach {:?}, got {reported:?}",
        row.status
    );

    let watching = Instant::now();
    while watching.elapsed() < WITHHELD_WINDOW {
        let held = statuses(&router, case, &queue_url).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a job that asked for no notification publishes nothing, got {held:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}
