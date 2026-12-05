// SPDX-License-Identifier: CC0-1.0

//! The `rateLimit` an endpoint's throttling configuration may be set to.
//!
//! RULE: a member whose own documentation closes the set of values it admits accepts only
//! those values, whatever wider constraint the model carries for it — so a
//! `throttleConfig.rateLimit` outside the set the member lists is refused `400
//! ValidationException` on EVERY write path that carries a `throttleConfig`, nothing is
//! stored for it, and a rate inside the set is stored and reported by the endpoint
//! readers.
//!
//! The model constrains the member to `@range(min: 0)` alone, so the boundary validator
//! can refuse a negative rate and nothing else: the unsupported rows below are all
//! non-negative, and the one negative row is there to pin that the modelled bound still
//! answers for itself.
//!
//! Every assertion goes over the wire through the same [`Emulator`] harness the sibling
//! suites use: only the HTTP status, the `x-amzn-errortype` header and the JSON body are
//! inspected, so a rate that is not computed from persisted state cannot pass.

use serde_json::{json, Value};

use super::web_function_endpoint::{
    create_endpoint, function_with_a_revision, get_endpoint, initial_revision, member,
    update_endpoint,
};
use super::web_function_lifecycle::{Emulator, Reply};

/// The region every request here signs with.
const REGION: &str = "us-east-1";

/// Every `rateLimit` the member documents, in the order it lists them: "The value must be
/// one of the following supported values: `0`, `100`, `200`, `300`, `400`, `500`, `600`,
/// `700`, `800`, `900`, `1000`, `2000`, `3000`, `4000`, `5000`, `6000`, `7000`, `8000`,
/// `9000`, or `10000`." (source: `smithy_query(query="doc", shape="ThrottleConfig",
/// member="rateLimit")`).
///
/// Written out here rather than read from the crate, so the catalog the service enforces
/// is pinned against the member's documentation and not against itself.
const SUPPORTED_RATES: [i64; 20] = [
    0, 100, 200, 300, 400, 500, 600, 700, 800, 900, 1_000, 2_000, 3_000, 4_000, 5_000, 6_000,
    7_000, 8_000, 9_000, 10_000,
];

/// The rates every row of the refusal tables asks for: non-negative values the member's
/// documentation does not list, spanning where they fall relative to the set — just past
/// its smallest value, between two listed values in the hundreds part and in the
/// thousands part, either side of a listed value, either side of its largest value, and
/// the largest an `Integer` member can carry at all.
const UNSUPPORTED_RATES: [i64; 11] = [
    1,
    50,
    99,
    101,
    // The rate the issue reports.
    137,
    250,
    1_100,
    1_500,
    9_999,
    10_001,
    i32::MAX as i64,
];

/// The whole sentence a rate outside the documented set is refused with: AWS's counted
/// envelope over the clause a value outside a declared value set fails, the member path
/// the request spells the offending member at, and the value the request carried — the
/// same sentence the front door states for a constraint failure on a member of this
/// service (pinned for the enumerated types by the `enum_constraint_message` suite).
///
/// Every part outside the angle brackets is fixed text; the value and the member path come
/// from the request, and the bracketed set is the one the member documents.
fn expected_message(member_path: &str, rate: i64) -> String {
    let supported: Vec<String> = SUPPORTED_RATES.iter().map(i64::to_string).collect();
    format!(
        "1 validation error detected: Value '{rate}' at '{member_path}' failed to satisfy \
         constraint: Member must satisfy enum value set: [{}]",
        supported.join(", ")
    )
}

/// The member path the two writes that take a `throttleConfig` directly spell the rate at.
const RATE_LIMIT_PATH: &str = "throttleConfig.rateLimit";

/// The member path `CreateWebFunction` spells it at: the configuration is one level deeper
/// there, under the initial endpoint's own member.
const INITIAL_RATE_LIMIT_PATH: &str = "endpointConfig.throttleConfig.rateLimit";

/// The `message` member of a refusal.
fn message(reply: &Reply) -> String {
    reply
        .string("message")
        .or_else(|| reply.string("Message"))
        .unwrap_or_default()
}

/// The `endpointConfig`/`CreateWebFunctionEndpoint` body for an endpoint asking for
/// `rate`, or for no throttling configuration at all when `rate` is `None`.
fn endpoint_body(endpoint_name: &str, rate: Option<i64>) -> Value {
    let mut body = json!({
        "endpointName": endpoint_name,
        "endpointType": "HomeRegion",
        "authType": "IamAuth",
    });
    body["throttleConfig"] = match rate {
        Some(rate) => json!({ "rateLimit": rate }),
        None => json!({}),
    };
    body
}

