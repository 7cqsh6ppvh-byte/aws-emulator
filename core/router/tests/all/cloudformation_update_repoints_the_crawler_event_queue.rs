// SPDX-License-Identifier: CC0-1.0

//! What a CloudFormation stack UPDATE does to a live Amazon S3 -> Amazon SQS -> AWS Glue
//! crawler pipeline: where the object-change notifications go afterwards, and which queue the
//! next event-mode crawl consumes.
//!
//! The rule under test: **a stack update applies each changed property of a resource it keeps
//! through the write call the service that OWNS that resource publishes**, so an update that
//! has answered `UPDATE_COMPLETE` has already repointed the LIVE resources — the bucket
//! publishes its `s3:ObjectCreated:*` notifications to exactly the destination its
//! `NotificationConfiguration` now names, and the `CRAWL_EVENT_MODE` crawler receives and
//! deletes from exactly the queue its `S3Target$EventQueueArn` now names ("a valid Amazon SQS
//! ARN", `smithy_query(query="shape",shape="S3Target")`). Each of those two halves is applied
//! on its own, so a template that moves one of them and leaves the other names two different
//! queues and the pipeline is wired exactly as it says.
//!
//! Five crates have to agree for that to hold — CloudFormation makes the create and the update
//! calls, IAM answers for the crawl role, Amazon SQS holds the queues, Amazon S3 holds the data
//! and publishes the notifications, and AWS Glue serves the crawl and the catalog — so the
//! suite lives here: a crate-local test can only ever see one side of it. The whole emulator is
//! assembled, exactly as the production entrypoint assembles it.
//!
//! The case of a stack update that repoints BOTH the bucket notification and the crawler's
//! event queue at a second queue is ONE row of the table below; the rows differ along what the
//! rule generalises over — which of the two halves the update moves: both, the notification
//! alone, the crawler alone, and neither (an update that changes another property of the
//! crawler and leaves the wiring where it was), which is what tells a rewire that took effect
//! from an update that merely broke the pipeline.
//!
//! Neither clock is waited for: the stack's due instants are pulled into the past
//! ([`crate::cloudformation_stack_clock::settle_the_stacks`]) and the crawl's is moved THROUGH
//! THE GLUE STORE
//! ([`crate::cloudformation_deployed_crawler_crawls_its_s3_target::move_the_crawl_due_instant`]),
//! so every transition here is the emulator's
//! own settling rather than a race against the host. What IS waited for is each queue's own
//! depth: installing a notification configuration leaves the destination the test notification
//! the install was validated with ("by sending a test notification",
//! `PutBucketNotificationConfiguration`'s own documentation), and an object event is published
//! after the write that produced it was answered, so a case polls until a queue reports the
//! depth the rule says it reaches ([`await_pending`]).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_glue_awsglue::state::{CRAWLER_STATE_READY, LAST_CRAWL_STATUS_SUCCEEDED};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_deployed_crawler_crawls_its_s3_target::move_the_crawl_due_instant;
use crate::cloudformation_provisions_glue_jobs::{cloudformation, glue, TRUST_POLICY};
use crate::cloudformation_stack_clock::settle_the_stacks;
use crate::query_wire::{elements, opt_element, outputs_of};
use crate::s3_notification_invokes_its_lambda_target::s3;
use crate::sqs_queue_metric_series::sqs;

/// The Region every stack here is deployed in, and the Region the pipeline runs in.
const REGION: &str = "us-east-1";

/// The logical ids the template gives the resources it declares.
const QUEUE_ONE: &str = "EventQueueOne";
const QUEUE_TWO: &str = "EventQueueTwo";
const QUEUE_ONE_POLICY: &str = "EventQueueOnePolicy";
const QUEUE_TWO_POLICY: &str = "EventQueueTwoPolicy";
const DATA_BUCKET: &str = "DataBucket";
const CRAWLER_ROLE: &str = "CrawlerRole";
const CATALOG_DATABASE: &str = "CatalogDatabase";
const CRAWLER: &str = "EventModeCrawler";

