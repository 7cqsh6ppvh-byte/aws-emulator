// SPDX-License-Identifier: CC0-1.0

//! A stack UPDATE that changes a SUB-RESOURCE CONFIGURATION of an `AWS::S3::Bucket` the stack
//! already has, end to end over the wires a client uses.
//!
//! RULE: a bucket is not re-created to change it — every sub-resource configuration Amazon S3
//! publishes a write call for is applied by THAT call to the bucket the stack created, and one
//! the declaration no longer states is taken off by the call that service publishes for
//! removing it. So an update that revises such a property settles `UPDATE_COMPLETE`, the
//! bucket keeps its identity, and a read of that sub-resource through Amazon S3's own wire
//! answers with what the new template declares. A property no such call writes is the boundary
//! of the rule: the change is reported as NOT applied, which fails the resource and unwinds
//! the operation, rather than being recorded as a configuration Amazon S3 was never asked for.
//!
//! The rows differ along what the rule generalises over: WHICH sub-resource is revised (the
//! event notifications, the default encryption, the object lifecycle, the request-metrics
//! configurations keyed by `Id`, the analytics configurations keyed by `Id`, and the Block
//! Public Access settings), and in which DIRECTION (added to a bucket that carried none,
//! changed to another value, one of several ids dropped, and dropped altogether).
//!
//! The recorded case — a notification repointed from one Amazon SQS queue at a second one — is
//! the first row, and the first test also drives it END TO END: after the update a new object's
//! `s3:ObjectCreated` event is delivered to the queue the new template names and the retired
//! queue stays empty, which is what a client that rewires an S3 → SQS pipeline by stack update
//! depends on.
//!
//! Nothing here sleeps for a span: a stack's terminal status is waited for by looking again
//! until it settles ([`crate::harness::settled_stack_status`]), and the delivered event is
//! waited for by polling the queue until the condition holds or a generous deadline passes.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{call, create_stack, member, settled_stack_status, xml_text, xml_texts, REGION};
use crate::stack_resource_provisioning::s3;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// Amazon SQS's `awsJson1_0` wire: the media type and the service shape its `X-Amz-Target`
/// names an operation under.
const SQS_JSON: &str = "application/x-amz-json-1.0";
/// See [`SQS_JSON`].
const SQS_TARGET_PREFIX: &str = "AmazonSQS";

/// How long the wait for a delivered event goes on before this suite calls it undelivered, and
/// how long it hands the runtime back between two looks. A generous DEADLINE over a loop that
/// waits for the CONDITION, so a loaded or a fast host reaches the same verdict.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(60);
/// See [`DELIVERY_DEADLINE`].
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The logical id the bucket is declared under in every template below.
const BUCKET_LOGICAL_ID: &str = "Store";

/// A router carrying CloudFormation and the services that own what these templates declare —
/// Amazon S3 for the bucket and Amazon SQS for the two queues — all on ONE engine, the shape
/// `core/router/src/lib.rs` mounts every service in.
///
/// Its own router rather than the shared harness's, for the reason
/// `minted_identity_survives_a_stack_update.rs` records: mounting Amazon SQS for every suite of
/// this target would change what the accounts those suites build hold.
fn estate() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        engine,
    ));
    router
}

/// One Amazon SQS call through the same router, signed for `sqs` the way a client's SDK signs
/// it, answered with the status and the document.
async fn sqs(
    router: &MultiServiceRouter,
    operation: &str,
    request: &Value,
) -> (u16, Value) {
    let http_request = http::Request::builder()
        .method("POST")
        .uri(format!("https://sqs.{REGION}.amazonaws.com/"))
        .header("content-type", SQS_JSON)
        .header("x-amz-target", format!("{SQS_TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sqs/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
            ),
        )
        .body(bytes::Bytes::from(request.to_string()))
        .expect("a well-formed awsJson request");
    let response = router.dispatch(http_request).await;
    let status = response.status().as_u16();
    let body = response.into_body().to_vec();
    let answered: Value = serde_json::from_slice(&body)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).to_string()));
    (status, answered)
}

/// The url Amazon SQS itself reports for the queue called `name`.
async fn queue_url(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let (code, read) = sqs(router, "GetQueueUrl", &json!({ "QueueName": name })).await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueUrl({name:?}) must answer 200, got {code} with {read}"
    );
    read["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: GetQueueUrl({name:?}) reports no url: {read}"))
        .to_string()
}

