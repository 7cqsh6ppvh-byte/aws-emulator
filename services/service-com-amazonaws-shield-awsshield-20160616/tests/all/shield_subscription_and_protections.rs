// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the Shield Advanced subscription + protection lifecycle:
//! CreateSubscription, DescribeSubscription, GetSubscriptionState, CreateProtection,
//! DescribeProtection, ListProtections and DeleteProtection.
//!
//! Every case goes over the wire — an `awsJson1_1` `POST /` with
//! `X-Amz-Target: AWSShield_20160616.<Operation>` through the same
//! `MultiServiceRouter` the production router serves — so routing, deserialization,
//! modelled-constraint validation, the handler and serialization are all exercised, and
//! what a create wrote is read back through a SEPARATE request.
//!
//! The rules under test, each grounded in this service's Smithy model:
//!
//! * an account holds at most one subscription, and every protection operation needs
//!   one;
//! * a protection is minted with a fresh 36-character `ProtectionId` and persisted, so
//!   both of `DescribeProtection`'s addresses report the stored record;
//! * one resource carries at most one protection;
//! * `ListProtections` reports every persisted protection exactly once, in creation
//!   order, `MaxResults` per page, and emits a `NextToken` only while more remain;
//! * `DeleteProtection` releases the record and its resource, and cannot be repeated;
//! * the `ProtectedResourceType` of a protection follows the ARN layouts
//!   `CreateProtectionRequest$ResourceArn` documents;
//! * this model declares TWO wire protocols — `rpcv2Cbor` beside `awsJson1_1`
//!   (`smithy_query(query="service_info")` reports both) — and a service that declares
//!   several serves each request in the protocol THAT request names, from the one store,
//!   with that protocol's own framing and error envelope. The cases for that rule are at
//!   the end of this file.

use std::collections::BTreeSet;
use std::sync::Arc;

use aws_smithy_cbor::data::Type;
use aws_smithy_cbor::{Decoder, Encoder};
use serde_json::{json, Value};
use service_com_amazonaws_shield_awsshield_20160616::ops::types::PROTECTED_RESOURCE_TYPE_VALUES;
use service_com_amazonaws_shield_awsshield_20160616::state::{
    protected_resource_type, AUTO_RENEW_ENABLED, DEFAULT_LIST_PROTECTIONS_MAX_RESULTS,
    MAX_PROTECTIONS_PER_ACCOUNT, PROACTIVE_ENGAGEMENT_STATUS_DISABLED, SUBSCRIPTION_STATE_ACTIVE,
    SUBSCRIPTION_STATE_INACTIVE, SUBSCRIPTION_TIME_COMMITMENT,
};
use service_com_amazonaws_shield_awsshield_20160616::EmulatedService;

/// The `X-Amz-Target` prefix from this crate's `OPERATIONS.md` wire-protocol section.
const TARGET_PREFIX: &str = "AWSShield_20160616.";

/// The account segment every emulated ARN carries.
const ACCOUNT_ID: &str = "000000000000";

/// One answer from the emulator: the HTTP status and the parsed JSON body.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// The wire error code (`__type`), or `""` for a success. A `__type` may be
    /// namespaced (`com.amazonaws.shield#Foo`); the code clients branch on is the
    /// shape name.
    fn error_code(&self) -> &str {
        error_code_of(&self.body)
    }

    /// Assert this reply is the modelled failure `code` with HTTP `status`.
    fn expect_error(&self, case: &str, status: u16, code: &str) {
        assert_eq!(
            (self.status, self.error_code()),
            (status, code),
            "case {case}: expected HTTP {status} {code}, got {self:?}"
        );
    }

    /// Assert this reply is a success, and hand back its body.
    fn expect_ok(&self, case: &str) -> &Value {
        assert_eq!(
            self.status, 200,
            "case {case}: expected HTTP 200, got {self:?}"
        );
        &self.body
    }
}

/// The emulator under test: one shared engine, one registered service, requests
/// dispatched through the production router.
struct Emulator {
    router: smithy_server_runtime::MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = smithy_server_runtime::MultiServiceRouter::new();
        // Signature verification is the emulator's concern, not this service's; the
        // routing key still comes from the `Authorization` header below.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, operation: &str, body: &Value) -> Reply {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("x-amz-target", format!("{TARGET_PREFIX}{operation}"))
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/us-east-1/shield/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0123456789abcdef",
            )
            .body(bytes::Bytes::from(body.to_string()))
            .expect("a well-formed test request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                panic!(
                    "{operation}: response body is not JSON ({e}): {}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Reply { status, body }
    }

    /// Activate Shield Advanced, asserting the activation succeeded.
    async fn subscribe(&self) {
        self.call("CreateSubscription", &json!({}))
            .await
            .expect_ok("CreateSubscription");
    }

    /// Create a protection and hand back its generated `ProtectionId`.
    async fn create_protection(&self, case: &str, name: &str, resource_arn: &str) -> String {
        let reply = self
            .call(
                "CreateProtection",
                &json!({ "Name": name, "ResourceArn": resource_arn }),
            )
            .await;
        let body = reply.expect_ok(case);
        body.get("ProtectionId")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("case {case}: CreateProtection returned no ProtectionId: {body}"))
            .to_string()
    }

    /// Every `Protection` one `ListProtections` page carries, plus the page's token.
    async fn list_page(&self, case: &str, request: &Value) -> (Vec<Value>, Option<String>) {
        let reply = self.call("ListProtections", request).await;
        let body = reply.expect_ok(case);
        let protections = body
            .get("Protections")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: ListProtections returned no Protections: {body}"))
            .clone();
        let next = body
            .get("NextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        (protections, next)
    }

    /// Walk every page of `ListProtections` for `request`, asserting no page exceeds
    /// `page_size` and that the last page carries no token. Hands back the ids in the
    /// order they were reported.
    async fn list_all_ids(&self, case: &str, request: &Value, page_size: usize) -> Vec<String> {
        let mut ids = Vec::new();
        let mut token: Option<String> = None;
        // One more iteration than there can be pages, so a token that never clears is
        // caught as a failure rather than hanging the suite.
        for page in 0..=MAX_PAGES {
            let mut body = request.clone();
            if let Some(token) = token.as_deref() {
                body["NextToken"] = json!(token);
            }
            let (protections, next) = self.list_page(case, &body).await;
            assert!(
                protections.len() <= page_size,
                "case {case}: page {page} carries {} protections, more than the page size {page_size}",
                protections.len()
            );
            for protection in &protections {
                ids.push(member(protection, "Id"));
            }
            match next {
                None => return ids,
                Some(next) => {
                    assert!(
                        !protections.is_empty(),
                        "case {case}: page {page} carries a NextToken but no protections"
                    );
                    token = Some(next);
                }
            }
        }
        panic!("case {case}: ListProtections never stopped issuing NextToken");
    }
}

