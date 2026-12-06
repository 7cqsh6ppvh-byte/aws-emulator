// SPDX-License-Identifier: CC0-1.0

//! An Interconnect listing hands back a `nextToken` whose SIZE is this service's own.
//!
//! The rule under test: **a paginated read carries the identity of the sequence a cursor
//! belongs to as a fixed-width stand-in, never as the request text that identity is built
//! from, so the length of an issued `nextToken` is decided by what the service itself puts
//! in a cursor and not by the call that asked for the page — and every token a listing
//! hands out therefore fits the `@length(min: 1, max: 1024)` the model gives the
//! `NextToken` member it has to come back on.**
//!
//! A page cursor names a position in ONE walked sequence, so it has to carry which
//! sequence that is: the listing, the Region whose endpoint answered, the Environment an
//! attach-point listing was scoped by, and the filters a listing was narrowed by. Every
//! one of those is REQUEST text — the Region read off the SigV4 credential scope, which no
//! model member bounds at all — so a cursor carrying them verbatim grows with the request
//! that asked for it, towards a value the service's own boundary validation refuses on the
//! way back in: a page named by a token the service will not accept cannot be fetched at
//! all. Both halves of the rule are therefore asserted together here: one token size
//! whatever the request spelled, and a cursor still served only by the listing that minted
//! it.
//!
//! The rows differ along what the rule generalises over: the listing (all three paginated
//! operations and all three scopes they mint under), which filters narrow it, the TEXT
//! each scope field holds (absent, a Region label, a filter at the modelled maximum of the
//! member it travels on, and text far past either), the width of the key a page ends on,
//! and — through the wire — the page size the walk is windowed by.
//!
//! This suite lives here, beside the other suites of the assembled emulator, because the
//! owning crate roots its integration tests at a hand-declared `tests/all.rs`, which a fix
//! may not edit; the router's `tests/all/` picks a new suite up with nothing to declare.
//! Every call goes through a router with Interconnect mounted beside the service that owns
//! the account's Direct Connect gateways on one engine, exactly as the production router
//! mounts them, so each assertion exercises the real wire path.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_interconnect_interconnect::ops::types::{AttachPoint, Provider};
use service_com_amazonaws_interconnect_interconnect::state::{
    attach_point_cursor_scope, connection_cursor_scope, cursor_not_issued_message, encode_cursor,
    environment_cursor_scope, PageTokenKey,
};
use smithy_server_runtime::MultiServiceRouter;

/// The signing name the Interconnect model gives the service, which is the credential
/// scope the router picks the claiming service by.
const SIGNING_NAME: &str = "interconnect";

/// The signing name and `awsJson1_1` target prefix of the service that owns the account's
/// Direct Connect gateways, which is what an attach point IS.
const DIRECT_CONNECT_SIGNING_NAME: &str = "directconnect";
const DIRECT_CONNECT_TARGET_PREFIX: &str = "OvertureService";

/// The Region whose endpoint answers the wire calls below.
const REGION: &str = "us-east-1";

/// A second Region, so a row can offer one endpoint's cursor to another: a cursor names a
/// position in ONE walked sequence, and each regional endpoint walks its own.
const OTHER_REGION: &str = "us-west-2";

/// The error this service models for a fault in the request's own input (HTTP 400), which
/// is the one class every listing refuses a cursor it did not issue with.
const VALIDATION_CODE: &str = "InterconnectValidationException";

/// The `@length` the model gives `NextToken` — the member a page cursor travels on, on the
/// INPUT and the output of every paginated operation of this service
/// (`smithy_query(query="shape",shape="NextToken")` -> length {min: 1, max: 1024}). A
/// token outside it is one the service's own boundary validation refuses, so a page named
/// by one could never be fetched.
const NEXT_TOKEN_MIN: usize = 1;
const NEXT_TOKEN_MAX: usize = 1024;

