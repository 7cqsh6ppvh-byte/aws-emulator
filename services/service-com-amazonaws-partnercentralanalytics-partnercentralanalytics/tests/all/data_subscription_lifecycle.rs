// SPDX-License-Identifier: CC0-1.0

//! End-to-end coverage for the PartnerCentral Analytics data-subscription
//! lifecycle: `CreateDataSubscription`, `GetDataSubscription`,
//! `ListDataSubscriptions`, `TagResource`, `ListTagsForResource` and
//! `DeleteDataSubscription`, driven over the wire through the same router the
//! production entrypoint serves.
//!
//! Every table row is a different input along what the rule under test
//! generalises over (catalog, dataset name, destination, tag count, page size,
//! which parameter of a repeated create differs, how far the clock has moved),
//! not a rename of one case.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_partnercentralanalytics_partnercentralanalytics as pca;
use service_com_amazonaws_partnercentralanalytics_partnercentralanalytics::state::{
    DELIVERY_STATE_CANCELLED, DELIVERY_STATUS_SPAN, MAX_SUBSCRIPTIONS, MAX_TAGS_PER_RESOURCE,
    SUBSCRIPTION_ID_BODY_LEN, SUBSCRIPTION_ID_PREFIX,
};
use service_com_amazonaws_partnercentralanalytics_partnercentralanalytics::ComAmazonawsPartnercentralanalyticsPartnercentralanalyticsState as AnalyticsState;

/// The account every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// This service's SigV4 signing name, which is the router's route key for it
/// (`OPERATIONS.md`: "sigv4 signing name: `partnercentral`").
const SIGNING_NAME: &str = "partnercentral";

/// The two values `Catalog`'s `^(AWS|Sandbox)$` pattern admits.
const CATALOGS: &[&str] = &["AWS", "Sandbox"];

/// The one value `DeliveryMethod` declares, read off the crate's generated
/// catalog rather than written out here.
fn delivery_method() -> &'static str {
    pca::ops::types::DELIVERY_METHOD_VALUES
        .first()
        .copied()
        .expect("DeliveryMethod declares at least one value")
}

/// One emulator, one shared engine: exactly what the router hands every handler.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Pin authentication off so the suite does not depend on the process setting.
        router.set_request_authentication(false);
        router.register_service(pca::EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// One call to `operation`, as a client on the wire makes it.
    async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTESTPCA/20260101/us-east-1/{SIGNING_NAME}/\
             aws4_request, SignedHeaders=host;x-amz-date, Signature=deadbeef"
        );
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("http://localhost/{operation}"))
            .header("content-type", "application/json")
            .header("authorization", authorization)
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = response.into_body();
        let parsed = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// A call that must have answered 200, and its body.
    async fn ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, answer) = self.call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} must answer 200, got {status} {answer}"
        );
        answer
    }

    /// A call that must have answered `status` with the error code `code`.
    async fn refused(&self, case: &str, operation: &str, body: &Value, status: u16, code: &str) {
        let (actual, answer) = self.call(operation, body).await;
        assert_eq!(
            actual, status,
            "case {case:?}: {operation} must answer HTTP {status} {code}, got {actual} {answer}"
        );
        assert_eq!(
            error_code(&answer),
            code,
            "case {case:?}: {operation} must answer the error code {code}, got {answer}"
        );
    }

    /// Create one subscription and answer its `dataSubscriptionIdentifier`.
    async fn create(&self, case: &str, request: &Value) -> String {
        let created = self.ok(case, "CreateDataSubscription", request).await;
        str_member(case, &created, "dataSubscriptionIdentifier")
    }

    /// Move one stored subscription's create instant `back` into the past, which
    /// is how this suite drives the lifecycle clock instead of waiting for it.
    fn backdate(&self, case: &str, arn: &str, back: Duration) {
        let state = self.engine.state::<AnalyticsState>();
        let mut store = state.lock();
        let subscription = store
            .subscriptions
            .get_mut(arn)
            .unwrap_or_else(|| panic!("case {case:?}: the store must hold {arn}"));
        subscription.create_timestamp = SystemTime::now()
            .checked_sub(back)
            .unwrap_or(SystemTime::UNIX_EPOCH);
    }
}