/// The most pages [`Emulator::list_all_ids`] follows before calling the pagination
/// broken.
const MAX_PAGES: usize = 64;

/// The wire error code a body names, as a client branches on it, or `""` for a success. A
/// `__type` may be namespaced (`com.amazonaws.shield#Foo`); the code clients branch on is
/// the shape name.
fn error_code_of(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit('#').next().unwrap_or(code))
        .unwrap_or_default()
}

/// A string member of a JSON object, which must be present.
fn member(body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("member {name} is absent or not a string in {body}"))
        .to_string()
}

/// A timestamp member as the wire carries it, in seconds.
///
/// The `awsJson1_1` default rendering for a timestamp is epoch seconds; a model that
/// asked for `date-time` would render an RFC 3339 string instead, so both are accepted
/// and only the VALUE is asserted on.
fn seconds(body: &Value, name: &str) -> f64 {
    let value = body
        .get(name)
        .unwrap_or_else(|| panic!("member {name} is absent in {body}"));
    match value {
        Value::Number(number) => number.as_f64().expect("a JSON number is an f64"),
        Value::String(rendered) => {
            let parsed = ::aws_smithy_types::DateTime::from_str(
                rendered,
                ::aws_smithy_types::date_time::Format::DateTime,
            )
            .unwrap_or_else(|e| panic!("member {name} is not an RFC 3339 instant ({e}): {rendered}"));
            parsed.as_secs_f64()
        }
        other => panic!("member {name} is neither a number nor a string: {other}"),
    }
}

/// The ARN layouts `CreateProtectionRequest$ResourceArn` documents, one row per
/// documented format, each with the `ProtectedResourceType` it names. The last row is
/// an ARN in NO documented layout (a Network Load Balancer, which Shield Advanced
/// protects only through an Elastic IP): it is protectable but carries no resource
/// type.
const RESOURCE_ARNS: &[(&str, &str, Option<&str>)] = &[
    (
        "application load balancer",
        "arn:aws:elasticloadbalancing:us-east-1:000000000000:loadbalancer/app/my-alb/0123456789abcdef",
        Some("APPLICATION_LOAD_BALANCER"),
    ),
    (
        "classic load balancer",
        "arn:aws:elasticloadbalancing:eu-west-1:000000000000:loadbalancer/my-classic-lb",
        Some("CLASSIC_LOAD_BALANCER"),
    ),
    (
        "cloudfront distribution",
        "arn:aws:cloudfront::000000000000:distribution/E1XMPLDISTRIBUTION",
        Some("CLOUDFRONT_DISTRIBUTION"),
    ),
    (
        "global accelerator",
        "arn:aws:globalaccelerator::000000000000:accelerator/1de2e4b1-0000-4000-8000-0123456789ab",
        Some("GLOBAL_ACCELERATOR"),
    ),
    (
        "route 53 hosted zone",
        "arn:aws:route53:::hostedzone/Z1XMPLHOSTEDZONE",
        Some("ROUTE_53_HOSTED_ZONE"),
    ),
    (
        "elastic ip allocation",
        "arn:aws:ec2:ap-southeast-2:000000000000:eip-allocation/eipalloc-0123456789abcdef0",
        Some("ELASTIC_IP_ALLOCATION"),
    ),
    (
        "network load balancer",
        "arn:aws:elasticloadbalancing:us-west-2:000000000000:loadbalancer/net/my-nlb/0123456789abcdef",
        None,
    ),
];

#[tokio::test]
async fn an_account_holds_at_most_one_subscription_and_reports_the_stored_one() {
    let emulator = Emulator::new();

    // Before activation there is no subscription to report, and the account is
    // INACTIVE.
    emulator
        .call("DescribeSubscription", &json!({}))
        .await
        .expect_error("describe before subscribe", 400, "ResourceNotFoundException");
    let state = emulator.call("GetSubscriptionState", &json!({})).await;
    assert_eq!(
        member(state.expect_ok("state before subscribe"), "SubscriptionState"),
        SUBSCRIPTION_STATE_INACTIVE,
        "case state before subscribe: expected {SUBSCRIPTION_STATE_INACTIVE}, got {state:?}"
    );

    emulator.subscribe().await;

    // A second activation is a conflict, not a second subscription.
    emulator
        .call("CreateSubscription", &json!({}))
        .await
        .expect_error("subscribe twice", 400, "ResourceAlreadyExistsException");

    let state = emulator.call("GetSubscriptionState", &json!({})).await;
    assert_eq!(
        member(state.expect_ok("state after subscribe"), "SubscriptionState"),
        SUBSCRIPTION_STATE_ACTIVE,
        "case state after subscribe: expected {SUBSCRIPTION_STATE_ACTIVE}, got {state:?}"
    );

    let first = emulator.call("DescribeSubscription", &json!({})).await;
    let first = first.expect_ok("describe subscription").clone();
    let subscription = first
        .get("Subscription")
        .unwrap_or_else(|| panic!("case describe subscription: no Subscription in {first}"));

    assert_eq!(
        member(subscription, "AutoRenew"),
        AUTO_RENEW_ENABLED,
        "case describe subscription: a new subscription renews automatically, got {subscription}"
    );
    assert_eq!(
        member(subscription, "ProactiveEngagementStatus"),
        PROACTIVE_ENGAGEMENT_STATUS_DISABLED,
        "case describe subscription: proactive engagement is off until asked for, got {subscription}"
    );
    let commitment = subscription
        .get("TimeCommitmentInSeconds")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case describe subscription: no TimeCommitmentInSeconds in {subscription}"));
    assert_eq!(
        commitment,
        SUBSCRIPTION_TIME_COMMITMENT.as_secs() as i64,
        "case describe subscription: expected the subscription's commitment, got {commitment}"
    );
    let start = seconds(subscription, "StartTime");
    let end = seconds(subscription, "EndTime");
    assert!(
        start > 1_700_000_000.0,
        "case describe subscription: StartTime must be a real clock reading, got {start}"
    );
    assert!(
        (end - start - commitment as f64).abs() < 1.0,
        "case describe subscription: EndTime must be StartTime plus the commitment, got {start} and {end}"
    );
    let subscription_arn = member(subscription, "SubscriptionArn");
    assert!(
        subscription_arn.starts_with(&format!("arn:aws:shield::{ACCOUNT_ID}:subscription/")),
        "case describe subscription: unexpected SubscriptionArn {subscription_arn}"
    );

    // Every protected resource type the model declares carries a limit, and the limits
    // the subscription grants match the protection cap this emulator enforces.
    let limits = subscription
        .get("SubscriptionLimits")
        .and_then(|l| l.get("ProtectionLimits"))
        .and_then(|l| l.get("ProtectedResourceTypeLimits"))
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case describe subscription: no ProtectedResourceTypeLimits in {subscription}"));
    let limited: BTreeSet<String> = limits.iter().map(|limit| member(limit, "Type")).collect();
    let modelled: BTreeSet<String> = PROTECTED_RESOURCE_TYPE_VALUES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    assert_eq!(
        limited, modelled,
        "case describe subscription: every modelled ProtectedResourceType must carry a limit, got {limits:?}"
    );
    for limit in limits {
        let max = limit.get("Max").and_then(Value::as_i64);
        assert_eq!(
            max,
            Some(MAX_PROTECTIONS_PER_ACCOUNT),
            "case describe subscription: limit {limit} must report the enforced maximum"
        );
    }

    // A read does not change what a later caller sees.
    let again = emulator.call("DescribeSubscription", &json!({})).await;
    assert_eq!(
        again.expect_ok("describe subscription again"),
        &first,
        "case describe subscription again: a read must not change the subscription"
    );
}