/// The output keys the template publishes: the handles a client that deployed the stack reaches
/// the pipeline through.
const QUEUE_ONE_URL_OUTPUT: &str = "EventQueueOneUrl";
const QUEUE_TWO_URL_OUTPUT: &str = "EventQueueTwoUrl";
const QUEUE_ONE_ARN_OUTPUT: &str = "EventQueueOneArn";
const QUEUE_TWO_ARN_OUTPUT: &str = "EventQueueTwoArn";
const CRAWLER_OUTPUT: &str = "EventModeCrawlerName";
const DATABASE_OUTPUT: &str = "CatalogDatabaseName";

/// The names the stack gives the entities it creates.
const STACK: &str = "glue-crawler-rewire";
const BUCKET: &str = "glue-crawler-rewire-lake";
const QUEUE_ONE_NAME: &str = "glue-crawler-rewire-one";
const QUEUE_TWO_NAME: &str = "glue-crawler-rewire-two";
const DATABASE: &str = "glue_crawler_rewire_db";
const CRAWLER_NAME: &str = "glue-crawler-rewire";

/// The include path the crawler's one Amazon S3 target names, relative to the bucket: the
/// folder whose `dt=` children are the slices of the data.
const INCLUDE_PATH: &str = "data/";

/// The table that include path is catalogued as — its own leaf folder name — and the partition
/// key the `dt=` folders below it are read as.
const TABLE: &str = "data";

/// The two partition folders the rows write, and the data each holds. Both carry the SAME
/// schema, so the include path stays one table whose partitions they are.
const FIRST_PARTITION: &str = "2023-01-01";
const SECOND_PARTITION: &str = "2023-01-02";
const FIRST_DATA: &str = "id,name\n1,ann\n";
const SECOND_DATA: &str = "id,name\n2,bob\n";

/// The event class the bucket notification subscribes to: "s3:ObjectCreated:*" covers every
/// way an object is created.
const OBJECT_CREATED: &str = "s3:ObjectCreated:*";

/// The principal a queue policy admits the publication from, and the call it admits — what
/// `PutBucketNotificationConfiguration` validates a queue destination against.
const S3_PRINCIPAL: &str = "s3.amazonaws.com";
const SEND_MESSAGE: &str = "sqs:SendMessage";

/// The `Description` the crawler carries when the stack is first deployed, so every row's
/// update changes a property of the crawler whether or not it moves the wiring.
const FIRST_DESCRIPTION: &str = "crawls the lake from the queue the stack first named";

/// How many settling rounds a stack operation is given to reach a terminal status. Generous:
/// each round materialises one level of the declaration's dependency chain, and no round waits
/// for the wall clock.
const SETTLING_ROUNDS: usize = 300;

/// How long a crawl's owed finish is polled for, and how often. Generous on purpose: the
/// condition polled for is the crawler's own state, never an elapsed time.
const CRAWL_POLL_ROUNDS: usize = 600;
const CRAWL_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How far into the past an owed instant is pulled, so the next read finds it due however
/// coarse the host clock is.
const ALREADY_DUE: Duration = Duration::from_secs(1);

/// How long a queue's depth is looked at for, and how often. An object event's delivery is
/// made after the write that produced it was answered — "best effort" is what
/// `PutBucketNotificationConfiguration`'s own documentation promises a destination — so a case
/// polls for the depth the rule says the queue reaches, generously, rather than reading it once
/// and racing the publication.
const PENDING_POLL_ROUNDS: usize = 400;
const PENDING_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Which of the stack's two queues one half of the wiring names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Queue {
    /// The queue the stack first wired both halves to.
    One,
    /// The second queue, which the update may repoint a half at.
    Two,
}

impl Queue {
    /// The logical id of this queue in the template, which is what `Fn::GetAtt` addresses.
    fn logical_id(self) -> &'static str {
        match self {
            Self::One => QUEUE_ONE,
            Self::Two => QUEUE_TWO,
        }
    }
}

