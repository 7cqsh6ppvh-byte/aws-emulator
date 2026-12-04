// SPDX-License-Identifier: CC0-1.0

//! The data subscriptions, end to end over HTTP.
//!
//! Every case here goes through the router, so it exercises routing,
//! deserialization, the modelled constraints, the handler, the persisted record
//! and serialization — the path a client takes. The rules under test are the ones
//! the operations' own documentation states:
//!
//! * a create mints ONE subscription, whose ARN is the dataset's with
//!   `Dataset/<name>` replaced by `DataSubscription/ds-<15>`, and every later read
//!   reports what was stored;
//! * the lifecycle (`Initiated` -> `Pending` -> `Created`) is owed by the CLOCK, not
//!   by a call, and `deliveryCompleteness` is "absent until the first successful
//!   delivery";
//! * "subscriptions are immutable": a live one to the same dataset, delivery method
//!   and destination is a conflict, and a `clientToken` replays its subscription
//!   while the same token with different parameters is rejected;
//! * a delete stops delivery immediately, succeeds a second time, and leaves the
//!   listing while staying readable by ARN;
//! * tags are added, overwritten and removed, and a key under the prefix AWS
//!   reserves is refused;
//! * a listing pages in creation order over the calling account's subscriptions
//!   only, and a `nextToken` it never issued names no page.
//!
//! Nothing here sleeps or asserts on how long anything took: the emulator's own
//! clock is stopped and advanced, so both sides of every span are observed by
//! moving time rather than by waiting for it.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_marketplacereporting_awsmarketplacereporting::state::ComAmazonawsMarketplacereportingAwsmarketplacereportingState as Store;
use service_com_amazonaws_marketplacereporting_awsmarketplacereporting::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The SigV4 access key id a case signs with unless it names another — the caller
/// identity a subscription's ownership is scoped by.
const DEFAULT_PRINCIPAL: &str = "AKIDEXAMPLE";

/// One step of a subscription's delivery setup, spelled out here rather than
/// imported from the crate so a wrong constant in `src/state/` fails this suite.
const SETUP_SPAN: Duration = Duration::from_secs(3);

/// How many tags one subscription holds, from `TagMap`'s `@length(min: 0, max: 50)`.
const MAX_TAGS: usize = 50;

/// How many live subscriptions to ONE dataset this emulator admits, spelled out
/// here for the same reason as [`SETUP_SPAN`].
const PER_DATASET_QUOTA: usize = 10;

/// Every seller dataset the model publishes, as the `<family>/Dataset/<name>` tail
/// of its ARN. The catalog is `SellerDatasetIdentifier`'s own `@pattern`, whose
/// alternation admits exactly these nine tails — read it with
/// `smithy_query(query="shape",shape="SellerDatasetIdentifier")`.
const SELLER_DATASET_TAILS: [&str; 9] = [
    "BillingEvent_V1/Dataset/BilledRevenue_V1",
    "BillingEvent_V1/Dataset/CollectionsAndDisbursements_V1",
    "Agreement_V1/Dataset/AgreementsAndRenewals_V1",
    "TaxItem_V1/Dataset/Tax_V1",
    "Usage_V1/Dataset/Usage_V1",
    "Marketing_V1/Dataset/CustomerAgreements_V1",
    "Marketing_V1/Dataset/ListingPerformance_V1",
    "Marketing_V1/Dataset/SearchPerformance_V1",
    "Marketing_V1/Dataset/BuyWithAws_V1",
];

/// The sentence every not-found refusal of a data subscription carries, as
/// `ResourceNotFoundException`'s own documentation words it.
const NOT_FOUND_MESSAGE: &str =
    "The requested data subscription does not exist or is not owned by the calling account.";

/// The ARN of the seller dataset `tail` for `account`.
fn dataset(account: &str, tail: &str) -> String {
    format!("arn:aws:aws-marketplace::{account}:AWSMarketplace/ReportingData/{tail}")
}

/// A bucket ARN, as `S3BucketArn`'s `@pattern` admits one
/// (`^arn:aws[a-zA-Z-]*:s3:::[a-z0-9][a-z0-9.\-]{1,61}[a-z0-9]$`).
fn bucket(name: &str) -> String {
    format!("arn:aws:s3:::{name}")
}

/// A key ARN, as `KmsKeyArn`'s `@pattern` admits one
/// (`^arn:aws[a-zA-Z-]*:kms:[a-z0-9-]+:[0-9]{12}:key/[a-zA-Z0-9-]+$`).
fn key(id: &str) -> String {
    format!("arn:aws:kms:{REGION}:123456789012:key/{id}")
}

/// A `CreateDataSubscription` body.
fn create_body(dataset_identifier: &str, s3: &str, kms: &str) -> Value {
    json!({
        "datasetIdentifier": dataset_identifier,
        "deliveryMethod": "S3",
        "s3Arn": s3,
        "kmsKeyArn": kms,
    })
}

