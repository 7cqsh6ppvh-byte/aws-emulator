// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the app and plan lifecycle: `CreateApp`, `GetApp`,
//! `CreatePlan`, `GetPlan`, `ListPlans`, `PublishDraft`, `ArchivePlan` and
//! `DeleteApp`.
//!
//! Every test drives the service the way the emulator does: through
//! `MultiServiceRouter::dispatch`, with a real restJson1 request, so the route, the
//! status code, the boundary validator and the serialized body are all exercised.
//!
//! The tables span the classes the rules generalise over — every `BillingCycle` the
//! model admits, both arms of the `AppQuotaConfig` union, both `PlanStage` values and
//! both `RequestScope` values, page sizes at and past the modelled `maxResults`
//! bounds — rather than one example.

use std::collections::HashSet;
use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_appmonetization_awsmonetizationaifrontend::state;
use service_com_amazonaws_appmonetization_awsmonetizationaifrontend::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs with, so the ARNs under test carry the request's region
/// rather than matching a hardcoded default.
const REGION: &str = "us-west-2";

/// The account every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// Every value the model's `com.amazonaws.appmonetization#BillingCycle` enum admits.
/// Source: `smithy_query(query="shape", shape="BillingCycle")`, mirrored by
/// `state`'s crate-level `BILLING_CYCLE_VALUES` catalog.
const BILLING_CYCLES: &[&str] = &["ANNUAL", "MONTHLY", "ONE_TIME"];

/// The published bounds of `com.amazonaws.appmonetization#MaxResults`
/// (`@range(min: 1, max: 100)`).
const MAX_RESULTS_MIN: i64 = 1;
const MAX_RESULTS_MAX: i64 = 100;

/// One HTTP answer, reduced to what the assertions read.
struct Answer {
    status: u16,
    /// The restJson1 error code, from `x-amzn-errortype` or the body's `__type`.
    error: Option<String>,
    body: Value,
}

impl Answer {
    fn member(&self, name: &str) -> &Value {
        &self.body[name]
    }

    fn string(&self, path: &[&str]) -> String {
        let mut value = &self.body;
        for segment in path {
            value = &value[*segment];
        }
        value
            .as_str()
            .unwrap_or_else(|| panic!("member {path:?} is not a string: {:?}", self.body))
            .to_string()
    }
}

/// A fresh emulator holding only this service, over its own engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's, not this service's, concern; the
    // tests assert handler behaviour, so it is switched off explicitly rather than
    // left to depend on the process default.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Send one restJson1 request, with any extra headers, and reduce the answer.
async fn call_with_headers(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> Answer {
    let host = format!("appmonetization.{REGION}.amazonaws.com");
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        // The credential scope is what names the service (so the router claims the
        // request) and the region (so the ARNs carry it).
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=TESTKEY/20240101/{REGION}/appmonetization/aws4_request, \
                 SignedHeaders=host, Signature=abc"
            ),
        );
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let payload = match &body {
        Some(value) => {
            request = request.header("content-type", "application/json");
            Bytes::from(serde_json::to_vec(value).expect("serializable request body"))
        }
        None => Bytes::new(),
    };
    let response = router
        .dispatch(request.body(payload).expect("a well-formed test request"))
        .await;

    let status = response.status().as_u16();
    let header_error = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(short_error_code);
    let bytes = response.into_body();
    let body: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    let error = header_error.or_else(|| {
        body.get("__type")
            .and_then(Value::as_str)
            .map(short_error_code)
    });
    Answer {
        status,
        error,
        body,
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    call_with_headers(router, method, uri, body, &[]).await
}

/// `com.amazonaws.appmonetization#ValidationException` and
/// `.../ValidationException:http://..` both reduce to `ValidationException`, the code a
/// client branches on.
fn short_error_code(raw: &str) -> String {
    raw.split(':')
        .next()
        .unwrap_or(raw)
        .rsplit(['#', '/'])
        .next()
        .unwrap_or(raw)
        .to_string()
}

