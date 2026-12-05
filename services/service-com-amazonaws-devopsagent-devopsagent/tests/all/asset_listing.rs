// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `ListAssets`: the assets one agent space holds,
//! reported a page at a time and narrowed by the filters the request names.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised.

use std::collections::BTreeSet;
use std::sync::Arc;

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    unrecognized_asset_type_message, ASSET_TYPE_RULES, BUILTIN_SKILLS, INVALID_ASSET_TOKEN_MESSAGE,
    SKILL_BUNDLE_ENTRY_POINT,
};

/// A SigV4 credential scope naming this service's signing name (`aidevops`), which
/// is how the router resolves which service claims a request. Signature
/// verification is switched off for these tests, so the signature is a placeholder.
const AUTHORIZATION: &str = concat!(
    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/us-west-2/aidevops/aws4_request, ",
    "SignedHeaders=host, Signature=0123456789abcdef"
);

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

/// Send one request and return its status and parsed body (`Value::Null` for an
/// empty body).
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

/// Create an agent space and return its id.
async fn create_space(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(router, "POST", "/v1/agentspaces", Some(json!({"name": name}))).await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateAgentSpace, got {status}: {body}"
    );
    body["agentSpace"]["agentSpaceId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: no agentSpaceId in {body}"))
        .to_string()
}

fn assets_uri(space: &str) -> String {
    format!("/asset/agent-space/{space}/assets")
}

fn asset_uri(space: &str, asset: &str) -> String {
    format!("/asset/agent-space/{space}/assets/{asset}")
}

/// The metadata a create of an asset of `asset_type` must describe the item with.
///
/// Source: this service's own asset type table (`ASSET_TYPE_RULES` in
/// `src/state.rs`) — a `skill` is named, an `artifact` titled, an `attachment`
/// carries a filename, and a type the table knows nothing about requires nothing.
fn required_metadata(asset_type: &str, value: &str) -> Value {
    match asset_type {
        "skill" => json!({"name": value}),
        "artifact" => json!({"title": value}),
        "attachment" => json!({"filename": value}),
        _ => json!({}),
    }
}