/// The longest text the members a `ListConnections` cursor's scope is built from can carry,
/// as the model bounds each (`smithy_query(query="shape",shape="EnvironmentId,Provider,
/// AttachPoint")`): `EnvironmentId` `@length(min: 1, max: 64)`; the `Provider` members
/// `CloudServiceProvider` and `LastMileProvider` `@length(max: 32)`; `AttachPoint$arn` ->
/// `AmazonResourceName` `@length(min: 59, max: 150)`, and `AttachPoint$directConnectGateway`
/// `@length(min: 36, max: 36)`.
const ENVIRONMENT_ID_MAX: usize = 64;
const PROVIDER_NAME_MAX: usize = 32;
const ATTACH_POINT_ARN_MAX: usize = 150;
const GATEWAY_IDENTIFIER_WIDTH: usize = 36;

/// The longest value `ConnectionState` models, which is the most the `state` filter can put
/// into a scope (`smithy_query(query="shape",shape="ConnectionState")` -> values: available,
/// requested, pending, down, deleting, deleted, failed, updating).
const CONNECTION_STATE_LONGEST: &str = "available";

/// How many connections the connection walk creates, which is more than one page at the
/// page sizes it walks.
const CONNECTIONS_CREATED: usize = 3;

/// How many Direct Connect gateways the attach-point walk creates, for the same reason.
const GATEWAYS_CREATED: usize = 3;

/// A router with Interconnect and the service owning the account's Direct Connect gateways
/// mounted over ONE engine, as the production router mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The Authorization header below still carries the credential scope the router routes
    // by; the signature itself is not what this suite is about.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_interconnect_interconnect::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_directconnect_overtureservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router
}

/// One call on one of the two mounted services, as a `(status, body)` pair.
async fn post(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: Value,
) -> (u16, Value) {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date;x-amz-target, Signature=not-verified"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.localhost"))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", target)
        .header("authorization", authorization)
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, decoded)
}

/// One Interconnect operation (`awsJson1_0`) signed for `region`.
async fn ic(router: &MultiServiceRouter, region: &str, operation: &str, body: Value) -> (u16, Value) {
    post(
        router,
        region,
        SIGNING_NAME,
        &format!("Interconnect.{operation}"),
        "1.0",
        body,
    )
    .await
}

/// One Interconnect operation signed for `region`, required to succeed.
async fn ic_ok(router: &MultiServiceRouter, region: &str, operation: &str, body: Value) -> Value {
    let (status, decoded) = ic(router, region, operation, body).await;
    assert_eq!(
        status, 200,
        "case {operation:?} in {region:?}: expected HTTP 200, got {status} with {decoded:?}"
    );
    decoded
}

/// One Direct Connect operation (`awsJson1_1`), required to succeed.
async fn dx_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, decoded) = post(
        router,
        REGION,
        DIRECT_CONNECT_SIGNING_NAME,
        &format!("{DIRECT_CONNECT_TARGET_PREFIX}.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {operation:?}: expected HTTP 200, got {status} with {decoded:?}"
    );
    decoded
}

/// A string member, or `""` when absent — so a missing member fails an assertion rather
/// than panicking the suite.
fn text(value: &Value, member: &str) -> String {
    value[member].as_str().unwrap_or_default().to_string()
}

/// The wire error code of an error body.
fn code(body: &Value) -> String {
    text(body, "__type")
}

