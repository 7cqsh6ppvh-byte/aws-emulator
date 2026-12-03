// SPDX-License-Identifier: CC0-1.0

//! The sentence EVERY create of this service refuses an already-existing resource with, over
//! the resource kinds that carry it, end to end over restJson1.
//!
//! The rule under test: a create whose resource this Region already holds is refused with
//! HTTP 400 and one sentence — "The following resource '<kind>' already exists: '<arn>'." —
//! where the kind is the resource type the ARN itself names, in the upper camel case this
//! model's shape names use, and the ARN is the one the resource that already carries it was
//! minted under, read from this service's own store. One wording and one derivation serve
//! every kind, so a kind named by its ARN cannot drift from the shape name this model gives
//! it.
//!
//! WHICH repeat collides is each create's own rule, and each resource's own suite owns it —
//! `tests/all/workflow_configuration_collision.rs` for a workflow build version,
//! `tests/all/component_document_sources.rs` for a component one,
//! `tests/all/container_recipe.rs` for a container recipe. What this suite adds is the rows
//! BETWEEN them: the same refusal, stated for three kinds, so the sentence and the kind token
//! are pinned across the creates rather than once per create.
//!
//! The rows differ along what the rule generalises over: the resource kind the create would
//! mint (a workflow build version, a component build version, a container recipe), hence the
//! ARN form and the kind token its refusal names, and whether the kind's name is normalized
//! into its ARN.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every case signs for.
const REGION: &str = "us-west-2";

/// The error a create whose resource already exists is refused with: a client error at HTTP
/// 400 ("The resource that you are trying to create already exists.").
const RESOURCE_ALREADY_EXISTS: &str = "ResourceAlreadyExistsException";

/// A component document this service accepts.
const COMPONENT_DOCUMENT: &str = "name: Collision\nschemaVersion: 1.0\nphases:\n  - name: build\n    steps:\n      - name: Run\n        action: ExecuteBash\n        inputs:\n          commands:\n            - echo hello\n";

/// A workflow document this service accepts.
const WORKFLOW_DOCUMENT: &str = "name: collision\nschemaVersion: 1.0\nsteps:\n  - name: Run\n    action: LaunchInstance\n    onFailure: Abort\n";

/// A Dockerfile template this service accepts, carrying the parent-image placeholder a
/// container recipe's template has to name.
const INLINE_TEMPLATE: &str = "FROM {{{ imagebuilder:parentImage }}}\nRUN echo hello\n";

/// One emulator with an empty store, mounted exactly as the router mounts it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_imagebuilder_imagebuilder::EmulatedService::new(engine),
    );
    router
}

/// Status and parsed body of one call, with the `x-amzn-errortype` header folded into
/// `__type` so one accessor reads either.
async fn call(router: &MultiServiceRouter, uri: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(uri)
        .header("host", format!("imagebuilder.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDIMAGEBUILDER/20260101/{REGION}/imagebuilder/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("serialize the request body"),
        ))
        .expect("a well-formed test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let mut parsed: Value = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).to_string()))
    };
    if let (Some(error_type), Value::Object(map)) = (error_type, &mut parsed) {
        map.entry("__type")
            .or_insert_with(|| Value::String(error_type));
    }
    (status, parsed)
}

/// The error code a refusal carries, from `__type`.
fn error_code(case: &str, body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected an error shape, got {body}"))
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The text one member of a response carries.
fn text(case: &str, body: &Value, name: &str) -> String {
    body.get(name)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected text in {name} of {body}"))
        .to_string()
}

/// One create whose repeat collides: the operation, the kind token its refusal names, the
/// output member carrying the ARN the create minted, and the body of one create, taken twice
/// with a token of its own each time.
struct Row {
    case: &'static str,
    operation: &'static str,
    kind: &'static str,
    minted: &'static str,
    body: fn(&str) -> Value,
}

/// The creates under test: three kinds, so the kind token a refusal names is pinned for each
/// of the ARN forms this service mints.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a workflow build version",
            operation: "CreateWorkflow",
            kind: "Workflow",
            minted: "workflowBuildVersionArn",
            body: |token| json!({
                "name": "Collision Flow",
                "semanticVersion": "1.0.0",
                "type": "TEST",
                "data": WORKFLOW_DOCUMENT,
                "clientToken": token,
            }),
        },
        Row {
            case: "a component build version",
            operation: "CreateComponent",
            kind: "Component",
            minted: "componentBuildVersionArn",
            body: |token| json!({
                "name": "collision-component",
                "semanticVersion": "2.11.3",
                "platform": "Linux",
                "data": COMPONENT_DOCUMENT,
                "clientToken": token,
            }),
        },
        Row {
            case: "a container recipe",
            operation: "CreateContainerRecipe",
            kind: "ContainerRecipe",
            minted: "containerRecipeArn",
            body: |token| json!({
                "name": "collision-recipe",
                "semanticVersion": "1.0.0",
                "containerType": "DOCKER",
                "dockerfileTemplateData": INLINE_TEMPLATE,
                "components": [{ "componentArn": format!(
                    "arn:aws:imagebuilder:{REGION}:000000000000:component/collision-component/2.11.3/1"
                ) }],
                "parentImage": "amazonlinux:latest",
                "targetRepository": {
                    "service": "ECR",
                    "repositoryName": "collision",
                },
                "clientToken": token,
            }),
        },
    ]
}

#[tokio::test]
async fn an_already_existing_resource_is_refused_naming_its_kind_and_its_arn() {
    let router = emulator();

    // The component is created first, so the container-recipe row names a component this
    // store really holds: a recipe whose component is missing is refused for THAT, and what
    // is under test here is the collision.
    for row in rows() {
        let case = row.case;
        let uri = format!("/{}", row.operation);

        let (status, created) = call(&router, &uri, &(row.body)("first")).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first create to succeed, got {status} with {created}"
        );
        let arn = text(case, &created, row.minted);

        // The identical create again, under a token of its own so the idempotency receipt is
        // not what answers it: the resource it would mint already exists.
        let (status, refused) = call(&router, &uri, &(row.body)("repeat")).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected the repeat to be refused, got {status} with {refused}"
        );
        let code = error_code(case, &refused);
        assert_eq!(
            code, RESOURCE_ALREADY_EXISTS,
            "case {case:?}: expected {RESOURCE_ALREADY_EXISTS}, got {code:?} with {refused}"
        );
        let expected = format!("The following resource '{}' already exists: '{arn}'.", row.kind);
        let actual = refused.get("message").and_then(Value::as_str).unwrap_or("");
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        // Every response of this service names the request it answered, failures included.
        assert!(
            refused.get("requestId").and_then(Value::as_str).is_some(),
            "case {case:?}: expected the refusal to name the request it answered, got {refused}"
        );
    }
}