#[tokio::test]
async fn every_documented_resource_arn_layout_round_trips_through_both_addresses() {
    let emulator = Emulator::new();
    emulator.subscribe().await;

    let mut ids: BTreeSet<String> = BTreeSet::new();
    for (case, resource_arn, resource_type) in RESOURCE_ARNS {
        let name = format!("protect-{case}").replace(' ', "-");
        let id = emulator.create_protection(case, &name, resource_arn).await;

        assert_eq!(
            id.len(),
            36,
            "case {case}: a ProtectionId is 36 characters, got {id:?}"
        );
        assert!(
            id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "case {case}: a ProtectionId matches ^[a-zA-Z0-9\\-]*$, got {id:?}"
        );
        // The canonical hyphenated version-4 UUID form: 8-4-4-4-12 lowercase hex with
        // the version nibble at index 14 and the variant nibble at index 19.
        let groups: Vec<&str> = id.split('-').collect();
        assert_eq!(
            groups.iter().map(|g| g.len()).collect::<Vec<_>>(),
            vec![8, 4, 4, 4, 12],
            "case {case}: a ProtectionId is a hyphenated UUID, got {id:?}"
        );
        assert!(
            groups
                .iter()
                .all(|group| group.chars().all(|c| c.is_ascii_hexdigit() && !c.is_uppercase())),
            "case {case}: a ProtectionId's groups are lowercase hex, got {id:?}"
        );
        assert_eq!(
            id.as_bytes()[14] as char,
            '4',
            "case {case}: a ProtectionId carries the version-4 nibble, got {id:?}"
        );
        assert!(
            matches!(id.as_bytes()[19] as char, '8' | '9' | 'a' | 'b'),
            "case {case}: a ProtectionId carries the RFC 4122 variant nibble, got {id:?}"
        );
        assert!(
            ids.insert(id.clone()),
            "case {case}: ProtectionId {id} was already issued to another protection"
        );

        // Both of the addresses `DescribeProtection` accepts report the SAME stored
        // record — the values the create persisted, not the request's own.
        let by_id = emulator
            .call("DescribeProtection", &json!({ "ProtectionId": id }))
            .await;
        let by_id = by_id.expect_ok(case).clone();
        let by_arn = emulator
            .call("DescribeProtection", &json!({ "ResourceArn": resource_arn }))
            .await;
        assert_eq!(
            by_arn.expect_ok(case),
            &by_id,
            "case {case}: describing by ResourceArn must report the same protection as by id"
        );

        let protection = by_id
            .get("Protection")
            .unwrap_or_else(|| panic!("case {case}: no Protection in {by_id}"));
        assert_eq!(
            member(protection, "Id"),
            id,
            "case {case}: expected the created id, got {protection}"
        );
        assert_eq!(
            member(protection, "Name"),
            name,
            "case {case}: expected the created name, got {protection}"
        );
        assert_eq!(
            member(protection, "ResourceArn"),
            *resource_arn,
            "case {case}: expected the protected resource's ARN, got {protection}"
        );
        assert_eq!(
            member(protection, "ProtectionArn"),
            format!("arn:aws:shield::{ACCOUNT_ID}:protection/{id}"),
            "case {case}: expected the protection's own ARN, got {protection}"
        );
        assert_eq!(
            protection.get("HealthCheckIds").and_then(Value::as_array),
            Some(&vec![]),
            "case {case}: a new protection has no health check associated, got {protection}"
        );

        // The resource type follows the ARN's documented layout, and every type this
        // service derives is one the model declares.
        assert_eq!(
            protected_resource_type(resource_arn),
            *resource_type,
            "case {case}: unexpected ProtectedResourceType for {resource_arn}"
        );
        if let Some(resource_type) = resource_type {
            assert!(
                PROTECTED_RESOURCE_TYPE_VALUES.contains(resource_type),
                "case {case}: {resource_type} is not a modelled ProtectedResourceType"
            );
        }
    }

    // `InclusionFilters` narrows the listed set, exactly as the stored records say:
    // one filter per type, and a protection must match every type given.
    for (case, resource_arn, resource_type) in RESOURCE_ARNS {
        let Some(resource_type) = resource_type else {
            continue;
        };
        let by_type = emulator
            .list_all_ids(
                case,
                &json!({ "InclusionFilters": { "ResourceTypes": [resource_type] } }),
                DEFAULT_LIST_PROTECTIONS_MAX_RESULTS as usize,
            )
            .await;
        let by_arn = emulator
            .list_all_ids(
                case,
                &json!({ "InclusionFilters": { "ResourceArns": [resource_arn] } }),
                DEFAULT_LIST_PROTECTIONS_MAX_RESULTS as usize,
            )
            .await;
        assert_eq!(
            by_type, by_arn,
            "case {case}: exactly one protection has resource type {resource_type}, so filtering \
             by type and by its ARN must report the same one"
        );
        assert_eq!(
            by_type.len(),
            1,
            "case {case}: expected one protection of type {resource_type}, got {by_type:?}"
        );
    }

    // A filter naming a value no protection carries matches nothing — not everything.
    let none = emulator
        .list_all_ids(
            "unmatched name filter",
            &json!({ "InclusionFilters": { "ProtectionNames": ["no-such-protection"] } }),
            DEFAULT_LIST_PROTECTIONS_MAX_RESULTS as usize,
        )
        .await;
    assert!(
        none.is_empty(),
        "case unmatched name filter: expected no protections, got {none:?}"
    );
}