/// Assert `reply` is the refusal of the rate `rate` outside the documented set, stated
/// about the member at `member_path`.
fn assert_refused(case: &str, member_path: &str, rate: i64, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected 400, got {} with {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error(),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {:?}",
        reply.body
    );
    let expected = expected_message(member_path, rate);
    assert_eq!(
        message(reply),
        expected,
        "case {case:?}: expected {expected:?}, got {:?}",
        message(reply)
    );
}

/// RULE, over the whole documented set and both write paths that SET a rate: every value
/// the member lists is accepted and reported back by the endpoint reader.
///
/// The set is walked through the update path, which asks one stored endpoint for each
/// value in turn, and three of its values — none of them a value another suite of this
/// crate already carries — also through the create path, so neither path admits a
/// narrower set than the other.
#[tokio::test]
async fn every_documented_rate_is_accepted_and_reported() {
    let emulator = Emulator::new();
    let function_name = "throttle-supported";
    function_with_a_revision(&emulator, function_name).await;

    for rate in [200_i64, 3_000, 9_000] {
        let endpoint_name = format!("created-{rate}");
        let created = create_endpoint(
            &emulator,
            function_name,
            endpoint_body(&endpoint_name, Some(rate)),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case create {rate}: expected 202, got {} with {:?}",
            created.status, created.body
        );
        assert_eq!(
            member(&created.body, "throttleConfig"),
            json!({ "rateLimit": rate }),
            "case create {rate}: the create reports the rate it was asked for, got {:?}",
            created.body
        );
        let read = get_endpoint(&emulator, function_name, &endpoint_name).await;
        assert_eq!(
            member(&read.body, "throttleConfig"),
            json!({ "rateLimit": rate }),
            "case create {rate}: the endpoint reader reports the stored rate, got {:?}",
            read.body
        );
    }

    let endpoint_name = "walked";
    let created = create_endpoint(
        &emulator,
        function_name,
        endpoint_body(endpoint_name, Some(100)),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the endpoint the set is walked on is created, got {} with {:?}",
        created.status, created.body
    );
    for rate in SUPPORTED_RATES {
        let updated = update_endpoint(
            &emulator,
            function_name,
            endpoint_name,
            json!({ "throttleConfig": { "rateLimit": rate } }),
        )
        .await;
        assert_eq!(
            updated.status, 202,
            "case update {rate}: expected 202, got {} with {:?}",
            updated.status, updated.body
        );
        let read = get_endpoint(&emulator, function_name, endpoint_name).await;
        assert_eq!(
            member(&read.body, "throttleConfig"),
            json!({ "rateLimit": rate }),
            "case update {rate}: the endpoint reader reports the stored rate, got {:?}",
            read.body
        );
    }
}

/// RULE on `CreateWebFunctionEndpoint`: a rate outside the set is refused and no endpoint
/// is stored for it, so the reader still reports the endpoint as absent.
#[tokio::test]
async fn an_unsupported_rate_is_refused_on_the_endpoint_create() {
    let emulator = Emulator::new();
    let function_name = "throttle-create";
    function_with_a_revision(&emulator, function_name).await;

    for rate in UNSUPPORTED_RATES {
        let case = format!("create {rate}");
        let endpoint_name = format!("refused-{rate}");
        let refused = create_endpoint(
            &emulator,
            function_name,
            endpoint_body(&endpoint_name, Some(rate)),
        )
        .await;
        assert_refused(&case, RATE_LIMIT_PATH, rate, &refused);
        let read = get_endpoint(&emulator, function_name, &endpoint_name).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: the refused create stored no endpoint, got {} with {:?}",
            read.status, read.body
        );
    }
}

/// RULE on `UpdateWebFunctionEndpoint`: a rate outside the set is refused and the stored
/// endpoint is left exactly as it was — the rate it already carries included.
#[tokio::test]
async fn an_unsupported_rate_is_refused_on_the_endpoint_update() {
    let emulator = Emulator::new();
    let function_name = "throttle-update";
    function_with_a_revision(&emulator, function_name).await;
    let endpoint_name = "stored";
    let created = create_endpoint(
        &emulator,
        function_name,
        endpoint_body(endpoint_name, Some(500)),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the endpoint the updates are refused on is created, got {} with {:?}",
        created.status, created.body
    );

    for rate in UNSUPPORTED_RATES {
        let case = format!("update {rate}");
        let refused = update_endpoint(
            &emulator,
            function_name,
            endpoint_name,
            json!({
                "description": "a description the refused update must not apply",
                "throttleConfig": { "rateLimit": rate },
            }),
        )
        .await;
        assert_refused(&case, RATE_LIMIT_PATH, rate, &refused);
        let read = get_endpoint(&emulator, function_name, endpoint_name).await;
        assert_eq!(
            member(&read.body, "throttleConfig"),
            json!({ "rateLimit": 500 }),
            "case {case:?}: the refused update left the stored rate, got {:?}",
            read.body
        );
        assert_eq!(
            member(&read.body, "description"),
            Value::Null,
            "case {case:?}: the refused update changed nothing else either, got {:?}",
            read.body
        );
    }
}