/// The modelled `AppId` pattern `^[A-Za-z0-9_-]+$` with `@length(1..64)`.
fn is_modelled_app_id(value: &str) -> bool {
    (1..=64).contains(&value.chars().count())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The modelled `PlanId` pattern `^[a-z0-9-]+$` with `@length(1..64)`.
fn is_modelled_plan_id(value: &str) -> bool {
    (1..=64).contains(&value.chars().count())
        && value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Seconds since the epoch for a `date-time` timestamp member, so two timestamps are
/// compared numerically rather than as text.
///
/// restJson1 renders a timestamp as epoch seconds unless the member carries
/// `@timestampFormat`, so both renderings are accepted here: the assertions are about
/// the instants, not about which of the protocol's encodings carries them.
fn seconds(value: &Value, case: &str) -> f64 {
    if let Some(epoch) = value.as_f64() {
        return epoch;
    }
    let text = value.as_str().unwrap_or_else(|| {
        panic!("case {case}: timestamp is neither a number nor a string: {value:?}")
    });
    DateTime::from_str(text, Format::DateTime)
        .unwrap_or_else(|error| panic!("case {case}: timestamp {text:?} is not ISO 8601: {error}"))
        .as_secs_f64()
}

async fn create_app(router: &MultiServiceRouter, body: Value) -> Answer {
    call(router, "POST", "/apps", Some(body)).await
}

/// An app with nothing but the required `name`, for a test that is about something
/// else; the created `appId`.
async fn an_app(router: &MultiServiceRouter, name: &str) -> String {
    let created = create_app(router, json!({"name": name})).await;
    assert_eq!(created.status, 200, "CreateApp: {:?}", created.body);
    created.string(&["app", "appId"])
}

async fn get_app(router: &MultiServiceRouter, app_id: &str) -> Answer {
    call(router, "GET", &format!("/apps/{app_id}"), None).await
}

/// The smallest `PlanDefinition` the model admits: the three required members.
fn plan_definition(name: &str) -> Value {
    json!({
        "name": name,
        "billingCycle": "MONTHLY",
        "subscriptionPrice": {"currencyCode": "USD", "amount": "9.99"},
    })
}

async fn create_plan(
    router: &MultiServiceRouter,
    app_id: &str,
    definition: &Value,
    client_token: Option<&str>,
) -> Answer {
    let mut body = json!({"definition": definition});
    if let Some(client_token) = client_token {
        body["clientToken"] = json!(client_token);
    }
    call(router, "POST", &format!("/apps/{app_id}/plans"), Some(body)).await
}

/// A plan on `app_id`'s draft offering; the created `planId`.
async fn a_plan(router: &MultiServiceRouter, app_id: &str, name: &str) -> String {
    let created = create_plan(router, app_id, &plan_definition(name), None).await;
    assert_eq!(created.status, 200, "CreatePlan: {:?}", created.body);
    created.string(&["plan", "planId"])
}

async fn list_plans(router: &MultiServiceRouter, app_id: &str, query: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/apps/{app_id}/plans?{query}"),
        None,
    )
    .await
}

async fn get_plan(
    router: &MultiServiceRouter,
    app_id: &str,
    plan_id: &str,
    query: &str,
) -> Answer {
    call(
        router,
        "GET",
        &format!("/apps/{app_id}/plans/{plan_id}?{query}"),
        None,
    )
    .await
}

async fn publish_draft(router: &MultiServiceRouter, app_id: &str) -> Answer {
    call(router, "POST", &format!("/apps/{app_id}/publish"), None).await
}

async fn archive_plan(router: &MultiServiceRouter, app_id: &str, plan_id: &str) -> Answer {
    call(
        router,
        "POST",
        &format!("/apps/{app_id}/plans/{plan_id}/archive"),
        None,
    )
    .await
}

async fn delete_app(router: &MultiServiceRouter, app_id: &str) -> Answer {
    call(router, "DELETE", &format!("/apps/{app_id}"), None).await
}

/// The `planId`s one listing reports, in the order it reports them.
fn plan_ids(answer: &Answer) -> Vec<String> {
    answer
        .member("plans")
        .as_array()
        .unwrap_or_else(|| panic!("plans is not a list: {:?}", answer.body))
        .iter()
        .map(|plan| {
            plan["planId"]
                .as_str()
                .unwrap_or_else(|| panic!("planId is not a string: {plan:?}"))
                .to_string()
        })
        .collect()
}

/// RULE: `CreateApp` mints an app identifier, stores the app, and answers out of the
/// stored record — so `GetApp` reports the same `appId`, `name`, `description`,
/// `status`, `createdAt` and `arn`, whatever optional members the create carried.
#[tokio::test]
async fn create_then_get_round_trips_every_app_shape() {
    let router = emulator();
    let mut minted: HashSet<String> = HashSet::new();

    // Rows differ along description (absent / empty / long), tag count (none / one /
    // several) and whether cost tracking was configured.
    let long_description = "d".repeat(1024);
    let cases: Vec<(&str, Value)> = vec![
        ("only the required name", json!({"name": "demo-app"})),
        (
            "an empty description",
            json!({"name": "empty description", "description": ""}),
        ),
        (
            "a description at the modelled maximum",
            json!({"name": "long description", "description": long_description}),
        ),
        (
            "one tag",
            json!({"name": "one tag", "description": "bootstrap demo", "tags": {"team": "billing"}}),
        ),
        (
            "several tags and cost tracking",
            json!({
                "name": "tracked app",
                "description": "bootstrap demo",
                "tags": {"team": "billing", "env": "dev", "owner": "ada"},
                "costTracking": {"roleArn": format!("arn:aws:iam::{ACCOUNT}:role/monetization")},
            }),
        ),
    ];

    for (case, body) in cases {
        let created = create_app(&router, body.clone()).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            created.status, created.body
        );

        let app = created.member("app").clone();
        let app_id = created.string(&["app", "appId"]);
        assert!(
            is_modelled_app_id(&app_id),
            "case {case:?}: expected an appId matching ^[A-Za-z0-9_-]{{1,64}}$, got {app_id:?}"
        );
        assert!(
            minted.insert(app_id.clone()),
            "case {case:?}: expected a fresh appId, got one already minted: {app_id:?}"
        );
        assert_eq!(
            app["name"], body["name"],
            "case {case:?}: expected the name as sent, got {:?}",
            app["name"]
        );
        assert_eq!(
            app["description"], body["description"],
            "case {case:?}: expected the description as sent, got {:?}",
            app["description"]
        );
        assert_eq!(
            app["status"], "ACTIVE",
            "case {case:?}: expected status ACTIVE, got {:?}",
            app["status"]
        );
        assert_eq!(
            app["arn"],
            json!(format!(
                "arn:aws:appmonetization:{REGION}:{ACCOUNT}:apps/{app_id}"
            )),
            "case {case:?}: expected the app's own ARN, got {:?}",
            app["arn"]
        );
        assert!(
            seconds(&app["createdAt"], case) > 0.0,
            "case {case:?}: expected a createdAt instant, got {:?}",
            app["createdAt"]
        );

        let read = get_app(&router, &app_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected GetApp to answer 200, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.member("app"),
            &app,
            "case {case:?}: expected GetApp to report the created app, got {:?}",
            read.member("app")
        );
    }
}