/// The ARN Amazon SQS itself reports for the queue called `name`, which is what the template's
/// `Fn::GetAtt … Arn` on the declared queue resolves to.
async fn queue_arn(case: &str, router: &MultiServiceRouter, name: &str) -> String {
    let url = queue_url(case, router, name).await;
    let (code, attributes) = sqs(
        router,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: GetQueueAttributes({name:?}) must answer 200, got {code} with \
         {attributes}"
    );
    attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the queue {name:?} reports no QueueArn"))
        .to_string()
}

/// Every message body waiting on the queue called `name`, taken off it.
async fn drained(case: &str, router: &MultiServiceRouter, name: &str) -> Vec<String> {
    let url = queue_url(case, router, name).await;
    let (code, received) = sqs(
        router,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10 }),
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: ReceiveMessage({name:?}) must answer 200, got {code} with {received}"
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    for message in &messages {
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            let (code, deleted) = sqs(
                router,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: DeleteMessage({name:?}) must answer 200, got {code} with \
                 {deleted}"
            );
        }
    }
    messages
        .iter()
        .filter_map(|message| message["Body"].as_str().map(str::to_string))
        .collect()
}

/// Look at the queue called `name` until one of its messages names the object key `key`, and
/// answer whether one did inside [`DELIVERY_DEADLINE`].
///
/// The CONDITION is what is waited for — a bucket publishes its notification on a task of its
/// own, so the write does not wait for the delivery — rather than a span.
async fn delivered_for(case: &str, router: &MultiServiceRouter, name: &str, key: &str) -> bool {
    let deadline = Instant::now() + DELIVERY_DEADLINE;
    loop {
        if drained(case, router, name)
            .await
            .iter()
            .any(|body| body.contains(key))
        {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The template every row deploys: the two queues the notifications may be delivered to, a
/// queue policy admitting Amazon S3 on each, and the bucket with the properties the row
/// declares.
///
/// The queue ARNs the bucket's notification names are read with `Fn::GetAtt`, so the
/// declaration resolves to the queue this stack created rather than to a literal a test wrote.
fn template(bucket: &str, first_queue: &str, second_queue: &str, properties: &Value) -> String {
    let mut declared = json!({ "BucketName": bucket });
    if let (Some(target), Some(source)) = (declared.as_object_mut(), properties.as_object()) {
        for (key, value) in source {
            target.insert(key.clone(), value.clone());
        }
    }
    let queue_policy = |queue: &str| {
        json!({
            "Type": "AWS::SQS::QueuePolicy",
            "Properties": {
                "Queues": [{ "Ref": queue }],
                "PolicyDocument": {
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": { "Service": "s3.amazonaws.com" },
                        "Action": "sqs:SendMessage",
                        "Resource": { "Fn::GetAtt": [queue, "Arn"] },
                    }],
                },
            },
        })
    };
    json!({
        "Resources": {
            "FirstQueue": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": first_queue },
            },
            "SecondQueue": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": second_queue },
            },
            "FirstQueuePolicy": queue_policy("FirstQueue"),
            "SecondQueuePolicy": queue_policy("SecondQueue"),
            BUCKET_LOGICAL_ID: {
                "Type": "AWS::S3::Bucket",
                "DependsOn": ["FirstQueuePolicy", "SecondQueuePolicy"],
                "Properties": declared,
            },
        },
    })
    .to_string()
}

/// The `NotificationConfiguration` a declaration states for the queue declared under
/// `logical_id`, which is the property the recorded case rewires.
fn notifying(logical_id: &str) -> Value {
    json!({
        "NotificationConfiguration": {
            "QueueConfigurations": [{
                "Event": "s3:ObjectCreated:*",
                "Queue": { "Fn::GetAtt": [logical_id, "Arn"] },
            }],
        },
    })
}

/// Deploy the first revision of `stack` and answer nothing but the fact that it settled
/// `CREATE_COMPLETE`.
async fn deploy(case: &str, router: &MultiServiceRouter, stack: &str, body: &str) {
    let (code, created) = create_stack(router, stack, body, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {created}"
    );
    let settled = settled_stack_status(case, router, REGION, stack).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: the stack must reach CREATE_COMPLETE, got {settled:?}"
    );
}

