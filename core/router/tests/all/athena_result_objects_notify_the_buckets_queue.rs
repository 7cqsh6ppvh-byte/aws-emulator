// SPDX-License-Identifier: CC0-1.0

//! The objects ATHENA writes for a caller, seen through the EVENT NOTIFICATIONS the bucket
//! they land in owes: a results bucket wired to an Amazon SQS queue, and a query whose output
//! location is a prefix of that bucket.
//!
//! RULE under test: **a bucket's event notification configuration is notified of every object
//! CREATED in that bucket, whichever call recorded the object — an object another service of
//! this emulator wrote for a caller (a query engine saving the results it produced) owes the
//! same deliveries, decided by the same event list and key-name filter, as an object a client
//! wrote through `PutObject` itself.** So the result object, the metadata information beside
//! it, the data manifest and the data objects a statement that writes its output wrote are
//! each published to the destinations the bucket's configuration names for them, and to no
//! others.
//!
//! Three crates have to agree for that to hold — Athena runs the statement and saves what it
//! produced, Amazon S3 holds the bucket, decides the configuration's event and filter rules
//! and makes the publication, and Amazon SQS holds the queue whose own access policy admits
//! that publication and hands the message back to a reader — so the suite lives here: a
//! crate-local suite can only ever see one side of it. The S3 crate's own notification suites
//! pin the rules for an object a CLIENT writes; what only this suite reaches is the object
//! ATHENA writes.
//!
//! The rows differ along what the rule generalises over: which class of statement is submitted
//! (a projection whose results are rows, a definition whose result is the engine's text output,
//! and an `UNLOAD` that writes its rows as objects of its own), which objects of the execution
//! the configuration admits (every one under the output prefix, only the one a suffix rule
//! names, only the data objects under their own prefix, and none at all for a location outside
//! the filter), and how the event is named (the `s3:ObjectCreated:*` wildcard and the exact
//! `s3:ObjectCreated:Put` value).
//!
//! Nothing here writes into a store to arrange what it asserts: every bucket, queue, policy and
//! configuration is installed over the wire, every object comes from a query Athena ran, and
//! every expectation is read back from Amazon S3 (`ListObjectsV2`, `GetObject`) or from Athena
//! itself (`GetQueryExecution`).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    query_results::RESULT_METADATA_SUFFIX, QUERY_STATE_CANCELLED, QUERY_STATE_FAILED,
    QUERY_STATE_SUCCEEDED,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::elements;
use crate::s3_notification_invokes_its_lambda_target::{
    authorization, build_router, create_bucket, driven, s3,
};

/// The Region every request here is signed for, and so the Region every queue lives in.
const REGION: &str = "us-east-1";

/// The XML namespace a client puts on an Amazon S3 request payload.
const S3_XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The service principal Amazon S3 publishes a bucket's notifications under — "for Amazon Web
/// Services services, the principal is a domain-style identifier that the service defines, such
/// as s3.amazonaws.com" (`AddPermission$Principal`) — and the action it performs on a queue
/// destination to publish one.
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const SEND_MESSAGE_ACTION: &str = "sqs:SendMessage";

/// The event values a configuration below is notified of: the wildcard, which "enables
/// notifications for every event of a type" (`Event`), and the exact value of the change a
/// single whole-object write records.
const OBJECT_CREATED_ANY: &str = "s3:ObjectCreated:*";
const OBJECT_CREATED_PUT: &str = "s3:ObjectCreated:Put";

/// The `eventName` the record of such a write carries, which is that event value without its
/// `s3:` prefix.
const CREATED_EVENT_NAME: &str = "ObjectCreated:Put";

/// The `Event` of the test notification a validated destination receives when the
/// configuration is installed.
const TEST_EVENT: &str = "s3:TestEvent";

/// The code and the fixed sentence Amazon S3 refuses a container whose destination it could
/// not validate with.
const INVALID_ARGUMENT: &str = "InvalidArgument";
const UNABLE_TO_VALIDATE: &str = "Unable to validate the following destination configurations";

/// Where every query here writes its results, and the prefix the `UNLOAD` row writes its data
/// objects under.
const RESULTS_PREFIX: &str = "results/";
const DATA_PREFIX: &str = "data/";

