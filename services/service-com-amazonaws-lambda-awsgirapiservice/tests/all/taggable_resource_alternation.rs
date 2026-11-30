// SPDX-License-Identifier: CC0-1.0

//! The `TaggableResource` alternation: that the expression a refusal QUOTES is the same
//! expression the boundary APPLIES, alternative for alternative.
//!
//! RULE: the `@pattern` on the `Resource` label of the three tag operations is both the
//! acceptance predicate for that label and the requirement a refusal states, so the two
//! cannot disagree: every Lambda resource ARN the alternation names reaches the handler and
//! is answered from state, and every value outside it is refused `400 ValidationException`
//! with AWS's constraint envelope quoting that same expression — the member's own, with the
//! `^`/`$` anchors a whole-value Smithy pattern wraps it in dropped and nothing else
//! changed.
//!
//! The alternation is the one AWS's own refusals quote, as the three tag operations' inputs
//! declare it (`smithy-model/local-additions.json`, see `smithy-model/LOCAL-ADDITIONS.md`):
//! a function, optionally qualified, a LAYER, a code-signing configuration, an event source
//! mapping, a capacity provider and a network connector. A layer is a taggable Lambda
//! resource like the rest of them, so an ARN naming one is inside the predicate and is
//! answered from state rather than refused for its form.
//!
//! The rows differ along what the rule generalises over: for the refused side, the FORM of
//! the inadmissible value (a bare resource name — a function name, as a client that forgot
//! the ARN sends — a value that is no ARN at all, another service's ARN, a resource type the
//! alternation does not name, and a near miss of each alternative that carries a bounded id);
//! for the admitted side, one ARN per alternative the expression names. Both sides are driven
//! through all three operations, so neither half is a property of one route.
//!
//! The whole-message table over the same member is `tests/all/tag_resource_arn_constraint.rs`;
//! what this suite adds is the agreement between the quoted expression and the predicate.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::function_lifecycle::{router_on, send, Answer, ACCOUNT, REGION};

/// Where the three tag operations are bound (`smithy_query(query="operation",
/// operation="ListTags")`: `GET /2017-03-31/tags/{Resource}`; `TagResource` and
/// `UntagResource` bind the same URI with `POST` and `DELETE`).
const TAGS_URI: &str = "/2017-03-31/tags";

/// The `Resource` requirement as AWS states it: the member's own pattern, as the three tag
/// operations' inputs declare it (`smithy-model/local-additions.json`), with the anchors
/// the whole-value expression is wrapped in dropped, and nothing else changed.
const RESOURCE_EXPRESSION: &str = r"arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:(function:[a-zA-Z0-9-_]+(:(\$LATEST|[a-zA-Z0-9-_]+))?|layer:([a-zA-Z0-9-_]+)|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})";

/// The error code the JSON protocols answer a constraint refusal with.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// One of the three operations bound to that URI: the wire name, the method, the query
/// string its own required members need, and its body.
struct TagOperation {
    name: &'static str,
    method: &'static str,
    query: &'static str,
    body: fn() -> Value,
}

/// `TagResource` carries the tags to add, `UntagResource` the keys to remove as its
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
        query: "?tagKeys=env",
        body: no_body,
    },
];

fn tag_body() -> Value {
    json!({ "Tags": { "env": "prod" } })
}

fn no_body() -> Value {
    Value::Null
}

/// Call one tag operation on `resource`.
async fn call_tag_operation(
    router: &smithy_server_runtime::MultiServiceRouter,
    operation: &TagOperation,
    resource: &str,
) -> Answer {
    let body = (operation.body)();
    let payload = if body.is_null() {
        Vec::new()
    } else {
        serde_json::to_vec(&body).expect("the test request body must serialize")
    };
    let uri = format!("{TAGS_URI}/{resource}{}", operation.query);
    send(
        router,
        operation.method,
        &uri,
        "application/json",
        payload,
        &[],
    )
    .await
}

/// The whole message AWS builds for one refused value.
fn pattern_refusal(value: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at 'resource' failed to satisfy \
         constraint: Member must satisfy regular expression pattern: {RESOURCE_EXPRESSION}"
    )
}

/// The error message member, however the envelope spells it.
fn message(answer: &Answer) -> String {
    answer
        .string("message")
        .or_else(|| answer.string("Message"))
        .unwrap_or_else(|| String::from_utf8_lossy(&answer.body).to_string())
}

