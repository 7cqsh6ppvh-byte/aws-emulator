// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the `@length` maximum the model declares on every body
//! an asset's content can arrive in, which is enforced wherever one is stored.
//!
//! Every case drives the service through the same router the emulator serves, so
//! the routes, status codes, protocol envelope and state are all exercised.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_devopsagent_devopsagent::state::{
    length_constraint_message, length_validation_message, MAX_ASSET_CONTENT_BYTES,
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

/// Create an asset of a bundle type whose content materialises `entries`, and
/// return its id.
async fn create_skill(
    router: &MultiServiceRouter,
    space: &str,
    case: &str,
    content: Value,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        &format!("/asset/agent-space/{space}/assets"),
        Some(json!({
            "assetType": "skill",
            "metadata": {"name": case},
            "content": content,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateAsset, got {status}: {created}"
    );
    created["asset"]["assetId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no assetId in {created}"))
        .to_string()
}

/// One request carrying a value past the modelled maximum.
struct OverLength {
    case: &'static str,
    method: &'static str,
    /// The URI, relative to the agent space and asset the test seeds.
    uri: String,
    body: Value,
    /// The JSON pointer of the member whose value is too long.
    pointer: &'static str,
    /// The length that member's value carries.
    length: usize,
}

/// RULE: every body an asset's content can arrive in is bounded by the `@length`
/// maximum the model declares for it (`AssetFileText`, `AssetFileBytes` and
/// `AssetZipBytes` at 6291456), so a value one unit past that maximum is refused
/// HTTP 400 `ValidationException` — the length class's own sentence, naming the
/// member by its JSON pointer and reporting the LENGTH of the value rather than the
/// value — wherever such a body is stored, and nothing is persisted.
#[tokio::test]
async fn a_body_past_the_modelled_maximum_is_refused_wherever_it_is_stored() {
    let router = new_router();
    let space = create_space(&router, "body-length-bound").await;
    let asset = create_skill(
        &router,
        &space,
        "body length",
        json!({"file": {"path": "SKILL.md", "body": {"text": "# skill"}}}),
    )
    .await;
    let files = format!("/asset/agent-space/{space}/assets/{asset}/files");
    let asset_uri = format!("/asset/agent-space/{space}/assets/{asset}");
    let assets_uri = format!("/asset/agent-space/{space}/assets");

    // One unit past the modelled maximum: a character for a text body, a byte for a
    // blob.
    let over_text = "y".repeat(MAX_ASSET_CONTENT_BYTES + 1);
    let over_bytes = aws_smithy_types::base64::encode(vec![0u8; MAX_ASSET_CONTENT_BYTES + 1]);
    let over_length = MAX_ASSET_CONTENT_BYTES + 1;

    // The rows differ along the operation that stores the body, the member it
    // arrives in (a file's content, an asset's single-file content, an asset's zip
    // bundle) and the union arm it carries (text, bytes).
    let rows: Vec<OverLength> = vec![
        OverLength {
            case: "CreateAssetFile with text",
            method: "POST",
            uri: format!("{files}/over.md"),
            body: json!({"content": {"text": over_text.clone()}}),
            pointer: "/content/text",
            length: over_length,
        },
        OverLength {
            case: "CreateAssetFile with bytes",
            method: "POST",
            uri: format!("{files}/over.bin"),
            body: json!({"content": {"bytes": over_bytes.clone()}}),
            pointer: "/content/bytes",
            length: over_length,
        },
        OverLength {
            case: "UpdateAssetFile with text",
            method: "PATCH",
            uri: format!("{files}/SKILL.md"),
            body: json!({"content": {"text": over_text.clone()}}),
            pointer: "/content/text",
            length: over_length,
        },
        OverLength {
            case: "CreateAsset with a single file",
            method: "POST",
            uri: assets_uri.clone(),
            body: json!({
                "assetType": "skill",
                "metadata": {"name": "over"},
                "content": {"file": {"path": "SKILL.md", "body": {"text": over_text.clone()}}},
            }),
            pointer: "/content/file/body/text",
            length: over_length,
        },
        OverLength {
            case: "CreateAsset with a zip bundle",
            method: "POST",
            uri: assets_uri,
            body: json!({
                "assetType": "skill",
                "metadata": {"name": "over"},
                "content": {"zip": {"zipFile": over_bytes.clone()}},
            }),
            pointer: "/content/zip/zipFile",
            length: over_length,
        },
        OverLength {
            case: "UpdateAsset with a single file",
            method: "PATCH",
            uri: asset_uri.clone(),
            body: json!({
                "content": {"file": {"path": "SKILL.md", "body": {"text": over_text}}},
            }),
            pointer: "/content/file/body/text",
            length: over_length,
        },
    ];

    for row in &rows {
        let case = row.case;
        let (status, refused) = call(&router, row.method, &row.uri, Some(row.body.clone())).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from {} {}, got {status}: {refused}",
            row.method, row.uri
        );
        assert_eq!(
            error_code(&refused),
            "ValidationException",
            "case {case:?}: refusal answered {:?}",
            error_code(&refused)
        );
        assert_eq!(
            error_message(&refused),
            length_validation_message(row.pointer, row.length, MAX_ASSET_CONTENT_BYTES),
            "case {case:?}: refusal message was {:?}",
            error_message(&refused)
        );
        assert_eq!(
            refused["fieldList"][0]["path"].as_str(),
            Some(row.pointer),
            "case {case:?}: the refusal names the member {:?}",
            refused["fieldList"][0]["path"]
        );
        assert_eq!(
            refused["fieldList"][0]["message"].as_str(),
            Some(
                length_constraint_message(row.pointer, row.length, MAX_ASSET_CONTENT_BYTES)
                    .as_str()
            ),
            "case {case:?}: the field clause was {:?}",
            refused["fieldList"][0]["message"]
        );
    }

    // Nothing above was persisted: the asset is still at the revision its create
    // left it at, holding the one file that create named.
    let (status, read_asset) = call(&router, "GET", &asset_uri, None).await;
    assert_eq!(
        status, 200,
        "expected 200 from GetAsset after the refusals, got {status}: {read_asset}"
    );
    assert_eq!(
        read_asset["asset"]["version"],
        json!(1),
        "a refused body minted revision {:?}",
        read_asset["asset"]["version"]
    );
    let (status, listed) = call(&router, "GET", &files, None).await;
    assert_eq!(
        status, 200,
        "expected 200 from ListAssetFiles after the refusals, got {status}: {listed}"
    );
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "a refused body left the asset holding {:?}",
        listed["items"]
    );
}