/// RULE: a create carrying a `clientToken` an earlier create was sent with answers
/// with the resource that call created, and the same token sent with a different
/// request is refused with `IdempotencyConflictException`; a create with no token, or
/// with a fresh one, mints a new resource.
#[tokio::test]
async fn a_repeated_create_replays_under_the_same_client_token() {
    let router = emulator();

    // Rows differ along the token's shape (the modelled `ClientToken` is
    // ^[!-~]+$, 1..128) and the request body carried with it. Each row also names the
    // FRESH token the row ends with, which has to stay inside the same bound.
    let longest_token = "t".repeat(128);
    let another_long_token = "u".repeat(128);
    let cases: Vec<(&str, &str, &str, Value)> = vec![
        (
            "a plain token",
            "tok-1",
            "tok-2",
            json!({"name": "demo-app"}),
        ),
        (
            "a token of punctuation",
            "~!@#$%^&*()_+",
            "+_)(*&^%$#@!~",
            json!({"name": "punctuated", "description": "bootstrap demo"}),
        ),
        (
            "a token at the modelled maximum length",
            longest_token.as_str(),
            another_long_token.as_str(),
            json!({"name": "long token", "tags": {"team": "billing"}}),
        ),
    ];

    for (case, token, fresh_token, body) in cases {
        let mut with_token = body.clone();
        with_token["clientToken"] = json!(token);

        let first = create_app(&router, with_token.clone()).await;
        assert_eq!(
            first.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            first.status, first.body
        );

        // Two more identical sends: each must answer with the FIRST app.
        for attempt in 0..2 {
            let replay = create_app(&router, with_token.clone()).await;
            assert_eq!(
                replay.status, 200,
                "case {case:?} replay {attempt}: expected HTTP 200, got {} with {:?}",
                replay.status, replay.body
            );
            assert_eq!(
                replay.member("app"),
                first.member("app"),
                "case {case:?} replay {attempt}: expected the app the original request created, \
                 got {:?}",
                replay.member("app")
            );
        }

        // The same token with a different request is the modelled conflict.
        let mut differing = with_token.clone();
        differing["description"] = json!("a different request");
        let conflict = create_app(&router, differing).await;
        assert_eq!(
            conflict.status, 409,
            "case {case:?}: expected HTTP 409 for a reused token, got {} with {:?}",
            conflict.status, conflict.body
        );
        assert_eq!(
            conflict.error.as_deref(),
            Some("IdempotencyConflictException"),
            "case {case:?}: expected IdempotencyConflictException, got {:?}",
            conflict.error
        );

        // A fresh token, same body, is a new app.
        let mut fresh = with_token.clone();
        fresh["clientToken"] = json!(fresh_token);
        let other = create_app(&router, fresh).await;
        assert_eq!(
            other.status, 200,
            "case {case:?}: expected HTTP 200 for a fresh token, got {} with {:?}",
            other.status, other.body
        );
        assert_ne!(
            other.string(&["app", "appId"]),
            first.string(&["app", "appId"]),
            "case {case:?}: expected a fresh token to mint another app"
        );
    }

    // And with no token at all, two identical creates are two apps.
    let one = create_app(&router, json!({"name": "untokened"})).await;
    let two = create_app(&router, json!({"name": "untokened"})).await;
    assert_ne!(
        one.string(&["app", "appId"]),
        two.string(&["app", "appId"]),
        "case no client token: expected two creates to mint two apps"
    );
}