/// A prefix no configuration below filters on: the row whose results land outside the filter
/// writes them here.
const UNWATCHED_PREFIX: &str = "elsewhere/";

/// How long this suite waits for work the clock owes — the install-time test notification, a
/// query reaching a terminal state, a notification being delivered — and how often it looks
/// while waiting. Generous: this suite shares its host with the rest of the test target, and
/// nothing here is about how fast that host is.
const DELIVERY_BUDGET: Duration = Duration::from_secs(120);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// How long a read that must see NOTHING MORE keeps looking. It runs only after the same row
/// has seen every delivery its configuration owes, so the absence is read against a chain known
/// to be live.
const QUIET_WINDOW: Duration = Duration::from_secs(5);

/// One object a query execution leaves in the bucket, named by WHAT it is rather than by the
/// key it takes — the key is the execution's own and is read back from Athena and Amazon S3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// The results object `ResultConfiguration.OutputLocation` names once the query is
    /// terminal.
    Results,
    /// The metadata information saved beside it, for a statement whose results are rows.
    Metadata,
    /// The data manifest of a statement that wrote objects.
    Manifest,
    /// The objects such a statement wrote, under the destination it named.
    Data,
}

/// One row: the bucket and queue it wires, the statement it submits, the configuration it
/// installs, and which objects of the execution that configuration must be notified of.
struct Row {
    /// What this row is about, named in every assertion it makes.
    case: &'static str,
    /// This row's own bucket, so one row's configuration can decide nothing about another's.
    bucket: &'static str,
    /// Its own destination queue.
    queue: &'static str,
    /// The statement submitted, with `{bucket}` standing for this row's bucket.
    sql: &'static str,
    /// The prefix of the bucket the results are written under.
    output_prefix: &'static str,
    /// The prefix a statement that writes its output wrote its data objects under, where this
    /// row submits one.
    data_prefix: Option<&'static str>,
    /// The `Event` values the installed configuration names.
    events: &'static [&'static str],
    /// Its key-name filter rules, as `(Name, Value)` pairs.
    filter: &'static [(&'static str, &'static str)],
    /// The objects of the execution the queue must receive a record for. Every other object the
    /// execution wrote must reach it with nothing.
    notified: &'static [Part],
}

/// The rows, spanning the statement classes and the filter forms the rule holds over.
const ROWS: &[Row] = &[
    Row {
        case: "a projection's results and their metadata information, under the notified prefix",
        bucket: "athena-notified-rows",
        queue: "athena-notified-rows-queue",
        sql: "SELECT 'north' AS region",
        output_prefix: RESULTS_PREFIX,
        data_prefix: None,
        events: &[OBJECT_CREATED_ANY],
        filter: &[("prefix", RESULTS_PREFIX)],
        notified: &[Part::Results, Part::Metadata],
    },
    Row {
        case: "the event named exactly rather than by the wildcard",
        bucket: "athena-notified-exact-event",
        queue: "athena-notified-exact-event-queue",
        sql: "SELECT 'south' AS region",
        output_prefix: RESULTS_PREFIX,
        data_prefix: None,
        events: &[OBJECT_CREATED_PUT],
        filter: &[("prefix", RESULTS_PREFIX)],
        notified: &[Part::Results, Part::Metadata],
    },
    Row {
        case: "a suffix rule admitting the results object and not its metadata sibling",
        bucket: "athena-notified-suffix-rule",
        queue: "athena-notified-suffix-rule-queue",
        sql: "SELECT 'east' AS region",
        output_prefix: RESULTS_PREFIX,
        data_prefix: None,
        events: &[OBJECT_CREATED_ANY],
        filter: &[("prefix", RESULTS_PREFIX), ("suffix", ".csv")],
        notified: &[Part::Results],
    },
    Row {
        case: "a statement whose result is the engine's text output",
        bucket: "athena-notified-text-output",
        queue: "athena-notified-text-output-queue",
        sql: "CREATE TABLE athena_notified_definition (id integer)",
        output_prefix: RESULTS_PREFIX,
        data_prefix: None,
        events: &[OBJECT_CREATED_ANY],
        filter: &[("prefix", RESULTS_PREFIX)],
        notified: &[Part::Results],
    },
    Row {
        case: "the data objects an UNLOAD wrote, under their own prefix",
        bucket: "athena-notified-unloaded-data",
        queue: "athena-notified-unloaded-data-queue",
        sql: "UNLOAD (SELECT 'west' AS region) TO 's3://athena-notified-unloaded-data/data/' \
              WITH (format = 'JSON')",
        output_prefix: RESULTS_PREFIX,
        data_prefix: Some(DATA_PREFIX),
        events: &[OBJECT_CREATED_ANY],
        filter: &[("prefix", DATA_PREFIX)],
        notified: &[Part::Data],
    },
    Row {
        case: "results written outside the prefix the filter names",
        bucket: "athena-notified-outside-filter",
        queue: "athena-notified-outside-filter-queue",
        sql: "SELECT 'central' AS region",
        output_prefix: UNWATCHED_PREFIX,
        data_prefix: None,
        events: &[OBJECT_CREATED_ANY],
        filter: &[("prefix", RESULTS_PREFIX)],
        notified: &[],
    },
];

