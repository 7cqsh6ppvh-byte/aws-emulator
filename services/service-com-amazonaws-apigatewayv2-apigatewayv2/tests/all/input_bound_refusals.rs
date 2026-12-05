// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the three bounds this service's WRITES hold their input to
//! that the Smithy model cannot state, each refused 400 `BadRequestException` before
//! anything is minted or written.
//!
//! The rules these cases assert, each one level above the recorded case that filed the
//! issue:
//!
//! > **A tag key a request writes carries between 1 and 128 characters.** `Tags` is a map
//! > whose key targets `__string` (`smithy_query(query="shape", shape="Tags")`), so the model
//! > bounds no key and the boundary validator refuses none — yet a key is bounded, at the
//! > 128-character maximum AWS publishes for a tag key, and an entry needs a key to be an
//! > entry. Every operation that writes a tag collection — the tag-plane write and every
//! > create of a taggable resource — refuses a collection carrying a key outside that window
//! > with AWS's validation report, which quotes the WHOLE submitted map in key order, names
//! > the member the collection arrived in and lists the two length requirements, and writes
//! > nothing. WHO states the report decides the member it names: the ARN-addressed tag plane
//! > is fronted by the resource-tagging layer, which states the tags the call ADDS, while a
//! > create states its own member.
//!
//! > **A JWT authorizer's identity source is ONE request header or request query-string
//! > selection expression.** "For JWT, a single entry that specifies where to extract the
//! > JSON Web Token (JWT) from inbound requests. Currently only header-based and query
//! > parameter-based selections are supported"
//! > (`smithy_query(query="doc", shape="CreateAuthorizerRequest", member="IdentitySource")`),
//! > and the list spells one comma-separated expression
//! > (`smithy_query(query="doc", shape="IdentitySourceList")`) — so a list of several
//! > entries, an entry of another form, or no entry at all is refused with AWS's sentence
//! > stating the expression the list spelled, by both writers of an authorizer, and no
//! > authorizer the refusal covered is ever listed.
//!
//! > **An integration's `TimeoutInMillis` falls in the window its api's PROTOCOL has**:
//! > "custom timeout between 50 and 29,000 milliseconds for WebSocket APIs and between 50
//! > and 30,000 milliseconds for HTTP APIs"
//! > (`smithy_query(query="doc", shape="CreateIntegrationRequest", member="TimeoutInMillis")`).
//! > The member's shape carries the wider of the two (`range` 50..30000), so a WebSocket
//! > api's ceiling is below anything the model can state: both writers of an integration
//! > refuse a value above it with the sentence stating that api's own window, and store
//! > nothing.
//!
//! The rows vary what each rule generalises over: for the tag key, WHICH writer carries the
//! collection (the tag-plane write on all six taggable kinds, and each of the six creates)
//! and the FORM of the offending key (one character over the maximum, far over it, a
//! non-ASCII key over it, the empty key, an offending key beside a storable one), beside the
//! keys at each end of the window, which are stored; for the identity source, how many
//! entries the list carries and which form each takes; for the timeout, the api's protocol
//! and where the value sits relative to both the protocol's ceiling and the modelled one.
//! Each recorded request that filed the issue is ONE row of its table.
//!
//! Every refusal is judged END TO END: the 400 status, the error code in the body and in the
//! `x-amzn-errortype` header a restJson1 client resolves the shape from, the message, and —
//! for a refusal this service's own handler words — the `content-length` of the envelope the
//! answer carries, which is what a client reads the message end from and what the ACCEPTED
//! write of the same operation states as `0`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{as_str, call, call_reading_headers, emulator, error_code};
use crate::domain_name_lifecycle::certificate_arn;
use crate::path_label::addressed;
use crate::portal_lifecycle::portal_content;
use crate::resource_tag_removal::{taggable_resources, TAGS};

/// The error code every refusal below carries, in the body's `__type` and in the
/// `x-amzn-errortype` header a restJson1 client resolves the shape from.
const BAD_REQUEST: &str = "BadRequestException";

