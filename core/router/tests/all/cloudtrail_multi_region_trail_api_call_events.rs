// SPDX-License-Identifier: CC0-1.0

//! The management-event fan-out of a MULTI-REGION trail, reaching EventBridge rules whose
//! patterns reach into the record's own `requestParameters`.
//!
//! RULE: while a trail of the account is logging management events of a call's read/write
//! class, every control-plane call the account serves is ALSO published onto the DEFAULT
//! event bus of the Region the call was SERVED in — with `source` `aws.<endpoint-prefix>` of
//! the serving service, `detail-type` `AWS API Call via CloudTrail` and the CloudTrail record
//! of the call as `detail` — and a rule of that bus is handed exactly the events its whole
//! pattern agrees with, the clauses that reach into the record's `requestParameters`
//! included. WHICH Regions a trail logs is the trail's own configuration: a trail that
//! applies to every Region of the account logs the calls of every Region, not only of the one
//! it is homed in.
//!
//! The sibling suites pin the same channel for a trail homed where the calls are served —
//! `all/cloudtrail_dynamodb_api_call_events` spans the envelope fields a pattern may pin (its
//! own row reaches into `requestParameters`) and the call classes published at all,
//! `all/cloudtrail_api_call_events_for_the_documented_trail_setup` the documented wiring,
//! `all/cloudtrail_api_call_events_on_a_started_emulator` the same channel on the started
//! binary, and `all/cloudtrail_api_call_events_by_region` which Region's bus carries a call's
//! event. What none of them drives is a call served OUTSIDE the trail's home Region reaching
//! that Region's own bus (they are homed where the calls are made, so a trail that applies to
//! every Region decides nothing there), two calls of the SAME event name in one Region told
//! apart only by the table the pattern's `requestParameters` clause names, or a trail's log
//! files landing in its one bucket under the key of EACH Region it logged. Those three are
//! this suite's subject: the wiring a client writes to react to one named resource's
//! lifecycle, account-wide.
//!
//! The rows span what the rule generalises over rather than the one call that motivated it:
//! which Region the rule's bus lives in (the trail's home Region, and another Region the
//! trail covers only by applying to every one), the event NAME the pattern pins (a create and
//! the delete of the same table, each reaching only its own rule), and the TABLE the
//! pattern's `requestParameters` clause names (the subject, a sibling created in the same
//! Region by a call of the same name, and a table no call names at all).
//!
//! Only a cross-service suite can pin this: the events are published by the service that
//! SERVED the calls (Amazon DynamoDB over awsJson1_0), the delivery decision belongs to
//! CloudTrail (awsJson1_1), the destination bucket and the log-file leg belong to Amazon S3,
//! the match and the hand-over belong to EventBridge (awsJson1_1) and what arrived is read
//! back from Amazon SQS — over ONE engine, as `core/router/src/lib.rs` mounts them.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region the trail is created in, which is its home Region.
const HOME_REGION: &str = "us-east-1";

/// A second Region, which the trail covers only by applying to every Region of the account.
const CALL_REGION: &str = "us-west-2";

/// The account every emulated resource belongs to (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The `detail-type` CloudTrail's management-event fan-out carries, and the `source` and
/// `eventSource` a DynamoDB call's event and record carry. Spelled out here rather than
/// imported from a service crate, so a wrong constant in the implementation cannot make this
/// suite pass.
const API_CALL_DETAIL_TYPE: &str = "AWS API Call via CloudTrail";
const DYNAMODB_EVENT_SOURCE: &str = "aws.dynamodb";
const DYNAMODB_RECORD_SOURCE: &str = "dynamodb.amazonaws.com";

/// The trail and the bucket it delivers its log files into.
const TRAIL: &str = "multi-region-fan-out";
const BUCKET: &str = "multi-region-fan-out-logs";

/// The table the subject create and the subject delete act on, in [`CALL_REGION`].
const SUBJECT_TABLE: &str = "multi-region-fan-out-subject";

/// A second table of [`CALL_REGION`], created by a call of the SAME name as the subject's
/// create — so a pattern that pins the table its `requestParameters` name is the only thing
/// telling the two creates apart.
const SIBLING_TABLE: &str = "multi-region-fan-out-sibling";

/// A table created in the trail's own home Region.
const HOME_TABLE: &str = "multi-region-fan-out-home";

