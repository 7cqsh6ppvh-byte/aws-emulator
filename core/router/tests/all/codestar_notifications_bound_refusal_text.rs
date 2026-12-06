// SPDX-License-Identifier: CC0-1.0

//! What `codestar-notifications` SAYS when a request meets one of the bounds it keeps, on
//! the ASSEMBLED emulator (`aws_emulator_router::build_router`, every service mounted, the
//! same dispatch a signed client reaches).
//!
//! RULE under test: **a bound this service keeps has ONE refusal text, declared in the
//! service crate's `state` module beside the bound it states, and EVERY path that meets
//! that bound answers with exactly that text** — so no handler renders its own copy of a
//! sentence another handler also states, and a change to the declared wording cannot leave
//! one path behind. Three bounds, each with its own text:
//!
//! * the per-rule tag bound (`state::over_tag_limit()`), met by the create path, by the
//!   path that applies tags to a rule that already stands, and by that path again when the
//!   MERGE of a request inside the bound would take the rule past it;
//! * the per-region rule bound (`state::over_region_rule_limit(region)`), which
//!   interpolates the Region the request was signed for;
//! * the whole-store rule bound (`state::over_total_rule_limit()`), which interpolates
//!   nothing of the request at all.
//!
//! Every expectation here is read off the service crate's own declaration rather than
//! written as a literal, which is what makes a path that re-renders the sentence visible:
//! such a path keeps answering its own copy once the declaration moves, and fails these
//! suites. Each suite asserts the rule over a TABLE whose rows differ along what it
//! generalises over — how far past the bound the request reaches, the shape of the tag keys
//! it names, how the overflow is composed between tags held and tags supplied, and the
//! Region the bound is met in.
//!
//! Why it lives beside the router's suites: the refusal text is what a client surfaces or
//! matches on whichever operation it called, and the assembled router is the surface that
//! client dials; the service crate's own suites drive the same bounds through a
//! single-service harness.

use aws_emulator_router::{build_router, new_engine};
use serde_json::{json, Value};
use service_com_amazonaws_codestarnotifications_codestarnotifications_20191015 as codestar;
use smithy_server_runtime::MultiServiceRouter;

/// The Region requests are signed for unless a case names another one.
const REGION: &str = "us-west-2";

/// One emulator, assembled as the binary assembles it, with an empty store.
fn emulator() -> MultiServiceRouter {
    let mut router = build_router(new_engine());
    // Signature verification is the emulator's own concern: switch it off so the suite
    // exercises the handlers rather than SigV4.
    router.set_request_authentication(false);
    router
}

/// POST one restJson1 request to this service, signed for `region` — the credential scope
/// the router routes on — and return its status and parsed body, with the wire error code
/// (restJson1 puts it in `x-amzn-errortype`) carried into the body a case asserts on.
async fn post_in(
    router: &MultiServiceRouter,
    region: &str,
    path: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://codestar-notifications.{region}.amazonaws.com{path}"
        ))
        .header("host", format!("codestar-notifications.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDCODESTARBOUND/20260101/{region}/codestar-notifications/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(code), Some(object)) = (error_type, parsed.as_object_mut()) {
        object.insert("__errorType".to_string(), Value::String(code));
    }
    (status, parsed)
}

/// POST one request signed for [`REGION`].
async fn post(router: &MultiServiceRouter, path: &str, body: &Value) -> (u16, Value) {
    post_in(router, REGION, path, body).await
}

/// POST a request that must succeed, and return its body.
async fn ok(router: &MultiServiceRouter, case: &str, path: &str, body: &Value) -> Value {
    let (status, parsed) = post(router, path, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {path}, got {status} with {parsed}"
    );
    parsed
}

/// The wire error code of a failed call.
fn error_code(body: &Value) -> String {
    body.get("__errorType")
        .and_then(Value::as_str)
        .or_else(|| body.get("__type").and_then(Value::as_str))
        .unwrap_or("<none>")
        .to_string()
}

