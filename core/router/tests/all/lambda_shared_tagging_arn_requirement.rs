// SPDX-License-Identifier: CC0-1.0

//! The requirement a tagging request's `Resource` label is held to on the
//! `/2017-03-31/tags/{Resource}` URI that two `lambda`-signing endpoints bind
//! identically, on the ASSEMBLED router where both are mounted.
//!
//! RULE: a tagging request is held to the taggable-resource expression published by the
//! ONE endpoint that claims it, and a value outside that expression is refused
//! `400 ValidationException` quoting THAT expression — the member's own, with the `^`/`$`
//! anchors a whole-value Smithy pattern wraps it in dropped and nothing else changed — so
//! the requirement a refusal states is the predicate the endpoint applies, and every
//! resource type the expression names (a LAYER among them) reaches a handler instead of
//! being refused for its form.
//!
//! The quoted expression is the only place a client learns which ARNs a tagging operation
//! accepts, and the Lambda control plane and Lambda MicroVMs publish DIFFERENT ones (the
//! control plane's names a capacity provider and a network connector with a bounded id;
//! the MicroVMs model's names a MicroVM image as well). Both name a layer. So which
//! endpoint claims a request on that shared URI decides which expression a refusal has to
//! quote, and the suites below drive both sides through all three tagging operations
//! (`ListTags` `GET`, `TagResource` `POST`, `UntagResource` `DELETE`, all bound to
//! `/2017-03-31/tags/{Resource}` in both models).
//!
//! Rows differ along what the rule generalises over: the FORM of an inadmissible value (a
//! bare resource name, a value that is no ARN at all, another service's ARN, a resource
//! type no alternative names, and a near miss of an alternative that bounds its id), the
//! resource TYPE of an admitted one (one ARN per alternative either expression names), the
//! operation, and which of the two endpoints owns the resource the ARN names.
//!
//! The claim itself — which service answers a request on this shared path space — is
//! pinned by `lambda_signing_name_routing.rs`, whose four-service router this suite mounts.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::lambda_signing_name_routing::{
    router_with_all_four_on, ACCOUNT, AUTHORIZATION, REGION, ROLE, ZIP_FILE,
};

/// Where all three tagging operations of both models are bound.
const TAGS_URI: &str = "/2017-03-31/tags";

/// The error shape a constraint refusal is answered with on these JSON protocols.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The `Resource` requirement the Lambda CONTROL PLANE publishes: that member's own
/// pattern, as the three tagging operations' inputs declare it
/// (`services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/local-additions.json`,
/// see that directory's `LOCAL-ADDITIONS.md`), with the anchors of the whole-value
/// expression dropped and nothing else changed.
const CONTROL_PLANE_EXPRESSION: &str = r"arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|layer:([a-zA-Z0-9-_]+)|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})";

/// The same requirement as Lambda MICROVMS publishes it
/// (`smithy_query(query="shape", shape="TaggableResource",
/// model_path="services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/smithy-model/com-amazonaws-lambdamicrovms-lambdamicrovms.json")`),
/// anchors dropped: the same alternation with a MicroVM image among its last alternatives.
const MICROVMS_EXPRESSION: &str = r"arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|layer:([a-zA-Z0-9-_]+)|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|(capacity-provider|network-connector|microvm-image):[a-zA-Z0-9-_]+)";

/// The alternative a layer ARN is admitted by, which both endpoints' expressions carry.
const LAYER_ALTERNATIVE: &str = "layer:([a-zA-Z0-9-_]+)";

/// One of the three operations bound to the shared tagging URI: its wire name, its method,
/// the query string its own required members need, and the body it carries.
struct TagOperation {
    name: &'static str,
    method: &'static str,
    query: &'static str,
    body: fn() -> Value,
}

/// `TagResource` carries the tags to add, `UntagResource` names the keys to remove in its
/// `@httpQuery("tagKeys")` member, and `ListTags` reads.
const TAG_OPERATIONS: &[TagOperation] = &[
    TagOperation {
        name: "ListTags",
        method: "GET",
        query: "",
        body: no_body,
    },
    TagOperation {
        name: "TagResource",
        method: "POST",
        query: "",
        body: tag_body,
    },
    TagOperation {
        name: "UntagResource",
        method: "DELETE",
        query: "?tagKeys=team",
        body: no_body,
    },
];

fn tag_body() -> Value {
    json!({ "Tags": { "team": "platform" } })
}

fn no_body() -> Value {
    Value::Null
}

/// One answer: the HTTP status, the error shape it names and its `message`.
struct Answer {
    status: u16,
    error_type: String,
    message: String,
    body: String,
}