/// The `message` an error body carries, under either casing the envelope may use.
fn message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The first Environment the Region's published catalog offers, which is what a create is
/// placed on.
async fn environment(router: &MultiServiceRouter, region: &str) -> Value {
    let listed = ic_ok(router, region, "ListEnvironments", json!({})).await;
    listed["environments"]
        .as_array()
        .and_then(|catalog| catalog.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {region:?}: expected a published Environment catalog"))
}

/// The `remoteAccount` an Environment asks a create for: identifying information of the
/// kind its `remoteIdentifierType` declares, or nothing at all for one declaring no type.
fn remote_account_for(environment: &Value) -> Option<Value> {
    match text(environment, "remoteIdentifierType").as_str() {
        "account" => Some(json!({ "identifier": engine::EMULATOR_ACCOUNT_ID })),
        "email" => Some(json!({ "identifier": "interconnect-cursor-size@example.test" })),
        _ => None,
    }
}

/// `count` Direct Connect gateways of the account, answered as their server-minted ids:
/// an attach point IS one of these, so this is what the attach-point listing walks.
async fn gateways(router: &MultiServiceRouter, count: usize) -> Vec<String> {
    let mut ids = Vec::with_capacity(count);
    for index in 0..count {
        let created = dx_ok(
            router,
            "CreateDirectConnectGateway",
            json!({ "directConnectGatewayName": format!("ic-cursor-size-{index}") }),
        )
        .await;
        ids.push(text(
            &created["directConnectGateway"],
            "directConnectGatewayId",
        ));
    }
    ids
}

/// `count` connections on the Region's first Environment, all attached to `gateway`, as
/// the records the service stored for them.
async fn connections(router: &MultiServiceRouter, gateway: &str, count: usize) -> Vec<Value> {
    let environment = environment(router, REGION).await;
    let bandwidth = environment["bandwidths"]["available"]
        .as_array()
        .and_then(|available| available.first())
        .and_then(|bandwidth| bandwidth.as_str())
        .expect("the Environment offers a bandwidth a connection can be created with")
        .to_string();
    let mut created = Vec::with_capacity(count);
    for index in 0..count {
        let mut request = Map::new();
        request.insert(
            "environmentId".to_string(),
            json!(text(&environment, "environmentId")),
        );
        request.insert("bandwidth".to_string(), json!(bandwidth));
        request.insert(
            "attachPoint".to_string(),
            json!({ "directConnectGateway": gateway }),
        );
        request.insert(
            "description".to_string(),
            json!(format!("cursor size case {index}")),
        );
        if let Some(remote_account) = remote_account_for(&environment) {
            request.insert("remoteAccount".to_string(), remote_account);
        }
        let answered = ic_ok(router, REGION, "CreateConnection", Value::Object(request)).await;
        created.push(answered["connection"].clone());
    }
    created
}

/// One page of `operation`, with `filters` in force, resuming from `token` and windowed by
/// `max_results`.
async fn page(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    filters: &Value,
    token: Option<&str>,
    max_results: Option<i64>,
) -> (u16, Value) {
    let mut request: Map<String, Value> = filters.as_object().cloned().unwrap_or_default();
    if let Some(token) = token {
        request.insert("nextToken".to_string(), json!(token));
    }
    if let Some(max) = max_results {
        request.insert("maxResults".to_string(), json!(max));
    }
    ic(router, region, operation, Value::Object(request)).await
}

/// One whole paged walk: the keys it reported in order, and every `nextToken` it handed
/// out on the way. Each page resumes from the token the page before it issued, and every
/// issued token is required to fit the bound the member it comes back on declares.
async fn walk(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    items_member: &str,
    key_member: &str,
    filters: &Value,
    max_results: Option<i64>,
) -> (Vec<String>, Vec<String>) {
    let mut keys: Vec<String> = Vec::new();
    let mut issued: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let (status, body) = page(
            router,
            REGION,
            operation,
            filters,
            token.as_deref(),
            max_results,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the page resuming from {token:?} to be served, got {status} \
             with {body:?}"
        );
        keys.extend(
            body[items_member]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|item| text(item, key_member)),
        );
        let Some(next) = body["nextToken"].as_str().map(str::to_string) else {
            return (keys, issued);
        };
        assert!(
            (NEXT_TOKEN_MIN..=NEXT_TOKEN_MAX).contains(&next.chars().count()),
            "case {case:?}: expected an issued cursor inside the {NEXT_TOKEN_MIN}..\
             ={NEXT_TOKEN_MAX} characters the NextToken member declares, got {} characters",
            next.chars().count()
        );
        issued.push(next.clone());
        token = Some(next);
    }
}