/// The `Message` member of an error body. restJson1 renders it under the modelled member
/// name; a client that lowercases it is served by the second lookup.
fn message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A well-formed `CreateNotificationRule` body, which a row then grows a `Tags` map onto.
fn create_body(name: &str) -> Value {
    json!({
        "Name": name,
        "Resource": format!("arn:aws:codecommit:{REGION}:123456789012:BoundRepo"),
        "DetailType": "BASIC",
        "EventTypeIds": ["codecommit-repository-comments-on-commits"],
        "Targets": [],
    })
}

/// A `Tags` map giving every key the same value: what the rows vary is the KEYS.
fn tags_object(keys: &[String]) -> Value {
    Value::Object(keys.iter().map(|key| (key.clone(), json!("v"))).collect())
}

/// Assert one refused call states a bound: the status and modelled error the model declares
/// for the class, the service's own text for that bound — and nothing of the request beyond
/// the bound itself, which is what lets one text serve every path.
fn assert_states_bound(
    case: &str,
    status: u16,
    body: &Value,
    expected: &str,
    submitted: &[String],
) {
    assert_eq!(
        status, 400,
        "case {case:?}: a bound refusal is a 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(body),
        "LimitExceededException",
        "case {case:?}: expected the modelled limit error, got {body}"
    );
    let stated = message(body);
    assert_eq!(
        stated, expected,
        "case {case:?}: expected {expected:?}, got {stated:?}"
    );
    for value in submitted {
        assert!(
            !stated.contains(value),
            "case {case:?}: the text states the bound, not the request, got {stated:?}"
        );
    }
}