/// RULE: `CreatePlan` mints a plan identifier, stores the definition as sent on the
/// app's DRAFT offering, and answers out of that record — so `GetPlan` and
/// `ListPlans` report the same plan, with the stage they read it from, for every
/// shape of definition the model admits.
#[tokio::test]
async fn create_plan_round_trips_through_get_plan_and_list_plans() {
    let router = emulator();
    let app_id = an_app(&router, "plan round trip").await;
    let mut minted: HashSet<String> = HashSet::new();

    // One row per `BillingCycle` the model admits, plus rows for each optional member
    // of `PlanDefinition` and for both arms of the `AppQuotaConfig` union.
    let mut cases: Vec<(String, Value)> = BILLING_CYCLES
        .iter()
        .map(|cycle| {
            (
                format!("billingCycle {cycle}"),
                json!({
                    "name": format!("plan {cycle}"),
                    "billingCycle": cycle,
                    "subscriptionPrice": {"currencyCode": "USD", "amount": "19.00"},
                }),
            )
        })
        .collect();
    cases.push((
        "a description and a tax code".to_string(),
        json!({
            "name": "Pro",
            "description": "everything in Basic, plus support",
            "billingCycle": "MONTHLY",
            "subscriptionPrice": {"currencyCode": "EUR", "amount": "0.01"},
            "taxCode": "taas_12345678",
        }),
    ));
    cases.push((
        "a flat included quota with a fixed overage".to_string(),
        json!({
            "name": "Metered",
            "billingCycle": "MONTHLY",
            "subscriptionPrice": {"currencyCode": "USD", "amount": "100"},
            "includedQuotas": {
                "tokens": {"flat": {
                    "includedQuantity": 1000,
                    "overagePolicy": "APPLY_FIXED_OVERAGE",
                    "overagePrice": {"currencyCode": "USD", "amount": "0.001"},
                    "maxQuantity": 5000,
                }},
            },
        }),
    ));
    cases.push((
        "a tiered included quota and a payment failure policy".to_string(),
        json!({
            "name": "Tiered",
            "billingCycle": "ANNUAL",
            "subscriptionPrice": {"currencyCode": "USD", "amount": "1200.50"},
            "includedQuotas": {
                "requests": {"tiered": {
                    "includedQuantity": 0,
                    "tieredPrice": {
                        "semantics": "GRADUATED",
                        "tiers": [
                            {"firstUnit": 1, "lastUnit": 100, "unitPrice": {"currencyCode": "USD", "amount": "0.10"}},
                            {"firstUnit": 101, "unitPrice": {"currencyCode": "USD", "amount": "0.05"}},
                        ],
                    },
                }},
            },
            "paymentFailurePolicy": {"retryAttempts": 3, "retryWindowDays": 7},
        }),
    ));

    for (case, definition) in cases {
        let created = create_plan(&router, &app_id, &definition, None).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            created.status, created.body
        );

        let plan = created.member("plan").clone();
        let plan_id = created.string(&["plan", "planId"]);
        assert!(
            is_modelled_plan_id(&plan_id),
            "case {case:?}: expected a planId matching ^[a-z0-9-]{{1,64}}$, got {plan_id:?}"
        );
        assert!(
            minted.insert(plan_id.clone()),
            "case {case:?}: expected a fresh planId, got one already minted: {plan_id:?}"
        );
        assert_eq!(
            plan["appId"], json!(app_id),
            "case {case:?}: expected the plan to name its app, got {:?}",
            plan["appId"]
        );
        assert_eq!(
            plan["definition"], definition,
            "case {case:?}: expected the definition as sent, got {:?}",
            plan["definition"]
        );
        assert_eq!(
            plan["stage"], "DRAFT",
            "case {case:?}: expected a created plan on the DRAFT offering, got {:?}",
            plan["stage"]
        );
        assert_eq!(
            plan["arn"],
            json!(format!(
                "arn:aws:appmonetization:{REGION}:{ACCOUNT}:apps/{app_id}/plans/{plan_id}"
            )),
            "case {case:?}: expected the plan's own ARN, got {:?}",
            plan["arn"]
        );
        assert_eq!(
            seconds(&plan["createdAt"], &case),
            seconds(&plan["updatedAt"], &case),
            "case {case:?}: expected createdAt and updatedAt to agree on a new plan"
        );

        let read = get_plan(&router, &app_id, &plan_id, "scope=sandbox&stage=DRAFT").await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected GetPlan to answer 200, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.member("plan"),
            &plan,
            "case {case:?}: expected GetPlan to report the created plan, got {:?}",
            read.member("plan")
        );

        // Nothing is published yet, so the same plan is absent from the other stage.
        let published = get_plan(&router, &app_id, &plan_id, "scope=live&stage=PUBLISHED").await;
        assert_eq!(
            published.status, 404,
            "case {case:?}: expected the PUBLISHED read of an unpublished plan to answer 404, \
             got {} with {:?}",
            published.status, published.body
        );
        assert_eq!(
            published.error.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            published.error
        );

        let listed = list_plans(&router, &app_id, "scope=sandbox&stage=DRAFT").await;
        assert!(
            plan_ids(&listed).contains(&plan_id),
            "case {case:?}: expected the DRAFT listing to hold {plan_id:?}, got {:?}",
            plan_ids(&listed)
        );
        assert!(
            !plan_ids(&list_plans(&router, &app_id, "scope=live&stage=PUBLISHED").await)
                .contains(&plan_id),
            "case {case:?}: expected the PUBLISHED listing not to hold {plan_id:?} before publish"
        );
    }
}