/// The member path the tag-plane write's refusal names: the collection it ADDS to the
/// resource. Spelled out here rather than taken from the crate's constant: a test that
/// asserts a handler's own constant back at it cannot catch the wording drifting away from
/// the service's.
const ADDED_TAGS: &str = "addedTags";

/// The member path a create's refusal names: the member its collection arrived in.
const TAGS_MEMBER: &str = "tags";

/// AWS's validation report for a tag collection whose key is outside the window, over the
/// WHOLE submitted map (rendered `{key=value, …}` in key order) and the member the
/// collection arrived in. Written out, bounds and all, for the reason [`ADDED_TAGS`] is.
fn tag_key_refusal(member: &str, rendered_map: &str) -> String {
    format!(
        "1 validation error detected: Value '{{{rendered_map}}}' at '{member}' failed to \
         satisfy constraint: Map keys must satisfy constraint: [Member must have length less \
         than or equal to 128, Member must have length greater than or equal to 1]"
    )
}

/// AWS's sentence for a JWT authorizer whose identity source names no single request
/// parameter: the expression the list spelled, then what the source has to be.
fn identity_source_refusal(sources: &[&str]) -> String {
    format!(
        "Invalid identity source expression: {}. The source must be a request header or \
         request querystring.",
        sources.join(",")
    )
}

/// AWS's sentence for a timeout outside a window, in the member's own unit.
fn timeout_refusal(max: i32) -> String {
    format!("Timeout should be between 50 ms and {max} ms")
}

/// Send one request and assert the refusal END TO END: the status, the error code in the
/// body AND on the response headers, and the message. Answers the response headers, so a
/// caller can judge the framing of the envelope as well.
async fn assert_refused(
    emulator: &MultiServiceRouter,
    case: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
    message: &str,
) -> http::HeaderMap {
    let (status, headers, answer) = call_reading_headers(emulator, method, uri, body).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400 from {method} {uri}, got {status} {answer}"
    );
    assert_eq!(
        error_code(&answer),
        BAD_REQUEST,
        "case {case:?}: expected {BAD_REQUEST}, got {answer}"
    );
    assert_eq!(
        headers
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok()),
        Some(BAD_REQUEST),
        "case {case:?}: expected {BAD_REQUEST} on the response headers, got {headers:?}"
    );
    assert_eq!(
        as_str(&answer, "message"),
        message,
        "case {case:?}: expected the refusal {message:?}, got {answer}"
    );
    headers
}

/// Assert the answer STATES the length of the envelope it carries, which is what a client
/// reads the message end from.
fn assert_states_envelope_length(case: &str, headers: &http::HeaderMap) {
    let stated_length = headers
        .get("content-length")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    assert!(
        stated_length.is_some_and(|length| length > 0),
        "case {case:?}: expected the refusal to state the length of the envelope it carries, \
         got {stated_length:?}"
    );
}

/// Send one request and assert it was accepted with `expected_status`, answering the parsed
/// body so a caller can read the identifiers the write minted.
async fn assert_accepted(
    emulator: &MultiServiceRouter,
    case: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
    expected_status: u16,
) -> Value {
    let (status, answer) = call(emulator, method, uri, body).await;
    assert_eq!(
        status, expected_status,
        "case {case:?}: expected {expected_status} from {method} {uri}, got {status} {answer}"
    );
    answer
}