/// The scopes the three listings of this service mint cursors under, labelled with the
/// request each stands for: the filters a listing can be narrowed by, each at the modelled
/// maximum of the member it travels on, over Region text from a Region label to text far
/// past any Region AWS has — the Region a scope carries is read off the request's own SigV4
/// credential scope, which no model member bounds.
fn scopes() -> Vec<(String, String)> {
    let label = REGION.to_string();
    let long_region = "r".repeat(500);
    let longest_region = "r".repeat(5_000);
    let environment_id = "e".repeat(ENVIRONMENT_ID_MAX);
    let cloud_provider = Provider::cloudServiceProvider("c".repeat(PROVIDER_NAME_MAX));
    let last_mile_provider = Provider::lastMileProvider("l".repeat(PROVIDER_NAME_MAX));
    let arn_point = AttachPoint::Arn("a".repeat(ATTACH_POINT_ARN_MAX));
    let gateway_point = AttachPoint::directConnectGateway("g".repeat(GATEWAY_IDENTIFIER_WIDTH));
    vec![
        (
            "ListConnections, no filter, a Region label".to_string(),
            connection_cursor_scope(&label, None, None, None, None),
        ),
        (
            "ListConnections, no filter, a 500-character Region".to_string(),
            connection_cursor_scope(&long_region, None, None, None, None),
        ),
        (
            "ListConnections, no filter, a 5000-character Region".to_string(),
            connection_cursor_scope(&longest_region, None, None, None, None),
        ),
        (
            "ListConnections, every filter at its modelled maximum".to_string(),
            connection_cursor_scope(
                &label,
                Some(CONNECTION_STATE_LONGEST),
                Some(environment_id.as_str()),
                Some(&cloud_provider),
                Some(&arn_point),
            ),
        ),
        (
            "ListConnections, the other union members at their modelled maximum".to_string(),
            connection_cursor_scope(
                &label,
                Some(CONNECTION_STATE_LONGEST),
                Some(environment_id.as_str()),
                Some(&last_mile_provider),
                Some(&gateway_point),
            ),
        ),
        (
            "ListConnections, every filter at its maximum on a 5000-character Region".to_string(),
            connection_cursor_scope(
                &longest_region,
                Some(CONNECTION_STATE_LONGEST),
                Some(environment_id.as_str()),
                Some(&cloud_provider),
                Some(&arn_point),
            ),
        ),
        (
            "ListEnvironments, no filter, a Region label".to_string(),
            environment_cursor_scope(&label, None),
        ),
        (
            "ListEnvironments, a provider at its maximum on a 5000-character Region".to_string(),
            environment_cursor_scope(&longest_region, Some(&cloud_provider)),
        ),
        (
            "ListAttachPoints, a Region label".to_string(),
            attach_point_cursor_scope(&label, "e"),
        ),
        (
            "ListAttachPoints, an environmentId at its maximum on a 5000-character Region"
                .to_string(),
            attach_point_cursor_scope(&longest_region, &environment_id),
        ),
    ]
}

/// The keys a page of this service can end on, each labelled: a connection id, an
/// `environmentId` of this service's catalog at the widest the member allows, and an
/// attach-point identifier in both of its forms — the widest being the ARN one.
fn page_keys() -> Vec<(String, String)> {
    vec![
        ("a connection id".to_string(), "lmcc-0123abcd".to_string()),
        (
            "an environmentId at its modelled maximum".to_string(),
            "e".repeat(ENVIRONMENT_ID_MAX),
        ),
        (
            "a gateway attach-point identifier".to_string(),
            "g".repeat(GATEWAY_IDENTIFIER_WIDTH),
        ),
        (
            "an ARN attach-point identifier at its modelled maximum".to_string(),
            "a".repeat(ATTACH_POINT_ARN_MAX),
        ),
    ]
}

/// RULE: every cursor this service mints fits the `@length` of the `NextToken` member it
/// has to come back on, for every scope a request can make a listing walk under — so a
/// page the service itself cut is always a page the service accepts a token for.
#[test]
fn an_issued_cursor_fits_the_modelled_token_bound() {
    let store_key = PageTokenKey::new();
    for (scope_case, scope) in scopes() {
        for (key_case, key) in page_keys() {
            let case = format!("{scope_case}, ending on {key_case}");
            let issued = encode_cursor(&store_key, &scope, &key);
            let width = issued.chars().count();
            assert!(
                (NEXT_TOKEN_MIN..=NEXT_TOKEN_MAX).contains(&width),
                "case {case:?}: expected an issued cursor inside the {NEXT_TOKEN_MIN}..\
                 ={NEXT_TOKEN_MAX} characters the NextToken member declares, got {width} \
                 characters"
            );
        }
    }
}