/// Every value outside the alternation, and why it falls outside: a bare resource name, a
/// value that is no ARN, another service's ARN, a resource type the alternation does not
/// name, and a near miss of each alternative that carries a bounded id.
fn outside_the_alternation() -> Vec<(&'static str, String)> {
    vec![
        ("a bare function name", "sim2real-bare-function".to_string()),
        ("a bare layer name", "my-layer".to_string()),
        ("no ARN at all", "totally-not-an-arn".to_string()),
        (
            "another service's ARN",
            format!("arn:aws:sqs:{REGION}:{ACCOUNT}:function:probe"),
        ),
        (
            "a resource type the alternation does not name",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:alias:blue"),
        ),
        (
            // `layer:([a-zA-Z0-9-_]+)` admits one segment of that class, so a dot in the
            // name and a version after it are both outside it.
            "a layer name carrying a character outside its class",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:my.layer"),
        ),
        (
            "a layer version ARN",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:my-layer:1"),
        ),
        (
            "an empty layer name",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:"),
        ),
        (
            // `csc-[a-z0-9]{17}` — sixteen characters is one short of it.
            "a code signing configuration id a character short",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:code-signing-config:csc-0123456789abcdef"),
        ),
        (
            "an event source mapping id that is no UUID",
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:event-source-mapping:not-a-uuid"),
        ),
    ]
}

/// One ARN per alternative the expression names, every one of which the boundary must
/// admit — including both forms of the function alternative and both of the two-type one.
fn inside_the_alternation() -> Vec<(&'static str, String)> {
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
            format!("arn:aws:lambda:{REGION}:{ACCOUNT}:layer:my-layer"),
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
    ]
}

#[tokio::test]
async fn the_quoted_expression_carries_every_alternative_the_member_declares() {
    // Read off the expression itself, so the two halves of the rule below are checked
    // against an expression that really is the member's own form: unanchored, and naming
    // every alternative AWS's refusals quote.
    assert!(
        !RESOURCE_EXPRESSION.starts_with('^') && !RESOURCE_EXPRESSION.ends_with('$'),
        "the stated expression carries no anchors, got {RESOURCE_EXPRESSION:?}"
    );
    for alternative in [
        "function:",
        "layer:",
        "code-signing-config:",
        "event-source-mapping:",
        "capacity-provider",
        "network-connector",
    ] {
        assert!(
            RESOURCE_EXPRESSION.contains(alternative),
            "case {alternative:?}: the quoted expression must name every taggable resource \
             type, got {RESOURCE_EXPRESSION:?}"
        );
    }

    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (case, resource) in outside_the_alternation() {
        for operation in TAG_OPERATIONS {
            let answer = call_tag_operation(&router, operation, &resource).await;
            let case_name = format!("{case} on {}", operation.name);
            let expected = pattern_refusal(&resource);
            assert_eq!(
                (answer.status, answer.error_code(), message(&answer)),
                (400, VALIDATION_EXCEPTION.to_string(), expected.clone()),
                "case {case_name:?} ({resource}): expected {expected:?}, got {} {}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
        }
    }
}

#[tokio::test]
async fn every_alternative_the_quoted_expression_names_reaches_the_handler() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    for (case, resource) in inside_the_alternation() {
        for operation in TAG_OPERATIONS {
            let answer = call_tag_operation(&router, operation, &resource).await;
            let case_name = format!("{case} on {}", operation.name);
            // The boundary admitted it: whatever the operation then answers out of state,
            // it is not a constraint refusal about this member's pattern.
            assert_ne!(
                answer.error_code(),
                VALIDATION_EXCEPTION,
                "case {case_name:?} ({resource}): the pattern must admit this ARN, got {} {}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            assert!(
                !message(&answer).contains("regular expression pattern"),
                "case {case_name:?} ({resource}): expected no pattern requirement, got {}",
                String::from_utf8_lossy(&answer.body)
            );
        }

        // `ListTags` is the implemented read: this account holds none of these resources,
        // so each one is the modelled not-found rather than a refusal of its form.
        let answer = call_tag_operation(&router, &TAG_OPERATIONS[0], &resource).await;
        if case == "a function at a qualifier" {
            // The one exception the member's own documentation states: "Lambda does not
            // support adding tags to function aliases or versions", so a qualified
            // function ARN names no tag set at all.
            assert_eq!(
                (answer.status, answer.error_code()),
                (400, "InvalidParameterValueException".to_string()),
                "case {case:?}: a qualified function names no tag set, got {} {}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            continue;
        }
        assert_eq!(
            (answer.status, answer.error_code()),
            (404, "ResourceNotFoundException".to_string()),
            "case {case:?}: a resource this account does not hold is the modelled not-found, \
             got {} {}",
            answer.status,
            String::from_utf8_lossy(&answer.body)
        );
    }
}