/// The error code a restJson1 failure carries.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        // An `__type` may be namespaced (`com.amazonaws…#Code`); the code is the
        // last segment.
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn str_member(case: &str, body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: member {member} missing from {body}"))
        .to_string()
}

fn number_member(case: &str, body: &Value, member: &str) -> f64 {
    body.get(member)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: member {member} missing from {body}"))
}

fn tag_map(case: &str, body: &Value, member: &str) -> BTreeMap<String, String> {
    let raw = body
        .get(member)
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("case {case:?}: member {member} missing from {body}"));
    raw.iter()
        .map(|(key, value)| {
            (
                key.clone(),
                value
                    .as_str()
                    .unwrap_or_else(|| panic!("case {case:?}: tag {key} must be a string"))
                    .to_string(),
            )
        })
        .collect()
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64()
}

/// The `dataSubscriptionIdentifier` pattern, checked segment by segment:
/// `^arn:aws:partnercentral::[0-9]{12}:catalog/(AWS|Sandbox)/ReportingData/[\w]+/
/// DataSubscription/ds-[0-9a-z]{15}$`.
fn assert_identifier(case: &str, arn: &str, catalog: &str, dataset: &str) {
    let expected_prefix = format!(
        "arn:aws:partnercentral::{ACCOUNT}:catalog/{catalog}/ReportingData/{dataset}/\
         DataSubscription/"
    );
    let id = arn.strip_prefix(&expected_prefix).unwrap_or_else(|| {
        panic!("case {case:?}: identifier {arn} must start with {expected_prefix}")
    });
    let body = id
        .strip_prefix(SUBSCRIPTION_ID_PREFIX)
        .unwrap_or_else(|| panic!("case {case:?}: id {id} must start with {SUBSCRIPTION_ID_PREFIX}"));
    assert_eq!(
        body.len(),
        SUBSCRIPTION_ID_BODY_LEN,
        "case {case:?}: id {id} must carry {SUBSCRIPTION_ID_BODY_LEN} characters after the prefix"
    );
    assert!(
        body.bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase()),
        "case {case:?}: id {id} must match ^ds-[0-9a-z]{{15}}$"
    );
}

/// The statuses a live subscription can be in: `DeliveryStatus`'s create
/// lifecycle, which excludes `Deleted` and the two failure values.
const LIVE_STATUSES: &[&str] = &["Initiated", "Pending", "Created"];

/// One create request, with every required member and nothing else.
fn create_request(catalog: &str, dataset: &str, bucket: &str, key_region: &str) -> Value {
    json!({
        "catalog": catalog,
        "datasetName": dataset,
        "deliveryMethod": delivery_method(),
        "s3Arn": format!("arn:aws:s3:::{bucket}"),
        "kmsKeyArn": format!("arn:aws:kms:{key_region}:123456789012:key/abcd-1234-ef56"),
    })
}

/// `request` with `member` set to `value`.
fn with(request: &Value, member: &str, value: Value) -> Value {
    let mut object: Map<String, Value> = request
        .as_object()
        .cloned()
        .expect("a create request is a JSON object");
    object.insert(member.to_string(), value);
    Value::Object(object)
}

// ---------------------------------------------------------------------------