/// Create one asset of `asset_type` described by `label`, and return its id.
async fn create_asset(
    router: &MultiServiceRouter,
    space: &str,
    asset_type: &str,
    label: &str,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        &assets_uri(space),
        Some(json!({
            "assetType": asset_type,
            "metadata": required_metadata(asset_type, label),
            "content": {"file": {"path": "entry.md", "body": {"text": label}}},
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {label:?}: expected 201 from CreateAsset, got {status}: {created}"
    );
    created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {label:?}: no assetId in {created}"))
        .to_string()
}

/// One `ListAssets` call, with `query` appended to the listing's route.
async fn list(router: &MultiServiceRouter, space: &str, query: &str) -> (u16, Value) {
    let uri = if query.is_empty() {
        assets_uri(space)
    } else {
        format!("{}?{query}", assets_uri(space))
    };
    call(router, "GET", &uri, None).await
}

/// The `assetId`s of one listing page, in the order the page reports them.
fn page_ids(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("items is not a list: {page}"))
        .iter()
        .map(|item| {
            item["assetId"]
                .as_str()
                .unwrap_or_else(|| panic!("no assetId in {item}"))
                .to_string()
        })
        .collect()
}

/// Walk every page of the listing `query` selects, `page_size` items at a time, and
/// return the assets in the order the walk reported them.
///
/// The walk follows the cursor the service issues and stops when a page carries
/// none, so it also proves the last page of a listing issues no token.
async fn walk(
    router: &MultiServiceRouter,
    space: &str,
    query: &str,
    page_size: Option<usize>,
    case: &str,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut next: Option<String> = None;
    // A walk cannot need more pages than there are assets plus one, so a cursor the
    // service never clears fails the case instead of looping forever.
    for _ in 0..MAX_WALK_PAGES {
        let mut parameters: Vec<String> = Vec::new();
        if !query.is_empty() {
            parameters.push(query.to_string());
        }
        if let Some(size) = page_size {
            parameters.push(format!("maxResults={size}"));
        }
        if let Some(token) = &next {
            parameters.push(format!("nextToken={token}"));
        }
        let (status, page) = list(router, space, &parameters.join("&")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssets, got {status}: {page}"
        );
        let ids = page_ids(&page);
        if let Some(size) = page_size {
            assert!(
                ids.len() <= size,
                "case {case:?}: a page of at most {size} carried {} items: {page}",
                ids.len()
            );
        }
        seen.extend(ids);
        match page["nextToken"].as_str() {
            None => return seen,
            Some(token) => next = Some(token.to_string()),
        }
    }
    panic!("case {case:?}: the listing never stopped issuing a nextToken")
}

/// The most pages a walk in this suite may need: every case lists far fewer assets
/// than this, so a listing that keeps issuing a cursor is a failure, not a slow test.
const MAX_WALK_PAGES: usize = 64;

/// An instant as a query-string value: the `date-time` form an `@httpQuery`
/// timestamp takes, with its colons percent-encoded.
fn query_instant(epoch_seconds: i64) -> String {
    DateTime::from_secs(epoch_seconds)
        .fmt(Format::DateTime)
        .expect("an instant renders as date-time")
        .replace(':', "%3A")
}

/// The `updatedAt` one listed asset reports, in whole epoch seconds.
fn updated_at(item: &Value) -> i64 {
    item["updatedAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("no numeric updatedAt in {item}")) as i64
}

/// The items one unfiltered page of the listing reports.
async fn listed(router: &MultiServiceRouter, space: &str, case: &str) -> Vec<Value> {
    let (status, page) = list(router, space, "").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from ListAssets, got {status}: {page}"
    );
    page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: items is not a list: {page}"))
        .clone()
}

/// The ids of the assets the space holds, out of the unfiltered listing.
async fn held_ids(router: &MultiServiceRouter, space: &str, case: &str) -> BTreeSet<String> {
    listed(router, space, case)
        .await
        .iter()
        .map(|item| {
            item["assetId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no assetId in {item}"))
                .to_string()
        })
        .collect()
}

/// RULE: an agent space is created holding the service's own built-in skills, so a
/// listing of a space nothing has created an asset in reports exactly those, each a
/// readable asset of that space.
#[tokio::test]
async fn a_new_space_is_created_holding_the_services_built_in_skills() {
    let router = new_router();
    let space = create_space(&router, "seeded-space").await;

    // One row per skill the service provides (`BUILTIN_SKILLS` in `src/state.rs`),
    // which is also the whole of what a fresh space holds.
    let items = listed(&router, &space, "a fresh space").await;
    assert_eq!(
        items.len(),
        BUILTIN_SKILLS.len(),
        "case \"a fresh space\": holds {} assets, not the {} built-in skills: {items:?}",
        items.len(),
        BUILTIN_SKILLS.len()
    );
    for skill in BUILTIN_SKILLS {
        let case = skill.name;
        let item = items
            .iter()
            .find(|item| item["metadata"]["name"] == json!(skill.name))
            .unwrap_or_else(|| panic!("case {case:?}: no asset of that name in {items:?}"));
        assert_eq!(
            item["assetType"],
            json!("skill"),
            "case {case:?}: reported type {:?}",
            item["assetType"]
        );
        assert_eq!(
            item["version"],
            json!(1),
            "case {case:?}: reported version {:?}",
            item["version"]
        );

        // It is a stored asset of the space like any other: the read of it reports
        // what the listing did, and its content is the entry point a skill is a
        // bundle around.
        let id = item["assetId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no assetId in {item}"));
        let (status, read) = call(&router, "GET", &asset_uri(&space, id), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetAsset, got {status}: {read}"
        );
        assert_eq!(
            &read["asset"], item,
            "case {case:?}: the read reported {}, the listing {item}",
            read["asset"]
        );
        let (status, file) = call(
            &router,
            "GET",
            &format!(
                "{}/files/{SKILL_BUNDLE_ENTRY_POINT}",
                asset_uri(&space, id)
            ),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 reading the entry point, got {status}: {file}"
        );
        let declared = file["file"]["content"]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no text content in {file}"));
        assert!(
            declared.contains(skill.name),
            "case {case:?}: the entry point declares {declared:?}"
        );
    }
}