/// RULE: `ListPlans` walks an offering in one stable order and resumes AFTER the
/// position its own `nextToken` names, so paging at any page size reports every plan
/// exactly once, in the order an unpaged listing reports them.
#[tokio::test]
async fn list_plans_pages_without_repeating_or_skipping_a_plan() {
    let router = emulator();
    let app_id = an_app(&router, "paged plans").await;
    for index in 0..5 {
        a_plan(&router, &app_id, &format!("plan {index}")).await;
    }

    let unpaged = list_plans(&router, &app_id, "scope=sandbox").await;
    assert_eq!(
        unpaged.status, 200,
        "case unpaged: expected HTTP 200, got {} with {:?}",
        unpaged.status, unpaged.body
    );
    let expected = plan_ids(&unpaged);
    assert_eq!(
        expected.len(),
        5,
        "case unpaged: expected all 5 stored plans on one page, got {expected:?}"
    );
    assert!(
        unpaged.member("nextToken").is_null(),
        "case unpaged: expected no nextToken on a complete page, got {:?}",
        unpaged.member("nextToken")
    );

    // Page sizes spanning one-at-a-time, an uneven split, exactly the collection, and
    // the modelled bounds of `maxResults`.
    for size in [1_i64, 2, 3, 5, MAX_RESULTS_MIN, MAX_RESULTS_MAX] {
        let mut walked: Vec<String> = Vec::new();
        let mut query = format!("scope=sandbox&maxResults={size}");
        // A generous bound on the walk: each page reports at least one plan, so the
        // walk cannot need more turns than there are plans.
        for turn in 0..=expected.len() {
            let page = list_plans(&router, &app_id, &query).await;
            assert_eq!(
                page.status, 200,
                "case maxResults {size} turn {turn}: expected HTTP 200, got {} with {:?}",
                page.status, page.body
            );
            let reported = plan_ids(&page);
            assert!(
                !reported.is_empty(),
                "case maxResults {size} turn {turn}: expected a non-empty page"
            );
            assert!(
                reported.len() as i64 <= size,
                "case maxResults {size} turn {turn}: expected at most {size} plans, got {}",
                reported.len()
            );
            walked.extend(reported);
            match page.member("nextToken").as_str() {
                None => break,
                Some(token) => {
                    query = format!("scope=sandbox&maxResults={size}&nextToken={token}");
                }
            }
        }
        assert_eq!(
            walked, expected,
            "case maxResults {size}: expected the paged walk to report every plan once, in the \
             unpaged order"
        );
    }

    // A maxResults outside the modelled range is refused by the boundary.
    for past in [MAX_RESULTS_MIN - 1, MAX_RESULTS_MAX + 1] {
        let refused = list_plans(&router, &app_id, &format!("scope=sandbox&maxResults={past}")).await;
        assert_eq!(
            refused.status, 400,
            "case maxResults {past}: expected HTTP 400, got {} with {:?}",
            refused.status, refused.body
        );
    }
}

/// RULE: a `nextToken` the listing being replayed did not issue names no position in
/// it, so it is refused with `ValidationException` rather than served some other
/// page — including a token issued for another app or another stage.
#[tokio::test]
async fn a_next_token_from_another_walk_is_refused() {
    let router = emulator();
    let app_id = an_app(&router, "token owner").await;
    let other_app = an_app(&router, "token stranger").await;
    for index in 0..3 {
        a_plan(&router, &app_id, &format!("mine {index}")).await;
        a_plan(&router, &other_app, &format!("theirs {index}")).await;
    }
    publish_draft(&router, &app_id).await;

    let mine = list_plans(&router, &app_id, "scope=sandbox&stage=DRAFT&maxResults=1").await;
    let issued = mine.string(&["nextToken"]);
    let theirs = list_plans(&router, &other_app, "scope=sandbox&stage=DRAFT&maxResults=1").await;

    // Rows: the token of another app's listing, the token of the other offering of the
    // same app, a token with a byte changed, and values a caller assembled.
    let tampered = {
        let mut bytes = issued.clone().into_bytes();
        let last = bytes.len() - 1;
        bytes[last] = if bytes[last] == b'0' { b'1' } else { b'0' };
        String::from_utf8(bytes).expect("hex stays UTF-8")
    };
    let cases: Vec<(&str, String)> = vec![
        ("another app's token", theirs.string(&["nextToken"])),
        (
            "the other offering's token",
            list_plans(&router, &app_id, "scope=live&stage=PUBLISHED&maxResults=1")
                .await
                .string(&["nextToken"]),
        ),
        ("a token with one character changed", tampered),
        ("a token the caller invented", "not-a-token".to_string()),
        ("an empty token", String::new()),
    ];

    for (case, token) in cases {
        let refused = list_plans(
            &router,
            &app_id,
            &format!("scope=sandbox&stage=DRAFT&maxResults=1&nextToken={token}"),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error.as_deref(),
            Some("ValidationException"),
            "case {case:?}: expected ValidationException, got {:?}",
            refused.error
        );
    }

    // The token this listing DID issue still resumes it.
    let resumed = list_plans(
        &router,
        &app_id,
        &format!("scope=sandbox&stage=DRAFT&maxResults=1&nextToken={issued}"),
    )
    .await;
    assert_eq!(
        resumed.status, 200,
        "case the issued token: expected HTTP 200, got {} with {:?}",
        resumed.status, resumed.body
    );
    assert_ne!(
        plan_ids(&resumed),
        plan_ids(&mine),
        "case the issued token: expected the next page, not the first again"
    );
}