/// RULE: the per-rule tag bound has ONE text, and both paths that take a tag map from a
/// caller state it — the create path, which would store the map on a rule it is minting,
/// and the path that applies a map to a rule that already stands.
///
/// The rows differ in how far past the bound the request reaches (one key, two keys, twice
/// the bound, four times it) and in the shape of the keys it names (the separator
/// characters `TagKey`'s pattern admits:
/// `smithy_query(query="shape",shape="TagKey")` — `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`), so
/// nothing in the text can be keyed to one request's map.
#[tokio::test]
async fn the_per_rule_tag_bound_states_the_services_one_text_on_every_path() {
    let router = emulator();
    let max = codestar::state::MAX_TAGS_PER_RULE;
    let expected = codestar::state::over_tag_limit();

    // (case, how many distinct keys the request names, the shape each key is built from)
    let rows: [(&str, usize, &str); 4] = [
        ("one key past the bound", max + 1, "key"),
        ("two keys past the bound", max + 2, "team.cost/center"),
        ("twice the bound", max * 2, "env=key"),
        ("four times the bound", max * 4, "key@name"),
    ];

    for (index, (case, count, shape)) in rows.iter().enumerate() {
        let keys: Vec<String> = (0..*count).map(|key| format!("{shape}-{key}")).collect();

        // The CREATE path: the map arrives with the rule it would be stored on.
        let mut created = create_body(&format!("tag-bound-create-{index}"));
        created["Tags"] = tags_object(&keys);
        let (status, body) = post(&router, "/createNotificationRule", &created).await;
        assert_states_bound(
            &format!("{case} on CreateNotificationRule"),
            status,
            &body,
            &expected,
            &keys,
        );

        // The refused create minted nothing, so the rule the next call tags is a new one.
        let host = ok(
            &router,
            case,
            "/createNotificationRule",
            &create_body(&format!("tag-bound-tag-{index}")),
        )
        .await;
        let host_arn = host
            .get("Arn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        // The path that APPLIES tags to a rule that already stands.
        let (status, body) = post(
            &router,
            "/tagResource",
            &json!({ "Arn": host_arn, "Tags": tags_object(&keys) }),
        )
        .await;
        assert_states_bound(
            &format!("{case} on TagResource"),
            status,
            &body,
            &expected,
            &keys,
        );
    }
}

/// RULE (the same one): the bound is on the tags one RULE holds, so a request that names
/// fewer keys than the bound still meets it when the MERGE into the tags the rule already
/// carries would take the rule past it — and that path states the same single text.
///
/// The rows differ in how the overflow is composed: the tags the rule already holds and the
/// keys the call then adds on top of them.
#[tokio::test]
async fn the_merged_tag_bound_states_the_services_same_one_text() {
    let router = emulator();
    let max = codestar::state::MAX_TAGS_PER_RULE;
    let expected = codestar::state::over_tag_limit();

    // (case, tags the rule is created with, keys the call then supplies)
    let rows: [(&str, usize, usize); 4] = [
        ("the whole bound held, one key added", max, 1),
        ("one under the bound, two keys added", max - 1, 2),
        ("half the bound held, the whole bound added", max / 2, max),
        ("nothing held, the bound passed in one call", 0, max + 1),
    ];

    for (index, (case, held, added)) in rows.iter().enumerate() {
        let held_keys: Vec<String> = (0..*held).map(|key| format!("held-{key}")).collect();
        let mut created = create_body(&format!("merged-bound-{index}"));
        created["Tags"] = tags_object(&held_keys);
        let host = ok(&router, case, "/createNotificationRule", &created).await;
        let host_arn = host
            .get("Arn")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        // None of the supplied keys is one the rule already holds, so the merge grows the
        // stored map by all of them.
        let added_keys: Vec<String> = (0..*added).map(|key| format!("added-{key}")).collect();
        let (status, body) = post(
            &router,
            "/tagResource",
            &json!({ "Arn": host_arn, "Tags": tags_object(&added_keys) }),
        )
        .await;
        assert_states_bound(case, status, &body, &expected, &added_keys);

        // The refused merge stored nothing: the rule still holds exactly the tags it was
        // created with.
        let described = ok(
            &router,
            case,
            "/describeNotificationRule",
            &json!({ "Arn": host_arn }),
        )
        .await;
        let held_now = described
            .get("Tags")
            .and_then(Value::as_object)
            .map_or(0, serde_json::Map::len);
        assert_eq!(
            held_now, *held,
            "case {case:?}: a refused merge must store nothing, expected {held} tags, got \
             {described}"
        );
    }
}

/// RULE (the same one, on the bounds that cap the STORE): the per-region rule bound and the
/// whole-store rule bound each have their own single text, and the create path states them
/// rather than rendering either sentence itself.
///
/// The rows are the Regions the store is filled through, so the per-region text is asserted
/// for more than one Region — the Region it interpolates is the one the request was signed
/// for, not a fixed value — and once every per-region budget is spent the store sits at its
/// global bound, which a create in a Region holding NO rules at all then states.
#[tokio::test]
async fn the_rule_count_bounds_state_the_services_one_text_per_bound() {
    let router = emulator();
    let per_region = codestar::state::MAX_RULES_PER_REGION;
    let total = codestar::state::MAX_RULES_TOTAL;
    // Each Region takes the per-region bound, so filling the global bound takes this many
    // of them — and the Region after those holds nothing at all.
    let regions = total / per_region;

    for region_index in 0..regions {
        let region = format!("eu-bound-{region_index}");
        for index in 0..per_region {
            // A rule name is taken for the whole account, so the Region is part of it.
            let (status, body) = post_in(
                &router,
                &region,
                "/createNotificationRule",
                &create_body(&format!("count-bound-{region}-{index}")),
            )
            .await;
            assert_eq!(
                status, 200,
                "case \"rule {index} in {region}\": expected 200, got {status} with {body}"
            );
        }

        // One past this Region's budget: the per-region text, over this Region.
        let (status, body) = post_in(
            &router,
            &region,
            "/createNotificationRule",
            &create_body(&format!("count-bound-{region}-past")),
        )
        .await;
        assert_states_bound(
            &format!("one past the per-region bound in {region}"),
            status,
            &body,
            &codestar::state::over_region_rule_limit(&region),
            &[],
        );
    }

    // Every per-region budget is spent, so the store sits at its global bound: a Region
    // holding no rules at all is refused with the text for THAT bound.
    let (status, body) = post_in(
        &router,
        "eu-bound-empty",
        "/createNotificationRule",
        &create_body("count-bound-fresh-region"),
    )
    .await;
    assert_states_bound(
        "a fresh Region once the store holds its global bound",
        status,
        &body,
        &codestar::state::over_total_rule_limit(),
        &[],
    );
}