#[tokio::test]
async fn create_persists_every_member_and_get_reads_it_back() {
    let emulator = Emulator::new();
    // Rows differ along catalog, dataset-name form and length, bucket-name form,
    // KMS key Region and tag count — every axis the create's members range over.
    let cases: &[(&str, &str, &str, &str, Value)] = &[
        ("AWS", "PartnerOpportunities", "my-analytics-bucket", "us-east-1", json!({"team": "analytics"})),
        ("Sandbox", "a", "abc", "eu-west-1", json!({})),
        ("AWS", "dataset_1", "my.bucket-with.dots", "ap-southeast-2", Value::Null),
        (
            "Sandbox",
            "Partner_Funding_Claims_2026",
            "a-very-long-bucket-name-that-is-still-within-the-modelled-bound",
            "us-west-2",
            json!({"env": "prod", "owner": "pca", "cost-center": "", "team": "analytics"}),
        ),
    ];

    for (catalog, dataset, bucket, key_region, tags) in cases {
        let case = format!("{catalog}/{dataset}/{bucket}");
        let mut request = create_request(catalog, dataset, bucket, key_region);
        if !tags.is_null() {
            request = with(&request, "tags", tags.clone());
        }

        let before = now_secs();
        let arn = emulator.create(&case, &request).await;
        let after = now_secs();
        assert_identifier(&case, &arn, catalog, dataset);

        let got = emulator
            .ok(
                &case,
                "GetDataSubscription",
                &json!({"catalog": catalog, "dataSubscriptionIdentifier": arn}),
            )
            .await;

        assert_eq!(
            str_member(&case, &got, "dataSubscriptionIdentifier"),
            arn,
            "case {case:?}: the get must answer the identifier the create minted, got {got}"
        );
        for (member, expected) in [
            ("catalog", (*catalog).to_string()),
            ("datasetName", (*dataset).to_string()),
            ("deliveryMethod", delivery_method().to_string()),
            ("s3Arn", format!("arn:aws:s3:::{bucket}")),
            (
                "kmsKeyArn",
                format!("arn:aws:kms:{key_region}:123456789012:key/abcd-1234-ef56"),
            ),
        ] {
            assert_eq!(
                str_member(&case, &got, member),
                expected,
                "case {case:?}: member {member} must read back as created, got {got}"
            );
        }

        let created_at = number_member(&case, &got, "createTimestamp");
        assert!(
            created_at >= before - 60.0 && created_at <= after + 60.0,
            "case {case:?}: createTimestamp {created_at} must be the instant of the create, \
             between {before} and {after}"
        );

        let status = str_member(&case, &got, "deliveryStatus");
        assert!(
            LIVE_STATUSES.contains(&status.as_str()),
            "case {case:?}: a live subscription's deliveryStatus must be one of \
             {LIVE_STATUSES:?}, got {status:?}"
        );
        for absent in [
            "deleteTimestamp",
            "deliveryState",
            "deliveryCompleteness",
            "deliveredThrough",
            "lastDeliveryTime",
            "initialDeliveryProgress",
        ] {
            assert!(
                got.get(absent).is_none_or(Value::is_null),
                "case {case:?}: member {absent} must be absent on a subscription nothing has \
                 been delivered for, got {got}"
            );
        }

        let listed = emulator
            .ok(
                &case,
                "ListTagsForResource",
                &json!({"catalog": catalog, "resourceArn": arn}),
            )
            .await;
        let expected_tags: BTreeMap<String, String> = tags
            .as_object()
            .map(|tags| {
                tags.iter()
                    .map(|(key, value)| {
                        (key.clone(), value.as_str().unwrap_or_default().to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            tag_map(&case, &listed, "tags"),
            expected_tags,
            "case {case:?}: the tags of the create must read back exactly, got {listed}"
        );
    }
}

#[tokio::test]
async fn two_creates_mint_two_subscriptions_with_distinct_identifiers() {
    let emulator = Emulator::new();
    let mut minted = BTreeSet::new();
    for index in 0..8 {
        let case = format!("create #{index}");
        let request = create_request("AWS", "PartnerOpportunities", "shared-bucket", "us-east-1");
        let arn = emulator.create(&case, &request).await;
        assert!(
            minted.insert(arn.clone()),
            "case {case:?}: identifier {arn} was minted twice"
        );
    }
}

#[tokio::test]
async fn a_repeated_client_token_returns_the_first_subscription() {
    let emulator = Emulator::new();
    // One row per axis the idempotency rule ranges over: how many tags the
    // create carried, and whether the token was first used in the other catalog.
    let cases: &[(&str, &str, &str, Value)] = &[
        ("AWS", "PartnerOpportunities", "tok-1", json!({"team": "analytics"})),
        ("AWS", "Billing_Extracts", "tok~2!", json!({})),
        ("Sandbox", "PartnerOpportunities", "tok-1", json!({"team": "analytics"})),
    ];

    for (catalog, dataset, token, tags) in cases {
        let case = format!("{catalog}/{dataset}/{token}");
        let request = with(
            &with(
                &create_request(catalog, dataset, "idempotent-bucket", "us-east-1"),
                "clientToken",
                json!(token),
            ),
            "tags",
            tags.clone(),
        );

        let first = emulator.create(&case, &request).await;
        let again = emulator.create(&case, &request).await;
        assert_eq!(
            again, first,
            "case {case:?}: repeating a clientToken with identical parameters must answer the \
             first identifier"
        );

        let listed = emulator
            .ok(
                &case,
                "ListDataSubscriptions",
                &json!({"catalog": catalog}),
            )
            .await;
        let summaries = listed
            .get("dataSubscriptions")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: dataSubscriptions missing from {listed}"));
        let matching = summaries
            .iter()
            .filter(|summary| {
                summary.get("dataSubscriptionIdentifier").and_then(Value::as_str) == Some(&first)
            })
            .count();
        assert_eq!(
            matching, 1,
            "case {case:?}: the retried create must have minted no second subscription, got \
             {listed}"
        );
    }
}

#[tokio::test]
async fn a_client_token_reused_with_other_parameters_is_refused() {
    let emulator = Emulator::new();
    let token = "tok-mismatch";
    let first = with(
        &with(
            &create_request("AWS", "PartnerOpportunities", "first-bucket", "us-east-1"),
            "clientToken",
            json!(token),
        ),
        "tags",
        json!({"team": "analytics"}),
    );
    let original = emulator.create("the first create", &first).await;

    // One row per parameter of the create: each must be part of what the token
    // is compared against.
    let cases: &[(&str, Value)] = &[
        ("datasetName", json!("Billing_Extracts")),
        ("s3Arn", json!("arn:aws:s3:::second-bucket")),
        (
            "kmsKeyArn",
            json!("arn:aws:kms:eu-west-1:123456789012:key/0000-1111"),
        ),
        ("tags", json!({"team": "finance"})),
        ("tags", json!({})),
    ];

    for (member, value) in cases {
        let case = format!("differing {member}");
        let differing = with(&first, member, value.clone());
        emulator
            .refused(
                &case,
                "CreateDataSubscription",
                &differing,
                409,
                "IdempotentParameterMismatchException",
            )
            .await;
    }

    // The refused retries stored nothing: the token still resolves to the one
    // subscription the first create minted.
    let again = emulator.create("the replayed create", &first).await;
    assert_eq!(
        again, original,
        "the original create must still be what this clientToken answers"
    );
    let state = emulator.engine.state::<AnalyticsState>();
    let held = state.lock().subscriptions.len();
    assert_eq!(
        held, 1,
        "a mismatching retry must store no subscription, got {held} in the store"
    );
}

#[tokio::test]
async fn list_pages_in_creation_order_and_round_trips_the_next_token() {
    let emulator = Emulator::new();
    let mut expected: Vec<String> = Vec::new();
    for index in 0..7 {
        let case = format!("seed #{index}");
        let request = create_request(
            "AWS",
            "PartnerOpportunities",
            &format!("bucket-{index}"),
            "us-east-1",
        );
        expected.push(emulator.create(&case, &request).await);
    }
    // A subscription of the other catalog must never appear in this one's list.
    let sandboxed = emulator
        .create(
            "the sandbox seed",
            &create_request("Sandbox", "PartnerOpportunities", "bucket-sandbox", "us-east-1"),
        )
        .await;

    // Rows differ along page size: one item at a time, an uneven split, the
    // whole collection, more than the collection holds, and no maxResults at all.
    for page_size in [None, Some(1), Some(2), Some(3), Some(7), Some(100)] {
        let case = format!("maxResults {page_size:?}");
        let mut seen: Vec<String> = Vec::new();
        let mut next: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut request = json!({"catalog": "AWS"});
            if let Some(size) = page_size {
                request = with(&request, "maxResults", json!(size));
            }
            if let Some(token) = next.as_ref() {
                request = with(&request, "nextToken", json!(token));
            }
            let answer = emulator.ok(&case, "ListDataSubscriptions", &request).await;
            let summaries = answer
                .get("dataSubscriptions")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case:?}: dataSubscriptions missing from {answer}"))
                .clone();
            if let Some(size) = page_size {
                assert!(
                    i64::try_from(summaries.len()).unwrap_or(i64::MAX) <= i64::from(size),
                    "case {case:?}: a page must hold at most {size} items, got {}",
                    summaries.len()
                );
            }
            for summary in &summaries {
                let identifier = str_member(&case, summary, "dataSubscriptionIdentifier");
                assert_eq!(
                    str_member(&case, summary, "datasetName"),
                    "PartnerOpportunities",
                    "case {case:?}: a summary must carry the stored dataset name, got {summary}"
                );
                assert!(
                    summary.get("deliveryState").is_none_or(Value::is_null),
                    "case {case:?}: a live subscription's deliveryState must be absent, got \
                     {summary}"
                );
                seen.push(identifier);
            }
            pages += 1;
            assert!(
                pages <= 16,
                "case {case:?}: paging must terminate, stopped after {pages} pages"
            );
            next = answer
                .get("nextToken")
                .and_then(Value::as_str)
                .map(str::to_string);
            if next.is_none() {
                break;
            }
        }

        assert_eq!(
            seen, expected,
            "case {case:?}: paging must answer every subscription of the catalog exactly once, \
             in creation order"
        );
        assert!(
            !seen.contains(&sandboxed),
            "case {case:?}: the Sandbox subscription {sandboxed} must not be listed under AWS"
        );
    }

    // A token this query never issued is refused rather than silently served the
    // whole collection from the start.
    for token in ["ds-000000000000000", "not-a-cursor"] {
        emulator
            .refused(
                &format!("nextToken {token}"),
                "ListDataSubscriptions",
                &json!({"catalog": "AWS", "nextToken": token}),
                400,
                "BadRequestException",
            )
            .await;
    }
}

#[tokio::test]
async fn tag_resource_adds_and_overwrites_what_list_tags_reports() {
    let emulator = Emulator::new();
    let request = with(
        &create_request("AWS", "PartnerOpportunities", "tagged-bucket", "us-east-1"),
        "tags",
        json!({"team": "analytics"}),
    );
    let arn = emulator.create("the tagged create", &request).await;

    // Each row is a write and the whole tag set it must leave behind: a new key,
    // an overwrite of an existing one, several at once, an empty write, and a
    // value the model admits at its lower bound.
    let cases: &[(Value, &[(&str, &str)])] = &[
        (json!({"env": "prod"}), &[("env", "prod"), ("team", "analytics")]),
        (
            json!({"team": "platform"}),
            &[("env", "prod"), ("team", "platform")],
        ),
        (
            json!({"owner": "pca", "tier": "gold"}),
            &[
                ("env", "prod"),
                ("owner", "pca"),
                ("team", "platform"),
                ("tier", "gold"),
            ],
        ),
        (
            json!({}),
            &[
                ("env", "prod"),
                ("owner", "pca"),
                ("team", "platform"),
                ("tier", "gold"),
            ],
        ),
        (
            json!({"owner": ""}),
            &[
                ("env", "prod"),
                ("owner", ""),
                ("team", "platform"),
                ("tier", "gold"),
            ],
        ),
    ];

    for (write, expected) in cases {
        let case = format!("TagResource {write}");
        emulator
            .ok(
                &case,
                "TagResource",
                &json!({"catalog": "AWS", "resourceArn": arn, "tags": write}),
            )
            .await;
        let listed = emulator
            .ok(
                &case,
                "ListTagsForResource",
                &json!({"catalog": "AWS", "resourceArn": arn}),
            )
            .await;
        let expected: BTreeMap<String, String> = expected
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        assert_eq!(
            tag_map(&case, &listed, "tags"),
            expected,
            "case {case:?}: ListTagsForResource must report exactly what is stored, got {listed}"
        );
    }
}

#[tokio::test]
async fn a_reserved_tag_key_is_refused_and_stores_nothing() {
    let emulator = Emulator::new();
    let arn = emulator
        .create(
            "the create to tag",
            &create_request("AWS", "PartnerOpportunities", "reserved-bucket", "us-east-1"),
        )
        .await;

    // `TagMap` documents the rule: "Keys beginning with the reserved `aws:`
    // prefix are rejected on write". Rows vary the case of the prefix and mix a
    // reserved key with an admissible one.
    for reserved in [
        json!({"aws:cloudformation:stack-name": "demo"}),
        json!({"AWS:Reserved": "demo"})  ,
        json!({"team": "analytics", "aws:createdBy": "demo"}),
    ] {
        let case = format!("reserved {reserved}");
        emulator
            .refused(
                &case,
                "TagResource",
                &json!({"catalog": "AWS", "resourceArn": arn, "tags": reserved}),
                400,
                "BadRequestException",
            )
            .await;
        emulator
            .refused(
                &case,
                "CreateDataSubscription",
                &with(
                    &create_request("AWS", "Reserved_Tags", "reserved-bucket-2", "us-east-1"),
                    "tags",
                    reserved.clone(),
                ),
                400,
                "BadRequestException",
            )
            .await;
    }

    let listed = emulator
        .ok(
            "after the refusals",
            "ListTagsForResource",
            &json!({"catalog": "AWS", "resourceArn": arn}),
        )
        .await;
    assert_eq!(
        tag_map("after the refusals", &listed, "tags"),
        BTreeMap::new(),
        "a refused tag write must store no tag at all, got {listed}"
    );
    let state = emulator.engine.state::<AnalyticsState>();
    let held = state.lock().subscriptions.len();
    assert_eq!(
        held, 1,
        "a refused create must store no subscription, got {held} in the store"
    );
}

#[tokio::test]
async fn the_tag_map_is_bounded_and_a_write_past_the_ceiling_is_refused() {
    let emulator = Emulator::new();
    // A map exactly AT the ceiling is accepted and stored whole.
    let at_bound: Map<String, Value> = (0..MAX_TAGS_PER_RESOURCE)
        .map(|index| (format!("key-{index:03}"), json!("held")))
        .collect();
    let arn = emulator
        .create(
            "a create at the tag ceiling",
            &with(
                &create_request("AWS", "PartnerOpportunities", "tag-bound-bucket", "us-east-1"),
                "tags",
                Value::Object(at_bound.clone()),
            ),
        )
        .await;
    let listed = emulator
        .ok(
            "a create at the tag ceiling",
            "ListTagsForResource",
            &json!({"catalog": "AWS", "resourceArn": arn}),
        )
        .await;
    let stored = tag_map("a create at the tag ceiling", &listed, "tags");
    assert_eq!(
        stored.len(),
        MAX_TAGS_PER_RESOURCE,
        "a create at the ceiling must store every tag, got {listed}"
    );

    // Rows: a write that only overwrites keys already held stays at the ceiling
    // and is accepted; one that would add a key past it is refused, whether it
    // adds one key or many.
    let overwrite = json!({"key-000": "overwritten", "key-001": "overwritten"});
    emulator
        .ok(
            "an overwrite at the ceiling",
            "TagResource",
            &json!({"catalog": "AWS", "resourceArn": arn, "tags": overwrite}),
        )
        .await;

    for extra in [1_usize, 5, MAX_TAGS_PER_RESOURCE] {
        let case = format!("{extra} new keys past the ceiling");
        let adding: Map<String, Value> = (0..extra)
            .map(|index| (format!("new-{index:03}"), json!("added")))
            .collect();
        emulator
            .refused(
                &case,
                "TagResource",
                &json!({
                    "catalog": "AWS",
                    "resourceArn": arn,
                    "tags": Value::Object(adding),
                }),
                400,
                "BadRequestException",
            )
            .await;
    }

    // The refused writes stored nothing, and the accepted overwrite is visible.
    let listed = emulator
        .ok(
            "after the refusals",
            "ListTagsForResource",
            &json!({"catalog": "AWS", "resourceArn": arn}),
        )
        .await;
    let stored = tag_map("after the refusals", &listed, "tags");
    assert_eq!(
        stored.len(),
        MAX_TAGS_PER_RESOURCE,
        "a refused tag write must leave the stored map at the ceiling, got {listed}"
    );
    assert_eq!(
        stored.get("key-000").map(String::as_str),
        Some("overwritten"),
        "the accepted overwrite must be what is stored, got {listed}"
    );
    assert!(
        stored.keys().all(|key| key.starts_with("key-")),
        "a refused tag write must add no key, got {listed}"
    );
}

#[tokio::test]
async fn delete_marks_the_subscription_and_succeeds_again() {
    let emulator = Emulator::new();
    for catalog in CATALOGS {
        let case = format!("delete in {catalog}");
        let arn = emulator
            .create(
                &case,
                &create_request(catalog, "PartnerOpportunities", "deleted-bucket", "us-east-1"),
            )
            .await;
        let delete = json!({"catalog": catalog, "dataSubscriptionIdentifier": arn});

        let before = now_secs();
        emulator.ok(&case, "DeleteDataSubscription", &delete).await;
        let after = now_secs();

        let got = emulator
            .ok(
                &case,
                "GetDataSubscription",
                &json!({"catalog": catalog, "dataSubscriptionIdentifier": arn}),
            )
            .await;
        assert_eq!(
            str_member(&case, &got, "deliveryStatus"),
            "Deleted",
            "case {case:?}: a deleted subscription's deliveryStatus must be Deleted, got {got}"
        );
        assert_eq!(
            str_member(&case, &got, "deliveryState"),
            DELIVERY_STATE_CANCELLED,
            "case {case:?}: a deleted subscription's deliveryState must be \
             {DELIVERY_STATE_CANCELLED}, got {got}"
        );
        let deleted_at = number_member(&case, &got, "deleteTimestamp");
        assert!(
            deleted_at >= before - 60.0 && deleted_at <= after + 60.0,
            "case {case:?}: deleteTimestamp {deleted_at} must be the instant of the delete, \
             between {before} and {after}"
        );

        let listed = emulator
            .ok(&case, "ListDataSubscriptions", &json!({"catalog": catalog}))
            .await;
        let summaries = listed
            .get("dataSubscriptions")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: dataSubscriptions missing from {listed}"));
        assert!(
            summaries.is_empty(),
            "case {case:?}: a deleted subscription must not be listed, got {listed}"
        );

        // "Deleting an already-deleted subscription succeeds", and the record it
        // leaves behind does not move with the retry.
        emulator.ok(&case, "DeleteDataSubscription", &delete).await;
        let again = emulator
            .ok(
                &case,
                "GetDataSubscription",
                &json!({"catalog": catalog, "dataSubscriptionIdentifier": arn}),
            )
            .await;
        assert_eq!(
            number_member(&case, &again, "deleteTimestamp"),
            deleted_at,
            "case {case:?}: a repeated delete must keep the first delete's instant, got {again}"
        );
        // The tags of a deleted subscription are still readable, so the record
        // really is held rather than dropped.
        emulator
            .ok(
                &case,
                "ListTagsForResource",
                &json!({"catalog": catalog, "resourceArn": arn}),
            )
            .await;
    }
}

#[tokio::test]
async fn the_create_lifecycle_advances_with_the_clock() {
    let emulator = Emulator::new();
    let arn = emulator
        .create(
            "the lifecycle create",
            &create_request("AWS", "PartnerOpportunities", "lifecycle-bucket", "us-east-1"),
        )
        .await;

    // Rows differ along how far the clock has moved since the create: nothing,
    // one span, two spans, and far past the last one.
    let cases: &[(Duration, &str)] = &[
        (Duration::ZERO, "Initiated"),
        (DELIVERY_STATUS_SPAN, "Pending"),
        (DELIVERY_STATUS_SPAN.saturating_mul(2), "Created"),
        (DELIVERY_STATUS_SPAN.saturating_mul(100), "Created"),
    ];

    for (elapsed, expected) in cases {
        let case = format!("{elapsed:?} after the create");
        emulator.backdate(&case, &arn, *elapsed);
        let got = emulator
            .ok(
                &case,
                "GetDataSubscription",
                &json!({"catalog": "AWS", "dataSubscriptionIdentifier": arn}),
            )
            .await;
        assert_eq!(
            str_member(&case, &got, "deliveryStatus"),
            *expected,
            "case {case:?}: deliveryStatus must be {expected}, got {got}"
        );
        assert!(
            got.get("deliveryState").is_none_or(Value::is_null),
            "case {case:?}: a live subscription's deliveryState must be absent, got {got}"
        );
    }

    // A read does not move the lifecycle: two reads at the same elapsed time
    // answer the same status.
    emulator.backdate("re-read", &arn, Duration::ZERO);
    for attempt in 0..3 {
        let case = format!("re-read #{attempt}");
        let got = emulator
            .ok(
                &case,
                "GetDataSubscription",
                &json!({"catalog": "AWS", "dataSubscriptionIdentifier": arn}),
            )
            .await;
        assert_eq!(
            str_member(&case, &got, "deliveryStatus"),
            "Initiated",
            "case {case:?}: reading a subscription must not advance its status, got {got}"
        );
    }
}

#[tokio::test]
async fn an_identifier_that_names_nothing_is_a_404() {
    let emulator = Emulator::new();
    let arn = emulator
        .create(
            "the only subscription",
            &create_request("AWS", "PartnerOpportunities", "present-bucket", "us-east-1"),
        )
        .await;
    let absent = format!(
        "arn:aws:partnercentral::{ACCOUNT}:catalog/AWS/ReportingData/PartnerOpportunities/\
         DataSubscription/ds-zzzzzzzzzzzzzzz"
    );

    // Rows: an identifier that was never minted, and a real one asked for in the
    // other catalog — neither names a subscription of the catalog the request
    // sent.
    let cases: &[(&str, &str)] = &[("AWS", absent.as_str()), ("Sandbox", arn.as_str())];

    for (catalog, identifier) in cases {
        for operation in [
            "GetDataSubscription",
            "DeleteDataSubscription",
            "TagResource",
            "ListTagsForResource",
        ] {
            let case = format!("{operation} on {catalog}/{identifier}");
            let request = match operation {
                "TagResource" => json!({
                    "catalog": catalog,
                    "resourceArn": identifier,
                    "tags": {"team": "analytics"},
                }),
                "ListTagsForResource" => {
                    json!({"catalog": catalog, "resourceArn": identifier})
                }
                _ => json!({
                    "catalog": catalog,
                    "dataSubscriptionIdentifier": identifier,
                }),
            };
            emulator
                .refused(&case, operation, &request, 404, "ResourceNotFoundException")
                .await;
        }
    }

    // An empty catalog holds an empty list rather than a refusal.
    let listed = emulator
        .ok(
            "the empty catalog",
            "ListDataSubscriptions",
            &json!({"catalog": "Sandbox"}),
        )
        .await;
    let summaries = listed
        .get("dataSubscriptions")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("dataSubscriptions missing from {listed}"));
    assert!(
        summaries.is_empty(),
        "a catalog holding no subscription must answer an empty list, got {listed}"
    );
    assert!(
        listed.get("nextToken").is_none_or(Value::is_null),
        "the last page must carry no nextToken, got {listed}"
    );
}

#[tokio::test]
async fn the_store_is_bounded_and_a_create_past_the_ceiling_is_refused() {
    let emulator = Emulator::new();
    for index in 0..MAX_SUBSCRIPTIONS {
        let case = format!("fill #{index}");
        let request = create_request(
            "AWS",
            "PartnerOpportunities",
            &format!("fill-bucket-{index}"),
            "us-east-1",
        );
        emulator.create(&case, &request).await;
    }

    emulator
        .refused(
            "one past the ceiling",
            "CreateDataSubscription",
            &create_request("AWS", "PartnerOpportunities", "one-too-many", "us-east-1"),
            402,
            "ServiceQuotaExceededException",
        )
        .await;

    let state = emulator.engine.state::<AnalyticsState>();
    let held = state.lock().subscriptions.len();
    assert_eq!(
        held, MAX_SUBSCRIPTIONS,
        "the store must hold exactly its ceiling after the refusal, got {held}"
    );
}