/// One emulator: a router carrying only this service over one shared engine, plus
/// the engine itself so a case can stop and advance the clock the handlers measure
/// their owed transitions against, and read the record a handler persisted.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Stop this emulator's clock where it stands, so no step of a delivery setup
    /// falls due until a case brings it there.
    fn stop_clock(&self) {
        ::service_common::clock::stop(&*self.engine)
            .expect("the shared in-memory engine holds a clock");
    }

    /// Move this emulator's clock on by `span` — which is how both sides of a span
    /// are observed without waiting for it.
    fn advance(&self, span: Duration) {
        ::service_common::clock::advance(&*self.engine, span)
            .expect("the shared in-memory engine holds a clock");
    }

    fn store(&self) -> ::engine::ServiceState<Store> {
        self.engine.state::<Store>()
    }

    /// `POST /<operation>` signed by `principal` (the SigV4 access key id, which is
    /// the caller identity a subscription's ownership is scoped by).
    async fn call_as(&self, principal: &str, path: &str, body: &Value) -> Answer {
        let credential = format!(
            "AWS4-HMAC-SHA256 Credential={principal}/20260101/{REGION}/aws-marketplace/aws4_request, \
             SignedHeaders=host, Signature=abc"
        );
        let request = ::http::Request::builder()
            .method("POST")
            .uri(format!("/{path}"))
            .header("host", "reporting-marketplace.us-east-1.amazonaws.com")
            .header("authorization", credential)
            .header("content-type", "application/json")
            .body(Bytes::from(body.to_string()))
            .expect("the test request is well formed");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "the answer is not JSON ({error}): {:?}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Answer { status, body }
    }

    async fn call(&self, path: &str, body: &Value) -> Answer {
        self.call_as(DEFAULT_PRINCIPAL, path, body).await
    }

    /// A create that must succeed, answering with the subscription's ARN.
    async fn created(&self, body: &Value) -> String {
        let answer = self.call("createDataSubscription", body).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (200, ""),
            "expected the create of {body} to be served, got {} {:?}",
            answer.status,
            answer.body
        );
        answer.identifier().to_string()
    }
}