/// RULE: the bound itself is admissible — a body exactly AT the modelled maximum is
/// stored, so what the refusal above states is the published maximum and not one
/// below it.
#[tokio::test]
async fn a_body_at_the_modelled_maximum_is_stored() {
    let router = new_router();
    let space = create_space(&router, "body-length-bound-edge").await;
    // An import materialises no file of its own, so the whole of what this service
    // holds for one asset's content is free for the file created below.
    let asset = create_skill(
        &router,
        &space,
        "at the bound",
        json!({"sourceUrl": {"url": "https://example.test/bundle.zip"}}),
    )
    .await;

    let at_the_bound = "y".repeat(MAX_ASSET_CONTENT_BYTES);
    let uri = format!("/asset/agent-space/{space}/assets/{asset}/files/at-the-bound.md");
    let (status, created) = call(
        &router,
        "POST",
        &uri,
        Some(json!({"content": {"text": at_the_bound.clone()}})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case \"at the bound\": expected 201 from CreateAssetFile, got {status}: {}",
        error_message(&created)
    );
    assert_eq!(
        created["file"]["content"]["text"]
            .as_str()
            .map(str::len),
        Some(MAX_ASSET_CONTENT_BYTES),
        "case \"at the bound\": the stored body carries {:?} characters",
        created["file"]["content"]["text"].as_str().map(str::len)
    );

    // READ BACK: the file at the bound is served with exactly the content it was
    // created with, so the bound is admissible and not merely unrefused.
    let (status, read) = call(&router, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case \"at the bound\": expected 200 from GetAssetFile, got {status}: {}",
        error_message(&read)
    );
    assert_eq!(
        read["file"]["content"]["text"].as_str(),
        Some(at_the_bound.as_str()),
        "case \"at the bound\": the read served {:?} characters",
        read["file"]["content"]["text"].as_str().map(str::len)
    );

    // And one unit past it, into the same asset, is refused.
    let (status, refused) = call(
        &router,
        "POST",
        &format!("/asset/agent-space/{space}/assets/{asset}/files/past-the-bound.md"),
        Some(json!({"content": {"text": "y".repeat(MAX_ASSET_CONTENT_BYTES + 1)}})),
    )
    .await;
    assert_eq!(
        status, 400,
        "case \"past the bound\": expected 400 from CreateAssetFile, got {status}: {refused}"
    );
    assert_eq!(
        error_message(&refused),
        length_validation_message(
            "/content/text",
            MAX_ASSET_CONTENT_BYTES + 1,
            MAX_ASSET_CONTENT_BYTES
        ),
        "case \"past the bound\": refusal message was {:?}",
        error_message(&refused)
    );
}