/// RULE: `PublishDraft` replaces the published offering with the draft as it stands,
/// leaving the draft untouched — so after it the same plans are readable at stage
/// PUBLISHED, each reporting the stage it was read from, and a later draft edit is
/// invisible until the next publish.
#[tokio::test]
async fn publish_draft_copies_the_draft_offering_and_leaves_the_draft() {
    let router = emulator();
    let app_id = an_app(&router, "publishing app").await;
    let first = a_plan(&router, &app_id, "Basic").await;
    let second = a_plan(&router, &app_id, "Pro").await;

    let published = publish_draft(&router, &app_id).await;
    assert_eq!(
        published.status, 200,
        "case publish: expected HTTP 200, got {} with {:?}",
        published.status, published.body
    );
    assert_eq!(
        published.member("app"),
        get_app(&router, &app_id).await.member("app"),
        "case publish: expected the stored app back, got {:?}",
        published.member("app")
    );

    // Both stages now hold both plans, and each read reports its own stage.
    for (case, stage) in [("DRAFT", "DRAFT"), ("PUBLISHED", "PUBLISHED")] {
        let listed = list_plans(&router, &app_id, &format!("scope=sandbox&stage={stage}")).await;
        let mut reported = plan_ids(&listed);
        reported.sort();
        let mut expected = vec![first.clone(), second.clone()];
        expected.sort();
        assert_eq!(
            reported, expected,
            "case stage {case}: expected both plans after publish, got {reported:?}"
        );
        for plan_id in &expected {
            let read = get_plan(&router, &app_id, plan_id, &format!("scope=sandbox&stage={stage}"))
                .await;
            assert_eq!(
                read.status, 200,
                "case stage {case} plan {plan_id}: expected HTTP 200, got {} with {:?}",
                read.status, read.body
            );
            assert_eq!(
                read.body["plan"]["stage"], json!(stage),
                "case stage {case} plan {plan_id}: expected the stage it was read from, got {:?}",
                read.body["plan"]["stage"]
            );
        }
    }

    // A plan created after the publish is on the draft only, until the next publish.
    let third = a_plan(&router, &app_id, "Enterprise").await;
    assert!(
        plan_ids(&list_plans(&router, &app_id, "scope=sandbox&stage=DRAFT").await)
            .contains(&third),
        "case a later draft edit: expected the new plan on the draft"
    );
    assert!(
        !plan_ids(&list_plans(&router, &app_id, "scope=sandbox&stage=PUBLISHED").await)
            .contains(&third),
        "case a later draft edit: expected the published offering unchanged until the next publish"
    );
    publish_draft(&router, &app_id).await;
    assert!(
        plan_ids(&list_plans(&router, &app_id, "scope=sandbox&stage=PUBLISHED").await)
            .contains(&third),
        "case a later draft edit: expected the next publish to carry the new plan over"
    );
}

/// RULE: `ArchivePlan` removes the plan from the DRAFT offering only; the removal
/// reaches the published offering on the next `PublishDraft`.
#[tokio::test]
async fn archive_plan_removes_the_plan_from_the_draft_offering() {
    let router = emulator();
    let app_id = an_app(&router, "archiving app").await;
    let kept = a_plan(&router, &app_id, "Basic").await;
    let archived = a_plan(&router, &app_id, "Retired").await;
    publish_draft(&router, &app_id).await;

    let answer = archive_plan(&router, &app_id, &archived).await;
    assert_eq!(
        answer.status, 200,
        "case archive: expected HTTP 200, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.member("planId"),
        &json!(archived),
        "case archive: expected the archived planId back, got {:?}",
        answer.member("planId")
    );
    assert_eq!(
        answer.member("appId"),
        &json!(app_id),
        "case archive: expected the app's id back, got {:?}",
        answer.member("appId")
    );

    assert_eq!(
        plan_ids(&list_plans(&router, &app_id, "scope=sandbox&stage=DRAFT").await),
        vec![kept.clone()],
        "case archive: expected only the kept plan on the draft"
    );
    let mut still_published = plan_ids(&list_plans(&router, &app_id, "scope=live").await);
    still_published.sort();
    let mut both = vec![kept.clone(), archived.clone()];
    both.sort();
    assert_eq!(
        still_published, both,
        "case archive: expected the published offering unchanged until the next publish"
    );

    publish_draft(&router, &app_id).await;
    assert_eq!(
        plan_ids(&list_plans(&router, &app_id, "scope=live").await),
        vec![kept],
        "case archive: expected the next publish to carry the removal over"
    );

    // Archiving what the draft no longer holds is a 404, whichever offering it was in.
    for (case, plan_id) in [
        ("an already archived plan", archived.as_str()),
        ("a plan that never existed", "no-such-plan"),
    ] {
        let refused = archive_plan(&router, &app_id, plan_id).await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected HTTP 404, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            refused.error
        );
    }
}