/// What the emulator answered.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    fn error_message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    fn identifier(&self) -> &str {
        self.body["dataSubscriptionIdentifier"]
            .as_str()
            .unwrap_or_default()
    }

    fn string(&self, member: &str) -> &str {
        self.body[member].as_str().unwrap_or_default()
    }

    /// A `Timestamp` member as restJson1 carries it: epoch seconds.
    fn seconds(&self, member: &str) -> Option<f64> {
        self.body[member].as_f64()
    }

    fn tags(&self) -> BTreeMap<String, String> {
        self.body["tags"]
            .as_object()
            .map(|held| {
                held.iter()
                    .map(|(name, value)| {
                        (name.clone(), value.as_str().unwrap_or_default().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `dataSubscriptionIdentifier`s a listing page reports, in order.
    fn page(&self) -> Vec<String> {
        self.body["dataSubscriptions"]
            .as_array()
            .map(|held| {
                held.iter()
                    .map(|entry| {
                        entry["dataSubscriptionIdentifier"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn next_token(&self) -> Option<&str> {
        self.body["nextToken"].as_str()
    }
}

/// The `DataSubscriptionIdentifier` a subscription to `dataset_identifier` must
/// carry, split into the prefix the dataset fixes and the `ds-…` id.
///
/// Spelled out from `DataSubscriptionIdentifier`'s `@pattern` here rather than
/// through the crate's own builder, so a wrong builder cannot make this suite pass:
/// the ARN is the dataset's with `Dataset/<name>` replaced by
/// `DataSubscription/<id>`, where the id is `ds-` and fifteen `[0-9a-z]`.
fn split_identifier(dataset_identifier: &str, identifier: &str) -> (String, String) {
    let (family, _) = dataset_identifier
        .split_once("/Dataset/")
        .unwrap_or_else(|| panic!("{dataset_identifier:?} is not a seller dataset ARN"));
    let expected_prefix = format!("{family}/DataSubscription/");
    let id = identifier
        .strip_prefix(&expected_prefix)
        .unwrap_or_default()
        .to_string();
    (expected_prefix, id)
}

/// Whether `id` is the `ds-[0-9a-z]{15}` form the model publishes.
fn is_subscription_id(id: &str) -> bool {
    id.strip_prefix("ds-").is_some_and(|rest| {
        rest.len() == 15 && rest.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

#[tokio::test]
async fn a_create_round_trips_through_get_for_every_dataset_the_model_publishes() {
    // The class the rule generalises over: every dataset the model publishes, a
    // different account per row (the ARN pattern admits any twelve digits), a
    // different bucket and key, and tag sets of every size a create carries — none,
    // one, and several.
    let emulator = Emulator::new();
    emulator.stop_clock();
    let mut seen: HashSet<String> = HashSet::new();

    for (index, tail) in SELLER_DATASET_TAILS.iter().enumerate() {
        let account = format!(
            "{:012}",
            (index as u64 + 1) * 111_111_111_111_u64 % 1_000_000_000_000
        );
        let dataset_identifier = dataset(&account, tail);
        let s3 = bucket(&format!("deliveries-{index}"));
        let kms = key(&format!("key-{index}"));
        let tags: BTreeMap<String, String> = match index % 3 {
            0 => BTreeMap::new(),
            1 => [("team".to_string(), "reporting".to_string())]
                .into_iter()
                .collect(),
            _ => [
                ("team".to_string(), "reporting".to_string()),
                ("tier".to_string(), String::new()),
                ("owner".to_string(), "seller".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let case = tail;

        let mut body = create_body(&dataset_identifier, &s3, &kms);
        if !tags.is_empty() {
            body["tags"] = json!(tags);
        }
        let identifier = emulator.created(&body).await;

        let (prefix, id) = split_identifier(&dataset_identifier, &identifier);
        assert!(
            is_subscription_id(&id),
            "case {case:?}: expected an ARN of the form {prefix}ds-<15 characters>, got \
             {identifier:?}"
        );
        assert!(
            seen.insert(identifier.clone()),
            "case {case:?}: identifier {identifier:?} was already minted — each create mints \
             its own"
        );

        // The read reports the record that was stored, not the request echoed back:
        // every member the create named comes back, and the ones the clock has not
        // made due yet are absent.
        let read = emulator
            .call(
                "getDataSubscription",
                &json!({ "dataSubscriptionIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (read.status, read.error_code()),
            (200, ""),
            "case {case:?}: expected the subscription to be readable, got {} {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            (
                read.string("dataSubscriptionIdentifier"),
                read.string("datasetIdentifier"),
                read.string("deliveryMethod"),
                read.string("s3Arn"),
                read.string("kmsKeyArn"),
                read.string("deliveryStatus"),
            ),
            (
                identifier.as_str(),
                dataset_identifier.as_str(),
                "S3",
                s3.as_str(),
                kms.as_str(),
                "Initiated",
            ),
            "case {case:?}: the read must report what was created, got {:?}",
            read.body
        );
        assert!(
            read.seconds("createTimestamp").is_some(),
            "case {case:?}: createTimestamp is @required, got {:?}",
            read.body
        );
        assert_eq!(
            (
                read.seconds("deliveryCompleteness"),
                read.seconds("deleteTimestamp")
            ),
            (None, None),
            "case {case:?}: no delivery has completed and nothing was deleted, got {:?}",
            read.body
        );

        // And the tags the create carried are the subscription's own.
        let listed = emulator
            .call(
                "listTagsForResource",
                &json!({ "resourceArn": identifier }),
            )
            .await;
        assert_eq!(
            (listed.status, listed.tags()),
            (200, tags.clone()),
            "case {case:?}: expected the created tags back, got {} {:?}",
            listed.status,
            listed.body
        );
    }
}

#[tokio::test]
async fn the_delivery_lifecycle_is_owed_by_the_clock_and_not_by_a_call() {
    // `DeliveryStatus` declares its states in lifecycle order (`Initiated |
    // Pending | Created | …`), and `deliveryCompleteness` is "absent until the
    // first successful delivery". One row per instant either side of each step,
    // plus one far past the last, so neither step can be reached early or missed.
    let rows: [(&str, Duration, &str, bool); 6] = [
        ("the instant it was created", Duration::ZERO, "Initiated", false),
        (
            "a second short of the first step",
            SETUP_SPAN.saturating_sub(Duration::from_secs(1)),
            "Initiated",
            false,
        ),
        ("the first step itself", SETUP_SPAN, "Pending", false),
        (
            "a second short of the second step",
            SETUP_SPAN.saturating_mul(2).saturating_sub(Duration::from_secs(1)),
            "Pending",
            false,
        ),
        ("the second step itself", SETUP_SPAN.saturating_mul(2), "Created", true),
        ("a day later", Duration::from_secs(24 * 60 * 60), "Created", true),
    ];

    for (case, elapsed, status, delivered) in rows {
        let emulator = Emulator::new();
        emulator.stop_clock();
        let identifier = emulator
            .created(&create_body(
                &dataset("123456789012", SELLER_DATASET_TAILS[0]),
                &bucket("deliveries"),
                &key("key-1"),
            ))
            .await;
        let read_at_create = emulator
            .call(
                "getDataSubscription",
                &json!({ "dataSubscriptionIdentifier": identifier }),
            )
            .await;
        let created_at = read_at_create
            .seconds("createTimestamp")
            .unwrap_or_else(|| panic!("case {case:?}: createTimestamp is @required"));

        emulator.advance(elapsed);
        let read = emulator
            .call(
                "getDataSubscription",
                &json!({ "dataSubscriptionIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (read.status, read.string("deliveryStatus")),
            (200, status),
            "case {case:?}: expected deliveryStatus {status:?}, got {} {:?}",
            read.status,
            read.body
        );
        match (delivered, read.seconds("deliveryCompleteness")) {
            (false, None) => {}
            (true, Some(completeness)) => {
                // The extract date the first successful delivery covers: the
                // instant the subscription reached `Created`, which is two steps
                // after it was created. A relation between two stored instants, not
                // a measurement of how long this test took.
                let expected = created_at + SETUP_SPAN.saturating_mul(2).as_secs_f64();
                assert!(
                    (completeness - expected).abs() < 1e-3,
                    "case {case:?}: expected deliveryCompleteness at {expected}, got \
                     {completeness}"
                );
            }
            (expected, got) => panic!(
                "case {case:?}: expected an extract date = {expected}, got {got:?} in {:?}",
                read.body
            ),
        }
        // Reading it again changes nothing: the steps were owed by the clock.
        let again = emulator
            .call(
                "getDataSubscription",
                &json!({ "dataSubscriptionIdentifier": identifier }),
            )
            .await;
        assert_eq!(
            (again.string("deliveryStatus"), again.seconds("deliveryCompleteness")),
            (status, read.seconds("deliveryCompleteness")),
            "case {case:?}: a second read must report the same thing, got {:?}",
            again.body
        );
    }
}

#[tokio::test]
async fn a_delete_stops_delivery_immediately_and_leaves_the_listing() {
    let emulator = Emulator::new();
    emulator.stop_clock();
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[3]);

    // Three subscriptions to one dataset, each to its own destination, so the one
    // deleted can be told from the ones left.
    let mut identifiers = Vec::new();
    for index in 0..3 {
        identifiers.push(
            emulator
                .created(&create_body(
                    &dataset_identifier,
                    &bucket(&format!("deliveries-{index}")),
                    &key(&format!("key-{index}")),
                ))
                .await,
        );
    }
    // Past the whole setup, so the delete lands on a subscription that was
    // delivering — "data already delivered stays in the caller's bucket".
    emulator.advance(SETUP_SPAN.saturating_mul(2));

    let deleted = &identifiers[1];
    let first = emulator
        .call(
            "deleteDataSubscription",
            &json!({ "dataSubscriptionIdentifier": deleted }),
        )
        .await;
    assert_eq!(
        (first.status, first.error_code()),
        (200, ""),
        "expected the delete to be served, got {} {:?}",
        first.status,
        first.body
    );

    // It is out of the listing ("deleted subscriptions are not listed") and still
    // readable by ARN, now terminal and stamped.
    let listed = emulator.call("listDataSubscriptions", &json!({})).await;
    assert_eq!(
        listed.page(),
        vec![identifiers[0].clone(), identifiers[2].clone()],
        "a deleted subscription must leave the listing, got {:?}",
        listed.body
    );
    let read = emulator
        .call(
            "getDataSubscription",
            &json!({ "dataSubscriptionIdentifier": deleted }),
        )
        .await;
    assert_eq!(
        (read.status, read.string("deliveryStatus")),
        (200, "Deleted"),
        "a deleted subscription must still be readable by its ARN, got {} {:?}",
        read.status,
        read.body
    );
    let stamped = read
        .seconds("deleteTimestamp")
        .unwrap_or_else(|| panic!("deleteTimestamp is present only on deleted subscriptions: {:?}", read.body));
    assert!(
        read.seconds("deliveryCompleteness").is_some(),
        "what was already delivered is not undone, got {:?}",
        read.body
    );

    // `@idempotent`: "deleting an already-deleted subscription succeeds", and the
    // instant delivery stopped does not move under the repeat.
    emulator.advance(Duration::from_secs(600));
    let second = emulator
        .call(
            "deleteDataSubscription",
            &json!({ "dataSubscriptionIdentifier": deleted }),
        )
        .await;
    assert_eq!(
        (second.status, second.error_code()),
        (200, ""),
        "a repeated delete must succeed, got {} {:?}",
        second.status,
        second.body
    );
    let reread = emulator
        .call(
            "getDataSubscription",
            &json!({ "dataSubscriptionIdentifier": deleted }),
        )
        .await;
    assert_eq!(
        reread.seconds("deleteTimestamp"),
        Some(stamped),
        "the repeat must keep the instant delivery actually stopped, got {:?}",
        reread.body
    );

    // An ARN of the right form that names no subscription of this caller, and one
    // that names another caller's: the same refusal, with the documented sentence.
    let foreign = emulator
        .created(&create_body(
            &dataset_identifier,
            &bucket("someone-elses"),
            &key("key-9"),
        ))
        .await;
    let unknown = format!(
        "{}/DataSubscription/ds-000000000000000",
        dataset_identifier
            .split_once("/Dataset/")
            .map(|(family, _)| family)
            .unwrap_or_default()
    );
    for (case, principal, identifier) in [
        ("an ARN naming no subscription", DEFAULT_PRINCIPAL, unknown.as_str()),
        ("another caller's subscription", "AKIDSOMEONEELSE", foreign.as_str()),
    ] {
        for operation in [
            "getDataSubscription",
            "deleteDataSubscription",
        ] {
            let answer = emulator
                .call_as(
                    principal,
                    operation,
                    &json!({ "dataSubscriptionIdentifier": identifier }),
                )
                .await;
            assert_eq!(
                (answer.status, answer.error_code(), answer.error_message()),
                (404, "ResourceNotFoundException", NOT_FOUND_MESSAGE),
                "case {case:?} on {operation}: expected the modelled 404, got {} {:?}",
                answer.status,
                answer.body
            );
        }
        for operation in ["listTagsForResource", "untagResource", "tagResource"] {
            let mut body = json!({ "resourceArn": identifier });
            if operation == "tagResource" {
                body["tags"] = json!({ "team": "reporting" });
            }
            if operation == "untagResource" {
                body["tagKeys"] = json!(["team"]);
            }
            let answer = emulator.call_as(principal, operation, &body).await;
            assert_eq!(
                (answer.status, answer.error_code(), answer.error_message()),
                (404, "ResourceNotFoundException", NOT_FOUND_MESSAGE),
                "case {case:?} on {operation}: expected the modelled 404, got {} {:?}",
                answer.status,
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn a_client_token_replays_its_subscription_and_rejects_different_parameters() {
    let emulator = Emulator::new();
    emulator.stop_clock();
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[2]);
    let s3 = bucket("deliveries");
    let kms = key("key-1");
    let token = "idempotency-token-1";

    let mut first = create_body(&dataset_identifier, &s3, &kms);
    first["clientToken"] = json!(token);
    first["tags"] = json!({ "team": "reporting", "tier": "gold" });
    let identifier = emulator.created(&first).await;

    // "Reusing a token within 24 hours with the same parameters returns the
    // original subscription": including the tags named in another order, which is
    // the same set.
    let mut replay = create_body(&dataset_identifier, &s3, &kms);
    replay["clientToken"] = json!(token);
    replay["tags"] = json!({ "tier": "gold", "team": "reporting" });
    for attempt in 1..=2 {
        let answer = emulator.call("createDataSubscription", &replay).await;
        assert_eq!(
            (answer.status, answer.identifier()),
            (200, identifier.as_str()),
            "attempt {attempt}: a replay must answer with the original subscription, got {} {:?}",
            answer.status,
            answer.body
        );
    }
    assert_eq!(
        emulator.store().lock().data_subscriptions.subscriptions.len(),
        1,
        "a replay must mint no second subscription"
    );

    // "Reusing it with different parameters is rejected" — one row per parameter
    // the create carries, so no single member decides it alone.
    let other_dataset = dataset("123456789012", SELLER_DATASET_TAILS[4]);
    let cases: [(&str, Value); 5] = [
        ("another dataset", json!(other_dataset)),
        ("another destination", json!("bucket")),
        ("another key", json!("kms")),
        ("another tag value", json!("tag-value")),
        ("one tag fewer", json!("fewer-tags")),
    ];
    for (case, _) in &cases {
        let mut body = create_body(&dataset_identifier, &s3, &kms);
        body["clientToken"] = json!(token);
        body["tags"] = json!({ "team": "reporting", "tier": "gold" });
        match *case {
            "another dataset" => body["datasetIdentifier"] = json!(other_dataset),
            "another destination" => body["s3Arn"] = json!(bucket("elsewhere")),
            "another key" => body["kmsKeyArn"] = json!(key("key-2")),
            "another tag value" => body["tags"] = json!({ "team": "reporting", "tier": "silver" }),
            _ => body["tags"] = json!({ "team": "reporting" }),
        }
        let answer = emulator.call("createDataSubscription", &body).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (409, "IdempotentParameterMismatchException"),
            "case {case:?}: expected the modelled mismatch, got {} {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            emulator.store().lock().data_subscriptions.subscriptions.len(),
            1,
            "case {case:?}: a rejected create must store nothing"
        );
    }

    // Idempotency is one caller's: another caller presenting the same token has a
    // token of its own, and gets its own subscription.
    let other = emulator
        .call_as("AKIDSOMEONEELSE", "createDataSubscription", &replay)
        .await;
    assert_eq!(
        other.status, 200,
        "another caller's identical token is a token of its own, got {:?}",
        other.body
    );
    assert_ne!(
        other.identifier(),
        identifier.as_str(),
        "another caller must get its own subscription, got {:?}",
        other.body
    );

    // Past the documented 24 hours the token answers with nothing, so the next
    // create under it mints again rather than replaying.
    emulator.advance(Duration::from_secs(24 * 60 * 60));
    let lapsed = emulator
        .call(
            "createDataSubscription",
            &{
                let mut body = replay.clone();
                body["s3Arn"] = json!(bucket("after-the-window"));
                body
            },
        )
        .await;
    assert_eq!(
        (lapsed.status, lapsed.error_code()),
        (200, ""),
        "past its day a token must not reject anything, got {} {:?}",
        lapsed.status,
        lapsed.body
    );
}

#[tokio::test]
async fn a_live_subscription_to_the_same_destination_is_a_conflict() {
    // The documented sentence, which is what the conflict says.
    const CONFLICT_MESSAGE: &str = "An active data subscription with the same dataset, delivery \
                                    method, and destination already exists for the caller.";

    let emulator = Emulator::new();
    emulator.stop_clock();
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[5]);
    let other_dataset = dataset("123456789012", SELLER_DATASET_TAILS[6]);
    let s3 = bucket("deliveries");
    let identifier = emulator
        .created(&create_body(&dataset_identifier, &s3, &key("key-1")))
        .await;

    // The conflict is about the dataset, the delivery method and the destination —
    // and about nothing else, so another key to the same destination still
    // conflicts while a different destination or dataset does not.
    let cases: [(&str, &str, &str, u16); 4] = [
        ("the same destination and key", s3.as_str(), "key-1", 409),
        ("the same destination, another key", s3.as_str(), "key-2", 409),
        ("another destination", "elsewhere", "key-1", 200),
        ("another destination again", "elsewhere-too", "key-2", 200),
    ];
    for (case, destination, key_id, status) in cases {
        let target = if destination.starts_with("arn:") {
            destination.to_string()
        } else {
            bucket(destination)
        };
        let answer = emulator
            .call(
                "createDataSubscription",
                &create_body(&dataset_identifier, &target, &key(key_id)),
            )
            .await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected {status}, got {} {:?}",
            answer.status, answer.body
        );
        if status == 409 {
            assert_eq!(
                (answer.error_code(), answer.error_message()),
                ("ConflictException", CONFLICT_MESSAGE),
                "case {case:?}: expected the modelled conflict, got {:?}",
                answer.body
            );
        }
    }

    // Another dataset to the destination already in use is no conflict at all.
    let answer = emulator
        .call(
            "createDataSubscription",
            &create_body(&other_dataset, &s3, &key("key-1")),
        )
        .await;
    assert_eq!(
        (answer.status, answer.error_code()),
        (200, ""),
        "another dataset to the same bucket is its own subscription, got {} {:?}",
        answer.status,
        answer.body
    );

    // "Subscriptions are immutable; delete and recreate to change one": once the
    // live one is gone the same destination is free again.
    let deleted = emulator
        .call(
            "deleteDataSubscription",
            &json!({ "dataSubscriptionIdentifier": identifier }),
        )
        .await;
    assert_eq!(deleted.status, 200, "{:?}", deleted.body);
    let recreated = emulator
        .call(
            "createDataSubscription",
            &create_body(&dataset_identifier, &s3, &key("key-1")),
        )
        .await;
    assert_eq!(
        (recreated.status, recreated.error_code()),
        (200, ""),
        "a deleted subscription holds no destination, got {} {:?}",
        recreated.status,
        recreated.body
    );
    assert_ne!(
        recreated.identifier(),
        identifier.as_str(),
        "recreating mints a new subscription, got {:?}",
        recreated.body
    );
}

#[tokio::test]
async fn the_per_dataset_quota_refuses_a_create_past_it() {
    // The documented sentence, which is what the quota refusal says.
    const QUOTA_MESSAGE: &str = "Creating the data subscription would exceed the per-dataset \
                                 subscription quota for the caller.";

    let emulator = Emulator::new();
    emulator.stop_clock();
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[7]);

    // Up to the quota every create is served; at it, the next one is refused and
    // nothing is stored for it.
    for index in 0..PER_DATASET_QUOTA {
        let answer = emulator
            .call(
                "createDataSubscription",
                &create_body(
                    &dataset_identifier,
                    &bucket(&format!("deliveries-{index}")),
                    &key("key-1"),
                ),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (200, ""),
            "subscription {index} of {PER_DATASET_QUOTA} must be served, got {} {:?}",
            answer.status,
            answer.body
        );
    }
    let held = emulator.store().lock().data_subscriptions.subscriptions.len();
    for attempt in 1..=2 {
        let answer = emulator
            .call(
                "createDataSubscription",
                &create_body(
                    &dataset_identifier,
                    &bucket("one-too-many"),
                    &key("key-1"),
                ),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code(), answer.error_message()),
            (402, "ServiceQuotaExceededException", QUOTA_MESSAGE),
            "attempt {attempt}: expected the modelled quota refusal, got {} {:?}",
            answer.status,
            answer.body
        );
    }
    assert_eq!(
        emulator.store().lock().data_subscriptions.subscriptions.len(),
        held,
        "a refused create must store nothing"
    );

    // The quota is PER dataset, so another dataset is unaffected — and deleting one
    // frees the capacity it held.
    let other = emulator
        .call(
            "createDataSubscription",
            &create_body(
                &dataset(" 123456789012".trim(), SELLER_DATASET_TAILS[8]),
                &bucket("another-dataset"),
                &key("key-1"),
            ),
        )
        .await;
    assert_eq!(
        (other.status, other.error_code()),
        (200, ""),
        "the quota is per dataset, got {} {:?}",
        other.status,
        other.body
    );

    let listed = emulator
        .call("listDataSubscriptions", &json!({ "maxResults": 1 }))
        .await;
    let first = listed
        .page()
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("the listing reports the subscriptions: {:?}", listed.body));
    let freed = emulator
        .call(
            "deleteDataSubscription",
            &json!({ "dataSubscriptionIdentifier": first }),
        )
        .await;
    assert_eq!(freed.status, 200, "{:?}", freed.body);
    let after = emulator
        .call(
            "createDataSubscription",
            &create_body(&dataset_identifier, &bucket("one-too-many"), &key("key-1")),
        )
        .await;
    assert_eq!(
        (after.status, after.error_code()),
        (200, ""),
        "a deleted subscription holds no quota, got {} {:?}",
        after.status,
        after.body
    );
}

/// One row of the tag-edit table: what the case is, the operation that makes the
/// edit, the members it adds to the request, and the whole tag set the edit must
/// leave on the subscription.
type TagEdit = (&'static str, &'static str, Value, Vec<(&'static str, &'static str)>);

#[tokio::test]
async fn tags_are_added_overwritten_and_removed() {    let emulator = Emulator::new();
    emulator.stop_clock();
    let identifier = emulator
        .created(&{
            let mut body = create_body(
                &dataset("123456789012", SELLER_DATASET_TAILS[0]),
                &bucket("deliveries"),
                &key("key-1"),
            );
            body["tags"] = json!({ "team": "reporting", "tier": "gold" });
            body
        })
        .await;

    // Each row is one edit and the whole tag set it must leave: adding a key,
    // overwriting one, adding and overwriting together, removing a key the
    // subscription holds, removing one it does not, and removing several at once.
    let edits: [TagEdit; 6] = [
        (
            "add a key",
            "tagResource",
            json!({ "tags": { "owner": "seller" } }),
            vec![("owner", "seller"), ("team", "reporting"), ("tier", "gold")],
        ),
        (
            "overwrite a key",
            "tagResource",
            json!({ "tags": { "tier": "silver" } }),
            vec![("owner", "seller"), ("team", "reporting"), ("tier", "silver")],
        ),
        (
            "add and overwrite together, with an empty value",
            "tagResource",
            json!({ "tags": { "tier": "", "region": "eu" } }),
            vec![
                ("owner", "seller"),
                ("region", "eu"),
                ("team", "reporting"),
                ("tier", ""),
            ],
        ),
        (
            "remove a key it holds",
            "untagResource",
            json!({ "tagKeys": ["tier"] }),
            vec![("owner", "seller"), ("region", "eu"), ("team", "reporting")],
        ),
        (
            "remove a key it does not hold",
            "untagResource",
            json!({ "tagKeys": ["tier"] }),
            vec![("owner", "seller"), ("region", "eu"), ("team", "reporting")],
        ),
        (
            "remove several at once",
            "untagResource",
            json!({ "tagKeys": ["owner", "region", "team"] }),
            vec![],
        ),
    ];
    for (case, operation, patch, expected) in edits {
        let mut body = json!({ "resourceArn": identifier });
        if let Some(members) = patch.as_object() {
            for (member, value) in members {
                body[member] = value.clone();
            }
        }
        let answer = emulator.call(operation, &body).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (200, ""),
            "case {case:?}: expected the edit to be served, got {} {:?}",
            answer.status,
            answer.body
        );
        let listed = emulator
            .call(
                "listTagsForResource",
                &json!({ "resourceArn": identifier }),
            )
            .await;
        let want: BTreeMap<String, String> = expected
            .into_iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        assert_eq!(
            (listed.status, listed.tags()),
            (200, want),
            "case {case:?}: expected the tags the edit leaves, got {} {:?}",
            listed.status,
            listed.body
        );
    }

    // `tags` is @required on the output, so a subscription holding none is
    // reported with an empty map rather than with the member absent.
    let listed = emulator
        .call(
            "listTagsForResource",
            &json!({ "resourceArn": identifier }),
        )
        .await;
    assert!(
        listed.body["tags"].is_object(),
        "tags is @required, got {:?}",
        listed.body
    );
}

#[tokio::test]
async fn a_tag_key_under_the_prefix_aws_reserves_is_refused() {
    let emulator = Emulator::new();
    emulator.stop_clock();
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[1]);
    let identifier = emulator
        .created(&create_body(
            &dataset_identifier,
            &bucket("deliveries"),
            &key("key-1"),
        ))
        .await;

    // "Keys beginning with the reserved `aws:` prefix are rejected" — the
    // reservation is of the prefix, so no spelling of it is the caller's, while a
    // key that merely CONTAINS it is.
    let refused = [
        "aws:cloudformation:stack-name",
        "aws:",
        "AWS:tier",
        "Aws:Team",
    ];
    let allowed = ["awsome", "team:aws:", "my-aws:key", "aws", "AWS"];

    for operation in ["tagResource", "createDataSubscription"] {
        for key_name in refused {
            let body = if operation == "tagResource" {
                json!({ "resourceArn": identifier, "tags": { key_name: "x" } })
            } else {
                let mut body = create_body(
                    &dataset_identifier,
                    &bucket("another-bucket"),
                    &key("key-2"),
                );
                body["tags"] = json!({ key_name: "x" });
                body
            };
            let answer = emulator.call(operation, &body).await;
            assert_eq!(
                (answer.status, answer.error_code()),
                (400, "BadRequestException"),
                "case {key_name:?} on {operation}: expected the modelled 400, got {} {:?}",
                answer.status,
                answer.body
            );
            assert!(
                answer.error_message().contains(key_name),
                "case {key_name:?} on {operation}: the refusal must name the key it refused, \
                 got {:?}",
                answer.error_message()
            );
        }
    }
    for key_name in allowed {
        let answer = emulator
            .call(
                "tagResource",
                &json!({ "resourceArn": identifier, "tags": { key_name: "x" } }),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (200, ""),
            "case {key_name:?}: a key outside the reserved prefix is the caller's own, got {} {:?}",
            answer.status,
            answer.body
        );
    }
    // Nothing a refused edit named was stored, and the keys the rows above allowed
    // are all there.
    let listed = emulator
        .call(
            "listTagsForResource",
            &json!({ "resourceArn": identifier }),
        )
        .await;
    let held = listed.tags();
    for key_name in refused {
        assert!(
            !held.contains_key(key_name),
            "case {key_name:?}: a refused edit must store nothing, got {held:?}"
        );
    }
    for key_name in allowed {
        assert!(
            held.contains_key(key_name),
            "case {key_name:?}: an allowed key must be stored, got {held:?}"
        );
    }
}

#[tokio::test]
async fn an_edit_past_the_modelled_tag_bound_is_refused() {
    let emulator = Emulator::new();
    emulator.stop_clock();
    let identifier = emulator
        .created(&create_body(
            &dataset("123456789012", SELLER_DATASET_TAILS[0]),
            &bucket("deliveries"),
            &key("key-1"),
        ))
        .await;

    // Right up to `TagMap`'s own `@length(max: 50)` every edit is served; the one
    // that would take the subscription past it is refused, and overwriting a key
    // it already holds is not an addition at all.
    for index in 0..MAX_TAGS {
        let answer = emulator
            .call(
                "tagResource",
                &json!({ "resourceArn": identifier, "tags": { format!("key-{index}"): "x" } }),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (200, ""),
            "tag {index} of {MAX_TAGS}: expected the edit to be served, got {} {:?}",
            answer.status,
            answer.body
        );
    }
    let over = emulator
        .call(
            "tagResource",
            &json!({ "resourceArn": identifier, "tags": { "one-too-many": "x" } }),
        )
        .await;
    assert_eq!(
        (over.status, over.error_code()),
        (400, "BadRequestException"),
        "expected the modelled 400 past the bound, got {} {:?}",
        over.status,
        over.body
    );
    let overwrite = emulator
        .call(
            "tagResource",
            &json!({ "resourceArn": identifier, "tags": { "key-0": "y" } }),
        )
        .await;
    assert_eq!(
        (overwrite.status, overwrite.error_code()),
        (200, ""),
        "overwriting a key the subscription holds adds nothing, got {} {:?}",
        overwrite.status,
        overwrite.body
    );
    let listed = emulator
        .call(
            "listTagsForResource",
            &json!({ "resourceArn": identifier }),
        )
        .await;
    assert_eq!(
        listed.tags().len(),
        MAX_TAGS,
        "the subscription must hold exactly the tags the served edits left, got {:?}",
        listed.body
    );
}

#[tokio::test]
async fn a_listing_pages_in_creation_order_over_this_callers_subscriptions_only() {
    let emulator = Emulator::new();
    emulator.stop_clock();
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[2]);

    // Five subscriptions, created in a known order, which is the order every page
    // size below must reproduce.
    let mut created = Vec::new();
    for index in 0..5 {
        created.push(
            emulator
                .created(&create_body(
                    &dataset_identifier,
                    &bucket(&format!("deliveries-{index}")),
                    &key("key-1"),
                ))
                .await,
        );
    }
    // Another caller's subscription, which must appear in no page of this one's.
    let foreign = emulator
        .call_as(
            "AKIDSOMEONEELSE",
            "createDataSubscription",
            &create_body(&dataset_identifier, &bucket("theirs"), &key("key-1")),
        )
        .await;
    assert_eq!(foreign.status, 200, "{:?}", foreign.body);

    // Every page size from one entry to one past the whole set, plus a listing that
    // names none at all.
    for page_size in [None, Some(1), Some(2), Some(3), Some(5), Some(6), Some(100)] {
        let case = page_size;
        let mut walked: Vec<String> = Vec::new();
        let mut next: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut body = json!({});
            if let Some(size) = page_size {
                body["maxResults"] = json!(size);
            }
            if let Some(token) = next.as_deref() {
                body["nextToken"] = json!(token);
            }
            let answer = emulator.call("listDataSubscriptions", &body).await;
            assert_eq!(
                (answer.status, answer.error_code()),
                (200, ""),
                "case {case:?} page {pages}: expected the listing to be served, got {} {:?}",
                answer.status,
                answer.body
            );
            let page = answer.page();
            assert!(
                page.len() <= page_size.unwrap_or(100) as usize,
                "case {case:?} page {pages}: expected at most {:?} entries, got {}",
                page_size,
                page.len()
            );
            walked.extend(page);
            next = answer.next_token().map(str::to_string);
            pages += 1;
            if next.is_none() {
                break;
            }
            assert!(
                pages <= 10,
                "case {case:?}: the listing must end, walked {walked:?}"
            );
        }
        assert_eq!(
            walked, created,
            "case {case:?}: expected every subscription once in creation order"
        );
        assert!(
            !walked.contains(&foreign.identifier().to_string()),
            "case {case:?}: another caller's subscription must appear in no page"
        );
    }

    // A caller with nothing gets an empty list rather than an error.
    let empty = emulator
        .call_as("AKIDNOBODY", "listDataSubscriptions", &json!({}))
        .await;
    assert_eq!(
        (empty.status, empty.page(), empty.next_token()),
        (200, Vec::new(), None),
        "a caller with no subscription gets an empty list, got {:?}",
        empty.body
    );

    // A `nextToken` this listing never issued names no page: one the caller
    // assembled, one of the shape a minted token has, and one minted for ANOTHER
    // caller's listing.
    let theirs = emulator
        .call_as(
            "AKIDSOMEONEELSE",
            "listDataSubscriptions",
            &json!({ "maxResults": 1 }),
        )
        .await;
    let mut forged: Vec<String> = vec![
        "not-a-token".to_string(),
        "00".repeat(40),
        "ff".repeat(40),
    ];
    let mine = emulator
        .call("listDataSubscriptions", &json!({ "maxResults": 1 }))
        .await;
    if let Some(token) = mine.next_token() {
        // The same token with a single character changed: only the authenticator
        // can refuse this one.
        let mut tampered: Vec<char> = token.chars().collect();
        if let Some(first) = tampered.first_mut() {
            *first = if *first == 'a' { 'b' } else { 'a' };
        }
        forged.push(tampered.into_iter().collect());
    }
    if let Some(token) = theirs.next_token() {
        forged.push(token.to_string());
    }
    for token in forged {
        let answer = emulator
            .call("listDataSubscriptions", &json!({ "nextToken": token }))
            .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, "BadRequestException"),
            "case {token:?}: a token this listing never issued names no page, got {} {:?}",
            answer.status,
            answer.body
        );
    }
}

#[tokio::test]
async fn the_models_own_constraints_are_refused_at_the_boundary() {
    // Each row violates a constraint the model declares, so it never reaches a
    // handler: it comes back as the boundary's `ValidationException`, and never as
    // a 501.
    let dataset_identifier = dataset("123456789012", SELLER_DATASET_TAILS[0]);
    let cases: [(&str, &str, Value); 10] = [
        (
            "a dataset outside the ARN pattern",
            "createDataSubscription",
            create_body(
                "arn:aws:aws-marketplace::123456789012:AWSMarketplace/ReportingData/Nope_V1/Dataset/Nope_V1",
                &bucket("deliveries"),
                &key("key-1"),
            ),
        ),
        (
            "an account id that is not twelve digits",
            "createDataSubscription",
            create_body(
                &dataset("12345678901", SELLER_DATASET_TAILS[0]),
                &bucket("deliveries"),
                &key("key-1"),
            ),
        ),
        (
            "a delivery method the enum does not carry",
            "createDataSubscription",
            json!({
                "datasetIdentifier": dataset_identifier,
                "deliveryMethod": "FTP",
                "s3Arn": bucket("deliveries"),
                "kmsKeyArn": key("key-1"),
            }),
        ),
        (
            "an s3Arn outside its pattern",
            "createDataSubscription",
            create_body(&dataset_identifier, "arn:aws:s3:::A", &key("key-1")),
        ),
        (
            "a kmsKeyArn outside its pattern",
            "createDataSubscription",
            create_body(
                &dataset_identifier,
                &bucket("deliveries"),
                "arn:aws:kms:us-east-1:123456789012:alias/one",
            ),
        ),
        (
            "no datasetIdentifier at all",
            "createDataSubscription",
            json!({
                "deliveryMethod": "S3",
                "s3Arn": bucket("deliveries"),
                "kmsKeyArn": key("key-1"),
            }),
        ),
        (
            "a subscription ARN outside its pattern",
            "getDataSubscription",
            json!({ "dataSubscriptionIdentifier": dataset_identifier }),
        ),
        (
            "maxResults below the published range",
            "listDataSubscriptions",
            json!({ "maxResults": 0 }),
        ),
        (
            "maxResults above the published range",
            "listDataSubscriptions",
            json!({ "maxResults": 101 }),
        ),
        (
            "an empty nextToken",
            "listDataSubscriptions",
            json!({ "nextToken": "" }),
        ),
    ];

    let emulator = Emulator::new();
    for (case, operation, body) in cases {
        let answer = emulator.call(operation, &body).await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (400, "ValidationException"),
            "case {case:?} on {operation}: expected the boundary's 400 ValidationException, got \
             {} {:?}",
            answer.status,
            answer.body
        );
    }

    // And the bounds the range publishes are themselves served.
    for max_results in [1, 100] {
        let answer = emulator
            .call(
                "listDataSubscriptions",
                &json!({ "maxResults": max_results }),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code()),
            (200, ""),
            "case maxResults {max_results}: a published bound must be served, got {} {:?}",
            answer.status,
            answer.body
        );
    }
}