/// Submit `body` as the stack's next revision and answer the status it settled on.
async fn updated(case: &str, router: &MultiServiceRouter, stack: &str, body: &str) -> String {
    let (code, answered) = call(
        router,
        "UpdateStack",
        &[member("StackName", stack), member("TemplateBody", body)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: UpdateStack must be accepted, got {code} {answered}"
    );
    settled_stack_status(case, router, REGION, stack).await
}

/// The `PhysicalResourceId` the stack reports for its bucket, which for this type IS the bucket
/// a client addresses.
async fn physical_id(case: &str, router: &MultiServiceRouter, stack: &str) -> String {
    let (code, body) = call(
        router,
        "DescribeStackResource",
        &[
            member("StackName", stack),
            member("LogicalResourceId", BUCKET_LOGICAL_ID),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: the bucket's record must be readable, got {code} {body}"
    );
    xml_text(&body, "PhysicalResourceId").unwrap_or_default()
}

/// Every queue ARN the bucket's notification configuration names, as Amazon S3 reports them.
async fn notified_queues(case: &str, router: &MultiServiceRouter, bucket: &str) -> Vec<String> {
    let answer = s3(router, "GET", &format!("/{bucket}?notification"), b"").await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: GetBucketNotificationConfiguration({bucket:?}) must answer 200, got {} \
         {}",
        answer.status, answer.body
    );
    xml_texts(&answer.body, "Queue")
}

/// RULE, end to end: an update that repoints a bucket's notification at a second queue is
/// applied in place — the stack settles `UPDATE_COMPLETE`, the bucket keeps its identity,
/// Amazon S3 reports the new queue, and the next object's event is delivered THERE while the
/// retired queue stays empty.
#[tokio::test]
async fn a_notification_repointed_at_another_queue_is_applied_and_delivers_there() {
    let case = "the bucket's notification repointed from the first queue at the second";
    let router = estate();
    let stack = "bucket-notification-rewire";
    let bucket = "bucket-notification-rewire-store";
    let (first, second) = ("rewire-first-queue", "rewire-second-queue");

    deploy(
        case,
        &router,
        stack,
        &template(bucket, first, second, &notifying("FirstQueue")),
    )
    .await;
    let first_arn = queue_arn(case, &router, first).await;
    let second_arn = queue_arn(case, &router, second).await;
    assert_eq!(
        notified_queues(case, &router, bucket).await,
        vec![first_arn.clone()],
        "case {case:?}: the created bucket must notify the first queue"
    );

    // The rewire: the one property that differs between the two revisions is the queue the
    // bucket's single `QueueConfiguration` names.
    let settled = updated(
        case,
        &router,
        stack,
        &template(bucket, first, second, &notifying("SecondQueue")),
    )
    .await;
    assert_eq!(
        settled,
        status::UPDATE_COMPLETE,
        "case {case:?}: expected the rewire to be applied in place, the stack settled \
         {settled:?}"
    );
    let reported = physical_id(case, &router, stack).await;
    assert_eq!(
        reported, bucket,
        "case {case:?}: expected the bucket to keep its identity, got {reported:?}"
    );
    assert_eq!(
        notified_queues(case, &router, bucket).await,
        vec![second_arn],
        "case {case:?}: Amazon S3 must report the queue the new template names"
    );

    // Everything either queue held before the rewire is taken off, so what is asserted below is
    // the delivery of the object written AFTER it.
    drained(case, &router, first).await;
    drained(case, &router, second).await;

    const KEY: &str = "after-the-rewire.txt";
    let written = s3(&router, "PUT", &format!("/{bucket}/{KEY}"), b"rows").await;
    assert_eq!(
        written.status, 200,
        "case {case:?}: the object must be written, got {} {}",
        written.status, written.body
    );
    assert!(
        delivered_for(case, &router, second, KEY).await,
        "case {case:?}: the event for {KEY:?} must be delivered to the queue the update named"
    );
    let retired = drained(case, &router, first).await;
    assert!(
        retired.is_empty(),
        "case {case:?}: the retired queue must take nothing after the rewire, got {retired:?}"
    );
}

/// One row of the table: the properties the revision declares beside the bucket's name, and
/// what Amazon S3 must then report about the bucket.
struct Revision {
    case: &'static str,
    properties: Value,
    /// The queue ARNs the notification configuration must name, by the logical id of the queue
    /// each is the ARN of — resolved against what Amazon SQS reports, never read back out of
    /// the answer under test.
    notified: Vec<&'static str>,
    /// The `SSEAlgorithm` the bucket's default encryption must report. A bucket whose
    /// declaration states none carries the base level Amazon S3 applies to every bucket
    /// ([`BASE_LEVEL_ENCRYPTION`]), so this is what a revision that DROPPED the property must
    /// leave behind as much as what one that states an algorithm must install.
    encryption: &'static str,
    /// The ids of the lifecycle rules the bucket must carry, in the declared order.
    lifecycle_rules: Vec<&'static str>,
    /// The ids of the request-metrics configurations the bucket must carry.
    metrics: Vec<&'static str>,
    /// The ids of the analytics configurations the bucket must carry.
    analytics: Vec<&'static str>,
    /// Whether the Block Public Access settings must report `BlockPublicAcls` on, or `None`
    /// where the bucket must carry no such configuration at all — which is what the removal
    /// call leaves behind. A bucket is CREATED with all four switches on
    /// ([`CREATED_BLOCK_PUBLIC_ACLS`]), so that is the state a revision stating none leaves.
    block_public_acls: Option<bool>,
}

impl Revision {
    /// A row that changes ONE sub-resource: every other expectation is the state the rows
    /// before it left the bucket in, so the table reads as the sequence of revisions it is.
    fn of(case: &'static str, properties: Value) -> Self {
        Self {
            case,
            properties,
            notified: Vec::new(),
            encryption: BASE_LEVEL_ENCRYPTION,
            lifecycle_rules: Vec::new(),
            metrics: Vec::new(),
            analytics: Vec::new(),
            block_public_acls: Some(CREATED_BLOCK_PUBLIC_ACLS),
        }
    }
}

/// The `SSEAlgorithm` Amazon S3 reports for a bucket whose declaration states no default
/// encryption: "Amazon S3 now applies server-side encryption with Amazon S3 managed keys
/// (SSE-S3) as the base level of encryption for every bucket", which is what a bucket is left
/// on when a revision drops the property.
const BASE_LEVEL_ENCRYPTION: &str = "AES256";

/// The `SSEAlgorithm` the rows below move the bucket's default encryption to: one of the
/// algorithms `ServerSideEncryptionByDefault$SSEAlgorithm` publishes, and not the base level,
/// so the read tells the declared configuration from the one every bucket carries.
const DECLARED_ENCRYPTION: &str = "aws:kms";

/// What `BlockPublicAcls` reads as on a bucket nothing has configured Block Public Access on:
/// "all new buckets have S3 Block Public Access enabled", so a revision that states no such
/// configuration leaves the bucket on it.
const CREATED_BLOCK_PUBLIC_ACLS: bool = true;

/// One lifecycle configuration, as a template writes it: the rule set `PutBucketLifecycleConfiguration`
/// takes.
fn lifecycle(id: &str, days: u32) -> Value {
    json!({
        "LifecycleConfiguration": {
            "Rules": [{ "Id": id, "Status": "Enabled", "ExpirationInDays": days }],
        },
    })
}

/// The `BucketEncryption` a declaration states for [`DECLARED_ENCRYPTION`], which is the
/// configuration `PutBucketEncryption` takes.
fn encrypting() -> Value {
    json!({
        "BucketEncryption": {
            "ServerSideEncryptionConfiguration": [
                { "ServerSideEncryptionByDefault": { "SSEAlgorithm": DECLARED_ENCRYPTION } },
            ],
        },
    })
}

/// The revisions the table drives, in order. Each states the WHOLE property document of the
/// bucket, so a property a row leaves out is one that revision DROPPED.
fn revisions() -> Vec<Revision> {
    vec![
        Revision {
            notified: vec!["SecondQueue"],
            ..Revision::of(
                "the notification repointed at the second queue",
                notifying("SecondQueue"),
            )
        },
        Revision {
            notified: vec!["SecondQueue"],
            encryption: DECLARED_ENCRYPTION,
            ..Revision::of(
                "a default encryption added beside the notification",
                merged(&[notifying("SecondQueue"), encrypting()]),
            )
        },
        Revision {
            notified: vec!["SecondQueue"],
            encryption: DECLARED_ENCRYPTION,
            lifecycle_rules: vec!["ExpireLogs"],
            ..Revision::of(
                "an object lifecycle added",
                merged(&[
                    notifying("SecondQueue"),
                    encrypting(),
                    lifecycle("ExpireLogs", 30),
                ]),
            )
        },
        Revision {
            notified: vec!["SecondQueue"],
            encryption: DECLARED_ENCRYPTION,
            lifecycle_rules: vec!["ExpireLogsSooner"],
            metrics: vec!["ByPrefix", "WholeBucket"],
            analytics: vec!["ByTier"],
            block_public_acls: Some(true),
            ..Revision::of(
                "the lifecycle rule changed, two metrics ids, one analytics id and the Block \
                 Public Access settings added",
                merged(&[
                    notifying("SecondQueue"),
                    encrypting(),
                    lifecycle("ExpireLogsSooner", 7),
                    json!({
                        "MetricsConfigurations": [
                            { "Id": "ByPrefix", "Prefix": "logs/" },
                            { "Id": "WholeBucket" },
                        ],
                        "AnalyticsConfigurations": [{
                            "Id": "ByTier",
                            "StorageClassAnalysis": {},
                        }],
                        "PublicAccessBlockConfiguration": { "BlockPublicAcls": true },
                    }),
                ]),
            )
        },
        Revision {
            notified: vec!["SecondQueue"],
            encryption: DECLARED_ENCRYPTION,
            lifecycle_rules: vec!["ExpireLogsSooner"],
            metrics: vec!["WholeBucket"],
            analytics: vec!["ByTier"],
            block_public_acls: Some(false),
            ..Revision::of(
                "one of the two metrics ids dropped and the Block Public Access setting turned \
                 off",
                merged(&[
                    notifying("SecondQueue"),
                    encrypting(),
                    lifecycle("ExpireLogsSooner", 7),
                    json!({
                        "MetricsConfigurations": [{ "Id": "WholeBucket" }],
                        "AnalyticsConfigurations": [{
                            "Id": "ByTier",
                            "StorageClassAnalysis": {},
                        }],
                        "PublicAccessBlockConfiguration": { "BlockPublicAcls": false },
                    }),
                ]),
            )
        },
        // Everything dropped at once: a bucket whose declaration states none of them carries
        // none of them — its default encryption is back at the base level every bucket carries
        // and its Block Public Access configuration is gone, which is what the removal calls
        // leave behind.
        Revision {
            block_public_acls: None,
            ..Revision::of("every sub-resource configuration dropped", json!({}))
        },
    ]
}

/// The one property document several declarations make together.
fn merged(documents: &[Value]) -> Value {
    let mut merged = json!({});
    for document in documents {
        if let (Some(target), Some(source)) = (merged.as_object_mut(), document.as_object()) {
            for (key, value) in source {
                target.insert(key.clone(), value.clone());
            }
        }
    }
    merged
}

/// The `SSEAlgorithm` Amazon S3 reports for the bucket's default encryption, which every
/// bucket has one of ([`BASE_LEVEL_ENCRYPTION`]).
async fn reported_encryption(router: &MultiServiceRouter, bucket: &str) -> String {
    let answer = s3(router, "GET", &format!("/{bucket}?encryption"), b"").await;
    if answer.status != 200 {
        return String::new();
    }
    xml_text(&answer.body, "SSEAlgorithm").unwrap_or_default()
}

/// The ids of the lifecycle rules Amazon S3 reports for the bucket, in document order.
async fn reported_lifecycle_rules(router: &MultiServiceRouter, bucket: &str) -> Vec<String> {
    let answer = s3(router, "GET", &format!("/{bucket}?lifecycle"), b"").await;
    if answer.status != 200 {
        return Vec::new();
    }
    xml_texts(&answer.body, "ID")
}

/// The ids of the configurations one of the bucket's id-keyed listings reports, sorted so the
/// comparison is about the SET the bucket carries.
async fn reported_ids(router: &MultiServiceRouter, bucket: &str, query: &str) -> Vec<String> {
    let answer = s3(router, "GET", &format!("/{bucket}?{query}"), b"").await;
    if answer.status != 200 {
        return Vec::new();
    }
    let mut ids = xml_texts(&answer.body, "Id");
    ids.sort();
    ids
}

/// Whether Amazon S3 reports `BlockPublicAcls` on for the bucket, or `None` where it reports no
/// Block Public Access configuration at all.
async fn reported_block_public_acls(router: &MultiServiceRouter, bucket: &str) -> Option<bool> {
    let answer = s3(router, "GET", &format!("/{bucket}?publicAccessBlock"), b"").await;
    (answer.status == 200)
        .then(|| xml_text(&answer.body, "BlockPublicAcls"))
        .flatten()
        .map(|flag| flag == "true")
}

/// RULE: every sub-resource configuration an updated declaration states is applied in place to
/// the bucket that exists, and one it no longer states is taken off — over the class of
/// configurations and in every direction a revision can change one.
#[tokio::test]
async fn a_changed_subresource_declaration_is_applied_to_the_bucket_that_exists() {
    let router = estate();
    let stack = "bucket-subresource-updates";
    let bucket = "bucket-subresource-updates-store";
    let (first, second) = ("subresource-first-queue", "subresource-second-queue");

    deploy(
        "the create",
        &router,
        stack,
        &template(bucket, first, second, &notifying("FirstQueue")),
    )
    .await;
    let arns = [
        ("FirstQueue", queue_arn("the create", &router, first).await),
        ("SecondQueue", queue_arn("the create", &router, second).await),
    ];

    for row in revisions() {
        let case = row.case;
        let settled = updated(
            case,
            &router,
            stack,
            &template(bucket, first, second, &row.properties),
        )
        .await;
        assert_eq!(
            settled,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the revision to be applied in place, the stack settled \
             {settled:?}"
        );
        // The resource kept its identity: nothing was replaced to change it.
        let reported = physical_id(case, &router, stack).await;
        assert_eq!(
            reported, bucket,
            "case {case:?}: expected the bucket to keep its identity, got {reported:?}"
        );

        let expected_queues: Vec<String> = row
            .notified
            .iter()
            .map(|logical_id| {
                arns.iter()
                    .find(|(named, _)| named == logical_id)
                    .map(|(_, arn)| arn.clone())
                    .unwrap_or_else(|| panic!("case {case:?}: no ARN for {logical_id}"))
            })
            .collect();
        assert_eq!(
            notified_queues(case, &router, bucket).await,
            expected_queues,
            "case {case:?}: Amazon S3 must report the notification the revision declares"
        );
        assert_eq!(
            reported_encryption(&router, bucket).await,
            row.encryption,
            "case {case:?}: Amazon S3 must report the default encryption the revision declares"
        );
        assert_eq!(
            reported_lifecycle_rules(&router, bucket).await,
            row.lifecycle_rules,
            "case {case:?}: Amazon S3 must report the lifecycle rules the revision declares"
        );
        assert_eq!(
            reported_ids(&router, bucket, "metrics").await,
            row.metrics,
            "case {case:?}: Amazon S3 must report the metrics ids the revision declares"
        );
        assert_eq!(
            reported_ids(&router, bucket, "analytics").await,
            row.analytics,
            "case {case:?}: Amazon S3 must report the analytics ids the revision declares"
        );
        assert_eq!(
            reported_block_public_acls(&router, bucket).await,
            row.block_public_acls,
            "case {case:?}: Amazon S3 must report the Block Public Access settings the revision \
             declares"
        );
    }
}

/// RULE, at its boundary: a revision that changes a property no Amazon S3 call here writes is
/// reported as NOT applied — the resource fails and the operation unwinds — rather than being
/// recorded as a configuration that service was never asked for.
#[tokio::test]
async fn a_revision_of_a_property_no_call_writes_is_not_reported_as_applied() {
    let case = "a canned access control added, which no call here writes";
    let router = estate();
    let stack = "bucket-unwritten-property";
    let bucket = "bucket-unwritten-property-store";
    let (first, second) = ("unwritten-first-queue", "unwritten-second-queue");

    deploy(
        case,
        &router,
        stack,
        &template(bucket, first, second, &notifying("FirstQueue")),
    )
    .await;
    let settled = updated(
        case,
        &router,
        stack,
        &template(
            bucket,
            first,
            second,
            &merged(&[notifying("FirstQueue"), json!({ "AccessControl": "PublicRead" })]),
        ),
    )
    .await;
    assert_eq!(
        settled,
        status::UPDATE_ROLLBACK_COMPLETE,
        "case {case:?}: expected the unapplied change to unwind the update, the stack settled \
         {settled:?}"
    );
}
