// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what an EVENT-MODE crawl does: the Amazon SQS queue its Amazon S3
//! target names is consumed, and the folders its notifications named are the ones catalogued.
//!
//! Every Glue call goes over the wire through the shared [`crate::wire`] harness, the objects a
//! crawl reads are staged through Amazon S3's own `PutObject`, and the notifications are queued
//! through Amazon SQS's own `SendMessage` — so what is asserted is HTTP behaviour over state the
//! data planes really hold, with all three services mounted on ONE shared engine.
//!
//! The rule under test: a crawler whose `RecrawlPolicy$RecrawlBehavior` is `CRAWL_EVENT_MODE` is
//! crawled FROM the object-change notifications waiting on each `EventQueueArn` its S3 targets
//! name — the crawl receives those messages and DELETES every one it received, so the queue is
//! left with nothing pending and nothing in flight, and the folders they named are the slices of
//! the data it describes, which is one partition per consumed folder on the table that covers
//! it. The FIRST crawl of such a crawler lists its targets in full and drains the queue all the
//! same; a crawler under any other recrawl behaviour leaves the queue alone; and an incremental
//! crawl looked only at what changed, so nothing of the catalog is removed by it.
//!
//! The recorded case — two queued notifications for two child prefixes of one include path — is
//! ONE row of the table below; the rows differ along what the rule generalises over: how many
//! notifications are queued, how many child prefixes and how many folders of one prefix they
//! name, the envelope each arrives in, whether the key it carries is URL encoded, a body that is
//! no notification at all, and a new object no notification named.
//!
//! The due instant a crawl's finish falls at is moved THROUGH THE STORE
//! ([`crate::crawler_runs::set_due_instant`]) rather than slept for, so every transition here is
//! deterministic.

use std::collections::HashMap;
use std::sync::Arc;

use aws_sdk_sqs::types::QueueAttributeName;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::crawler_runs::{already_past, given_database, set_due_instant, stage, DATABASE};
use crate::wire::{call, ok, REGION};

/// The crawler every row here starts.
pub(crate) const CRAWLER: &str = "event-mode-crawler";

/// The include path every crawler here is given, relative to its bucket: the folder whose CHILD
/// prefixes are the datasets.
pub(crate) const INCLUDE_PATH: &str = "data/";

/// The data under the first child prefix: delimited text with a header.
pub(crate) const TABLE_A_DATA: &str = "id,name\n1,ann\n";

/// The data under the second child prefix. Its schema SHARES no field with
/// [`TABLE_A_DATA`], so the two child prefixes are two tables rather than partitions of one —
/// which is what makes the include path's children addressable as `tablea` and `tableb`.
const TABLE_B_DATA: &str = "sku,price,qty\nx-1,1.5,2\n";

/// The data under a third child prefix, whose schema shares no field with either of the two
/// above — so a target holding it carries three datasets, each its own table.
const TABLE_C_DATA: &str = "ts,level,note\n1,info,hello\n";

/// The partition every row's first (full) crawl finds under each child prefix.
pub(crate) const FIRST_PARTITION: &str = "2024-01-01";