#[tokio::test]
async fn describe_protection_needs_exactly_one_address() {
    let emulator = Emulator::new();
    emulator.subscribe().await;
    let arn = RESOURCE_ARNS[0].1;
    let id = emulator.create_protection("seed", "seed", arn).await;

    // Both addresses, or neither, is refused — the model documents "either ... but not
    // both".
    emulator
        .call(
            "DescribeProtection",
            &json!({ "ProtectionId": id, "ResourceArn": arn }),
        )
        .await
        .expect_error("both addresses", 400, "InvalidParameterException");
    emulator
        .call("DescribeProtection", &json!({}))
        .await
        .expect_error("neither address", 400, "InvalidParameterException");

    // An address that resolves to nothing is a missing resource, whichever form it
    // took. The unknown id is a well-formed `ProtectionId` (36 characters), so it is
    // the LOOKUP that fails, not the constraint validator.
    for (case, request) in [
        (
            "unknown id",
            json!({ "ProtectionId": "00000000-0000-4000-8000-000000000000" }),
        ),
        (
            "unknown arn",
            json!({ "ResourceArn": "arn:aws:cloudfront::000000000000:distribution/ENOTPROTECTED" }),
        ),
    ] {
        emulator
            .call("DescribeProtection", &request)
            .await
            .expect_error(case, 400, "ResourceNotFoundException");
    }
}

#[tokio::test]
async fn one_resource_carries_at_most_one_protection() {
    let emulator = Emulator::new();
    emulator.subscribe().await;

    for (case, resource_arn, _) in RESOURCE_ARNS {
        let id = emulator.create_protection(case, "first", resource_arn).await;

        // A second protection for the same resource is refused however it is named.
        emulator
            .call(
                "CreateProtection",
                &json!({ "Name": "second", "ResourceArn": resource_arn }),
            )
            .await
            .expect_error(case, 400, "ResourceAlreadyExistsException");

        // Releasing the protection releases the resource: it can be protected again,
        // under a new id.
        emulator
            .call("DeleteProtection", &json!({ "ProtectionId": id }))
            .await
            .expect_ok(case);
        let again = emulator
            .create_protection(case, "third", resource_arn)
            .await;
        assert_ne!(
            again, id,
            "case {case}: re-protecting a resource mints a new ProtectionId"
        );
    }
}

#[tokio::test]
async fn list_protections_reports_every_protection_once_in_creation_order() {
    let emulator = Emulator::new();
    emulator.subscribe().await;

    // Seven protections, so the page sizes below divide the set evenly, unevenly, and
    // not at all.
    let mut created = Vec::new();
    for index in 0..7 {
        created.push(
            emulator
                .create_protection(
                    &format!("seed {index}"),
                    &format!("protection-{index}"),
                    &format!("arn:aws:cloudfront::{ACCOUNT_ID}:distribution/E{index:013}"),
                )
                .await,
        );
    }

    // Every page size reports the same protections, in creation order, each exactly
    // once — including a size larger than the set and the model's default (no
    // `MaxResults` at all).
    for page_size in [1_usize, 2, 3, 6, 7, 8, 10_000] {
        let ids = emulator
            .list_all_ids(
                &format!("page size {page_size}"),
                &json!({ "MaxResults": page_size }),
                page_size,
            )
            .await;
        assert_eq!(
            ids, created,
            "case page size {page_size}: expected every protection once in creation order"
        );
    }
    let ids = emulator
        .list_all_ids(
            "default page size",
            &json!({}),
            DEFAULT_LIST_PROTECTIONS_MAX_RESULTS as usize,
        )
        .await;
    assert_eq!(
        ids, created,
        "case default page size: expected every protection once in creation order"
    );

    // The first page of a two-at-a-time walk carries a token, and the page is exactly
    // the first two created.
    let (page, token) = emulator
        .list_page("first page of two", &json!({ "MaxResults": 2 }))
        .await;
    let page_ids: Vec<String> = page.iter().map(|p| member(p, "Id")).collect();
    assert_eq!(
        page_ids,
        created[..2].to_vec(),
        "case first page of two: expected the first two protections created"
    );
    let token = token.expect("case first page of two: four protections remain, so a NextToken is due");

    // A token keeps meaning the same place after an earlier protection is deleted: the
    // page that follows it never repeats what was already reported.
    emulator
        .call("DeleteProtection", &json!({ "ProtectionId": created[0] }))
        .await
        .expect_ok("delete the first protection");
    let (page, _) = emulator
        .list_page(
            "resume after a delete",
            &json!({ "MaxResults": 2, "NextToken": token }),
        )
        .await;
    let page_ids: Vec<String> = page.iter().map(|p| member(p, "Id")).collect();
    assert_eq!(
        page_ids,
        created[2..4].to_vec(),
        "case resume after a delete: expected the protections after the token's place"
    );

    // A token this service did not issue is refused rather than half-understood.
    for (case, token) in [
        ("not hex", "not-a-token"),
        ("hex of foreign text", "6e6f742d612d746f6b656e"),
        ("hex of a bad position", &::hex::encode("protections/v1:nope")),
        ("empty-ish", "00"),
    ] {
        emulator
            .call("ListProtections", &json!({ "NextToken": token }))
            .await
            .expect_error(case, 400, "InvalidPaginationTokenException");
    }
}

#[tokio::test]
async fn deleting_a_protection_removes_it_and_cannot_be_repeated() {
    let emulator = Emulator::new();
    emulator.subscribe().await;

    let mut ids = Vec::new();
    for (case, resource_arn, _) in RESOURCE_ARNS {
        ids.push(
            emulator
                .create_protection(case, "to-be-deleted", resource_arn)
                .await,
        );
    }

    for (index, id) in ids.iter().enumerate() {
        let case = format!("delete {index}");
        emulator
            .call("DeleteProtection", &json!({ "ProtectionId": id }))
            .await
            .expect_ok(&case);

        // Gone from both readers...
        emulator
            .call("DescribeProtection", &json!({ "ProtectionId": id }))
            .await
            .expect_error(&case, 400, "ResourceNotFoundException");
        let listed = emulator
            .list_all_ids(&case, &json!({ "MaxResults": 2 }), 2)
            .await;
        assert_eq!(
            listed,
            ids[index + 1..].to_vec(),
            "case {case}: expected only the protections not yet deleted"
        );

        // ...and a repeat delete finds nothing.
        emulator
            .call("DeleteProtection", &json!({ "ProtectionId": id }))
            .await
            .expect_error(&format!("{case} again"), 400, "ResourceNotFoundException");
    }
}