/// RULE: the size of an issued cursor is decided by what the SERVICE puts in it — the key
/// the page ran to — and not by the request the sequence's identity was built from: one
/// page key mints one token width whatever the scope holds, so no request can make a
/// listing hand out a longer cursor than another request on the same sequence does.
#[test]
fn an_issued_cursors_size_does_not_follow_the_request() {
    let store_key = PageTokenKey::new();
    let table = scopes();
    let (first_case, first_scope) = table
        .first()
        .cloned()
        .expect("the scope table names at least one scope");
    for (key_case, key) in page_keys() {
        let expected = encode_cursor(&store_key, &first_scope, &key).chars().count();
        for (scope_case, scope) in &table {
            let width = encode_cursor(&store_key, scope, &key).chars().count();
            assert_eq!(
                width, expected,
                "case {scope_case:?}, ending on {key_case:?}: expected the width \
                 {first_case:?} mints for that key ({expected} characters), got {width}"
            );
        }
    }
}

/// RULE: a connection walk's own cursors are served back to it, at every page size, and
/// the cursor a position mints is the same size however the request that reached that
/// position was narrowed — the filters decide WHICH sequence is walked, never how big the
/// token naming a position in it is.
#[tokio::test]
async fn a_connection_walk_hands_back_cursors_sized_by_the_service() {
    let router = emulator();
    let gateway = gateways(&router, 1).await.remove(0);
    let created = connections(&router, &gateway, CONNECTIONS_CREATED).await;
    assert_eq!(
        created.len(),
        CONNECTIONS_CREATED,
        "case \"the connections walked\": expected {CONNECTIONS_CREATED} records, got {created:?}"
    );
    let environment_id = text(&created[0], "environmentId");
    let provider = created[0]["provider"].clone();

    // The same sequence reached two ways: with nothing narrowing it, and with every filter
    // that selects it in force — which is the most request text a `ListConnections` scope
    // of this estate can hold. `state` is left out of both because the clock carries a
    // created connection along the documented progression, so what it selects is not the
    // same sequence from one call to the next.
    let unfiltered = json!({});
    let filtered = json!({
        "environmentId": environment_id,
        "provider": provider,
        "attachPoint": { "directConnectGateway": gateway },
    });

    let whole = ic_ok(&router, REGION, "ListConnections", json!({})).await;
    let all_keys: Vec<String> = whole["connections"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| text(item, "id"))
        .collect();
    assert_eq!(
        all_keys.len(),
        CONNECTIONS_CREATED,
        "case \"the unwindowed listing\": expected every created connection, got {all_keys:?}"
    );

    for size in 1..=CONNECTIONS_CREATED as i64 {
        let mut widths: Vec<(&str, Vec<usize>)> = Vec::new();
        for (case, filters) in [("unfiltered", &unfiltered), ("every filter", &filtered)] {
            let label = format!("ListConnections at page size {size}, {case}");
            let (keys, issued) = walk(
                &router,
                &label,
                "ListConnections",
                "connections",
                "id",
                filters,
                Some(size),
            )
            .await;
            assert_eq!(
                keys, all_keys,
                "case {label:?}: expected the paged walk to equal the whole sequence, got {keys:?}"
            );
            widths.push((case, issued.iter().map(|token| token.chars().count()).collect()));
        }
        let (first_case, first_widths) = widths[0].clone();
        for (case, case_widths) in &widths[1..] {
            assert_eq!(
                case_widths, &first_widths,
                "case \"ListConnections at page size {size}, {case}\": expected the cursor widths \
                 {first_case} issues ({first_widths:?}), got {case_widths:?}"
            );
        }
    }
}