/// An emulator with this service, Amazon S3 and Amazon SQS on ONE shared engine, plus the engine
/// itself so a test can move the due instant a crawl's finish falls at.
///
/// Each is mounted because the crawl really reaches it: it reads the objects under its target
/// through the object store's own data plane and consumes its event queue through that service's
/// own API, both over the emulator's in-process callback.
pub(crate) fn emulator_with_s3_and_sqs() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = crate::wire::emulator_on(Arc::clone(&engine));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// The Amazon SQS client this suite stages notifications and reads queue attributes with, over
/// the emulator's own in-process callback — the transport the crawl consumes the queue through.
pub(crate) fn sqs_client(router: &MultiServiceRouter) -> aws_sdk_sqs::Client {
    let callback = smithy_server_runtime::EmbeddedEmulator::from_router(router.clone());
    let config = aws_sdk_sqs::Config::builder()
        .behavior_version(aws_sdk_sqs::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(aws_sdk_sqs::config::Region::new(REGION))
        .endpoint_url(format!("https://sqs.{REGION}.amazonaws.com"))
        .retry_config(aws_sdk_sqs::config::retry::RetryConfig::disabled())
        .timeout_config(aws_sdk_sqs::config::timeout::TimeoutConfig::disabled())
        .identity_cache(aws_sdk_sqs::config::IdentityCache::no_cache())
        .stalled_stream_protection(aws_sdk_sqs::config::StalledStreamProtectionConfig::disabled())
        .build();
    aws_sdk_sqs::Client::from_conf(config)
}

/// Create the event queue every row crawls from, and answer its URL beside the ARN the service
/// minted for it — the value the crawler's target carries, read back from the queue itself so the
/// target names the queue this emulator really holds.
pub(crate) async fn given_queue(router: &MultiServiceRouter, name: &str) -> (String, String) {
    let client = sqs_client(router);
    let created = client
        .create_queue()
        .queue_name(name)
        .send()
        .await
        .unwrap_or_else(|error| panic!("the queue {name} must be created, got {error:?}"));
    let url = created
        .queue_url
        .unwrap_or_else(|| panic!("CreateQueue must report the url of {name}"));
    let arn = attributes_of(&client, &url, &[QueueAttributeName::QueueArn])
        .await
        .get(&QueueAttributeName::QueueArn)
        .cloned()
        .unwrap_or_else(|| panic!("the queue {name} must report its own ARN"));
    (url, arn)
}

/// The attributes `names` of the queue at `url`, as that service answers them.
async fn attributes_of(
    client: &aws_sdk_sqs::Client,
    url: &str,
    names: &[QueueAttributeName],
) -> HashMap<QueueAttributeName, String> {
    let mut request = client.get_queue_attributes().queue_url(url);
    for name in names {
        request = request.attribute_names(name.clone());
    }
    request
        .send()
        .await
        .unwrap_or_else(|error| panic!("the attribute read of {url} must answer, got {error:?}"))
        .attributes
        .unwrap_or_default()
}

/// How many messages the queue at `url` reports waiting, and how many it reports in flight — the
/// two figures a client checks a consumed queue by.
pub(crate) async fn pending_messages(
    client: &aws_sdk_sqs::Client,
    url: &str,
) -> (String, String) {
    let reported = attributes_of(
        client,
        url,
        &[
            QueueAttributeName::ApproximateNumberOfMessages,
            QueueAttributeName::ApproximateNumberOfMessagesNotVisible,
        ],
    )
    .await;
    let read = |name: &QueueAttributeName| {
        reported
            .get(name)
            .cloned()
            .unwrap_or_else(|| panic!("the queue must report {name:?}"))
    };
    (
        read(&QueueAttributeName::ApproximateNumberOfMessages),
        read(&QueueAttributeName::ApproximateNumberOfMessagesNotVisible),
    )
}

/// Put further objects into a bucket that already holds some.
pub(crate) async fn put(router: &MultiServiceRouter, bucket: &str, objects: &[(String, &str)]) {
    let client = crate::wire::s3_client(router);
    for (key, body) in objects {
        client
            .put_object()
            .bucket(bucket)
            .key(key)
            .body(aws_sdk_s3::primitives::ByteStream::from(
                body.as_bytes().to_vec(),
            ))
            .send()
            .await
            .unwrap_or_else(|error| panic!("the object {key} must be stored, got {error:?}"));
    }
}

/// Remove one object from a bucket, so a later crawl of it finds that slice of the data gone.
async fn remove(router: &MultiServiceRouter, bucket: &str, key: &str) {
    crate::wire::s3_client(router)
        .delete_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await
        .unwrap_or_else(|error| panic!("the object {key} must be removed, got {error:?}"));
}

/// Create the crawler a row crawls with: one Amazon S3 target over [`INCLUDE_PATH`] of `bucket`
/// carrying `queue_arn` as its `EventQueueArn`, with whatever `policies` adds.
async fn given_crawler(
    router: &MultiServiceRouter,
    bucket: &str,
    queue_arn: &str,
    policies: Value,
) {
    crate::crawler_runs::given_crawler_over(
        router,
        CRAWLER,
        json!([{
            "Path": format!("s3://{bucket}/{INCLUDE_PATH}"),
            "EventQueueArn": queue_arn,
        }]),
        policies,
    )
    .await;
}

/// The policies a crawler crawled from its event queue carries: the event-mode recrawl
/// behaviour, and the schema-change policy the recorded flow states.
pub(crate) fn event_mode_policies() -> Value {
    json!({
        "RecrawlPolicy": { "RecrawlBehavior": "CRAWL_EVENT_MODE" },
        "SchemaChangePolicy": {
            "UpdateBehavior": "UPDATE_IN_DATABASE",
            "DeleteBehavior": "LOG",
        },
    })
}

/// Start the crawl of [`CRAWLER`], make the finish the clock owes it due, and answer the
/// `Crawler` a read reports once it has come to rest.
pub(crate) async fn crawl(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
) -> Value {
    let started = ok(router, "StartCrawler", &json!({ "Name": CRAWLER })).await;
    assert_eq!(
        started,
        json!({}),
        "case {case:?}: StartCrawler reports no member of its own, got {started}"
    );
    // The finish the clock owes the crawler is made due through the store, so the read below
    // reports the crawl that finished without anything waiting for a span to pass.
    set_due_instant(engine, already_past());
    let body = ok(router, "GetCrawler", &json!({ "Name": CRAWLER })).await;
    body.get("Crawler")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: GetCrawler must report a Crawler, got {body}"))
}

/// Assert the crawler came to rest having carried its crawl out: back in the state with no run
/// in it, with the crawl it just finished reported as succeeded.
pub(crate) fn assert_settled_succeeded(case: &str, crawler: &Value) {
    assert_eq!(
        crawler.get("State").and_then(Value::as_str),
        Some("READY"),
        "case {case:?}: expected the crawler back in READY, got {crawler}"
    );
    assert_eq!(
        crawler.pointer("/LastCrawl/Status").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: expected the last crawl to report SUCCEEDED, got {crawler}"
    );
}

/// The partition values `GetPartitions` serves for one table, in the order it reports them.
///
/// `None` when the catalog holds no such table at all, which is how a row states that a crawl
/// catalogued nothing under that name.
async fn partitions_of(router: &MultiServiceRouter, table: &str) -> Option<Vec<Vec<String>>> {
    let (status, body) = call(
        router,
        "GetPartitions",
        &json!({ "DatabaseName": DATABASE, "TableName": table }),
    )
    .await;
    if status != 200 {
        return None;
    }
    Some(
        body["Partitions"]
            .as_array()
            .unwrap_or_else(|| panic!("GetPartitions must report a Partitions list, got {body}"))
            .iter()
            .map(|partition| {
                partition["Values"]
                    .as_array()
                    .unwrap_or_else(|| panic!("a reported partition carries Values, got {partition}"))
                    .iter()
                    .map(|value| {
                        value
                            .as_str()
                            .unwrap_or_else(|| panic!("a partition value is text, got {value}"))
                            .to_string()
                    })
                    .collect()
            })
            .collect(),
    )
}

/// Assert `table` holds exactly the partitions `expected` addresses, each a single partition-key
/// value.
pub(crate) async fn assert_partitions(
    router: &MultiServiceRouter,
    case: &str,
    table: &str,
    expected: &[&str],
) {
    let actual = partitions_of(router, table).await;
    let wanted: Vec<Vec<String>> = expected
        .iter()
        .map(|value| vec![(*value).to_string()])
        .collect();
    assert_eq!(
        actual.as_deref(),
        Some(wanted.as_slice()),
        "case {case:?}: expected {table} to hold the partitions {wanted:?}, got {actual:?}"
    );
}

/// How a row's notification is worded on the event queue.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Envelope {
    /// The Amazon S3 event message structure: a `Records` envelope whose record carries
    /// `s3.bucket.name` and `s3.object.key`, with the key URL encoded — the message this
    /// emulator's own object store delivers to a queue (its `state::notifications`, following
    /// the Amazon S3 User Guide's *Event message structure*).
    Records,
    /// The EventBridge envelope of the same change, whose `detail` carries `bucket.name` and
    /// `object.key` with the key as it is.
    EventBridge,
    /// A body that is no object-change notification at all.
    Unreadable,
}