/// A table no call of this suite names, which a rule pinned to it must never be handed.
const ABSENT_TABLE: &str = "multi-region-fan-out-absent";

/// How long a delivery, or a table's status, is waited for. Generous: the suite waits for the
/// CONDITION, and this is only the point at which waiting longer cannot help.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(120);

/// How long between two looks at a queue, or at a table's status, while waiting for one.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The services this fan-out runs through, over ONE shared engine, as the emulator mounts
/// them.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    // Signing is not the subject here, so requests are unauthenticated; the credential scope
    // is still carried, because it is what names the Region.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` whose credential scope names `service` and `region`, which is what
/// routes the request and what names the Region it was signed for. The signature is never
/// checked here.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// One service's RPC coordinates: the name its requests are signed and addressed under, the
/// prefix its `X-Amz-Target` carries, and the `awsJson` version it speaks. Stated once as data
/// per service, so one call helper serves all four of them.
struct Rpc {
    /// The service's signing name, which is what routes the request.
    signing_name: &'static str,
    /// The `X-Amz-Target` prefix the service's operations are named under.
    target_prefix: &'static str,
    /// The `awsJson` version, as it appears in the content type.
    json_version: &'static str,
}

/// The four services this suite calls (`smithy_query(query="digest")` of each gives its
/// protocol and target prefix).
const EVENTS: Rpc = Rpc {
    signing_name: "events",
    target_prefix: "AWSEvents",
    json_version: "1.1",
};
const SQS: Rpc = Rpc {
    signing_name: "sqs",
    target_prefix: "AmazonSQS",
    json_version: "1.0",
};
const DYNAMODB: Rpc = Rpc {
    signing_name: "dynamodb",
    target_prefix: "DynamoDB_20120810",
    json_version: "1.0",
};
const CLOUDTRAIL: Rpc = Rpc {
    signing_name: "cloudtrail",
    target_prefix: "CloudTrail_20131101",
    json_version: "1.1",
};

/// One `X-Amz-Target` RPC call of `service` in `region`, which must answer 200, as the JSON it
/// answered.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    service: &Rpc,
    operation: &str,
    body: &Value,
) -> Value {
    let Rpc {
        signing_name,
        target_prefix,
        json_version,
    } = service;
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{region}.amazonaws.com"))
        .header("authorization", authorization(signing_name, region))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation} in {region}, \
         got {status} with {parsed}"
    );
    parsed
}

/// A CloudTrail call made in the trail's own Region, which must answer 200.
async fn cloudtrail(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    served(router, case, HOME_REGION, &CLOUDTRAIL, operation, body).await
}

/// One Amazon S3 request against the account's object store in [`HOME_REGION`], as its status
/// and body text.
async fn s3(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    content_type: &str,
    body: Bytes,
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("s3.{HOME_REGION}.amazonaws.com"))
        .header("content-type", content_type)
        .header("authorization", authorization("s3", HOME_REGION))
        .body(body)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// The destination bucket, carrying the policy CloudTrail's own documentation gives for a