/// An ARN as a client puts it in the non-greedy `{Resource}` path label: its `:` and `/`
/// percent-encoded.
fn label(value: &str) -> String {
    value.replace(':', "%3A").replace('/', "%2F")
}

/// Dispatch one request through the assembled router.
async fn send(router: &MultiServiceRouter, method: &str, uri: &str, body: Value) -> Answer {
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).expect("the test request body must serialize")
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "localhost:9297")
        .header("content-type", "application/json")
        .header("authorization", AUTHORIZATION)
        .body(Bytes::from(payload))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let body = String::from_utf8_lossy(&raw).to_string();
    let parsed: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let error_type = parsed
        .get("__type")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or(header_type)
        .unwrap_or_default()
        // An error shape may be named qualified (`com.amazonaws.lambda#Foo`).
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = parsed
        .get("message")
        .or_else(|| parsed.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Answer {
        status,
        error_type,
        message,
        body,
    }
}

/// Call one tagging operation on `resource`, sent as a client sends a non-greedy label.
async fn call_tag_operation(
    router: &MultiServiceRouter,
    operation: &TagOperation,
    resource: &str,
) -> Answer {
    let uri = format!("{TAGS_URI}/{}{}", label(resource), operation.query);
    send(router, operation.method, &uri, (operation.body)()).await
}

/// The whole message a value outside `expression` is refused with.
fn pattern_refusal(value: &str, expression: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at 'resource' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {expression}"
    )
}