#[tokio::test]
async fn the_account_protection_limit_refuses_one_create_too_many() {
    let emulator = Emulator::new();
    emulator.subscribe().await;

    // Fill the account to its limit. Each ARN is distinct, so nothing is refused as a
    // duplicate on the way up.
    let mut ids = Vec::new();
    for index in 0..MAX_PROTECTIONS_PER_ACCOUNT {
        ids.push(
            emulator
                .create_protection(
                    "filling the account",
                    &format!("protection-{index}"),
                    &format!("arn:aws:cloudfront::{ACCOUNT_ID}:distribution/EFILL{index:011}"),
                )
                .await,
        );
    }

    // One more would exceed the limit, and the refusal names the limit it would
    // exceed.
    let over = emulator
        .call(
            "CreateProtection",
            &json!({
                "Name": "one-too-many",
                "ResourceArn": format!("arn:aws:cloudfront::{ACCOUNT_ID}:distribution/EOVERTHELIMIT"),
            }),
        )
        .await;
    over.expect_error("one past the limit", 400, "LimitsExceededException");
    assert_eq!(
        over.body.get("Limit").and_then(Value::as_i64),
        Some(MAX_PROTECTIONS_PER_ACCOUNT),
        "case one past the limit: the refusal must carry the threshold, got {over:?}"
    );
    assert_eq!(
        member(&over.body, "Type"),
        "protection",
        "case one past the limit: the refusal must name the limit's type, got {over:?}"
    );

    // Releasing a protection makes room for exactly one more.
    emulator
        .call("DeleteProtection", &json!({ "ProtectionId": ids[0] }))
        .await
        .expect_ok("free one slot");
    emulator
        .create_protection(
            "after freeing a slot",
            "room-for-one-more",
            &format!("arn:aws:cloudfront::{ACCOUNT_ID}:distribution/EOVERTHELIMIT"),
        )
        .await;
    emulator
        .call(
            "CreateProtection",
            &json!({
                "Name": "one-too-many-again",
                "ResourceArn": format!("arn:aws:cloudfront::{ACCOUNT_ID}:distribution/EONEMORE"),
            }),
        )
        .await
        .expect_error("full again", 400, "LimitsExceededException");
}

#[tokio::test]
async fn protection_operations_need_a_subscription() {
    let emulator = Emulator::new();

    // Without a subscription there is nothing to add a protection to, and no set to
    // list.
    emulator
        .call(
            "CreateProtection",
            &json!({ "Name": "unsubscribed", "ResourceArn": RESOURCE_ARNS[0].1 }),
        )
        .await
        .expect_error("create without a subscription", 400, "ResourceNotFoundException");
    emulator
        .call("ListProtections", &json!({}))
        .await
        .expect_error("list without a subscription", 400, "ResourceNotFoundException");

    // And once the account subscribes, the very same calls work.
    emulator.subscribe().await;
    let id = emulator
        .create_protection("create after subscribing", "subscribed", RESOURCE_ARNS[0].1)
        .await;
    let listed = emulator
        .list_all_ids(
            "list after subscribing",
            &json!({}),
            DEFAULT_LIST_PROTECTIONS_MAX_RESULTS as usize,
        )
        .await;
    assert_eq!(
        listed,
        vec![id],
        "case list after subscribing: expected the protection just created"
    );
}

// ---------------------------------------------------------------------------
// The second wire protocol this model declares
// ---------------------------------------------------------------------------
//
// RULE: a service whose model declares several protocol traits serves every request in
// the protocol THAT request names — `POST /service/{Service}/operation/{Operation}` with
// `smithy-protocol: rpc-v2-cbor` and a CBOR body for the one, `POST /` with
// `X-Amz-Target` and a JSON body for the other — decoding both to the same modelled
// input, serving both from the one store, and answering each in the framing and the error
// envelope of the protocol that carried the call. A request that names NONE of the
// declared protocols is not served at all.
//
// The rows below differ along what that rule generalises over: which wire carried the
// call, how a CBOR request writes its container lengths, which operation and which
// resource it names, and which class of answer it earns.

/// The `{Service}` label of this service's `rpcv2Cbor` request paths: the local name of
/// the model's service shape (`smithy_query(query="service_info")` reports the service
/// `AWSShield_20160616`), which is also the prefix of its `awsJson1_1` `X-Amz-Target`.
const SERVICE_LABEL: &str = "AWSShield_20160616";

/// The header that protocol's specification requires on every one of its requests and
/// responses, and the value it carries.
const SMITHY_PROTOCOL: (&str, &str) = ("smithy-protocol", "rpc-v2-cbor");

/// The media type that protocol carries its bodies under.
const CBOR_MEDIA_TYPE: &str = "application/cbor";

/// A `ProtectionId` no create ever minted, in the exact form the model declares for
/// `DescribeProtectionRequest$ProtectionId` (length 36..36, pattern `^[a-zA-Z0-9\-]*$`),
/// so only the absence of the record can decide the answer.
const UNKNOWN_PROTECTION_ID: &str = "00000000-0000-4000-8000-000000000000";

/// How a CBOR request writes its container headers. Both forms are CBOR and both are what
/// some client sends, so every case is sent in each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lengths {
    /// Every map and array declares its entry count up front.
    Declared,
    /// Every map and array is opened and closed by a break, as the framework's own
    /// serializer writes them.
    Indefinite,
}

impl Lengths {
    /// Both framings, for a case that is sent in each.
    const BOTH: [Self; 2] = [Self::Declared, Self::Indefinite];

    /// How a case names this framing.
    fn case(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Indefinite => "indefinite",
        }
    }
}

/// `value` as the CBOR item carrying the same members, with container lengths written as
/// `lengths` says.
///
/// Encoded with the CBOR implementation the framework's own codec is built on, so the
/// bytes a case sends are the bytes a client of this protocol sends.
fn cbor_bytes(value: &Value, lengths: Lengths) -> Vec<u8> {
    fn write(encoder: &mut Encoder, value: &Value, lengths: Lengths) {
        match value {
            Value::Null => {
                encoder.null();
            }
            Value::Bool(flag) => {
                encoder.boolean(*flag);
            }
            Value::Number(number) => match number.as_i64() {
                Some(whole) => {
                    encoder.long(whole);
                }
                None => {
                    encoder.double(number.as_f64().unwrap_or_default());
                }
            },
            Value::String(text) => {
                encoder.str(text);
            }
            Value::Array(elements) => {
                match lengths {
                    Lengths::Declared => encoder.array(elements.len()),
                    Lengths::Indefinite => encoder.begin_array(),
                };
                for element in elements {
                    write(encoder, element, lengths);
                }
                if lengths == Lengths::Indefinite {
                    encoder.end();
                }
            }
            Value::Object(members) => {
                match lengths {
                    Lengths::Declared => encoder.map(members.len()),
                    Lengths::Indefinite => encoder.begin_map(),
                };
                for (name, held) in members {
                    encoder.str(name);
                    write(encoder, held, lengths);
                }
                if lengths == Lengths::Indefinite {
                    encoder.end();
                }
            }
        }
    }
    let mut encoder = Encoder::new(Vec::new());
    write(&mut encoder, value, lengths);
    encoder.into_writer()
}