/// One row: which queue each half of the wiring names after the update, the `Description` that
/// update states, and what the rule then says about the pipeline.
struct Row {
    case: &'static str,
    /// The queue the UPDATED bucket notification publishes to.
    notifies: Queue,
    /// The queue the UPDATED crawler consumes its events from.
    crawls_from: Queue,
    /// The crawler `Description` the update states — changed in every row, so the update is a
    /// change to carry out whether or not it moves the wiring.
    description: &'static str,
    /// The partition values the crawled table holds once the post-update crawl has settled.
    partitions: &'static [&'static str],
    /// What the two queues report waiting once the post-update object's event has been
    /// published, as `(one, two)` — counting the test notification an update that INSTALLS the
    /// configuration on a queue leaves there (see [`ROWS`]).
    pending_after_the_put: (&'static str, &'static str),
    /// What the two queues report waiting once that crawl has settled, as `(one, two)`.
    pending_after_the_crawl: (&'static str, &'static str),
}

/// The rows: one per way an update can move the two halves of the wiring.
///
/// An update that INSTALLS the notification configuration on a queue (the two rows that move
/// the destination) leaves that queue the test notification the install was validated with, so
/// the queue the post-update object event lands on reports two messages in those rows and one
/// in the rows whose destination did not move. Either way the queue the crawler names is
/// consumed and the queue it does not name is left exactly as it was.
const ROWS: &[Row] = &[
    Row {
        case: "the update repoints both the notification and the crawler at the second queue",
        notifies: Queue::Two,
        crawls_from: Queue::Two,
        description: "crawls the lake from the second queue",
        partitions: &[FIRST_PARTITION, SECOND_PARTITION],
        pending_after_the_put: ("0", "2"),
        pending_after_the_crawl: ("0", "0"),
    },
    Row {
        case: "the update repoints the notification only, leaving the crawler on the first \
               queue",
        notifies: Queue::Two,
        crawls_from: Queue::One,
        description: "publishes to the second queue and crawls from the first",
        partitions: &[FIRST_PARTITION],
        pending_after_the_put: ("0", "2"),
        pending_after_the_crawl: ("0", "2"),
    },
    Row {
        case: "the update repoints the crawler only, leaving the notification on the first \
               queue",
        notifies: Queue::One,
        crawls_from: Queue::Two,
        description: "publishes to the first queue and crawls from the second",
        partitions: &[FIRST_PARTITION],
        pending_after_the_put: ("1", "0"),
        pending_after_the_crawl: ("1", "0"),
    },
    Row {
        case: "the update changes another property of the crawler and moves neither half",
        notifies: Queue::One,
        crawls_from: Queue::One,
        description: "still crawls the lake from the first queue",
        partitions: &[FIRST_PARTITION, SECOND_PARTITION],
        pending_after_the_put: ("1", "0"),
        pending_after_the_crawl: ("0", "0"),
    },
];

/// The emulator as it is ASSEMBLED, on one engine: the stack's calls, the notifications the
/// object store publishes, the queues they land on and the catalog the crawl writes all land in
/// the same store the production entrypoint serves from.
fn build_router_and_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(Arc::clone(&engine));
    router.set_request_authentication(false);
    (router, engine)
}

/// The `Policies` list the crawl role carries: the two Amazon S3 calls a crawl makes over the
/// data, and the three Amazon SQS calls an event-mode crawl makes on EITHER queue — the role is
/// granted both so that what decides which queue is consumed is the crawler's own target and
/// never a missing grant.
fn crawl_policies() -> Value {
    json!([{
        "PolicyName": "crawl-the-event-driven-lake",
        "PolicyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Effect": "Allow",
                    "Action": ["s3:ListBucket", "s3:GetObject"],
                    "Resource": ["arn:aws:s3:::*", "arn:aws:s3:::*/*"],
                },
                {
                    "Effect": "Allow",
                    "Action": [
                        "sqs:ReceiveMessage",
                        "sqs:GetQueueAttributes",
                        "sqs:DeleteMessage",
                    ],
                    "Resource": [
                        { "Fn::GetAtt": [QUEUE_ONE, "Arn"] },
                        { "Fn::GetAtt": [QUEUE_TWO, "Arn"] },
                    ],
                },
            ],
        },
    }])
}