/// Every value outside the expression of the endpoint that claims it: (case, the value,
/// the expression its refusal must quote).
fn outside_the_claimed_expression() -> Vec<(&'static str, String, &'static str)> {
    vec![
        (
            "a label that is no ARN at all",
            "totally-not-an-arn".to_string(),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            "a bare function name, as a client that forgot the ARN sends",
            "tagging-probe".to_string(),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            "a bare layer name",
            "shared-layer".to_string(),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            "another service's ARN",
            format!("arn:aws:sqs:{REGION}:{ACCOUNT}:function:probe"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            "a resource type no alternative names",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:alias:blue"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            // `layer:([a-zA-Z0-9-_]+)` admits ONE segment of that class, so a dot in the
            // name and a version after it both fall outside it.
            "a layer name carrying a character outside its class",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:shared.layer"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            "a layer version ARN",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:shared-layer:1"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            // `csc-[a-z0-9]{17}`: sixteen characters is one short of it.
            "a code signing configuration id a character short",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:code-signing-config:csc-0123456789abcdef"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            "an event source mapping id that is no UUID",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:event-source-mapping:not-a-uuid"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            // `\d{12}`: an account field of any other length falls outside it.
            "an account field that is not twelve digits",
            format!("arn:aws:lambda:{REGION}:12345:function:probe"),
            CONTROL_PLANE_EXPRESSION,
        ),
        (
            // A MicroVM image ARN is the MicroVMs endpoint's own resource, so ITS
            // expression is the one the refusal quotes — `microvm-image:[a-zA-Z0-9-_]+`,
            // which a dot in the id falls outside.
            "a MicroVM image id carrying a character outside its class",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:microvm-image:image.1"),
            MICROVMS_EXPRESSION,
        ),
        (
            "a MicroVM image ARN with neither region nor account",
            "arn:aws:lambda:::microvm-image:image-2".to_string(),
            MICROVMS_EXPRESSION,
        ),
    ]
}

/// One ARN per alternative either expression names, every one of which the claiming
/// endpoint must admit — including both forms of the function alternative, both of the
/// control plane's two-type one, and the MicroVM image only the MicroVMs endpoint names.
fn inside_the_claimed_expression() -> Vec<(&'static str, String)> {
    let longest_provider = "p".repeat(64);
    vec![
        (
            "a function",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:probe-fn"),
        ),
        (
            "a function at a qualifier",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:probe-fn:7"),
        ),
        (
            "a layer",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:shared-layer"),
        ),
        (
            "a code signing configuration",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:code-signing-config:csc-0123456789abcdefg"),
        ),
        (
            "an event source mapping",
            format!(
                "arn:aws:lambda:{REGION}:{ACCOUNT}:event-source-mapping:\
                 12345678-1234-1234-1234-123456789012"
            ),
        ),
        (
            "a capacity provider",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:capacity-provider:fleet-1"),
        ),
        (
            "a capacity provider id at its published maximum",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:capacity-provider:{longest_provider}"),
        ),
        (
            "a network connector",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:network-connector:link-1"),
        ),
        (
            "a MicroVM image",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:microvm-image:image-1"),
        ),
    ]
}

#[test]
fn every_endpoints_expression_names_the_layer_alternative_among_its_resource_types() {
    // Read off the two expressions, so the wire halves below are checked against
    // expressions that really are the members' own form: unanchored, and naming a layer
    // between the function and the code-signing-configuration alternatives.
    for (endpoint, expression) in [
        ("the Lambda control plane", CONTROL_PLANE_EXPRESSION),
        ("Lambda MicroVMs", MICROVMS_EXPRESSION),
    ] {
        assert!(
            !expression.starts_with('^') && !expression.ends_with('$'),
            "case {endpoint:?}: the stated expression carries no anchors, got {expression:?}"
        );
        let layer = expression.find(LAYER_ALTERNATIVE);
        let function = expression.find("function:[a-zA-Z0-9-_]+");
        let code_signing = expression.find("code-signing-config:");
        assert!(
            layer.is_some_and(|layer| function.is_some_and(|function| function < layer)
                && code_signing.is_some_and(|code_signing| layer < code_signing)),
            "case {endpoint:?}: the expression must name {LAYER_ALTERNATIVE} between its \
             function and code-signing-configuration alternatives, got {expression:?}"
        );
    }
}

#[tokio::test]
async fn a_label_outside_the_claiming_endpoints_expression_is_refused_quoting_it() {
    let router = router_with_all_four_on(&Arc::new(engine::InMemoryEngine::new()));

    for (case, resource, expression) in outside_the_claimed_expression() {
        for operation in TAG_OPERATIONS {
            let answer = call_tag_operation(&router, operation, &resource).await;
            let case_name = format!("{case} on {}", operation.name);
            let expected = pattern_refusal(&resource, expression);
            assert_eq!(
                (
                    answer.status,
                    answer.error_type.as_str(),
                    answer.message.as_str()
                ),
                (400, VALIDATION_EXCEPTION, expected.as_str()),
                "case {case_name:?} ({resource}): expected HTTP 400 {VALIDATION_EXCEPTION} \
                 {expected:?}, got {} {} {}",
                answer.status,
                answer.error_type,
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn an_arn_of_every_type_the_claiming_endpoints_expression_names_reaches_a_handler() {
    let router = router_with_all_four_on(&Arc::new(engine::InMemoryEngine::new()));

    for (case, resource) in inside_the_claimed_expression() {
        for operation in TAG_OPERATIONS {
            let answer = call_tag_operation(&router, operation, &resource).await;
            let case_name = format!("{case} on {}", operation.name);
            // The boundary admitted it: whatever the claiming endpoint then answers out of
            // its own state, it is not a refusal of this member's form.
            assert_ne!(
                answer.error_type, VALIDATION_EXCEPTION,
                "case {case_name:?} ({resource}): the claiming endpoint's expression must \
                 admit this ARN, got {} {} {}",
                answer.status, answer.error_type, answer.body
            );
            assert!(
                !answer.message.contains("regular expression pattern"),
                "case {case_name:?} ({resource}): expected no pattern requirement, got {} {}",
                answer.status,
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn a_tag_write_on_the_shared_path_is_served_from_the_claiming_endpoints_state() {
    let router = router_with_all_four_on(&Arc::new(engine::InMemoryEngine::new()));
    let name = "shared-tagging-path-probe";

    let created = send(
        &router,
        "POST",
        "/2015-03-31/functions",
        json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": "index.handler",
            "Code": {"ZipFile": ZIP_FILE},
        }),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case \"CreateFunction\": expected HTTP 201 from the Lambda control plane, got {} {}",
        created.status, created.body
    );

    let resource = format!("arn:aws:lambda:{REGION}:{ACCOUNT}:function:{name}");
    let tagged = call_tag_operation(&router, &TAG_OPERATIONS[1], &resource).await;
    assert_eq!(
        tagged.status, 204,
        "case \"TagResource on the shared path\": expected the modelled HTTP 204, got {} {}",
        tagged.status, tagged.body
    );

    let listed = call_tag_operation(&router, &TAG_OPERATIONS[0], &resource).await;
    assert_eq!(
        listed.status, 200,
        "case \"ListTags after TagResource\": expected HTTP 200, got {} {}",
        listed.status, listed.body
    );
    let reported: Value = serde_json::from_str(&listed.body).unwrap_or(Value::Null);
    assert_eq!(
        reported["Tags"]["team"].as_str(),
        Some("platform"),
        "case \"ListTags after TagResource\": the tag written on the shared path must read \
         back, got {}",
        listed.body
    );
}