/// trail: `s3:GetBucketAcl` on the bucket, and `s3:PutObject` on the keys under
/// `AWSLogs/<account-id>/` with the bucket-owner-full-control condition. The grant is written
/// over the account's whole log-file root rather than over one Region's keys, which is what a
/// trail applying to every Region needs: its files land under one such key per Region it logs.
async fn create_bucket(router: &MultiServiceRouter) {
    // The bucket is made in the partition's leader Region, where a create names no location.
    let (status, body) = s3(
        router,
        "PUT",
        &format!("/{BUCKET}"),
        "application/xml",
        Bytes::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateBucket({BUCKET:?}) must succeed, got {status} with {body:?}"
    );

    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Sid": "AWSCloudTrailAclCheck",
                "Effect": "Allow",
                "Principal": { "Service": "cloudtrail.amazonaws.com" },
                "Action": "s3:GetBucketAcl",
                "Resource": format!("arn:aws:s3:::{BUCKET}"),
            },
            {
                "Sid": "AWSCloudTrailWrite",
                "Effect": "Allow",
                "Principal": { "Service": "cloudtrail.amazonaws.com" },
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{BUCKET}/AWSLogs/{ACCOUNT}/*"),
                "Condition": {
                    "StringEquals": { "s3:x-amz-acl": "bucket-owner-full-control" },
                },
            },
        ],
    })
    .to_string();
    let (status, body) = s3(
        router,
        "PUT",
        &format!("/{BUCKET}?policy"),
        "application/json",
        Bytes::from(policy),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "setup: PutBucketPolicy({BUCKET:?}) must succeed, got {status} with {body:?}"
    );
}

/// How many objects the bucket holds under the log-file prefix of `region` — the trail's own
/// layout, `AWSLogs/<account-id>/CloudTrail/<region>/`.
async fn delivered_log_files(router: &MultiServiceRouter, region: &str) -> usize {
    let prefix = format!("AWSLogs/{ACCOUNT}/CloudTrail/{region}/");
    let (status, body) = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        "application/xml",
        Bytes::new(),
    )
    .await;
    assert_eq!(
        status, 200,
        "the trail's bucket must be listable, got {status} with {body:?}"
    );
    body.matches("<Key>").count()
}

/// One rule this suite installs: the Region whose bus it lives on, the event name and the
/// table its pattern pins, and whether a call of this suite must reach it.
struct Row {
    case: &'static str,
    /// The Region the rule and its queue are created in, which is the bus it watches.
    region: &'static str,
    /// The `detail.eventName` the pattern pins.
    event_name: &'static str,
    /// The `detail.requestParameters.tableName` the pattern pins.
    table: &'static str,
    /// Whether the one envelope the pattern names must reach this row.
    expects: bool,
}

/// The rules, each on its own queue so what arrived at one is never read as another's.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the create of the table the rule names, served outside the trail's home Region",
            region: CALL_REGION,
            event_name: "CreateTable",
            table: SUBJECT_TABLE,
            expects: true,
        },
        Row {
            case: "the near-miss rule of that same table, pinned to its delete",
            region: CALL_REGION,
            event_name: "DeleteTable",
            table: SUBJECT_TABLE,
            expects: true,
        },
        Row {
            case: "the same event name pinned to another table of that Region",
            region: CALL_REGION,
            event_name: "CreateTable",
            table: SIBLING_TABLE,
            expects: true,
        },
        Row {
            case: "a rule of the trail's own home Region, pinned to the table created there",
            region: HOME_REGION,
            event_name: "CreateTable",
            table: HOME_TABLE,
            expects: true,
        },
        Row {
            case: "a rule of the home Region naming a table created in another Region",
            region: HOME_REGION,
            event_name: "CreateTable",
            table: SUBJECT_TABLE,
            expects: false,
        },
        Row {
            case: "a rule naming a table no call of this account names",
            region: CALL_REGION,
            event_name: "CreateTable",
            table: ABSENT_TABLE,
            expects: false,
        },
    ]
}

/// The rule `slug` on the default bus of `row`'s Region, pinned to one named call on one named
/// table, with its own queue; answers the queue's url.
///
/// The queue's grant is written as the queue is CREATED, before any rule exists to scope it
/// to: an unconditioned `sqs:SendMessage` for the service principal EventBridge delivers as,
/// which is the grant a client writes when it wires the queue up ahead of the rule.
async fn wired(router: &MultiServiceRouter, row: &Row, slug: &str) -> String {
    let queue_arn = format!("arn:aws:sqs:{}:{ACCOUNT}:{slug}", row.region);
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "events.amazonaws.com" },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
        }],
    });
    let created = served(
        router,
        row.case,
        row.region,
        &SQS,
        "CreateQueue",
        &json!({
            "QueueName": slug,
            "Attributes": { "Policy": document.to_string() },
        }),
    )
    .await;
    let url = created["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: expected a QueueUrl for {slug:?}, got {created}"))
        .to_string();
    // The ARN the grant was written over is the one the service that owns the queue reports,
    // rather than one this suite only spelled for itself.
    let attributes = served(
        router,
        row.case,
        row.region,
        &SQS,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        attributes["Attributes"]["QueueArn"],
        json!(queue_arn),
        "case {:?}: the grant must be written over the queue's own ARN, got {attributes}",
        row.case
    );

    let pattern = json!({
        "source": [DYNAMODB_EVENT_SOURCE],
        "detail-type": [API_CALL_DETAIL_TYPE],
        "detail": {
            "eventSource": [DYNAMODB_RECORD_SOURCE],
            "eventName": [row.event_name],
            "requestParameters": { "tableName": [row.table] },
        },
    });
    served(
        router,
        row.case,
        row.region,
        &EVENTS,
        "PutRule",
        &json!({ "Name": slug, "EventPattern": pattern.to_string() }),
    )
    .await;
    let targeted = served(
        router,
        row.case,
        row.region,
        &EVENTS,
        "PutTargets",
        &json!({
            "Rule": slug,
            "Targets": [{ "Id": "the-queue", "Arn": &queue_arn }],
        }),
    )
    .await;
    assert_eq!(
        targeted["FailedEntryCount"],
        json!(0),
        "case {:?}: the queue target must be accepted, got {targeted}",
        row.case
    );
    url
}

/// Create the table `table` in `region`, the way a client creates one.
async fn create_table(router: &MultiServiceRouter, region: &str, table: &str) {
    let created = served(
        router,
        table,
        region,
        &DYNAMODB,
        "CreateTable",
        &json!({
            "TableName": table,
            "AttributeDefinitions": [{ "AttributeName": "pk", "AttributeType": "S" }],
            "KeySchema": [{ "AttributeName": "pk", "KeyType": "HASH" }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    assert_eq!(
        created["TableDescription"]["TableName"],
        json!(table),
        "setup: CreateTable({table:?}) must answer with the table it created, got {created}"
    );
}

/// Look at the table's status in `region` until it reports `wanted`, or
/// [`DELIVERY_DEADLINE`] has passed. A create reaches `ACTIVE` on its own clock, so the
/// CONDITION is what is waited for.
async fn table_status(
    router: &MultiServiceRouter,
    region: &str,
    table: &str,
    wanted: &str,
) -> String {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let described = served(
            router,
            table,
            region,
            &DYNAMODB,
            "DescribeTable",
            &json!({ "TableName": table }),
        )
        .await;
        let status = described["Table"]["TableStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status == wanted || Instant::now() >= deadline {
            return status;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Receive up to ten messages from `url`, draining them, as their parsed bodies — which for a
/// queue target carrying no input transformation is the whole event envelope.
async fn drained(router: &MultiServiceRouter, case: &str, region: &str, url: &str) -> Vec<Value> {
    let answer = served(
        router,
        case,
        region,
        &SQS,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    answer["Messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .map(|message| {
                    let body = message["Body"].as_str().unwrap_or_default();
                    serde_json::from_str(body).unwrap_or_else(|error| {
                        panic!("case {case:?}: a delivered envelope is JSON ({error}): {body}")
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look at `url` until it has handed back at least `wanted` envelopes, or
/// [`DELIVERY_DEADLINE`] has passed — whichever comes first, and then ONCE more.
///
/// The extra look is what lets a row read "exactly one envelope": a second envelope for the
/// same rule arriving a moment after the first would otherwise be read as one delivery.
async fn delivered(
    router: &MultiServiceRouter,
    case: &str,
    region: &str,
    url: &str,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    let mut seen = Vec::new();
    loop {
        seen.extend(drained(router, case, region, url).await);
        if seen.len() >= wanted || Instant::now() >= deadline {
            seen.extend(drained(router, case, region, url).await);
            return seen;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// RULE: a trail that applies to every Region of the account publishes every Region's
/// control-plane calls onto the default bus of the Region each call was served in, and a rule
/// whose pattern also names the record's `requestParameters` is handed exactly the call that
/// agrees with it.
#[tokio::test]
async fn a_multi_region_trail_fans_every_regions_control_plane_calls_out_to_its_own_bus() {
    let router = router();

    // A trail of the account that applies to EVERY Region, created against a bucket carrying
    // the policy CloudTrail documents, and left with the selectors a trail is created with —
    // which log all of the account's read and write management events.
    create_bucket(&router).await;
    let created = cloudtrail(
        &router,
        "setup",
        "CreateTrail",
        &json!({
            "Name": TRAIL,
            "S3BucketName": BUCKET,
            "IsMultiRegionTrail": true,
            "IncludeGlobalServiceEvents": true,
        }),
    )
    .await;
    assert_eq!(
        created["IsMultiRegionTrail"],
        json!(true),
        "setup: the trail must apply to every Region, got {created}"
    );
    // `CreateTrailResponse` carries no `HomeRegion` member, so where the trail is homed is
    // read from the trail's own record, which does (`Trail$HomeRegion`).
    let described = cloudtrail(
        &router,
        "setup",
        "DescribeTrails",
        &json!({ "trailNameList": [TRAIL] }),
    )
    .await;
    assert_eq!(
        described["trailList"][0]["HomeRegion"],
        json!(HOME_REGION),
        "setup: the trail must be homed where it was created, got {described}"
    );
    cloudtrail(&router, "setup", "StartLogging", &json!({ "Name": TRAIL })).await;
    let status = cloudtrail(&router, "setup", "GetTrailStatus", &json!({ "Name": TRAIL })).await;
    assert_eq!(
        status["IsLogging"],
        json!(true),
        "setup: the trail must be logging, got {status}"
    );

    // One rule per row, each on its own queue, all on the DEFAULT bus of the row's Region —
    // the only bus an AWS-published event reaches. No target carries an input
    // transformation, so what a consumer reads is the whole envelope.
    let rows = rows();
    let mut queues = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let slug = format!("multi-region-fan-out-sink-{index}");
        queues.push(wired(&router, row, &slug).await);
    }

    // The calls the rows above are decided against: two creates of one Region, one create of
    // the trail's home Region, and the delete of the subject — made once it is ACTIVE, which
    // is the state a table is deleted from.
    create_table(&router, CALL_REGION, SUBJECT_TABLE).await;
    create_table(&router, CALL_REGION, SIBLING_TABLE).await;
    create_table(&router, HOME_REGION, HOME_TABLE).await;
    let active = table_status(&router, CALL_REGION, SUBJECT_TABLE, "ACTIVE").await;
    assert_eq!(
        active, "ACTIVE",
        "setup: {SUBJECT_TABLE:?} must reach ACTIVE, got {active:?}"
    );
    let deleted = served(
        &router,
        "the delete",
        CALL_REGION,
        &DYNAMODB,
        "DeleteTable",
        &json!({ "TableName": SUBJECT_TABLE }),
    )
    .await;
    assert_eq!(
        deleted["TableDescription"]["TableName"],
        json!(SUBJECT_TABLE),
        "setup: DeleteTable must answer with the table it removed, got {deleted}"
    );

    // The rows expecting a delivery are collected FIRST, in a pass of their own: once each of
    // them holds its envelope, the publications have been matched against every rule of the
    // account, so a row that must stay empty is read after its event would have arrived rather
    // than before. Two passes rather than one walk, so the order `rows` lists them in decides
    // nothing about that.
    let mut arrived: Vec<Vec<Value>> = vec![Vec::new(); rows.len()];
    for expecting in [true, false] {
        for (index, (row, url)) in rows.iter().zip(queues.iter()).enumerate() {
            if row.expects != expecting {
                continue;
            }
            let wanted = usize::from(row.expects);
            arrived[index] = delivered(&router, row.case, row.region, url, wanted).await;
        }
    }

    for ((row, url), delivery) in rows.iter().zip(queues.iter()).zip(arrived.iter()) {
        let case = row.case;
        if !row.expects {
            assert!(
                delivery.is_empty(),
                "case {case:?}: expected no delivery on {url}, got {delivery:?}"
            );
            continue;
        }
        assert_eq!(
            delivery.len(),
            1,
            "case {case:?}: expected exactly one delivered envelope, got {delivery:?}"
        );
        let envelope = &delivery[0];
        for (pointer, expected) in [
            ("/source", json!(DYNAMODB_EVENT_SOURCE)),
            ("/detail-type", json!(API_CALL_DETAIL_TYPE)),
            ("/account", json!(ACCOUNT)),
            ("/region", json!(row.region)),
            ("/detail/eventSource", json!(DYNAMODB_RECORD_SOURCE)),
            ("/detail/eventName", json!(row.event_name)),
            ("/detail/awsRegion", json!(row.region)),
            ("/detail/recipientAccountId", json!(ACCOUNT)),
            ("/detail/readOnly", json!(false)),
            ("/detail/eventCategory", json!("Management")),
            ("/detail/requestParameters/tableName", json!(row.table)),
        ] {
            let actual = envelope.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {pointer} to be {expected}, got {actual} in {envelope}"
            );
        }
    }

    // The trail's other leg, which travels with the same records: a trail applying to every
    // Region writes the log files of EACH Region it logged into its one bucket, under that
    // Region's own key — which is why the destination grant above is written over the
    // account's whole log-file root.
    for region in [CALL_REGION, HOME_REGION] {
        let files = delivered_log_files(&router, region).await;
        assert!(
            files > 0,
            "the trail must deliver the log files of {region:?} into its bucket, got {files}"
        );
    }
}