/// A CBOR response body as the value a client of this protocol decodes, decoded with the
/// same implementation rather than scanned as bytes — so what an assertion reads is the
/// WHOLE decoded answer.
///
/// Every number is carried as a double, because the two protocols write one number in
/// different wire forms and the form is each codec's own; [`agree`] compares the two
/// answers on their values.
fn decoded_cbor(body: &[u8]) -> Value {
    fn read(decoder: &mut Decoder<'_>) -> Value {
        let datatype = decoder
            .datatype()
            .unwrap_or_else(|error| panic!("the body ends where an item was expected: {error}"));
        match datatype {
            Type::String | Type::StringIndef => Value::String(
                decoder
                    .string()
                    .unwrap_or_else(|error| panic!("a text item does not read: {error}")),
            ),
            Type::Bool => Value::Bool(
                decoder
                    .boolean()
                    .unwrap_or_else(|error| panic!("a boolean does not read: {error}")),
            ),
            Type::U8 | Type::U16 | Type::U32 | Type::U64 | Type::I8 | Type::I16 | Type::I32
            | Type::I64 | Type::Int => number(
                decoder
                    .long()
                    .unwrap_or_else(|error| panic!("a whole number does not read: {error}"))
                    as f64,
            ),
            Type::F16 | Type::F32 | Type::F64 => number(
                decoder
                    .double()
                    .unwrap_or_else(|error| panic!("a number does not read: {error}")),
            ),
            Type::Null => {
                decoder.null().expect("a null reads");
                Value::Null
            }
            // A timestamp: this protocol writes one as a TAGGED number of epoch seconds,
            // where the other wire writes the bare number, so it is read back as that
            // number and the two answers compare on the same instant.
            Type::Tag => number(
                decoder
                    .timestamp()
                    .unwrap_or_else(|error| panic!("a timestamp does not read: {error}"))
                    .as_secs_f64(),
            ),
            Type::Array | Type::ArrayIndef => {
                let declared = decoder
                    .list()
                    .unwrap_or_else(|error| panic!("an array header does not read: {error}"));
                let mut elements = Vec::new();
                while !at_end(decoder, declared, elements.len()) {
                    elements.push(read(decoder));
                }
                end_container(decoder, declared);
                Value::Array(elements)
            }
            Type::Map | Type::MapIndef => {
                let declared = decoder
                    .map()
                    .unwrap_or_else(|error| panic!("a map header does not read: {error}"));
                let mut entries = serde_json::Map::new();
                while !at_end(decoder, declared, entries.len()) {
                    let key = decoder
                        .string()
                        .unwrap_or_else(|error| panic!("a map key is not text: {error}"));
                    entries.insert(key, read(decoder));
                }
                end_container(decoder, declared);
                Value::Object(entries)
            }
            other => panic!("a response body carries no item of type {other:?}"),
        }
    }

    /// Whether a container that declared `declared` entries (or none, for an indefinite
    /// one) ends here, `read` entries in.
    fn at_end(decoder: &mut Decoder<'_>, declared: Option<u64>, read: usize) -> bool {
        match declared {
            Some(entries) => read as u64 == entries,
            None => matches!(
                decoder
                    .datatype()
                    .unwrap_or_else(|error| panic!("a container ends mid-entry: {error}")),
                Type::Break
            ),
        }
    }

    /// Consume the break that terminates an indefinite-length container.
    fn end_container(decoder: &mut Decoder<'_>, declared: Option<u64>) {
        if declared.is_none() {
            decoder
                .skip()
                .unwrap_or_else(|error| panic!("the break of a container does not read: {error}"));
        }
    }

    let mut decoder = Decoder::new(body);
    read(&mut decoder)
}

/// `held` as a JSON number, which every finite double is.
fn number(held: f64) -> Value {
    serde_json::Number::from_f64(held).map_or(Value::Null, Value::Number)
}

/// How far apart two numbers may be and still be the same value: one millisecond.
///
/// The two protocols write a TIMESTAMP with the precision each of their codecs keeps —
/// the CBOR one a tagged number of epoch seconds to the millisecond, the JSON one the
/// bare number to the microsecond — and that precision is the codec's, not part of the
/// payload. Every other number this service answers is whole, so nothing else turns on
/// it.
const SAME_NUMBER: f64 = 0.001;

/// Whether two answers carry the same payload: the same members, the same elements in the
/// same order, and values equal — numbers to within [`SAME_NUMBER`], since the wire FORM
/// and the precision a number travels in are each protocol's own.
fn agree(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(held), Value::Number(other)) => {
            (held.as_f64().unwrap_or_default() - other.as_f64().unwrap_or_default()).abs()
                <= SAME_NUMBER
        }
        (Value::Array(held), Value::Array(other)) => {
            held.len() == other.len()
                && held
                    .iter()
                    .zip(other.iter())
                    .all(|(element, peer)| agree(element, peer))
        }
        (Value::Object(held), Value::Object(other)) => {
            held.len() == other.len()
                && held
                    .iter()
                    .all(|(name, value)| other.get(name).is_some_and(|peer| agree(value, peer)))
        }
        _ => left == right,
    }
}

/// One answer an `rpcv2Cbor` call earns: the status, the framing markers the response
/// carries, and its decoded body.
#[derive(Debug, Clone, PartialEq)]
struct CborAnswer {
    status: u16,
    content_type: String,
    smithy_protocol: String,
    body: Value,
}

/// How one wire answered a refused call: the status, the class a client branches on, and
/// the sentence it states.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Stated {
    status: u16,
    code: String,
    message: String,
}