/// The access policy one queue carries, which is what admits the object store's publication —
/// "after Amazon S3 validates the destination" is what
/// `PutBucketNotificationConfiguration` does before it records a queue destination.
fn queue_policy(queue: Queue) -> Value {
    json!({
        "Type": "AWS::SQS::QueuePolicy",
        "Properties": {
            "Queues": [{ "Ref": queue.logical_id() }],
            "PolicyDocument": {
                "Version": "2012-10-17",
                "Statement": [{
                    "Effect": "Allow",
                    "Principal": { "Service": S3_PRINCIPAL },
                    "Action": SEND_MESSAGE,
                    "Resource": { "Fn::GetAtt": [queue.logical_id(), "Arn"] },
                }],
            },
        },
    })
}

/// The template one deployment states: two queues each admitting the publication, the bucket
/// whose notification names `notifies`, the crawl role, the catalog database, and the
/// event-mode crawler whose one Amazon S3 target is crawled from `crawls_from`.
///
/// The bucket is declared `DependsOn` both queue policies because its notification destination
/// is validated against the policy in force, and the crawler `DependsOn` the bucket because its
/// target is data it merely references — the resources a declaration needs IN PLACE rather than
/// ones it names.
fn template(notifies: Queue, crawls_from: Queue, description: &str) -> String {
    let trust: Value = serde_json::from_str(TRUST_POLICY).expect("the trust policy is a document");
    json!({
        "Description": "an event-mode Glue crawler fed by an Amazon S3 bucket notification",
        "Resources": {
            QUEUE_ONE: {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": QUEUE_ONE_NAME },
            },
            QUEUE_TWO: {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": QUEUE_TWO_NAME },
            },
            QUEUE_ONE_POLICY: queue_policy(Queue::One),
            QUEUE_TWO_POLICY: queue_policy(Queue::Two),
            DATA_BUCKET: {
                "Type": "AWS::S3::Bucket",
                "DependsOn": [QUEUE_ONE_POLICY, QUEUE_TWO_POLICY],
                "Properties": {
                    "BucketName": BUCKET,
                    "NotificationConfiguration": {
                        "QueueConfigurations": [{
                            "Queue": { "Fn::GetAtt": [notifies.logical_id(), "Arn"] },
                            "Event": OBJECT_CREATED,
                        }],
                    },
                },
            },
            CRAWLER_ROLE: {
                "Type": "AWS::IAM::Role",
                "Properties": {
                    "AssumeRolePolicyDocument": trust,
                    "Policies": crawl_policies(),
                },
            },
            CATALOG_DATABASE: {
                "Type": "AWS::Glue::Database",
                "Properties": { "DatabaseInput": { "Name": DATABASE } },
            },
            CRAWLER: {
                "Type": "AWS::Glue::Crawler",
                "DependsOn": [DATA_BUCKET],
                "Properties": {
                    "Name": CRAWLER_NAME,
                    "Description": description,
                    "Role": { "Fn::GetAtt": [CRAWLER_ROLE, "Arn"] },
                    "DatabaseName": { "Ref": CATALOG_DATABASE },
                    "Targets": {
                        "S3Targets": [{
                            "Path": format!("s3://{BUCKET}/{INCLUDE_PATH}"),
                            "EventQueueArn": {
                                "Fn::GetAtt": [crawls_from.logical_id(), "Arn"]
                            },
                        }],
                    },
                    "RecrawlPolicy": { "RecrawlBehavior": "CRAWL_EVENT_MODE" },
                    "SchemaChangePolicy": {
                        "UpdateBehavior": "UPDATE_IN_DATABASE",
                        "DeleteBehavior": "LOG",
                    },
                },
            },
        },
        "Outputs": {
            QUEUE_ONE_URL_OUTPUT: { "Value": { "Ref": QUEUE_ONE } },
            QUEUE_TWO_URL_OUTPUT: { "Value": { "Ref": QUEUE_TWO } },
            QUEUE_ONE_ARN_OUTPUT: { "Value": { "Fn::GetAtt": [QUEUE_ONE, "Arn"] } },
            QUEUE_TWO_ARN_OUTPUT: { "Value": { "Fn::GetAtt": [QUEUE_TWO, "Arn"] } },
            CRAWLER_OUTPUT: { "Value": { "Ref": CRAWLER } },
            DATABASE_OUTPUT: { "Value": { "Ref": CATALOG_DATABASE } },
        },
    })
    .to_string()
}