/// The body one notification is queued as: `key` is the object's key AS THE ENVELOPE SPELLS IT,
/// which for the records form is the URL-encoded spelling.
pub(crate) fn notification(bucket: &str, key: &str, envelope: Envelope) -> String {
    match envelope {
        Envelope::Records => json!({
            "Records": [{
                "eventSource": "aws:s3",
                "eventName": "ObjectCreated:Put",
                "s3": {
                    "bucket": { "name": bucket },
                    "object": { "key": key, "size": 32 },
                },
            }],
        })
        .to_string(),
        Envelope::EventBridge => json!({
            "source": "aws.s3",
            "detail-type": "Object Created",
            "detail": {
                "bucket": { "name": bucket },
                "object": { "key": key, "size": 32 },
            },
        })
        .to_string(),
        Envelope::Unreadable => "this is not an object change notification".to_string(),
    }
}

/// One row of the incremental-crawl table.
struct Row {
    case: &'static str,
    /// The objects written under the include path before the incremental crawl, each key
    /// relative to [`INCLUDE_PATH`], with the data to write.
    written: &'static [(&'static str, &'static str)],
    /// The notifications queued ahead of that crawl: the key as the envelope spells it
    /// (relative to the include path, so the test and the data agree) and the envelope.
    notified: &'static [(&'static str, Envelope)],
    /// What `tablea`'s partition values must be afterwards, in the order the catalog reports
    /// them (lexicographic by value list).
    table_a: &'static [&'static str],
    /// The same for `tableb`.
    table_b: &'static [&'static str],
}