/// One Amazon SQS call (`awsJson1_0`, `AmazonSQS.<Operation>`) that must be answered.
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
        "case {case:?}: expected HTTP 200 from Amazon SQS {operation}, got {status} with {parsed}"
    );
    parsed
}

/// One Athena call (`awsJson1_1`, `AmazonAthena.<Operation>`) that must be answered.
async fn athena(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("athena.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonAthena.{operation}"))
        .header("authorization", authorization("athena"))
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
        "case {case:?}: expected HTTP 200 from Athena {operation}, got {status} with {parsed}"
    );
    parsed
}

/// A queue called `name`: the url and the ARN Amazon SQS reports for it, with no access policy
/// of its own yet.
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

/// Grant the Amazon S3 service principal `sqs:SendMessage` on the queue at `url`, narrowed to
/// the notifications of `bucket` — the grant a destination queue has to carry for Amazon S3 to
/// publish that bucket's notifications to it.
async fn grant_publication(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    queue_arn: &str,
    bucket: &str,
) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowS3Notifications",
            "Effect": "Allow",
            "Principal": { "Service": S3_PRINCIPAL },
            "Action": SEND_MESSAGE_ACTION,
            "Resource": queue_arn,
            "Condition": {
                "ArnEquals": { "aws:SourceArn": format!("arn:aws:s3:::{bucket}") },
            },
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": url, "Attributes": { "Policy": document } }),
    )
    .await;
}

/// `PUT /<bucket>?notification` with one queue destination: the events `events` names and the
/// key-name filter `filter` states.
///
/// The elements are the ones S3's own model binds the container to
/// (`smithy_query(query="shape",shape="QueueConfiguration")`: the ARN member is bound as
/// `Queue`, the event list as a flattened `Event`, and the key filter as `Filter`/`S3Key`).
async fn put_notification(
    router: &MultiServiceRouter,
    bucket: &str,
    queue_arn: &str,
    events: &[&str],
    filter: &[(&str, &str)],
) -> (u16, String) {
    let published: String = events
        .iter()
        .map(|event| format!("<Event>{event}</Event>"))
        .collect();
    let rules: String = filter
        .iter()
        .map(|(name, value)| {
            format!("<FilterRule><Name>{name}</Name><Value>{value}</Value></FilterRule>")
        })
        .collect();
    let body = format!(
        "<NotificationConfiguration xmlns=\"{S3_XMLNS}\"><QueueConfiguration>\
         <Queue>{queue_arn}</Queue>{published}<Filter><S3Key>{rules}</S3Key></Filter>\
         </QueueConfiguration></NotificationConfiguration>"
    );
    let answer = s3(router, "PUT", &format!("/{bucket}?notification"), &body).await;
    (answer.status, answer.body)
}