/// RULE on `CreateWebFunction`'s initial endpoint, the third write path that carries the
/// member: the rate is judged there too, and the refusal creates no function at all.
#[tokio::test]
async fn an_unsupported_rate_is_refused_on_the_function_create() {
    let emulator = Emulator::new();
    for rate in UNSUPPORTED_RATES {
        let case = format!("function create {rate}");
        let function_name = format!("throttle-initial-{rate}");
        let refused = emulator
            .send(
                "PUT",
                "/web-functions",
                REGION,
                Some(json!({
                    "functionName": function_name,
                    "revisionConfig": initial_revision(&function_name),
                    "endpointConfig": endpoint_body("initial", Some(rate)),
                })),
            )
            .await;
        assert_refused(&case, INITIAL_RATE_LIMIT_PATH, rate, &refused);
        let path = format!("/web-functions/{function_name}");
        let read = emulator.send("GET", &path, REGION, None).await;
        assert_eq!(
            read.status, 404,
            "case {case:?}: the refused create stored no function, got {} with {:?}",
            read.status, read.body
        );
    }
}

/// The modelled bound still answers for itself: `@range(min: 0)` is what refuses a
/// NEGATIVE rate, at the boundary, in the front door's own words — so the documented set
/// is not the only thing judging the member, and the two refusals do not collide.
#[tokio::test]
async fn a_negative_rate_is_refused_by_the_modelled_bound() {
    let emulator = Emulator::new();
    let function_name = "throttle-negative";
    function_with_a_revision(&emulator, function_name).await;

    for rate in [-1_i64, -100, i32::MIN as i64] {
        let case = format!("negative {rate}");
        let refused = create_endpoint(
            &emulator,
            function_name,
            endpoint_body(&format!("negative-{}", rate.abs()), Some(rate)),
        )
        .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected 400, got {} with {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?}",
            refused.body
        );
        // The same envelope, the same member path and the same echoed value as the
        // documented set states — only the requirement half is the modelled bound's, which
        // is the framework's to word.
        let prefix = format!(
            "1 validation error detected: Value '{rate}' at '{RATE_LIMIT_PATH}' failed to \
             satisfy constraint: "
        );
        assert!(
            message(&refused).starts_with(&prefix),
            "case {case:?}: expected a refusal opening {prefix:?}, got {:?}",
            message(&refused)
        );
        assert_ne!(
            message(&refused),
            expected_message(RATE_LIMIT_PATH, rate),
            "case {case:?}: the modelled bound states its own requirement, got {:?}",
            message(&refused)
        );
    }
}

/// A `throttleConfig` that names no rate asks for none, so there is nothing for the rule
/// to judge: it is the absent configuration on a create and the documented clear of a
/// previously set value on an update, and neither is refused.
#[tokio::test]
async fn a_throttle_config_that_names_no_rate_is_not_judged() {
    let emulator = Emulator::new();
    let function_name = "throttle-empty";
    function_with_a_revision(&emulator, function_name).await;

    let created = create_endpoint(&emulator, function_name, endpoint_body("empty", None)).await;
    assert_eq!(
        created.status, 202,
        "an empty throttleConfig is accepted on the create, got {} with {:?}",
        created.status, created.body
    );
    let read = get_endpoint(&emulator, function_name, "empty").await;
    assert_eq!(
        member(&read.body, "throttleConfig"),
        Value::Null,
        "an endpoint created with an empty throttleConfig reports none, got {:?}",
        read.body
    );

    let created =
        create_endpoint(&emulator, function_name, endpoint_body("cleared", Some(700))).await;
    assert_eq!(
        created.status, 202,
        "the endpoint whose rate is cleared is created, got {} with {:?}",
        created.status, created.body
    );
    let cleared = update_endpoint(
        &emulator,
        function_name,
        "cleared",
        json!({ "throttleConfig": {} }),
    )
    .await;
    assert_eq!(
        cleared.status, 202,
        "an empty throttleConfig clears a set rate, got {} with {:?}",
        cleared.status, cleared.body
    );
    let read = get_endpoint(&emulator, function_name, "cleared").await;
    assert_eq!(
        member(&read.body, "throttleConfig"),
        Value::Null,
        "the cleared endpoint reports no throttling configuration, got {:?}",
        read.body
    );
}