/// Submit `action` for the stack with `body` and answer the `DescribeStacks` XML of the stack
/// once it has reached a terminal status — which it reaches on its own clock, pulled into the
/// past rather than waited for.
async fn deploy(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    action: &str,
    body: &str,
) -> String {
    let (status, answer) = cloudformation(
        router,
        REGION,
        action,
        &[
            ("StackName", STACK),
            ("TemplateBody", body),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with {answer}"
    );
    for _ in 0..SETTLING_ROUNDS {
        settle_the_stacks(router, engine, case).await;
        let (_, described) =
            cloudformation(router, REGION, "DescribeStacks", &[("StackName", STACK)]).await;
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if reported.ends_with("_COMPLETE") || reported.ends_with("_FAILED") {
            return described;
        }
    }
    panic!("case {case:?}: the stack never reached a terminal status after {action}");
}

/// The value of one published output, which is the handle a client that deployed the stack
/// holds.
fn output(case: &str, described: &str, key: &str) -> String {
    outputs_of(described)
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the stack must publish {key}, got {described}"))
}

/// The `Crawler` structure `GetCrawler` reports for `name`.
async fn crawler_of(router: &MultiServiceRouter, case: &str, name: &str) -> Value {
    let (status, body) = glue(router, REGION, "GetCrawler", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetCrawler({name:?}), got {status} with {body}"
    );
    body.get("Crawler")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: GetCrawler must report a Crawler, got {body}"))
}

/// Start the crawl of `name` and answer the crawler once the finish the clock owed it has been
/// materialised: polled for the CONDITION — its run state — rather than for any elapsed time.
async fn crawl(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
) -> Value {
    let (status, answer) = glue(router, REGION, "StartCrawler", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from StartCrawler({name:?}), got {status} with {answer}"
    );
    for _ in 0..CRAWL_POLL_ROUNDS {
        move_the_crawl_due_instant(engine, SystemTime::now() - ALREADY_DUE);
        let crawler = crawler_of(router, case, name).await;
        if crawler.get("State").and_then(Value::as_str) == Some(CRAWLER_STATE_READY) {
            return crawler;
        }
        tokio::time::sleep(CRAWL_POLL_INTERVAL).await;
    }
    panic!("case {case:?}: the crawl of {name:?} never came to rest");
}

/// Assert the crawler came to rest having carried its crawl out.
fn assert_crawl_succeeded(case: &str, crawler: &Value) {
    assert_eq!(
        crawler.get("State").and_then(Value::as_str),
        Some(CRAWLER_STATE_READY),
        "case {case:?}: expected the crawler back in {CRAWLER_STATE_READY}, got {crawler}"
    );
    assert_eq!(
        crawler.pointer("/LastCrawl/Status").and_then(Value::as_str),
        Some(LAST_CRAWL_STATUS_SUCCEEDED),
        "case {case:?}: expected the finished crawl to report \
         {LAST_CRAWL_STATUS_SUCCEEDED}, got {crawler}"
    );
}

/// The partition values `GetPartitions` serves for the crawled table, in the order it reports
/// them.
async fn partitions_of(router: &MultiServiceRouter, case: &str, database: &str) -> Vec<Vec<String>> {
    let (status, body) = glue(
        router,
        REGION,
        "GetPartitions",
        &json!({ "DatabaseName": database, "TableName": TABLE }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetPartitions({TABLE:?}), got {status} with {body}"
    );
    body.get("Partitions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: GetPartitions must report a list, got {body}"))
        .iter()
        .map(|partition| {
            partition
                .get("Values")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .collect()
}

/// Assert the crawled table holds exactly the partitions `expected` addresses, each a single
/// `dt` value.
async fn assert_partitions(
    router: &MultiServiceRouter,
    case: &str,
    database: &str,
    expected: &[&str],
) {
    let actual = partitions_of(router, case, database).await;
    let wanted: Vec<Vec<String>> = expected
        .iter()
        .map(|value| vec![(*value).to_string()])
        .collect();
    assert_eq!(
        actual, wanted,
        "case {case:?}: expected {TABLE} to hold the partitions {wanted:?}, got {actual:?}"
    );
}

/// Put one object under a `dt=` folder of the include path, which is what the bucket publishes a
/// notification for.
async fn put_object(router: &MultiServiceRouter, case: &str, partition: &str, body: &str) {
    let key = format!("{INCLUDE_PATH}dt={partition}/data.csv");
    let answer = s3(router, "PUT", &format!("/{BUCKET}/{key}"), body).await;
    assert!(
        (200..300).contains(&answer.status),
        "case {case:?}: PutObject({key:?}) must succeed, got {} with {}",
        answer.status,
        answer.body
    );
}

/// How many messages the queue at `url` reports waiting, as that service answers it.
async fn pending_messages(router: &MultiServiceRouter, case: &str, url: &str) -> String {
    let reported = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": url, "AttributeNames": ["ApproximateNumberOfMessages"] }),
    )
    .await;
    reported["Attributes"]["ApproximateNumberOfMessages"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the queue {url} must report its waiting count, got {reported}")
        })
        .to_string()
}

/// Look at the two queues until they report `expected` waiting, as `(one, two)`.
///
/// The CONDITION is what is waited for, never a span: a publication is made after the write
/// that produced it was answered, so a case that read the depth once would be racing the
/// delivery rather than asserting the depth the rule says the queue reaches.
async fn await_pending(
    router: &MultiServiceRouter,
    case: &str,
    stage: &str,
    urls: (&str, &str),
    expected: (&str, &str),
) {
    let mut actual = (String::new(), String::new());
    for round in 0..PENDING_POLL_ROUNDS {
        actual = (
            pending_messages(router, case, urls.0).await,
            pending_messages(router, case, urls.1).await,
        );
        if (actual.0.as_str(), actual.1.as_str()) == expected {
            return;
        }
        if round + 1 < PENDING_POLL_ROUNDS {
            tokio::time::sleep(PENDING_POLL_INTERVAL).await;
        }
    }
    panic!(
        "case {case:?}: {stage}: expected the two queues to report {expected:?} waiting, got \
         {actual:?}"
    );
}

/// The queue ARNs `GetBucketNotificationConfiguration` reports for the bucket, in the order it
/// reports them.
async fn notified_queues(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let answer = s3(router, "GET", &format!("/{BUCKET}?notification"), "").await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: GetBucketNotificationConfiguration must answer 200, got {} with {}",
        answer.status, answer.body
    );
    elements(&answer.body, "Queue")
}