/// The `items` a collection reader reported — the empty list for a reader that reports no
/// `items` member at all.
fn items(body: &Value) -> Vec<Value> {
    body.get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The URI one tag operation of `arn` is addressed at: the ARN is the operation's one path
/// label, percent-encoded the way an SDK client sends it.
fn tags_uri(arn: &str) -> String {
    format!("{TAGS}/{}", addressed(arn))
}

/// A tag collection of one pair, for a row whose key is built rather than written out —
/// `json!` takes a literal key.
fn one_tag(key: &str, value: &str) -> Value {
    let mut tags = serde_json::Map::new();
    tags.insert(key.to_string(), Value::String(value.to_string()));
    Value::Object(tags)
}

/// The keys outside the window, each with the map its report quotes (one entry per row, so
/// the whole map IS the offending entry): the forms the bound generalises over.
fn out_of_bound_keys() -> Vec<(&'static str, Value, String)> {
    let over = "k".repeat(129);
    let far_over = "z".repeat(400);
    let non_ascii = "é".repeat(129);
    vec![
        (
            "a key one character over the 128-character maximum",
            one_tag(&over, "over"),
            format!("{over}=over"),
        ),
        (
            "a key far over the maximum",
            one_tag(&far_over, "far-over"),
            format!("{far_over}=far-over"),
        ),
        (
            // A key of non-ASCII letters is bounded by how many LETTERS it has, the way a
            // key of ASCII ones is.
            "a key of non-ASCII letters over the maximum",
            one_tag(&non_ascii, "accented"),
            format!("{non_ascii}=accented"),
        ),
        (
            "the empty key, which names no tag",
            one_tag("", "empty-key"),
            "=empty-key".to_string(),
        ),
    ]
}

#[tokio::test]
async fn a_tag_write_refuses_a_key_outside_the_published_window_and_writes_nothing() {
    let emulator = emulator();
    let created = json!({ "team": "payments" });
    let targets = taggable_resources(&emulator, "bounded-keys", &created).await;

    for target in &targets {
        for (form, tags, rendered) in out_of_bound_keys() {
            let case = format!("{form} written onto {}", target.kind);
            let headers = assert_refused(
                &emulator,
                &case,
                "POST",
                &tags_uri(&target.arn),
                Some(json!({ "tags": tags })),
                &tag_key_refusal(ADDED_TAGS, &rendered),
            )
            .await;
            // The recorded answer to this write carries a JSON envelope and states its
            // length, where the accepted write carries no content at all.
            assert_states_envelope_length(&case, &headers);
        }

        // An offending key BESIDE a storable one: the collection is refused as a whole, so
        // the storable entry is not written either, and the report quotes the whole map the
        // request carried, in KEY order.
        let mut mixed = serde_json::Map::new();
        mixed.insert("env".to_string(), Value::String("staging".to_string()));
        mixed.insert("k".repeat(129), Value::String("over".to_string()));
        let case = format!("an offending key beside a storable one, on {}", target.kind);
        assert_refused(
            &emulator,
            &case,
            "POST",
            &tags_uri(&target.arn),
            Some(json!({ "tags": Value::Object(mixed) })),
            &tag_key_refusal(
                ADDED_TAGS,
                &format!("env=staging, {}=over", "k".repeat(129)),
            ),
        )
        .await;
    }

    // Not one refused write reached a record: every resource carries exactly the collection
    // it was created with.
    for target in &targets {
        let case = format!("the tags of {} after the refusals", target.kind);
        let reported = assert_accepted(
            &emulator,
            &case,
            "GET",
            &tags_uri(&target.arn),
            None,
            200,
        )
        .await;
        assert_eq!(
            reported.get("tags"),
            Some(&created),
            "case {case:?}: expected a refused tag write to write nothing, got {reported}"
        );
    }

    // Both ENDS of the window are storable, so the refusal bounds the key rather than
    // forbidding a long or a short one.
    let api = &targets[0];
    let at_bound = "k".repeat(128);
    let mut expected = serde_json::Map::new();
    expected.insert("team".to_string(), json!("payments"));
    expected.insert("k".to_string(), json!("one-character"));
    expected.insert(at_bound.clone(), json!("at-the-maximum"));
    for (case, tags) in [
        ("a key at the 128-character maximum", one_tag(&at_bound, "at-the-maximum")),
        ("a key of one character", one_tag("k", "one-character")),
    ] {
        assert_accepted(
            &emulator,
            case,
            "POST",
            &tags_uri(&api.arn),
            Some(json!({ "tags": tags })),
            204,
        )
        .await;
    }
    let reported = assert_accepted(
        &emulator,
        "the tags of the api after both accepted writes",
        "GET",
        &tags_uri(&api.arn),
        None,
        200,
    )
    .await;
    assert_eq!(
        reported.get("tags"),
        Some(&Value::Object(expected)),
        "case \"the tags of the api after both accepted writes\": expected both keys at the \
         window's ends beside the created one, got {reported}"
    );
}

#[tokio::test]
async fn every_create_that_carries_a_tag_collection_refuses_a_key_outside_the_window() {
    let emulator = emulator();

    // The api the stage rows are created under, carrying no tag of its own.
    let api = assert_accepted(
        &emulator,
        "the api the stage rows are created under",
        "POST",
        "/v2/apis",
        Some(json!({ "name": "bounded-create-parent", "protocolType": "HTTP" })),
        201,
    )
    .await;
    let api_id = as_str(&api, "apiId");

    // One row per create of a taggable resource: all six kinds whose modelled shape carries
    // a `Tags` member.
    let creates: Vec<(&str, String, Value)> = vec![
        (
            "CreateApi",
            "/v2/apis".to_string(),
            json!({ "name": "bounded-create-api", "protocolType": "HTTP" }),
        ),
        (
            "CreateStage",
            format!("/v2/apis/{api_id}/stages"),
            json!({ "stageName": "dev" }),
        ),
        (
            "CreateVpcLink",
            "/v2/vpclinks".to_string(),
            json!({ "name": "bounded-create-link", "subnetIds": ["subnet-0a1b2c3d"] }),
        ),
        (
            "CreateDomainName",
            "/v2/domainnames".to_string(),
            json!({
                "domainName": "bounded-create.example.com",
                "domainNameConfigurations": [
                    { "certificateArn": certificate_arn("bounded-create") }
                ]
            }),
        ),
        (
            "CreatePortal",
            "/v2/portals".to_string(),
            json!({
                "authorization": { "none": {} },
                "endpointConfiguration": { "none": {} },
                "portalContent": portal_content("Bounded create portal")
            }),
        ),
        (
            "CreatePortalProduct",
            "/v2/portalproducts".to_string(),
            json!({ "displayName": "Bounded create product" }),
        ),
    ];

    for (operation, uri, request) in &creates {
        for (form, tags, rendered) in out_of_bound_keys() {
            let case = format!("{operation} carrying {form}");
            let mut body = request.clone();
            body["tags"] = tags;
            assert_refused(
                &emulator,
                &case,
                "POST",
                uri,
                Some(body),
                &tag_key_refusal(TAGS_MEMBER, &rendered),
            )
            .await;
        }
    }

    // Not one refused create minted a resource: every collection holds only what was set up
    // before the rows ran.
    for (case, uri, expected) in [
        ("the apis the account holds", "/v2/apis".to_string(), 1),
        (
            "the stages the api holds",
            format!("/v2/apis/{api_id}/stages"),
            0,
        ),
        ("the VPC links the account holds", "/v2/vpclinks".to_string(), 0),
        (
            "the custom domain names the account holds",
            "/v2/domainnames".to_string(),
            0,
        ),
        ("the portals the account holds", "/v2/portals".to_string(), 0),
        (
            "the portal products the account holds",
            "/v2/portalproducts".to_string(),
            0,
        ),
    ] {
        let listed = assert_accepted(&emulator, case, "GET", &uri, None, 200).await;
        assert_eq!(
            items(&listed).len(),
            expected,
            "case {case:?}: expected {expected} after the refused creates, got {listed}"
        );
    }

    // And a create whose every key is inside the window still mints its resource, so the
    // bound refuses a key rather than the member.
    let created = assert_accepted(
        &emulator,
        "CreateApi carrying keys at both ends of the window",
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "bounded-create-accepted",
            "protocolType": "HTTP",
            "tags": { "k": "one-character", "team": "payments" }
        })),
        201,
    )
    .await;
    assert_eq!(
        created.get("tags"),
        Some(&json!({ "k": "one-character", "team": "payments" })),
        "case \"CreateApi carrying keys at both ends of the window\": expected the created \
         collection, got {created}"
    );
}