/// RULE: `ListAssets` reports the assets the named space holds in one total order,
/// a page at a time, so a cursor walk yields each stored asset exactly once however
/// large the pages are, and the last page carries no `nextToken`.
#[tokio::test]
async fn a_cursor_walk_reports_each_stored_asset_exactly_once() {
    let router = new_router();
    let space = create_space(&router, "walk-space").await;

    // Mixed types, so the walk is over a set the type filter would split: the rows
    // below differ only in the page SIZE, which is what the rule generalises over.
    // A space is created holding the service's built-in skills, which are stored
    // assets of it like any other, so the walk must report those too.
    let mut stored: BTreeSet<String> = held_ids(&router, &space, "a fresh space").await;
    for (asset_type, label) in [
        ("skill", "one"),
        ("artifact", "two"),
        ("attachment", "three"),
        ("runbook", "four"),
        ("skill", "five"),
    ] {
        stored.insert(create_asset(&router, &space, asset_type, label).await);
    }

    // One row per page size the walk is driven at: sizes below the stored count, the
    // exact count, one above it, the published maximum, and a request that names no
    // bound at all.
    let exact = stored.len();
    for page_size in [Some(1), Some(2), Some(3), Some(exact), Some(exact + 1), Some(100), None] {
        let case = format!("maxResults={page_size:?}");
        let walked = walk(&router, &space, "", page_size, &case).await;
        assert_eq!(
            walked.len(),
            stored.len(),
            "case {case:?}: the walk reported {} assets, not {}: {walked:?}",
            walked.len(),
            stored.len()
        );
        let unique: BTreeSet<String> = walked.iter().cloned().collect();
        assert_eq!(
            unique, stored,
            "case {case:?}: the walk reported {unique:?}, not {stored:?}"
        );
    }

    // The order is the same whatever the page size, because the pages are cut out of
    // ONE order over the stored assets.
    let by_one = walk(&router, &space, "", Some(1), "order at maxResults=1").await;
    let in_full = walk(&router, &space, "", None, "order with no bound").await;
    assert_eq!(
        by_one, in_full,
        "case \"one order\": paging one at a time reported {by_one:?}, a single page {in_full:?}"
    );

    // What the listing reports for an asset is what a read of that asset reports:
    // one projection of one stored record.
    let (_, page) = list(&router, &space, "").await;
    for item in page["items"].as_array().expect("items is a list") {
        let id = item["assetId"].as_str().expect("an assetId");
        let (status, read) = call(&router, "GET", &asset_uri(&space, id), None).await;
        assert_eq!(
            status, 200,
            "case {id:?}: expected 200 from GetAsset, got {status}: {read}"
        );
        assert_eq!(
            &read["asset"], item,
            "case {id:?}: the listing reported {item}, the read {}",
            read["asset"]
        );
    }
}