/// RULE: `DeleteApp` refuses with `ConflictException` while the app's PUBLISHED
/// offering still configures anything; once it does not, the app and everything it
/// owns leave the store, so the delete reports `DELETED` and every later read of the
/// app is a `ResourceNotFoundException`.
#[tokio::test]
async fn delete_app_refuses_while_the_published_offering_is_in_use() {
    let router = emulator();

    // An app whose draft alone holds a plan deletes: only the PUBLISHED offering
    // blocks it.
    let draft_only = an_app(&router, "draft only").await;
    a_plan(&router, &draft_only, "Basic").await;
    let deleted = delete_app(&router, &draft_only).await;
    assert_eq!(
        deleted.status, 200,
        "case a draft-only app: expected HTTP 200, got {} with {:?}",
        deleted.status, deleted.body
    );
    assert_eq!(
        deleted.member("status"),
        &json!("DELETED"),
        "case a draft-only app: expected status DELETED, got {:?}",
        deleted.member("status")
    );

    // An app with a published plan does not, until the plan is archived AND the
    // emptied draft is published.
    let app_id = an_app(&router, "published app").await;
    let plan_id = a_plan(&router, &app_id, "Pro").await;
    publish_draft(&router, &app_id).await;

    let refused = delete_app(&router, &app_id).await;
    assert_eq!(
        refused.status, 409,
        "case a published offering in use: expected HTTP 409, got {} with {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error.as_deref(),
        Some("ConflictException"),
        "case a published offering in use: expected ConflictException, got {:?}",
        refused.error
    );
    assert_eq!(
        get_app(&router, &app_id).await.status,
        200,
        "case a published offering in use: expected the refused delete to leave the app"
    );

    archive_plan(&router, &app_id, &plan_id).await;
    assert_eq!(
        delete_app(&router, &app_id).await.status,
        409,
        "case archived but not published: expected the published offering to still block the delete"
    );

    publish_draft(&router, &app_id).await;
    let deleted = delete_app(&router, &app_id).await;
    assert_eq!(
        deleted.status, 200,
        "case an emptied published offering: expected HTTP 200, got {} with {:?}",
        deleted.status, deleted.body
    );
    assert_eq!(
        deleted.member("appId"),
        &json!(app_id),
        "case an emptied published offering: expected the app's id back, got {:?}",
        deleted.member("appId")
    );
    assert_eq!(
        deleted.member("arn"),
        &json!(format!(
            "arn:aws:appmonetization:{REGION}:{ACCOUNT}:apps/{app_id}"
        )),
        "case an emptied published offering: expected the app's ARN back, got {:?}",
        deleted.member("arn")
    );

    // The app and everything it owned are gone.
    for (case, answer) in [
        ("GetApp after the delete", get_app(&router, &app_id).await),
        (
            "DeleteApp again",
            delete_app(&router, &app_id).await,
        ),
        (
            "ListPlans after the delete",
            list_plans(&router, &app_id, "scope=sandbox").await,
        ),
        (
            "GetPlan after the delete",
            get_plan(&router, &app_id, &plan_id, "scope=sandbox").await,
        ),
    ] {
        assert_eq!(
            answer.status, 404,
            "case {case:?}: expected HTTP 404, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            answer.error
        );
    }
}

/// RULE: a read that names no `stage` resolves against the offering its `scope`
/// implies — PUBLISHED for the live environment, DRAFT for the sandbox — and a `stage`
/// the request does name decides it whatever the scope.
#[tokio::test]
async fn an_absent_stage_resolves_from_the_requests_scope() {
    let router = emulator();
    let app_id = an_app(&router, "staged reads").await;
    let published_plan = a_plan(&router, &app_id, "Published").await;
    publish_draft(&router, &app_id).await;
    let draft_plan = a_plan(&router, &app_id, "Draft only").await;

    // Rows: each scope with no stage, and each scope with each stage named.
    let cases: Vec<(&str, &str, Vec<&String>)> = vec![
        ("live, no stage", "scope=live", vec![&published_plan]),
        (
            "sandbox, no stage",
            "scope=sandbox",
            vec![&published_plan, &draft_plan],
        ),
        (
            "live, stage=DRAFT",
            "scope=live&stage=DRAFT",
            vec![&published_plan, &draft_plan],
        ),
        (
            "sandbox, stage=PUBLISHED",
            "scope=sandbox&stage=PUBLISHED",
            vec![&published_plan],
        ),
    ];

    for (case, query, expected) in cases {
        let listed = list_plans(&router, &app_id, query).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: expected HTTP 200, got {} with {:?}",
            listed.status, listed.body
        );
        let mut reported = plan_ids(&listed);
        reported.sort();
        let mut wanted: Vec<String> = expected.iter().map(|id| (*id).clone()).collect();
        wanted.sort();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the offering the request resolves to, got {reported:?}"
        );

        // The same resolution governs the single read.
        let read = get_plan(&router, &app_id, &draft_plan, query).await;
        let expected_status = if wanted.contains(&draft_plan) { 200 } else { 404 };
        assert_eq!(
            read.status, expected_status,
            "case {case:?}: expected GetPlan to answer {expected_status}, got {} with {:?}",
            read.status, read.body
        );
    }
}