/// The class and the sentence `body` states, under either spelling an error shape of this
/// model or the framework's own renderer may use. The class is read with the one reader
/// both wires share, so the two cannot drift.
fn stated(status: u16, body: &Value) -> Stated {
    Stated {
        status,
        code: error_code_of(body).to_string(),
        message: body
            .get("message")
            .or_else(|| body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    }
}

impl Emulator {
    /// Call `operation` over this service's `rpcv2Cbor` protocol: the operation named by
    /// the request PATH, the body as CBOR, the framing header, and no `X-Amz-Target` —
    /// which is what a client of that protocol sends.
    async fn cbor_call(&self, lengths: Lengths, operation: &str, body: &Value) -> CborAnswer {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("/service/{SERVICE_LABEL}/operation/{operation}"))
            .header(SMITHY_PROTOCOL.0, SMITHY_PROTOCOL.1)
            .header("content-type", CBOR_MEDIA_TYPE)
            .header("accept", CBOR_MEDIA_TYPE)
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/us-east-1/shield/aws4_request, \
                 SignedHeaders=host;x-amz-date, Signature=0123456789abcdef",
            )
            .body(bytes::Bytes::from(cbor_bytes(body, lengths)))
            .expect("a well-formed rpc-v2-cbor request");
        let response = self.router.dispatch(request).await;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        let content_type = header("content-type");
        let smithy_protocol = header(SMITHY_PROTOCOL.0);
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            decoded_cbor(&bytes)
        };
        CborAnswer {
            status,
            content_type,
            smithy_protocol,
            body,
        }
    }

    /// [`Emulator::cbor_call`] for a call that must succeed, asserting the framing every
    /// answer of this protocol carries and handing back the decoded output.
    async fn cbor_ok(&self, case: &str, lengths: Lengths, operation: &str, body: &Value) -> Value {
        let answer = self.cbor_call(lengths, operation, body).await;
        assert_eq!(
            answer.status,
            200,
            "case {case}: {operation} must succeed over rpc-v2-cbor with {} lengths, got {answer:?}",
            lengths.case()
        );
        assert_eq!(
            (
                answer.content_type.as_str(),
                answer.smithy_protocol.as_str()
            ),
            (CBOR_MEDIA_TYPE, SMITHY_PROTOCOL.1),
            "case {case}: {operation} must declare this protocol's framing, got {answer:?}"
        );
        answer.body
    }
}

#[tokio::test]
async fn the_protection_lifecycle_is_served_over_the_rpcv2_cbor_wire() {
    for lengths in Lengths::BOTH {
        let emulator = Emulator::new();
        let case = format!("the lifecycle over rpc-v2-cbor, {} lengths", lengths.case());

        emulator
            .cbor_ok(&case, lengths, "CreateSubscription", &json!({}))
            .await;
        let state = emulator
            .cbor_ok(&case, lengths, "GetSubscriptionState", &json!({}))
            .await;
        assert_eq!(
            member(&state, "SubscriptionState"),
            SUBSCRIPTION_STATE_ACTIVE,
            "case {case}: the account is subscribed, got {state}"
        );

        // One create per ARN layout `CreateProtectionRequest$ResourceArn` documents, so
        // the rows differ in the resource protected as well as in the framing.
        let mut ids = Vec::new();
        for (arn_case, resource_arn, _) in RESOURCE_ARNS {
            let row = format!("{case}: {arn_case}");
            let created = emulator
                .cbor_ok(
                    &row,
                    lengths,
                    "CreateProtection",
                    &json!({ "Name": "over-cbor", "ResourceArn": resource_arn }),
                )
                .await;
            let id = member(&created, "ProtectionId");
            let read = emulator
                .cbor_ok(
                    &row,
                    lengths,
                    "DescribeProtection",
                    &json!({ "ProtectionId": id }),
                )
                .await;
            let protection = read
                .get("Protection")
                .unwrap_or_else(|| panic!("case {row}: DescribeProtection returned no Protection: {read}"));
            assert_eq!(
                (
                    member(protection, "Id"),
                    member(protection, "ResourceArn"),
                    member(protection, "ProtectionArn"),
                ),
                (
                    id.clone(),
                    (*resource_arn).to_string(),
                    format!("arn:aws:shield::{ACCOUNT_ID}:protection/{id}"),
                ),
                "case {row}: the protection must read back as it was written, got {protection}"
            );
            ids.push(id);
        }

        // An input carrying a nested structure and a list of enum values decodes the same
        // way off this wire: one filter per documented resource type reports exactly the
        // protection of that type.
        for (index, (arn_case, _, resource_type)) in RESOURCE_ARNS.iter().enumerate() {
            let Some(resource_type) = resource_type else {
                continue;
            };
            let row = format!("{case}: filtering on {arn_case}");
            let filtered = emulator
                .cbor_ok(
                    &row,
                    lengths,
                    "ListProtections",
                    &json!({ "InclusionFilters": { "ResourceTypes": [resource_type] } }),
                )
                .await;
            let matched: Vec<String> = filtered
                .get("Protections")
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {row}: no Protections in {filtered}"))
                .iter()
                .map(|protection| member(protection, "Id"))
                .collect();
            assert_eq!(
                matched,
                vec![ids[index].clone()],
                "case {row}: expected exactly the protection created for this ARN layout, which \
                 is the only one of type {resource_type}"
            );
        }

        let listed = emulator
            .cbor_ok(&case, lengths, "ListProtections", &json!({}))
            .await;
        let reported: Vec<String> = listed
            .get("Protections")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: ListProtections returned no Protections: {listed}"))
            .iter()
            .map(|protection| member(protection, "Id"))
            .collect();
        assert_eq!(
            reported, ids,
            "case {case}: every protection written over this wire is reported once, in creation \
             order"
        );

        for id in &ids {
            emulator
                .cbor_ok(
                    &case,
                    lengths,
                    "DeleteProtection",
                    &json!({ "ProtectionId": id }),
                )
                .await;
        }
        let emptied = emulator
            .cbor_ok(&case, lengths, "ListProtections", &json!({}))
            .await;
        assert_eq!(
            emptied
                .get("Protections")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(0),
            "case {case}: every protection was released, got {emptied}"
        );
    }
}