/// The rows: one per form the rule has to hold in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "two notifications for two child prefixes, in the records envelope",
            written: &[
                ("tablea/dt=2024-01-02/data.csv", TABLE_A_DATA),
                ("tableb/dt=2024-01-02/data.csv", TABLE_B_DATA),
            ],
            notified: &[
                ("tablea/dt%3D2024-01-02/data.csv", Envelope::Records),
                ("tableb/dt%3D2024-01-02/data.csv", Envelope::Records),
            ],
            table_a: &["2024-01-01", "2024-01-02"],
            table_b: &["2024-01-01", "2024-01-02"],
        },
        Row {
            case: "one notification, with a second child prefix written and not notified",
            written: &[
                ("tablea/dt=2024-01-02/data.csv", TABLE_A_DATA),
                ("tableb/dt=2024-01-02/data.csv", TABLE_B_DATA),
            ],
            notified: &[("tablea/dt%3D2024-01-02/data.csv", Envelope::Records)],
            table_a: &["2024-01-01", "2024-01-02"],
            table_b: &["2024-01-01"],
        },
        Row {
            case: "the EventBridge envelope of the same two changes",
            written: &[
                ("tablea/dt=2024-01-02/data.csv", TABLE_A_DATA),
                ("tableb/dt=2024-01-02/data.csv", TABLE_B_DATA),
            ],
            notified: &[
                ("tablea/dt=2024-01-02/data.csv", Envelope::EventBridge),
                ("tableb/dt=2024-01-02/data.csv", Envelope::EventBridge),
            ],
            table_a: &["2024-01-01", "2024-01-02"],
            table_b: &["2024-01-01", "2024-01-02"],
        },
        Row {
            case: "a records envelope whose key carries a space, published as a plus",
            written: &[("tablea/dt=2024-01-02 am/data.csv", TABLE_A_DATA)],
            notified: &[("tablea/dt%3D2024-01-02+am/data.csv", Envelope::Records)],
            table_a: &["2024-01-01", "2024-01-02 am"],
            table_b: &["2024-01-01"],
        },
        Row {
            case: "two notifications for two folders of one child prefix",
            written: &[
                ("tablea/dt=2024-01-02/data.csv", TABLE_A_DATA),
                ("tablea/dt=2024-01-03/data.csv", TABLE_A_DATA),
            ],
            notified: &[
                ("tablea/dt%3D2024-01-02/data.csv", Envelope::Records),
                ("tablea/dt%3D2024-01-03/data.csv", Envelope::Records),
            ],
            table_a: &["2024-01-01", "2024-01-02", "2024-01-03"],
            table_b: &["2024-01-01"],
        },
        Row {
            case: "a body that is no notification, queued ahead of one that is",
            written: &[("tablea/dt=2024-01-02/data.csv", TABLE_A_DATA)],
            notified: &[
                ("", Envelope::Unreadable),
                ("tablea/dt%3D2024-01-02/data.csv", Envelope::Records),
            ],
            table_a: &["2024-01-01", "2024-01-02"],
            table_b: &["2024-01-01"],
        },
        Row {
            case: "no notification at all, with a new object written",
            written: &[("tablea/dt=2024-01-02/data.csv", TABLE_A_DATA)],
            notified: &[],
            table_a: &["2024-01-01"],
            table_b: &["2024-01-01"],
        },
    ]
}