/// Submit `sql` writing its results under `location`, and answer the `QueryExecution`
/// `GetQueryExecution` reports once it is TERMINAL — which must be `SUCCEEDED`.
async fn succeeded_query(
    router: &MultiServiceRouter,
    case: &str,
    sql: &str,
    location: &str,
) -> Value {
    let started = athena(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "ResultConfiguration": { "OutputLocation": location },
        }),
    )
    .await;
    let id = started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a query execution id, got {started}"))
        .to_string();

    let deadline = Instant::now() + DELIVERY_BUDGET;
    loop {
        let reported = athena(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let execution = reported["QueryExecution"].clone();
        let state = execution["Status"]["State"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if state == QUERY_STATE_SUCCEEDED {
            return execution;
        }
        assert!(
            state != QUERY_STATE_FAILED && state != QUERY_STATE_CANCELLED,
            "case {case:?}: {sql} must succeed, got {}",
            execution["Status"]
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {sql} never reached a terminal state, last saw {}",
            execution["Status"]
        );
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Take every message waiting on the queue at `url` off it, as the text each body carries.
async fn drained(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<String> {
    let mut found = Vec::new();
    loop {
        let answered = sqs(
            router,
            case,
            "ReceiveMessage",
            &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
        )
        .await;
        let messages = answered["Messages"].as_array().cloned().unwrap_or_default();
        if messages.is_empty() {
            return found;
        }
        for message in messages {
            found.push(message["Body"].as_str().unwrap_or_default().to_string());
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
    }
}

/// Every `Records` entry the bodies in `bodies` carry. A body that is not such an envelope —
/// the `s3:TestEvent` a validated destination receives on install — carries none.
fn records_of(bodies: &[String]) -> Vec<Value> {
    bodies
        .iter()
        .filter_map(|text| serde_json::from_str::<Value>(text).ok())
        .flat_map(|parsed| parsed["Records"].as_array().cloned().unwrap_or_default())
        .collect()
}

/// The object key one record names.
fn key_of(record: &Value) -> String {
    record["s3"]["object"]["key"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Drain the queue at `url` until the install-time `s3:TestEvent` has been taken off it, so each
/// object event that follows is observed on its own.
async fn awaited_test_event(router: &MultiServiceRouter, case: &str, url: &str) {
    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut seen: Vec<String> = Vec::new();
    loop {
        seen.extend(drained(router, case, url).await);
        if seen.iter().any(|text| text.contains(TEST_EVENT)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: installing the configuration must send the validated queue the \
             {TEST_EVENT} probe, saw {seen:?}"
        );
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// The body Amazon S3 serves for `key` of `bucket`, or `None` when it holds no such object.
async fn served_object(router: &MultiServiceRouter, bucket: &str, key: &str) -> Option<String> {
    let answer = s3(router, "GET", &format!("/{bucket}/{key}"), "").await;
    (answer.status == 200).then_some(answer.body)
}

/// Every key `bucket` holds under `prefix`, as `ListObjectsV2` reports them.
async fn keys_under(
    router: &MultiServiceRouter,
    case: &str,
    bucket: &str,
    prefix: &str,
) -> Vec<String> {
    let answer = s3(
        router,
        "GET",
        &format!("/{bucket}?list-type=2&prefix={prefix}"),
        "",
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: ListObjectsV2({bucket:?}, {prefix:?}) must answer 200, got {} with {}",
        answer.status, answer.body
    );
    elements(&answer.body, "Key")
}

/// The key of the `s3://<bucket>/<key>` URI `uri`, or `None` when it addresses another bucket
/// or no object at all.
fn key_in(bucket: &str, uri: &str) -> Option<String> {
    uri.strip_prefix(&format!("s3://{bucket}/"))
        .filter(|key| !key.is_empty())
        .map(::std::string::ToString::to_string)
}

/// Every object the execution `execution` left in `row`'s bucket, each with WHAT it is — read
/// back from Athena's own report of the execution and from Amazon S3, so nothing here is a key
/// this suite invented.
async fn written_objects(
    router: &MultiServiceRouter,
    row: &Row,
    execution: &Value,
) -> Vec<(Part, String)> {
    let case = row.case;
    let mut written: Vec<(Part, String)> = Vec::new();

    // The results object is the one `ResultConfiguration.OutputLocation` names once the query is
    // terminal, and the metadata information is its `.metadata` sibling where the statement saved
    // one.
    let location = execution["ResultConfiguration"]["OutputLocation"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the execution to name its results object, got {execution}")
        })
        .to_string();
    let results = key_in(row.bucket, &location).unwrap_or_else(|| {
        panic!("case {case:?}: expected the results object to be in s3://{}, got {location:?}", row.bucket)
    });
    assert!(
        served_object(router, row.bucket, &results).await.is_some(),
        "case {case:?}: the execution must have saved {results:?} in s3://{}",
        row.bucket
    );
    written.push((Part::Results, results.clone()));
    let metadata = format!("{results}{RESULT_METADATA_SUFFIX}");
    if served_object(router, row.bucket, &metadata).await.is_some() {
        written.push((Part::Metadata, metadata));
    }

    // The data manifest, where the statement wrote objects, and the objects under the prefix it
    // wrote them to.
    if let Some(manifest) = execution["Statistics"]["DataManifestLocation"]
        .as_str()
        .and_then(|uri| key_in(row.bucket, uri))
    {
        assert!(
            served_object(router, row.bucket, &manifest).await.is_some(),
            "case {case:?}: the execution names the manifest {manifest:?}, so s3://{} must hold it",
            row.bucket
        );
        written.push((Part::Manifest, manifest));
    }
    if let Some(prefix) = row.data_prefix {
        let data = keys_under(router, case, row.bucket, prefix).await;
        assert!(
            !data.is_empty(),
            "case {case:?}: the statement writes its output under {prefix:?}, so s3://{} must \
             hold at least one object there",
            row.bucket
        );
        written.extend(data.into_iter().map(|key| (Part::Data, key)));
    }
    written
}

/// Every object Athena wrote for a caller is published to the destinations the bucket's own
/// notification configuration names for it — the results object, the metadata information
/// beside it, the manifest and the data objects alike — and the objects that configuration does
/// not admit reach the destination with nothing.
#[test]
fn athenas_written_objects_notify_the_destinations_their_bucket_names() {
    driven(
        "athena-result-objects-notify",
        || Box::pin(athenas_written_objects_notify_the_destinations_their_bucket_names_body()),
    );
}

async fn athenas_written_objects_notify_the_destinations_their_bucket_names_body() {
    let router = build_router();
    for row in ROWS {
        let case = row.case;
        create_bucket(&router, case, row.bucket).await;
        let (url, queue_arn) = queue(&router, case, row.queue).await;
        grant_publication(&router, case, &url, &queue_arn, row.bucket).await;
        let (status, body) =
            put_notification(&router, row.bucket, &queue_arn, row.events, row.filter).await;
        assert_eq!(
            status, 200,
            "case {case:?}: installing the configuration must succeed, got {status} with {body}"
        );
        // The install-time probe is drained first, so what is read afterwards is only what the
        // objects Athena wrote owe.
        awaited_test_event(&router, case, &url).await;

        let execution = succeeded_query(
            &router,
            case,
            &row.sql.replace("{bucket}", row.bucket),
            &format!("s3://{}/{}", row.bucket, row.output_prefix),
        )
        .await;
        let written = written_objects(&router, row, &execution).await;
        for part in row.notified {
            assert!(
                written.iter().any(|(held, _)| held == part),
                "case {case:?}: the row expects {part:?} to be notified, so the execution must \
                 have written one; it wrote {written:?}"
            );
        }
        let expected: BTreeSet<String> = written
            .iter()
            .filter(|(part, _)| row.notified.contains(part))
            .map(|(_, key)| key.clone())
            .collect();

        // Wait for the records the configuration owes, then keep looking: an object it does not
        // admit must reach the queue with nothing.
        let deadline = Instant::now() + DELIVERY_BUDGET;
        let mut records: Vec<Value> = Vec::new();
        loop {
            records.extend(records_of(&drained(&router, case, &url).await));
            let seen: BTreeSet<String> = records.iter().map(key_of).collect();
            if expected.iter().all(|key| seen.contains(key)) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected a record for each of {expected:?}, saw {seen:?}"
            );
            ::tokio::time::sleep(LOOK_INTERVAL).await;
        }
        let quiet_until = Instant::now() + QUIET_WINDOW;
        while Instant::now() < quiet_until {
            records.extend(records_of(&drained(&router, case, &url).await));
            ::tokio::time::sleep(LOOK_INTERVAL).await;
        }

        let notified: BTreeSet<String> = records.iter().map(key_of).collect();
        assert_eq!(
            notified, expected,
            "case {case:?}: expected the queue to be notified of exactly {expected:?} out of the \
             objects {written:?} the execution wrote, got {notified:?}"
        );
        for record in &records {
            assert_eq!(
                record["eventName"].as_str(),
                Some(CREATED_EVENT_NAME),
                "case {case:?}: a whole-object write records a put, got {record}"
            );
            assert_eq!(
                record["s3"]["bucket"]["name"].as_str(),
                Some(row.bucket),
                "case {case:?}: expected the record to name the publishing bucket, got {record}"
            );
            // The record is backed by the object the store holds: the key it names is served,
            // and the size it reports is the size of what is served for the text objects of the
            // execution (the data objects are compressed streams, whose bytes are not text).
            let key = key_of(record);
            let served = served_object(&router, row.bucket, &key)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: the record names {key:?}, so s3://{} must serve it",
                        row.bucket
                    )
                });
            if key.ends_with(".csv") || key.ends_with(".txt") || key.ends_with(RESULT_METADATA_SUFFIX)
            {
                assert_eq!(
                    record["s3"]["object"]["size"].as_u64(),
                    Some(served.len() as u64),
                    "case {case:?}: expected the record of {key:?} to report the {} bytes the \
                     object store serves for it, got {record}",
                    served.len()
                );
            }
        }
    }
}

/// The whole chain the issue's client wires, in the order a client wires it: the configuration
/// is refused while the destination queue's own policy does not admit the publication, accepted
/// once it does, and the result object the query then writes is delivered to the queue.
#[test]
fn a_results_bucket_is_wired_to_its_queue_only_once_that_queue_admits_the_publication() {
    driven("athena-result-objects-queue-grant", || {
        Box::pin(a_results_bucket_is_wired_to_its_queue_only_once_that_queue_admits_the_publication_body())
    });
}

async fn a_results_bucket_is_wired_to_its_queue_only_once_that_queue_admits_the_publication_body() {
    let case = "a results bucket wired to a queue that does not admit the publication yet";
    let bucket = "athena-notified-wiring";
    let router = build_router();
    create_bucket(&router, case, bucket).await;
    let (url, queue_arn) = queue(&router, case, "athena-notified-wiring-queue").await;

    // Refused WHOLE while the queue's own access policy grants Amazon S3 nothing: "if the
    // message fails, the entire PUT action will fail, and Amazon S3 will not add the
    // configuration to your bucket".
    let (status, body) = put_notification(
        &router,
        bucket,
        &queue_arn,
        &[OBJECT_CREATED_ANY],
        &[("prefix", RESULTS_PREFIX)],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: the configuration must be refused while the queue admits nothing, got \
         {status} with {body}"
    );
    assert!(
        body.contains(INVALID_ARGUMENT) && body.contains(UNABLE_TO_VALIDATE),
        "case {case:?}: expected the {INVALID_ARGUMENT} refusal naming the destinations that did \
         not validate, got {body}"
    );
    let reported = s3(&router, "GET", &format!("/{bucket}?notification"), "").await;
    assert!(
        !reported.body.contains(&queue_arn),
        "case {case:?}: a refused container is not recorded, got {}",
        reported.body
    );

    // Accepted once it does, and the result object the query writes is delivered.
    grant_publication(&router, case, &url, &queue_arn, bucket).await;
    let (status, body) = put_notification(
        &router,
        bucket,
        &queue_arn,
        &[OBJECT_CREATED_ANY],
        &[("prefix", RESULTS_PREFIX)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the configuration must be accepted once the queue admits the \
         publication, got {status} with {body}"
    );
    let reported = s3(&router, "GET", &format!("/{bucket}?notification"), "").await;
    assert!(
        reported.body.contains(&queue_arn),
        "case {case:?}: expected the bucket to carry the queue destination, got {}",
        reported.body
    );
    awaited_test_event(&router, case, &url).await;

    let execution = succeeded_query(
        &router,
        case,
        "SELECT 'delivered' AS marker",
        &format!("s3://{bucket}/{RESULTS_PREFIX}"),
    )
    .await;
    let results = execution["ResultConfiguration"]["OutputLocation"]
        .as_str()
        .and_then(|uri| key_in(bucket, uri))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the execution to name its results object, got {execution}")
        });

    let deadline = Instant::now() + DELIVERY_BUDGET;
    let mut records: Vec<Value> = Vec::new();
    loop {
        records.extend(records_of(&drained(&router, case, &url).await));
        if records.iter().any(|record| key_of(record) == results) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the queue to be notified of the result object {results:?}, \
             got {records:?}"
        );
        ::tokio::time::sleep(LOOK_INTERVAL).await;
    }
}
