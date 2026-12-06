// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListAssetTypes` (GET `/asset/types`).
//!
//! Every case drives the service through the same router the emulator serves, so the
//! routes, status codes, protocol envelope and state are all exercised.
//!
//! The rules under test:
//!
//! * The listing reports the asset types this service SUPPORTS — the same catalogue
//!   every other operation of the asset plane enforces — each as its identifier and a
//!   description of it, and reporting them changes nothing a later caller sees.
//! * A page is bounded by `maxResults` and resumed by an opaque `nextToken` that names
//!   the position the page stopped after, exclusively; the last page carries no token,
//!   and walking the pages yields the whole catalogue once, in one order, whatever the
//!   page size.
//! * A `nextToken` this service did not issue names no position in the listing and is
//!   refused as invalid (400 `ValidationException`).
//!
//! The page-size table spans the class rather than one row: both published bounds of
//! `maxResults`, every size that does and does not divide the catalogue, and one past
//! the upper bound. The forged-token table spans the forms a token that is not one
//! this service issued can take — no version marker, an unknown marker, a body that is
//! not hex, a body that decodes to something that names no supported type, and one of
//! the greatest length the member allows.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::INVALID_ASSET_TYPE_TOKEN_MESSAGE;

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which is
/// how the router resolves which service claims a request. Signature verification is
/// switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

/// The published bounds of `ListAssetTypesInput$maxResults` (`@range(min: 1, max:
/// 100)`), from `smithy_query(query="operation", operation="ListAssetTypes")`.
const MAX_RESULTS_MIN: usize = 1;
const MAX_RESULTS_MAX: usize = 100;

/// The published bounds of `AssetTypeSummary$assetType` (`AssetType`,
/// `@length(min: 1, max: 64)`) and of `$description` (`String`,
/// `@length(min: 0, max: 1024)`), from
/// `smithy_query(query="shape", shape="AssetTypeSummary")`.
const ASSET_TYPE_MIN_LEN: usize = 1;
const ASSET_TYPE_MAX_LEN: usize = 64;
const DESCRIPTION_MAX_LEN: usize = 1024;

/// The published bound of `ListAssetTypesInput$nextToken` (`NextToken`,
/// `@length(min: 1, max: 2048)`), from
/// `smithy_query(query="operation", operation="ListAssetTypes")`.
const NEXT_TOKEN_MAX_LEN: usize = 2048;

/// An asset type no catalogue of this service defines, used to show that a listed
/// type is listed because the service recognises it and not merely because the
/// listing names it.
const UNSUPPORTED_ASSET_TYPE: &str = "runbook";

/// One emulator: a single shared engine behind the production router.
fn new_router() -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_devopsagent_devopsagent::EmulatedService::new(Arc::new(
            engine::InMemoryEngine::new(),
        )),
    );
    router
}

/// Send one request and return its status and parsed body (`Value::Null` for an empty
/// body).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|b| Bytes::from(serde_json::to_vec(b).expect("serialize request body")))
        .unwrap_or_default();
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "aidevops.us-west-2.amazonaws.com")
        .header("authorization", AUTHORIZATION);
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("build request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            panic!(
                "response body is not JSON ({e}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`) of an error response.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` of an error response.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// `GET /asset/types` with `query` appended, as the wire carries it.
async fn list_asset_types(router: &MultiServiceRouter, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        "/asset/types".to_string()
    } else {
        format!("/asset/types?{query}")
    };
    call(router, "GET", &uri, None).await
}

/// The `items` of a successful listing.
fn items(case: &str, body: &Value) -> Vec<Value> {
    body["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: items must be a list, got {body}"))
        .clone()
}