/// RULE: an event-mode crawl consumes the notifications waiting on its target's event queue —
/// receiving and DELETING every message, so the queue reports nothing pending and nothing in
/// flight — and catalogues the folders they named, one new partition each, on the table that
/// covers the folder; a folder no notification named is left exactly as it was.
#[tokio::test]
async fn an_event_mode_crawl_drains_its_event_queue_and_catalogues_what_it_named() {
    for (index, row) in rows().into_iter().enumerate() {
        // One emulator per row: each row stages its own bucket, queue and catalog, so no row
        // can see what another wrote.
        let (router, engine) = emulator_with_s3_and_sqs();
        let bucket = format!("event-mode-lake-{index}");
        let queues = sqs_client(&router);
        let (queue_url, queue_arn) = given_queue(&router, &format!("crawler-events-{index}")).await;
        stage(
            &router,
            &bucket,
            &[
                (
                    &format!("{INCLUDE_PATH}tablea/dt={FIRST_PARTITION}/data.csv"),
                    TABLE_A_DATA,
                ),
                (
                    &format!("{INCLUDE_PATH}tableb/dt={FIRST_PARTITION}/data.csv"),
                    TABLE_B_DATA,
                ),
            ],
        )
        .await;
        given_database(&router, DATABASE).await;
        given_crawler(&router, &bucket, &queue_arn, event_mode_policies()).await;

        // The FIRST crawl of an event-mode crawler lists its whole target: one table per child
        // prefix, each carrying the one partition its data sits in.
        let first = crawl(&router, &engine, row.case).await;
        assert_settled_succeeded(row.case, &first);
        assert_partitions(&router, row.case, "tablea", &[FIRST_PARTITION]).await;
        assert_partitions(&router, row.case, "tableb", &[FIRST_PARTITION]).await;

        // The data changes, and the row's notifications are queued ahead of the next crawl.
        let objects: Vec<(String, &str)> = row
            .written
            .iter()
            .map(|(key, body)| (format!("{INCLUDE_PATH}{key}"), *body))
            .collect();
        put(&router, &bucket, &objects).await;
        for (key, envelope) in row.notified {
            let body = notification(&bucket, &format!("{INCLUDE_PATH}{key}"), *envelope);
            queues
                .send_message()
                .queue_url(&queue_url)
                .message_body(body)
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("case {:?}: the notification must be queued, got {error:?}", row.case)
                });
        }

        let second = crawl(&router, &engine, row.case).await;
        assert_settled_succeeded(row.case, &second);
        let (pending, in_flight) = pending_messages(&queues, &queue_url).await;
        assert_eq!(
            (pending.as_str(), in_flight.as_str()),
            ("0", "0"),
            "case {:?}: expected the crawl to leave the event queue drained, it reports \
             {pending} pending and {in_flight} in flight",
            row.case
        );
        assert_partitions(&router, row.case, "tablea", row.table_a).await;
        assert_partitions(&router, row.case, "tableb", row.table_b).await;
    }
}