/// RULE: an update that answered `UPDATE_COMPLETE` has already applied each changed property to
/// the live resource through its owning service's own write, so the bucket publishes its
/// object-created notifications to the destination its notification configuration now names and
/// the event-mode crawl consumes the queue its target now names — each half on its own.
#[tokio::test]
async fn a_stack_update_repoints_the_notification_and_the_crawl_at_the_queues_it_names() {
    for row in ROWS {
        let case = row.case;
        // One emulator per row: each row deploys its own stack, so no row can see what another
        // wired.
        let (router, engine) = build_router_and_engine();

        // The pipeline as the stack first deploys it: both halves on the first queue.
        let created = deploy(
            &router,
            &engine,
            case,
            "CreateStack",
            &template(Queue::One, Queue::One, FIRST_DESCRIPTION),
        )
        .await;
        assert_eq!(
            opt_element(&created, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {created}"
        );
        let queue_one_url = output(case, &created, QUEUE_ONE_URL_OUTPUT);
        let queue_two_url = output(case, &created, QUEUE_TWO_URL_OUTPUT);
        let queue_arns = (
            output(case, &created, QUEUE_ONE_ARN_OUTPUT),
            output(case, &created, QUEUE_TWO_ARN_OUTPUT),
        );
        let crawler_name = output(case, &created, CRAWLER_OUTPUT);
        let database = output(case, &created, DATABASE_OUTPUT);
        let urls = (queue_one_url.as_str(), queue_two_url.as_str());

        // The first object's change is published to the queue the first wiring names, beside
        // the test notification the install of that configuration left there, and the first
        // crawl of the event-mode crawler lists its whole target and drains that queue.
        put_object(&router, case, FIRST_PARTITION, FIRST_DATA).await;
        await_pending(&router, case, "the first object's event", urls, ("2", "0")).await;
        let first = crawl(&router, &engine, case, &crawler_name).await;
        assert_crawl_succeeded(case, &first);
        assert_partitions(&router, case, &database, &[FIRST_PARTITION]).await;
        await_pending(&router, case, "after the first crawl", urls, ("0", "0")).await;

        // The update the row states.
        let updated = deploy(
            &router,
            &engine,
            case,
            "UpdateStack",
            &template(row.notifies, row.crawls_from, row.description),
        )
        .await;
        assert_eq!(
            opt_element(&updated, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: expected the stack to reach UPDATE_COMPLETE, got {updated}"
        );

        // What the OWNING services hold now: the destination the bucket publishes to and the
        // queue the crawler consumes are the ones the updated template named, and the other
        // property the update changed is applied with them.
        let expected_notified = queue_arn(&queue_arns, row.notifies);
        let expected_crawled = queue_arn(&queue_arns, row.crawls_from);
        let reported = notified_queues(&router, case).await;
        assert_eq!(
            reported,
            vec![expected_notified.to_string()],
            "case {case:?}: expected the bucket to publish to {expected_notified}, got \
             {reported:?}"
        );
        let crawler = crawler_of(&router, case, &crawler_name).await;
        assert_eq!(
            crawler
                .pointer("/Targets/S3Targets/0/EventQueueArn")
                .and_then(Value::as_str),
            Some(expected_crawled),
            "case {case:?}: expected the crawler to be crawled from {expected_crawled}, got \
             {crawler}"
        );
        assert_eq!(
            crawler.get("Description").and_then(Value::as_str),
            Some(row.description),
            "case {case:?}: expected the updated description to be applied, got {crawler}"
        );

        // A post-update object: its event reaches the queue the bucket now names and ONLY that
        // one.
        put_object(&router, case, SECOND_PARTITION, SECOND_DATA).await;
        await_pending(
            &router,
            case,
            "the post-update object's event",
            urls,
            row.pending_after_the_put,
        )
        .await;

        // And the next crawl consumes the queue the crawler now names: it catalogues the folder
        // a message on THAT queue named, and leaves a message on the other queue where it is.
        let second = crawl(&router, &engine, case, &crawler_name).await;
        assert_crawl_succeeded(case, &second);
        assert_partitions(&router, case, &database, row.partitions).await;
        await_pending(
            &router,
            case,
            "after the post-update crawl",
            urls,
            row.pending_after_the_crawl,
        )
        .await;
    }
}

/// The ARN of `queue`, out of the pair the stack published.
fn queue_arn(arns: &(String, String), queue: Queue) -> &str {
    match queue {
        Queue::One => arns.0.as_str(),
        Queue::Two => arns.1.as_str(),
    }
}