/// RULE: the same holds for the listing whose sequence is another service's state and
/// whose keys are the widest this service pages on — an attach-point walk's own cursors
/// are served back to it and fit the member they travel on.
#[tokio::test]
async fn an_attach_point_walk_hands_back_cursors_sized_by_the_service() {
    let router = emulator();
    let created = gateways(&router, GATEWAYS_CREATED).await;
    let environment_id = text(&environment(&router, REGION).await, "environmentId");
    let filters = json!({ "environmentId": environment_id });

    let whole = ic_ok(
        &router,
        REGION,
        "ListAttachPoints",
        filters.clone(),
    )
    .await;
    let all_keys: Vec<String> = whole["attachPoints"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| text(item, "identifier"))
        .collect();
    assert_eq!(
        all_keys.len(),
        created.len(),
        "case \"the unwindowed attach-point listing\": expected one attach point per gateway of \
         the account, got {all_keys:?}"
    );

    for size in 1..=created.len() as i64 {
        let label = format!("ListAttachPoints at page size {size}");
        let (keys, issued) = walk(
            &router,
            &label,
            "ListAttachPoints",
            "attachPoints",
            "identifier",
            &filters,
            Some(size),
        )
        .await;
        assert_eq!(
            keys, all_keys,
            "case {label:?}: expected the paged walk to equal the whole sequence, got {keys:?}"
        );
        assert_eq!(
            issued.len(),
            all_keys.len().div_ceil(size as usize) - 1,
            "case {label:?}: expected a cursor for every page but the last, got {}",
            issued.len()
        );
    }
}

/// RULE: carrying the sequence's identity as a fixed-width stand-in still tells one
/// sequence from another — a cursor is served ONLY by the listing that minted it, and a
/// listing narrowed differently, another Region's endpoint and a sibling listing each
/// refuse it with HTTP 400, this service's one class and one wording for a cursor it did
/// not issue.
#[tokio::test]
async fn a_cursor_is_still_served_only_by_the_sequence_it_names() {
    let router = emulator();
    let gateway = gateways(&router, 1).await.remove(0);
    let created = connections(&router, &gateway, CONNECTIONS_CREATED).await;
    let environment_id = text(&created[0], "environmentId");
    let provider = created[0]["provider"].clone();

    // A cursor the unfiltered listing of this Region issued.
    let (status, first) = page(&router, REGION, "ListConnections", &json!({}), None, Some(1)).await;
    assert_eq!(
        status, 200,
        "case \"the first page\": expected HTTP 200, got {status} with {first:?}"
    );
    let issued = first["nextToken"]
        .as_str()
        .expect("a windowed page of several connections hands back a cursor")
        .to_string();

    // The listing that minted it serves it.
    let (status, resumed) = page(
        &router,
        REGION,
        "ListConnections",
        &json!({}),
        Some(&issued),
        Some(1),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the listing that minted it\": expected its own cursor to be served, got {status} \
         with {resumed:?}"
    );

    // And no other sequence does, however narrowly it differs.
    let elsewhere: Vec<(&str, &str, &str, Value)> = vec![
        (
            "the same listing narrowed by an environmentId",
            REGION,
            "ListConnections",
            json!({ "environmentId": environment_id }),
        ),
        (
            "the same listing narrowed by a provider",
            REGION,
            "ListConnections",
            json!({ "provider": provider }),
        ),
        (
            "the same listing narrowed by an attachPoint",
            REGION,
            "ListConnections",
            json!({ "attachPoint": { "directConnectGateway": gateway } }),
        ),
        (
            "another Region's endpoint",
            OTHER_REGION,
            "ListConnections",
            json!({}),
        ),
        (
            "the Environment listing",
            REGION,
            "ListEnvironments",
            json!({}),
        ),
        (
            "an attach-point listing",
            REGION,
            "ListAttachPoints",
            json!({ "environmentId": text(&created[0], "environmentId") }),
        ),
    ];
    for (case, region, operation, filters) in elsewhere {
        let (status, body) = page(&router, region, operation, &filters, Some(&issued), None).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 for a cursor that listing did not issue, got \
             {status} with {body:?}"
        );
        assert!(
            code(&body).contains(VALIDATION_CODE),
            "case {case:?}: expected {VALIDATION_CODE}, got {:?}",
            code(&body)
        );
        assert_eq!(
            message(&body),
            cursor_not_issued_message(operation),
            "case {case:?}: expected this service's one wording for a cursor it did not issue, \
             got {:?}",
            message(&body)
        );
    }
}