/// RULE: the FIRST crawl of an event-mode crawler lists its whole target — there is no previous
/// crawl for a change to be incremental to — and consumes the queue all the same, so the
/// notifications that arrived before it are not read a second time by the crawl after it.
#[tokio::test]
async fn the_first_crawl_of_an_event_mode_crawler_lists_its_target_and_drains_the_queue() {
    let case = "a notification and an unreadable body queued before the first crawl";
    let (router, engine) = emulator_with_s3_and_sqs();
    let bucket = "event-mode-first-crawl";
    let queues = sqs_client(&router);
    let (queue_url, queue_arn) = given_queue(&router, "crawler-events-first").await;
    stage(
        &router,
        bucket,
        &[
            (
                &format!("{INCLUDE_PATH}tablea/dt={FIRST_PARTITION}/data.csv"),
                TABLE_A_DATA,
            ),
            (
                &format!("{INCLUDE_PATH}tableb/dt={FIRST_PARTITION}/data.csv"),
                TABLE_B_DATA,
            ),
        ],
    )
    .await;
    given_database(&router, DATABASE).await;
    given_crawler(&router, bucket, &queue_arn, event_mode_policies()).await;

    for (key, envelope) in [
        ("tablea/dt%3D2024-01-01/data.csv", Envelope::Records),
        ("", Envelope::Unreadable),
    ] {
        let body = notification(bucket, &format!("{INCLUDE_PATH}{key}"), envelope);
        queues
            .send_message()
            .queue_url(&queue_url)
            .message_body(body)
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the body must be queued: {error:?}"));
    }

    let crawler = crawl(&router, &engine, case).await;
    assert_settled_succeeded(case, &crawler);
    // The whole target was listed: both child prefixes are tables, not only the notified one.
    assert_partitions(&router, case, "tablea", &[FIRST_PARTITION]).await;
    assert_partitions(&router, case, "tableb", &[FIRST_PARTITION]).await;
    let (pending, in_flight) = pending_messages(&queues, &queue_url).await;
    assert_eq!(
        (pending.as_str(), in_flight.as_str()),
        ("0", "0"),
        "case {case:?}: expected the first crawl to drain the queue too, it reports {pending} \
         pending and {in_flight} in flight"
    );
}

/// RULE: which crawls consume the event queue is decided by the recrawl behaviour IN FORCE on
/// the crawler and not by the presence of a queue: a crawler under any other behaviour — the one
/// a crawler stating no policy carries included — lists its whole target every time and leaves
/// every message where it is.
#[tokio::test]
async fn a_crawler_that_is_not_in_event_mode_leaves_its_event_queue_alone() {
    let rows: &[(&str, Value)] = &[
        (
            "the behaviour that crawls the entire dataset again",
            json!({ "RecrawlPolicy": { "RecrawlBehavior": "CRAWL_EVERYTHING" } }),
        ),
        (
            "the behaviour a crawler stating no recrawl policy carries",
            json!({}),
        ),
        (
            "the behaviour that crawls only the folders added since the last run",
            json!({ "RecrawlPolicy": { "RecrawlBehavior": "CRAWL_NEW_FOLDERS_ONLY" } }),
        ),
    ];
    for (index, (case, policies)) in rows.iter().enumerate() {
        let (router, engine) = emulator_with_s3_and_sqs();
        let bucket = format!("not-event-mode-lake-{index}");
        let queues = sqs_client(&router);
        let (queue_url, queue_arn) = given_queue(&router, &format!("kept-events-{index}")).await;
        stage(
            &router,
            &bucket,
            &[
                (
                    &format!("{INCLUDE_PATH}tablea/dt={FIRST_PARTITION}/data.csv"),
                    TABLE_A_DATA,
                ),
                (
                    &format!("{INCLUDE_PATH}tableb/dt={FIRST_PARTITION}/data.csv"),
                    TABLE_B_DATA,
                ),
            ],
        )
        .await;
        given_database(&router, DATABASE).await;
        given_crawler(&router, &bucket, &queue_arn, policies.clone()).await;
        assert_settled_succeeded(case, &crawl(&router, &engine, case).await);

        put(
            &router,
            &bucket,
            &[(
                format!("{INCLUDE_PATH}tablea/dt=2024-01-02/data.csv"),
                TABLE_A_DATA,
            )],
        )
        .await;
        queues
            .send_message()
            .queue_url(&queue_url)
            .message_body(notification(
                &bucket,
                &format!("{INCLUDE_PATH}tablea/dt%3D2024-01-02/data.csv"),
                Envelope::Records,
            ))
            .send()
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: the notification must be queued: {error:?}"));

        assert_settled_succeeded(case, &crawl(&router, &engine, case).await);
        // The listing found the new folder on its own, and the message is untouched.
        assert_partitions(&router, case, "tablea", &["2024-01-01", "2024-01-02"]).await;
        let (pending, in_flight) = pending_messages(&queues, &queue_url).await;
        assert_eq!(
            (pending.as_str(), in_flight.as_str()),
            ("1", "0"),
            "case {case:?}: expected the message to stay on the queue, it reports {pending} \
             pending and {in_flight} in flight"
        );
    }
}