#[tokio::test]
async fn a_resource_written_over_one_declared_wire_is_read_back_through_the_other() {
    for lengths in Lengths::BOTH {
        // Each row writes the subscription over one wire and the protection over the
        // other, so neither record can have been served out of a per-protocol store.
        for created_over_cbor in [false, true] {
            let case = format!(
                "a protection created over {}, {} lengths",
                if created_over_cbor {
                    "rpc-v2-cbor"
                } else {
                    "awsJson1_1"
                },
                lengths.case()
            );
            let emulator = Emulator::new();
            let request = json!({ "Name": "either-wire", "ResourceArn": RESOURCE_ARNS[2].1 });
            let id = if created_over_cbor {
                emulator.subscribe().await;
                member(
                    &emulator
                        .cbor_ok(&case, lengths, "CreateProtection", &request)
                        .await,
                    "ProtectionId",
                )
            } else {
                emulator
                    .cbor_ok(&case, lengths, "CreateSubscription", &json!({}))
                    .await;
                member(
                    emulator.call("CreateProtection", &request).await.expect_ok(&case),
                    "ProtectionId",
                )
            };

            // Both wires report the one stored protection, and the one stored
            // subscription, as the same payload.
            for operation in ["DescribeProtection", "DescribeSubscription"] {
                let body = if operation == "DescribeProtection" {
                    json!({ "ProtectionId": id })
                } else {
                    json!({})
                };
                let over_cbor = emulator.cbor_ok(&case, lengths, operation, &body).await;
                let over_json = emulator.call(operation, &body).await;
                let over_json = over_json.expect_ok(&case).clone();
                assert!(
                    agree(&over_cbor, &over_json),
                    "case {case}: {operation} reports one stored record on both wires, got \
                     {over_cbor:?} over rpc-v2-cbor and {over_json:?} over awsJson1_1"
                );
            }

            // And what was stored is what was submitted, whichever wire submitted it.
            let read = emulator
                .cbor_ok(
                    &case,
                    lengths,
                    "DescribeProtection",
                    &json!({ "ProtectionId": id }),
                )
                .await;
            let protection = read
                .get("Protection")
                .unwrap_or_else(|| panic!("case {case}: no Protection in {read}"));
            assert_eq!(
                member(protection, "ResourceArn"),
                RESOURCE_ARNS[2].1,
                "case {case}: the stored protection carries the submitted resource, got \
                 {protection}"
            );
        }
    }
}

/// One call that must be refused, and whether the account holds a subscription when it is
/// made. Every request is well formed under the model unless the row is ABOUT a modelled
/// constraint, so nothing but the stated cause can decide the answer.
struct Refusal {
    case: &'static str,
    subscribed: bool,
    operation: &'static str,
    request: fn() -> Value,
    status: u16,
    code: &'static str,
}

/// One refusal per class this surface can answer with: a record that is absent, a record
/// that is already there, a value outside a modelled constraint (a pattern and a length,
/// on two different members), and a token the service never issued.
const REFUSALS: &[Refusal] = &[
    Refusal {
        case: "a protection id no create minted",
        subscribed: true,
        operation: "DescribeProtection",
        request: || json!({ "ProtectionId": UNKNOWN_PROTECTION_ID }),
        status: 400,
        code: "ResourceNotFoundException",
    },
    Refusal {
        case: "a protection list on an account that never subscribed",
        subscribed: false,
        operation: "ListProtections",
        request: || json!({}),
        status: 400,
        code: "ResourceNotFoundException",
    },
    Refusal {
        case: "a second subscription for one account",
        subscribed: true,
        operation: "CreateSubscription",
        request: || json!({}),
        status: 400,
        code: "ResourceAlreadyExistsException",
    },
    Refusal {
        case: "a resource arn outside the pattern the model declares",
        subscribed: true,
        operation: "CreateProtection",
        request: || json!({ "Name": "refused", "ResourceArn": "not-an-arn" }),
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        case: "a protection name outside the length the model declares",
        subscribed: true,
        operation: "CreateProtection",
        request: || json!({ "Name": "", "ResourceArn": RESOURCE_ARNS[0].1 }),
        status: 400,
        code: "ValidationException",
    },
    Refusal {
        case: "a pagination token this service never issued",
        subscribed: true,
        operation: "ListProtections",
        request: || json!({ "NextToken": "not-a-token-this-service-issued" }),
        status: 400,
        code: "InvalidPaginationTokenException",
    },
];

#[tokio::test]
async fn a_refusal_is_the_same_class_and_sentence_on_both_declared_wires() {
    for lengths in Lengths::BOTH {
        for refusal in REFUSALS {
            let case = format!("{} on both wires, {} lengths", refusal.case, lengths.case());

            // The same call on two accounts in the same state, one asked over each wire.
            let over_json = Emulator::new();
            if refusal.subscribed {
                over_json.subscribe().await;
            }
            let json_reply = over_json.call(refusal.operation, &(refusal.request)()).await;
            let json_stated = stated(json_reply.status, &json_reply.body);

            let over_cbor = Emulator::new();
            if refusal.subscribed {
                over_cbor
                    .cbor_ok(&case, lengths, "CreateSubscription", &json!({}))
                    .await;
            }
            let answer = over_cbor
                .cbor_call(lengths, refusal.operation, &(refusal.request)())
                .await;
            assert_eq!(
                (
                    answer.content_type.as_str(),
                    answer.smithy_protocol.as_str()
                ),
                (CBOR_MEDIA_TYPE, SMITHY_PROTOCOL.1),
                "case {case}: a refusal declares this protocol's framing too, got {answer:?}"
            );
            let cbor_stated = stated(answer.status, &answer.body);

            assert_eq!(
                (cbor_stated.status, cbor_stated.code.as_str()),
                (refusal.status, refusal.code),
                "case {case}: expected HTTP {} {}, got {cbor_stated:?}",
                refusal.status,
                refusal.code
            );
            assert!(
                !cbor_stated.message.is_empty(),
                "case {case}: a refusal states why it refused, got {cbor_stated:?}"
            );
            assert_eq!(
                cbor_stated, json_stated,
                "case {case}: one logical failure is one class, status and sentence on both \
                 wires, got {cbor_stated:?} over rpc-v2-cbor and {json_stated:?} over awsJson1_1"
            );
        }
    }
}

#[tokio::test]
async fn a_request_naming_neither_declared_protocol_is_not_served() {
    let emulator = Emulator::new();
    emulator.subscribe().await;

    // Each row reaches this service — the SigV4 credential scope names its signing name —
    // but names neither protocol the model declares: no `smithy-protocol` header and no
    // `rpcv2Cbor` path for the one, no `X-Amz-Target` and no `application/x-amz-json-*`
    // media type for the other.
    for (case, content_type) in [
        ("a bare JSON media type", "application/json"),
        (
            "the form-urlencoded media type of the query protocols",
            "application/x-www-form-urlencoded",
        ),
        ("no media type at all", ""),
    ] {
        let mut builder = http::Request::builder().method("POST").uri("/").header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/us-east-1/shield/aws4_request, \
             SignedHeaders=host;x-amz-date, Signature=0123456789abcdef",
        );
        if !content_type.is_empty() {
            builder = builder.header("content-type", content_type);
        }
        let request = builder
            .body(bytes::Bytes::from_static(b"{}"))
            .expect("a well-formed test request");
        let status = emulator.router.dispatch(request).await.status().as_u16();
        assert_eq!(
            status, 404,
            "case {case}: a request that names none of the declared protocols is not served, \
             got HTTP {status}"
        );
    }
}