/// RULE: `assetType` selects only the assets of that type, out of the asset types
/// this service's own catalogue defines — so a type of the catalogue the space holds
/// no asset of selects nothing, and a value the catalogue does not define is refused
/// with HTTP 400 `ValidationException` naming the member.
#[tokio::test]
async fn the_type_filter_reports_only_the_assets_of_that_type() {
    let router = new_router();
    let space = create_space(&router, "filter-space").await;

    // Assets of two of the types the service's catalogue defines (`ASSET_TYPE_RULES`
    // in `src/state.rs`) and one of a value it does not. A space is created holding
    // the service's built-in skills, so the skills it holds are those plus the ones
    // created here.
    let seeded_skills: BTreeSet<String> = held_ids(&router, &space, "a fresh space").await;
    let skill = create_asset(&router, &space, "skill", "skill-one").await;
    let other_skill = create_asset(&router, &space, "skill", "skill-two").await;
    let artifact = create_asset(&router, &space, "artifact", "artifact-one").await;
    let every_skill: BTreeSet<String> = seeded_skills
        .iter()
        .cloned()
        .chain([skill.clone(), other_skill.clone()])
        .collect();

    // One row per type the catalogue defines: the two the space holds assets of, and
    // the one it holds none of.
    let cases: Vec<(&str, BTreeSet<String>)> = vec![
        ("skill", every_skill.clone()),
        ("artifact", BTreeSet::from([artifact.clone()])),
        ("attachment", BTreeSet::new()),
    ];
    for (asset_type, expected) in cases {
        let case = format!("assetType={asset_type}");
        let (status, page) = list(&router, &space, &format!("assetType={asset_type}")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssets, got {status}: {page}"
        );
        let reported: BTreeSet<String> = page_ids(&page).into_iter().collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: reported {reported:?}, not {expected:?}"
        );
        for item in page["items"].as_array().expect("items is a list") {
            assert_eq!(
                item["assetType"],
                json!(asset_type),
                "case {case:?}: an item of type {:?} was reported",
                item["assetType"]
            );
        }
    }

    // Every type the catalogue defines is one the filter serves, whichever entry it
    // is: the rows above name them, and this holds the table to them.
    for rule in ASSET_TYPE_RULES {
        let case = format!("the catalogue's {:?}", rule.asset_type);
        let (status, page) = list(
            &router,
            &space,
            &format!("assetType={}", rule.asset_type),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssets, got {status}: {page}"
        );
    }

    // The rows differ along what makes the value no type of the catalogue: another
    // plausible asset type, a type of another case, free text, and a value the
    // modelled length admits at its bound.
    for named in [
        "runbook".to_string(),
        "playbook".to_string(),
        "SKILL".to_string(),
        "skills".to_string(),
        "not-a-type".to_string(),
        "t".repeat(64),
    ] {
        let named = named.as_str();
        let case = format!("assetType={named}");
        let (status, refused) = list(&router, &space, &format!("assetType={named}")).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for a type the catalogue does not define, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: answered {:?}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            unrecognized_asset_type_message(named),
            "case {case:?}: message was {:?}",
            error_message(&refused)
        );
    }

    // The filter narrows a PAGED walk the same way it narrows one page.
    let walked = walk(&router, &space, "assetType=skill", Some(1), "paged skills").await;
    assert_eq!(
        walked.iter().cloned().collect::<BTreeSet<String>>(),
        every_skill,
        "case \"paged skills\": the walk reported {walked:?}"
    );
}