/// RULE: an incremental crawl looked at the folders its notifications named and at no other, so
/// what it did not find it also did not look for: a table of the crawler's whose data is gone is
/// left exactly as it was, whatever the `DeleteBehavior` in force says about data a crawl no
/// longer finds.
#[tokio::test]
async fn an_incremental_crawl_removes_nothing_it_was_not_told_about() {
    let case = "a table whose data is gone, under the behaviour that deletes such a table";
    let (router, engine) = emulator_with_s3_and_sqs();
    let bucket = "event-mode-deletes";
    let queues = sqs_client(&router);
    let (queue_url, queue_arn) = given_queue(&router, "crawler-events-deletes").await;
    let gone = format!("{INCLUDE_PATH}tableb/dt={FIRST_PARTITION}/data.csv");
    stage(
        &router,
        bucket,
        &[
            (
                &format!("{INCLUDE_PATH}tablea/dt={FIRST_PARTITION}/data.csv"),
                TABLE_A_DATA,
            ),
            (&gone, TABLE_B_DATA),
            (
                &format!("{INCLUDE_PATH}tablec/dt={FIRST_PARTITION}/data.csv"),
                TABLE_C_DATA,
            ),
        ],
    )
    .await;
    given_database(&router, DATABASE).await;
    given_crawler(
        &router,
        bucket,
        &queue_arn,
        json!({
            "RecrawlPolicy": { "RecrawlBehavior": "CRAWL_EVENT_MODE" },
            "SchemaChangePolicy": {
                "UpdateBehavior": "UPDATE_IN_DATABASE",
                "DeleteBehavior": "DELETE_FROM_DATABASE",
            },
        }),
    )
    .await;
    assert_settled_succeeded(case, &crawl(&router, &engine, case).await);
    assert_partitions(&router, case, "tableb", &[FIRST_PARTITION]).await;

    // The second child prefix's data is removed and nothing notifies the crawl about it, while
    // a change under the first one is notified. The third one keeps the target's datasets
    // apart, so the layout the crawl writes its output as is the same one as before.
    remove(&router, bucket, &gone).await;
    put(
        &router,
        bucket,
        &[(
            format!("{INCLUDE_PATH}tablea/dt=2024-01-02/data.csv"),
            TABLE_A_DATA,
        )],
    )
    .await;
    queues
        .send_message()
        .queue_url(&queue_url)
        .message_body(notification(
            bucket,
            &format!("{INCLUDE_PATH}tablea/dt%3D2024-01-02/data.csv"),
            Envelope::Records,
        ))
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the notification must be queued: {error:?}"));

    assert_settled_succeeded(case, &crawl(&router, &engine, case).await);
    assert_partitions(&router, case, "tablea", &["2024-01-01", "2024-01-02"]).await;
    assert_partitions(&router, case, "tableb", &[FIRST_PARTITION]).await;
    assert_partitions(&router, case, "tablec", &[FIRST_PARTITION]).await;
}