/// RULE: an operation whose path names an app the store does not hold answers
/// `ResourceNotFoundException`, and names the app as the missing resource.
#[tokio::test]
async fn an_unknown_app_is_reported_as_not_found() {
    let router = emulator();
    // Well-formed `AppId`s (^[A-Za-z0-9_-]+$, 1..64) that address nothing: the
    // shortest the model admits, the longest, and one of each admitted character
    // class.
    for app_id in ["a", &"z".repeat(64), "App_0-9"] {
        let definition = plan_definition("Pro");
        let cases: Vec<(&str, Answer)> = vec![
            ("GetApp", get_app(&router, app_id).await),
            (
                "CreatePlan",
                create_plan(&router, app_id, &definition, None).await,
            ),
            (
                "ListPlans",
                list_plans(&router, app_id, "scope=sandbox").await,
            ),
            (
                "GetPlan",
                get_plan(&router, app_id, "some-plan", "scope=sandbox").await,
            ),
            ("PublishDraft", publish_draft(&router, app_id).await),
            (
                "ArchivePlan",
                archive_plan(&router, app_id, "some-plan").await,
            ),
            ("DeleteApp", delete_app(&router, app_id).await),
        ];
        for (case, answer) in cases {
            assert_eq!(
                answer.status, 404,
                "case {case} with appId {app_id:?}: expected HTTP 404, got {} with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error.as_deref(),
                Some("ResourceNotFoundException"),
                "case {case} with appId {app_id:?}: expected ResourceNotFoundException, got {:?}",
                answer.error
            );
            assert_eq!(
                answer.member("resourceId"),
                &json!(app_id),
                "case {case} with appId {app_id:?}: expected the missing app named, got {:?}",
                answer.member("resourceId")
            );
            assert_eq!(
                answer.member("resourceType"),
                &json!("App"),
                "case {case} with appId {app_id:?}: expected the resource type App, got {:?}",
                answer.member("resourceType")
            );
        }
    }
}

/// RULE: where an app is named both by the path's `appId` and by an ARN in the
/// `x-amz-monetization-resource-arn` header, the two must name the same app; a header
/// naming another app is refused with `ValidationException`.
#[tokio::test]
async fn the_identifier_header_must_name_the_app_the_path_names() {
    let router = emulator();
    let app_id = an_app(&router, "identified app").await;
    let other_app = an_app(&router, "another app").await;
    let own_arn = format!("arn:aws:appmonetization:{REGION}:{ACCOUNT}:apps/{app_id}");
    let other_arn = format!("arn:aws:appmonetization:{REGION}:{ACCOUNT}:apps/{other_app}");

    let agreeing = call_with_headers(
        &router,
        "GET",
        &format!("/apps/{app_id}"),
        None,
        &[("x-amz-monetization-resource-arn", &own_arn)],
    )
    .await;
    assert_eq!(
        agreeing.status, 200,
        "case an agreeing identifier: expected HTTP 200, got {} with {:?}",
        agreeing.status, agreeing.body
    );
    assert_eq!(
        agreeing.string(&["app", "appId"]),
        app_id,
        "case an agreeing identifier: expected the app the path names"
    );

    for (case, method, uri) in [
        ("GetApp", "GET", format!("/apps/{app_id}")),
        ("DeleteApp", "DELETE", format!("/apps/{app_id}")),
    ] {
        let refused = call_with_headers(
            &router,
            method,
            &uri,
            None,
            &[("x-amz-monetization-resource-arn", &other_arn)],
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case} with another app's ARN: expected HTTP 400, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error.as_deref(),
            Some("ValidationException"),
            "case {case} with another app's ARN: expected ValidationException, got {:?}",
            refused.error
        );
    }

    // The refused delete left both apps where they were.
    for named in [&app_id, &other_app] {
        assert_eq!(
            get_app(&router, named).await.status,
            200,
            "case a refused delete: expected app {named} to still be there"
        );
    }
}

/// The values this service's handlers hold as constants are still the model's own, so
/// a constant cannot drift from the generated catalog it was taken from.
#[test]
fn the_state_constants_are_the_models_own_values() {
    use service_com_amazonaws_appmonetization_awsmonetizationaifrontend::ops::types::{
        APP_STATUS_VALUES, BILLING_CYCLE_VALUES, PLAN_STAGE_VALUES, REQUEST_SCOPE_VALUES,
    };

    for status in [state::APP_STATUS_ACTIVE, state::APP_STATUS_DELETED] {
        assert!(
            APP_STATUS_VALUES.contains(&status),
            "case {status:?}: expected a member of the model's AppStatus, which holds \
             {APP_STATUS_VALUES:?}"
        );
    }
    let stages: Vec<&str> = vec![state::Stage::Draft.wire(), state::Stage::Published.wire()];
    let mut sorted = stages.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        PLAN_STAGE_VALUES.to_vec(),
        "expected the stages this service reads to be exactly the model's PlanStage values"
    );
    let mut scopes = state::REQUEST_SCOPE_VALUES_IN_MODEL_ORDER.to_vec();
    scopes.sort_unstable();
    assert_eq!(
        scopes,
        REQUEST_SCOPE_VALUES.to_vec(),
        "expected the scopes this service reads to be exactly the model's RequestScope values"
    );
    assert_eq!(
        BILLING_CYCLES,
        BILLING_CYCLE_VALUES,
        "expected this suite's billing cycles to be the model's own BillingCycle values"
    );
    assert_eq!(
        i64::from(state::MAX_PAGE_SIZE),
        MAX_RESULTS_MAX,
        "expected the default page size to be the modelled maximum of maxResults"
    );
}