/// RULE: the update window is read against the instant the listing reports for the
/// asset, closed at its start (`updatedAfter`) and open at its end
/// (`updatedBefore`).
#[tokio::test]
async fn the_update_window_selects_by_the_reported_instant() {
    let router = new_router();
    let space = create_space(&router, "window-space").await;
    let asset = create_asset(&router, &space, "artifact", "windowed").await;

    // The bound values are derived from the instant the service itself reports for
    // the asset, so no case depends on when the test ran.
    let items = listed(&router, &space, "the windowed asset").await;
    let item = items
        .iter()
        .find(|item| item["assetId"] == json!(asset))
        .unwrap_or_else(|| panic!("the created asset is not listed: {items:?}"));
    let reported = updated_at(item);

    // Each bound at the reported instant itself, one second either side of it, and a
    // window naming both ends.
    let cases: Vec<(&str, String, bool)> = vec![
        (
            "updatedAfter at the reported instant",
            format!("updatedAfter={}", query_instant(reported)),
            true,
        ),
        (
            "updatedAfter one second before it",
            format!("updatedAfter={}", query_instant(reported - 1)),
            true,
        ),
        (
            "updatedAfter one second after it",
            format!("updatedAfter={}", query_instant(reported + 1)),
            false,
        ),
        (
            "updatedBefore at the reported instant",
            format!("updatedBefore={}", query_instant(reported)),
            false,
        ),
        (
            "updatedBefore one second after it",
            format!("updatedBefore={}", query_instant(reported + 1)),
            true,
        ),
        (
            "updatedBefore one second before it",
            format!("updatedBefore={}", query_instant(reported - 1)),
            false,
        ),
        (
            "a window around it",
            format!(
                "updatedAfter={}&updatedBefore={}",
                query_instant(reported - 60),
                query_instant(reported + 60)
            ),
            true,
        ),
        (
            "a window that closes before it",
            format!(
                "updatedAfter={}&updatedBefore={}",
                query_instant(reported - 60),
                query_instant(reported)
            ),
            false,
        ),
        (
            "a window that opens after it",
            format!(
                "updatedAfter={}&updatedBefore={}",
                query_instant(reported + 1),
                query_instant(reported + 60)
            ),
            false,
        ),
    ];
    for (case, query, inside) in cases {
        let (status, page) = list(&router, &space, &query).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from ListAssets, got {status}: {page}"
        );
        let reported_ids = page_ids(&page);
        assert_eq!(
            reported_ids.contains(&asset),
            inside,
            "case {case:?}: reported {reported_ids:?}, which {} the windowed asset {asset:?}",
            if inside { "omits" } else { "holds" }
        );
    }
}

/// RULE: a `nextToken` this service did not issue names no position in the listing,
/// so it is refused with HTTP 400 `ValidationException` rather than read as a resume
/// point past every stored asset.
#[tokio::test]
async fn a_next_token_the_service_never_issued_is_refused() {
    let router = new_router();
    let space = create_space(&router, "token-space").await;
    let asset = create_asset(&router, &space, "skill", "tokened").await;
    create_asset(&router, &space, "skill", "also-tokened").await;

    // The token this service issues carries a version marker and the hex of the
    // asset the page stopped after, so each row below is a value that cannot have
    // come out of this listing: free text, the marker alone, the marker with a body
    // that is not hex, hex of something that is no `assetId`, hex of an id with no
    // asset-plane prefix, and an unmarked hex body.
    let cases: Vec<(&str, String)> = vec![
        ("free text", "not-a-cursor".to_string()),
        ("the marker alone", "v1%3A".to_string()),
        ("a body that is not hex", "v1%3Azz".to_string()),
        (
            "hex of a value that is no assetId",
            format!("v1%3A{}", hex_of("nonsense")),
        ),
        (
            "hex of an id without the asset-plane prefix",
            format!("v1%3A{}", hex_of("00000000-0000-4000-8000-000000000000")),
        ),
        (
            "hex of the asset without the marker",
            hex_of(&asset),
        ),
        (
            "the asset id itself",
            asset.clone(),
        ),
    ];
    for (case, token) in cases {
        let (status, refused) = list(&router, &space, &format!("nextToken={token}")).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 for a token this service never issued, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: answered {:?}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            INVALID_ASSET_TOKEN_MESSAGE,
            "case {case:?}: message was {:?}",
            error_message(&refused)
        );
    }

    // The token the listing DOES issue is accepted and resumes after the page it was
    // issued with.
    let (status, first) = list(&router, &space, "maxResults=1").await;
    assert_eq!(status, 200, "expected 200 from ListAssets, got {status}: {first}");
    let token = first["nextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a first page of two assets issues a cursor: {first}"));
    let (status, second) = list(&router, &space, &format!("maxResults=1&nextToken={token}")).await;
    assert_eq!(
        status, 200,
        "case \"an issued token\": expected 200, got {status}: {second}"
    );
    assert_ne!(
        page_ids(&second),
        page_ids(&first),
        "case \"an issued token\": the second page repeated the first: {second}"
    );
}

/// The hex of `value`, which is the body an issued cursor carries
/// (`crate::state::encode_next_token` encodes one through the same crate).
fn hex_of(value: &str) -> String {
    hex::encode(value.as_bytes())
}