/// The `CreateAuthorizer` request for a JWT authorizer taking its token from `sources`.
fn jwt_authorizer(name: &str, sources: &[&str]) -> Value {
    json!({
        "name": name,
        "authorizerType": "JWT",
        "identitySource": sources,
        "jwtConfiguration": {
            "issuer": "https://example-issuer.test/oauth2",
            "audience": ["an-audience"]
        }
    })
}

#[tokio::test]
async fn a_jwt_authorizer_names_one_request_parameter_and_a_refused_one_is_never_listed() {
    let emulator = emulator();
    let api = assert_accepted(
        &emulator,
        "the api the authorizers are created under",
        "POST",
        "/v2/apis",
        Some(json!({ "name": "jwt-source-api", "protocolType": "HTTP" })),
        201,
    )
    .await;
    let api_id = as_str(&api, "apiId");
    let authorizers = format!("/v2/apis/{api_id}/authorizers");

    // Every list that is not one request header or query-string parameter: several entries,
    // another form of entry, and no entry at all.
    let refused: Vec<(&str, Vec<&str>)> = vec![
        (
            "a query-string source and a header source in one list",
            vec!["$request.querystring.token", "$request.header.Authorization"],
        ),
        (
            "the same header twice",
            vec!["$request.header.Authorization", "$request.header.Authorization"],
        ),
        ("a context parameter", vec!["$context.identity.sourceIp"]),
        ("a stage variable", vec!["$stagevariables.token"]),
        (
            // The spelling a WebSocket api's authorizer takes, which a JWT authorizer — an
            // HTTP api's resource — does not.
            "a WebSocket api's unprefixed header spelling",
            vec!["route.request.header.Auth"],
        ),
        ("a prefix naming no parameter", vec!["$request.header."]),
        ("no entry at all", Vec::new()),
    ];
    for (form, sources) in &refused {
        let case = format!("CreateAuthorizer with {form}");
        assert_refused(
            &emulator,
            &case,
            "POST",
            &authorizers,
            Some(jwt_authorizer("refused-jwt", sources)),
            &identity_source_refusal(sources),
        )
        .await;
    }

    // Not one refused create minted an authorizer: the collection is still empty.
    let listed = assert_accepted(
        &emulator,
        "the authorizers after the refused creates",
        "GET",
        &authorizers,
        None,
        200,
    )
    .await;
    assert!(
        items(&listed).is_empty(),
        "case \"the authorizers after the refused creates\": expected no authorizer to have \
         been created, got {listed}"
    );

    // Both admitted forms are created, and the collection then holds exactly them.
    let mut created_ids = Vec::new();
    for (case, source) in [
        ("a request header", "$request.header.Authorization"),
        ("a request query-string parameter", "$request.querystring.token"),
    ] {
        let created = assert_accepted(
            &emulator,
            case,
            "POST",
            &authorizers,
            Some(jwt_authorizer(&format!("accepted-{case}"), &[source])),
            201,
        )
        .await;
        assert_eq!(
            created.get("identitySource"),
            Some(&json!([source])),
            "case {case:?}: expected the stored identity source, got {created}"
        );
        created_ids.push(as_str(&created, "authorizerId"));
    }
    let listed = assert_accepted(
        &emulator,
        "the authorizers after both accepted creates",
        "GET",
        &authorizers,
        None,
        200,
    )
    .await;
    assert_eq!(
        items(&listed).len(),
        created_ids.len(),
        "case \"the authorizers after both accepted creates\": expected only the accepted \
         authorizers, got {listed}"
    );

    // A patch that would leave a stored authorizer naming no single request parameter is
    // refused too, and the stored list is untouched.
    let first = &created_ids[0];
    let patched = vec!["$request.querystring.token", "$request.header.Authorization"];
    assert_refused(
        &emulator,
        "UpdateAuthorizer patching the list to two entries",
        "PATCH",
        &format!("{authorizers}/{first}"),
        Some(json!({ "identitySource": patched })),
        &identity_source_refusal(&patched),
    )
    .await;
    let read_back = assert_accepted(
        &emulator,
        "the patched authorizer after the refusal",
        "GET",
        &format!("{authorizers}/{first}"),
        None,
        200,
    )
    .await;
    assert_eq!(
        read_back.get("identitySource"),
        Some(&json!(["$request.header.Authorization"])),
        "case \"the patched authorizer after the refusal\": expected the stored list to be \
         untouched, got {read_back}"
    );

    // Deleting every authorizer the api holds leaves the collection EMPTY: no refused create
    // left a record behind for the teardown to miss.
    for id in &created_ids {
        let (status, body) = call(
            &emulator,
            "DELETE",
            &format!("{authorizers}/{id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 204,
            "case \"deleting the accepted authorizers\": expected 204 from DeleteAuthorizer, \
             got {status} {body}"
        );
    }
    let listed = assert_accepted(
        &emulator,
        "the authorizers after the teardown",
        "GET",
        &authorizers,
        None,
        200,
    )
    .await;
    assert!(
        items(&listed).is_empty(),
        "case \"the authorizers after the teardown\": expected the collection to be empty, got \
         {listed}"
    );
}

/// Create one api of `protocol` and answer its `ApiId`.
async fn api_of(emulator: &MultiServiceRouter, protocol: &str, name: &str) -> String {
    let mut request = json!({ "name": name, "protocolType": protocol });
    if protocol == "WEBSOCKET" {
        // "This property is required for WebSocket APIs"
        // (`CreateApi$RouteSelectionExpression`).
        request["routeSelectionExpression"] = json!("$request.body.action");
    }
    let created = assert_accepted(emulator, name, "POST", "/v2/apis", Some(request), 201).await;
    as_str(&created, "apiId")
}

/// The `CreateIntegration` request an api of `protocol` takes, carrying `timeout`.
fn integration_of(protocol: &str, timeout: i32) -> Value {
    if protocol == "WEBSOCKET" {
        json!({ "integrationType": "MOCK", "timeoutInMillis": timeout })
    } else {
        json!({
            "integrationType": "HTTP_PROXY",
            "integrationUri": "https://example.com/upstream",
            "integrationMethod": "GET",
            "payloadFormatVersion": "1.0",
            "timeoutInMillis": timeout
        })
    }
}

#[tokio::test]
async fn an_integration_timeout_is_held_to_the_window_its_apis_protocol_has() {
    let emulator = emulator();
    let websocket = api_of(&emulator, "WEBSOCKET", "timeout-websocket").await;
    let http = api_of(&emulator, "HTTP", "timeout-http").await;

    // Every value admitted: both ends of each protocol's window, and a value an HTTP api
    // takes that a WebSocket api does not.
    let admitted: Vec<(&str, &str, &str, i32)> = vec![
        (
            "a WebSocket api at the lower bound",
            "WEBSOCKET",
            websocket.as_str(),
            50,
        ),
        (
            "a WebSocket api at its ceiling",
            "WEBSOCKET",
            websocket.as_str(),
            29_000,
        ),
        (
            "an HTTP api above the WebSocket ceiling",
            "HTTP",
            http.as_str(),
            29_001,
        ),
        ("an HTTP api at its ceiling", "HTTP", http.as_str(), 30_000),
    ];
    let mut websocket_integration = String::new();
    for (case, protocol, api_id, timeout) in &admitted {
        let created = assert_accepted(
            &emulator,
            case,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(integration_of(protocol, *timeout)),
            201,
        )
        .await;
        assert_eq!(
            created.get("timeoutInMillis"),
            Some(&json!(timeout)),
            "case {case:?}: expected the stored timeout, got {created}"
        );
        // The WebSocket api's FIRST integration is the one the patch row below addresses,
        // so its stored timeout is the one that row reads back.
        if *protocol == "WEBSOCKET" && websocket_integration.is_empty() {
            websocket_integration = as_str(&created, "integrationId");
        }
    }

    // Every value refused, with the window the refusal states: a value above the api's own
    // ceiling states that api's window and is worded by the handler, which knows the parent
    // api's protocol, while a value outside the window the MEMBER's shape declares is
    // refused before any handler runs and states the modelled window, whatever the api's
    // protocol.
    let refused: Vec<(&str, &str, &str, i32, i32, bool)> = vec![
        (
            "a WebSocket api one millisecond over its ceiling",
            "WEBSOCKET",
            websocket.as_str(),
            29_001,
            29_000,
            true,
        ),
        (
            "a WebSocket api at the modelled ceiling",
            "WEBSOCKET",
            websocket.as_str(),
            30_000,
            29_000,
            true,
        ),
        (
            "a WebSocket api over the modelled ceiling",
            "WEBSOCKET",
            websocket.as_str(),
            30_001,
            30_000,
            false,
        ),
        (
            "an HTTP api one millisecond over its ceiling",
            "HTTP",
            http.as_str(),
            30_001,
            30_000,
            false,
        ),
        (
            "an HTTP api below the lower bound",
            "HTTP",
            http.as_str(),
            49,
            30_000,
            false,
        ),
        (
            "a WebSocket api below the lower bound",
            "WEBSOCKET",
            websocket.as_str(),
            49,
            30_000,
            false,
        ),
    ];
    for (case, protocol, api_id, timeout, stated_max, worded_by_the_handler) in &refused {
        let headers = assert_refused(
            &emulator,
            case,
            "POST",
            &format!("/v2/apis/{api_id}/integrations"),
            Some(integration_of(protocol, *timeout)),
            &timeout_refusal(*stated_max),
        )
        .await;
        if *worded_by_the_handler {
            // A refusal this service's own handler words is serialized by this service's
            // error channel, so the envelope it carries states its length. The rows outside
            // the MODELLED window are refused before any handler runs, at the framework's
            // own refusal seam, which this service does not reframe.
            assert_states_envelope_length(case, &headers);
        }
    }

    // Not one refused create stored an integration: each api holds exactly the ones it
    // accepted.
    for (case, api_id, expected) in [
        (
            "the integrations of the WebSocket api",
            websocket.as_str(),
            2,
        ),
        ("the integrations of the HTTP api", http.as_str(), 2),
    ] {
        let listed = assert_accepted(
            &emulator,
            case,
            "GET",
            &format!("/v2/apis/{api_id}/integrations"),
            None,
            200,
        )
        .await;
        assert_eq!(
            items(&listed).len(),
            expected,
            "case {case:?}: expected only the accepted integrations, got {listed}"
        );
    }

    // And a patch cannot raise a stored timeout past its api's ceiling either: the refusal
    // is the same sentence and the stored value is untouched.
    let integration = format!("/v2/apis/{websocket}/integrations/{websocket_integration}");
    assert_refused(
        &emulator,
        "UpdateIntegration raising a WebSocket timeout past its ceiling",
        "PATCH",
        &integration,
        Some(json!({ "timeoutInMillis": 30_000 })),
        &timeout_refusal(29_000),
    )
    .await;
    let read_back = assert_accepted(
        &emulator,
        "the patched integration after the refusal",
        "GET",
        &integration,
        None,
        200,
    )
    .await;
    assert_eq!(
        read_back.get("timeoutInMillis"),
        Some(&json!(50)),
        "case \"the patched integration after the refusal\": expected the stored timeout to be \
         untouched, got {read_back}"
    );
}