/// The `assetType`s a listing reported, in the order it reported them.
fn listed_types(case: &str, body: &Value) -> Vec<String> {
    items(case, body)
        .iter()
        .map(|item| {
            item["assetType"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no assetType in {item}"))
                .to_string()
        })
        .collect()
}

/// The `nextToken` a listing issued, if any.
fn next_token(body: &Value) -> Option<String> {
    body.get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Walk the whole listing `maxResults` entries at a time, and return every
/// `assetType` reported, in order, with the pages it took.
async fn walk(router: &MultiServiceRouter, case: &str, page_size: usize) -> (Vec<String>, usize) {
    let mut collected: Vec<String> = Vec::new();
    let mut pages = 0usize;
    let mut token: Option<String> = None;
    loop {
        let query = match token.as_deref() {
            None => format!("maxResults={page_size}"),
            Some(cursor) => format!("maxResults={page_size}&nextToken={cursor}"),
        };
        let (status, body) = list_asset_types(router, &query).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 on page {pages}, got {status} with {body}"
        );
        let page = listed_types(case, &body);
        assert!(
            page.len() <= page_size,
            "case {case:?}: a page of at most {page_size} was asked for, got {} in {body}",
            page.len()
        );
        collected.extend(page);
        pages += 1;
        token = next_token(&body);
        if token.is_none() {
            break;
        }
        assert!(
            pages <= MAX_RESULTS_MAX,
            "case {case:?}: the listing never stopped issuing tokens, at {collected:?}"
        );
    }
    (collected, pages)
}

/// Create an agent space and return its minted id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected HTTP 201, got {status} with {body}"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

#[tokio::test]
async fn the_listing_reports_every_supported_asset_type_with_its_description() {
    let router = new_router();
    let case = "the whole catalogue in one page";

    let (status, body) = list_asset_types(&router, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    let reported = items(case, &body);
    assert!(
        !reported.is_empty(),
        "case {case:?}: the service supports asset types, so the catalogue is not empty, got {body}"
    );
    assert_eq!(
        next_token(&body),
        None,
        "case {case:?}: a single-page listing carries no nextToken, got {body}"
    );

    for item in &reported {
        let asset_type = item["assetType"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetType in {item}"));
        let description = item["description"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no description in {item}"));
        assert!(
            (ASSET_TYPE_MIN_LEN..=ASSET_TYPE_MAX_LEN).contains(&asset_type.chars().count()),
            "case {case:?}: assetType must be {ASSET_TYPE_MIN_LEN}..={ASSET_TYPE_MAX_LEN} \
             characters, got {asset_type:?}"
        );
        assert!(
            description.chars().count() <= DESCRIPTION_MAX_LEN,
            "case {case:?}: description must be at most {DESCRIPTION_MAX_LEN} characters, \
             got {} in {item}",
            description.chars().count()
        );
        assert!(
            !description.trim().is_empty(),
            "case {case:?}: {asset_type:?} is described, got {item}"
        );
        let members: BTreeSet<&str> = item
            .as_object()
            .unwrap_or_else(|| panic!("case {case:?}: an item is an object, got {item}"))
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            members,
            BTreeSet::from(["assetType", "description"]),
            "case {case:?}: an item carries exactly the modelled members, got {item}"
        );
    }

    let names = listed_types(case, &body);
    let distinct: BTreeSet<&String> = names.iter().collect();
    assert_eq!(
        distinct.len(),
        names.len(),
        "case {case:?}: each supported type is reported once, got {names:?}"
    );
}

#[tokio::test]
async fn reporting_the_catalogue_changes_nothing_a_later_caller_sees() {
    let router = new_router();
    let case = "two readings of the catalogue";

    let (first_status, first) = list_asset_types(&router, "").await;
    let (second_status, second) = list_asset_types(&router, "").await;
    assert_eq!(
        (first_status, second_status),
        (200, 200),
        "case {case:?}: expected HTTP 200 twice, got {first_status} and {second_status}"
    );
    assert_eq!(
        first, second,
        "case {case:?}: a read reports the same catalogue, got {first} then {second}"
    );
}

#[tokio::test]
async fn every_listed_type_is_one_the_asset_plane_recognises() {
    let router = new_router();
    let case = "the listed types against the types the asset plane selects by";
    let space = create_space(&router, "asset-type-catalogue").await;

    let (status, body) = list_asset_types(&router, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );

    for asset_type in listed_types(case, &body) {
        let (status, body) = call(
            &router,
            "GET",
            &format!("/asset/agent-space/{space}/assets?assetType={asset_type}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: selecting assets of the listed type {asset_type:?} is served, \
             got {status} with {body}"
        );
    }

    // A type the catalogue does not define is refused by that same selection, so the
    // listing above reports what the service recognises rather than a list of its own.
    let (status, body) = call(
        &router,
        "GET",
        &format!("/asset/agent-space/{space}/assets?assetType={UNSUPPORTED_ASSET_TYPE}"),
        None,
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: selecting assets of the unlisted type {UNSUPPORTED_ASSET_TYPE:?} \
         is refused, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {body}"
    );
}

#[tokio::test]
async fn walking_the_pages_yields_the_catalogue_once_whatever_the_page_size() {
    let router = new_router();
    let whole = "the whole catalogue in one page";
    let (status, body) = list_asset_types(&router, "").await;
    assert_eq!(
        status, 200,
        "case {whole:?}: expected HTTP 200, got {status} with {body}"
    );
    let expected = listed_types(whole, &body);

    // Every page size that spans the class: the smallest the model allows, each size
    // that does and does not divide the catalogue, exactly its length, one past it,
    // and the largest the model allows.
    let mut sizes: BTreeSet<usize> = BTreeSet::from([MAX_RESULTS_MIN, MAX_RESULTS_MAX]);
    for size in 1..=expected.len() + 1 {
        sizes.insert(size);
    }

    for page_size in sizes {
        let case = format!("pages of {page_size}");
        let (collected, pages) = walk(&router, &case, page_size).await;
        assert_eq!(
            collected, expected,
            "case {case:?}: walking the pages yields the single-page listing, got {collected:?}"
        );
        let expected_pages = expected.len().div_ceil(page_size).max(1);
        assert_eq!(
            pages, expected_pages,
            "case {case:?}: expected {expected_pages} page(s), got {pages}"
        );
    }
}

#[tokio::test]
async fn a_page_size_past_the_published_bound_is_refused() {
    let router = new_router();
    let case = "a page size one past the published maximum";
    let query = format!("maxResults={}", MAX_RESULTS_MAX + 1);
    let (status, body) = list_asset_types(&router, &query).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {body}"
    );
}

#[tokio::test]
async fn a_token_this_service_never_issued_is_refused() {
    let router = new_router();

    // One forged token per form a token that is not one this service issued can take.
    let listing = "the whole catalogue in one page";
    let (status, body) = list_asset_types(&router, "").await;
    assert_eq!(
        status, 200,
        "case {listing:?}: expected HTTP 200, got {status} with {body}"
    );
    let first_type = listed_types(listing, &body)
        .first()
        .cloned()
        .expect("the catalogue is not empty");

    let rows: Vec<(&str, String)> = vec![
        ("no version marker at all", "not-a-token".to_string()),
        (
            "a version marker this service does not issue",
            format!("v9:{}", hex::encode(first_type.as_bytes())),
        ),
        (
            "a body that is not hex",
            "v1:not-hex-at-all".to_string(),
        ),
        (
            "a body that decodes to a type the catalogue does not define",
            format!("v1:{}", hex::encode(UNSUPPORTED_ASSET_TYPE.as_bytes())),
        ),
        (
            "a body that decodes to an identifier of another resource",
            format!("v1:{}", hex::encode(b"asset-0000000000000001")),
        ),
        (
            "a token of the greatest length the member allows",
            format!("v1:{}", "a".repeat(NEXT_TOKEN_MAX_LEN - 3)),
        ),
    ];

    for (case, token) in rows {
        assert!(
            (1..=NEXT_TOKEN_MAX_LEN).contains(&token.chars().count()),
            "case {case:?}: the forged token stays inside the member's own bound, got {} \
             characters",
            token.chars().count()
        );
        let (status, body) = list_asset_types(&router, &format!("nextToken={token}")).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            INVALID_ASSET_TYPE_TOKEN_MESSAGE,
            "case {case:?}: expected the refusal {INVALID_ASSET_TYPE_TOKEN_MESSAGE:?}, got {body}"
        );
    }
}

#[tokio::test]
async fn a_token_the_listing_issued_resumes_after_the_page_it_ended() {
    let router = new_router();
    let case = "one entry at a time";

    let (status, body) = list_asset_types(&router, "maxResults=1").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {body}"
    );
    let first = listed_types(case, &body);
    assert_eq!(
        first.len(),
        1,
        "case {case:?}: a page of one carries one entry, got {first:?}"
    );
    let token = next_token(&body).unwrap_or_else(|| {
        panic!("case {case:?}: a page followed by more entries carries a nextToken, got {body}")
    });

    // The cursor is exclusive: the entry the page ended at is not reported again.
    let (status, body) = list_asset_types(&router, &format!("nextToken={token}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 on the resumed page, got {status} with {body}"
    );
    let rest = listed_types(case, &body);
    assert!(
        !rest.contains(&first[0]),
        "case {case:?}: the resumed page excludes {:?}, got {rest:?}",
        first[0]
    );
    assert_eq!(
        next_token(&body),
        None,
        "case {case:?}: the resumed page is the last one, got {body}"
    );
}