/// RULE: the listing is computed from the stored assets, so an asset created after
/// an earlier listing appears in a later one and a deleted asset is gone from it.
#[tokio::test]
async fn the_listing_follows_what_the_space_stores() {
    let router = new_router();
    let space = create_space(&router, "mutating-space").await;

    // What a space holds before anything creates an asset in it: the service's own
    // built-in skills, and no cursor, because one page serves them.
    let (status, seeded) = list(&router, &space, "").await;
    assert_eq!(
        status, 200,
        "expected 200 from ListAssets, got {status}: {seeded}"
    );
    let created_with: BTreeSet<String> = page_ids(&seeded).into_iter().collect();
    assert_eq!(
        created_with.len(),
        BUILTIN_SKILLS.len(),
        "case \"a space nothing created an asset in\": reported {seeded}"
    );
    assert!(
        seeded["nextToken"].is_null(),
        "case \"a space nothing created an asset in\": a cursor was issued: {seeded}"
    );

    let survivor = create_asset(&router, &space, "artifact", "survivor").await;
    let doomed = create_asset(&router, &space, "skill", "doomed").await;
    let after_creates: BTreeSet<String> = walk(&router, &space, "", Some(1), "after the creates")
        .await
        .into_iter()
        .collect();
    let expected: BTreeSet<String> = created_with
        .iter()
        .cloned()
        .chain([survivor.clone(), doomed.clone()])
        .collect();
    assert_eq!(
        after_creates, expected,
        "case \"after the creates\": reported {after_creates:?}, not {expected:?}"
    );

    let (status, deleted) = call(&router, "DELETE", &asset_uri(&space, &doomed), None).await;
    assert_eq!(
        status, 200,
        "case \"the delete\": expected 200 from DeleteAsset, got {status}: {deleted}"
    );
    let after_delete: BTreeSet<String> = walk(&router, &space, "", Some(1), "after the delete")
        .await
        .into_iter()
        .collect();
    let expected: BTreeSet<String> = created_with
        .iter()
        .cloned()
        .chain([survivor.clone()])
        .collect();
    assert_eq!(
        after_delete, expected,
        "case \"after the delete\": reported {after_delete:?}, not {expected:?}"
    );

    // An asset of ANOTHER space is reachable only through that space, so it is not
    // in this one's listing.
    let other = create_space(&router, "other-space").await;
    let elsewhere = create_asset(&router, &other, "artifact", "elsewhere").await;
    let here: BTreeSet<String> = walk(&router, &space, "", None, "with a second space")
        .await
        .into_iter()
        .collect();
    assert_eq!(
        here, expected,
        "case \"with a second space\": reported {here:?}, not {expected:?}"
    );
    let there: BTreeSet<String> = walk(&router, &other, "", None, "the second space")
        .await
        .into_iter()
        .collect();
    assert!(
        there.contains(&elsewhere),
        "case \"the second space\": reported {there:?}, which omits its own asset {elsewhere:?}"
    );
    assert!(
        there.is_disjoint(&here),
        "case \"the second space\": reported {there:?}, which holds assets of the first space"
    );
}

/// RULE: the asset plane authorises the caller against the named agent space before
/// it can know what is inside one, so a space it cannot reach fails closed with HTTP
/// 403 `AccessDenied` rather than reporting an empty listing.
#[tokio::test]
async fn the_listing_fails_closed_on_an_unreachable_agent_space() {
    let router = new_router();
    let space = create_space(&router, "reachable-space").await;
    create_asset(&router, &space, "artifact", "reachable").await;

    for (case, named) in [
        ("a space that never existed", "00000000-0000-4000-8000-000000000000"),
        ("a value that is no space id", "not-a-space"),
    ] {
        let (status, refused) = list(&router, named, "").await;
        assert_eq!(
            status, 403,
            "case {case:?}: expected 403 for an unreachable space, got {status}: {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "AccessDeniedException",
            "case {case:?}: answered {:?}",
            error_code(&refused)
        );
    }
}
