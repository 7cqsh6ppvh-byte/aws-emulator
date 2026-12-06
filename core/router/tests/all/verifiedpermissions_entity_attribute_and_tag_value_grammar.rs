// SPDX-License-Identifier: CC0-1.0

//! Verified Permissions grades an entity's `attributes` and its Cedar `tags` by ONE value
//! grammar.
//!
//! The rule under test: **an entity's attribute values and its Cedar tag values are the
//! same Cedar value grammar, so one submitted value is converted and bounded identically
//! whichever of the two members carries it** — `AttributeValue` and `CedarTagValue` declare
//! the same ten arms over the same targets with the same constraints
//! (`smithy_query(query="shape", shape="AttributeValue,CedarTagValue")`), so the value a
//! policy sees, and the refusal an out-of-bounds value earns, cannot depend on which member
//! it arrived in.
//!
//! Every row below is therefore submitted TWICE — once as the resource entity's
//! `attributes`, once as its Cedar `tags` — over both the single-request and the batch
//! authorization operation, and the four answers are compared with each other as well as
//! with the expectation. An arm, an escape or a bound that held on one member and not on
//! the other fails here.
//!
//! What a row proves is that the value REACHED Cedar as the value it denotes and not as a
//! record that looks like one: the policy compares it to a Cedar literal of its own type
//! (`ip(...)`, `decimal(...)`, `datetime(...)`, `duration(...)`, an entity uid, a set, a
//! record), the matching value must be permitted with no evaluation error, and a DIFFERENT
//! value of the same arm must be denied — so no answer here can come from the value being
//! ignored.
//!
//! The suite sits with the cross-service tests because the owning crate's integration-test
//! target is still rooted at a hand-written `tests/all.rs` which declares every suite and
//! which a fix may neither edit nor add to; the router's target declares its suites from the
//! directory itself, so a new suite is a new file here. Everything it exercises is Verified
//! Permissions' own, over the same assembled router the emulator binary serves.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request here is signed for.
const REGION: &str = "us-east-1";

/// The entity type of the resource every request asks about, and its id. The entity list
/// describes this entity, so the value under test is the one the policy reads.
const RESOURCE_TYPE: &str = "App::Photo";
const RESOURCE_ID: &str = "p0";

/// The attribute (and tag) name the value under test is carried under.
const VALUE_KEY: &str = "v";

/// How a policy reads a value that arrived as an entity's `attributes`.
const ATTRIBUTE_READ: &str = "resource.v";

/// How a policy reads the same value when it arrived as an entity's Cedar `tags`: Cedar
/// reads a tag through `getTag` rather than as an attribute, which is what makes the two
/// stores below differ at all.
const TAG_READ: &str = "resource.getTag(\"v\")";

/// The two members of an entity item that carry a value of this grammar, each with how a
/// policy reads a value that arrived in it.
const MEMBERS: [(&str, &str); 2] = [("attributes", ATTRIBUTE_READ), ("tags", TAG_READ)];

/// `MAX_VALUE_DEPTH` in the service crate's `src/state/cedar.rs`: how deep one attribute or
/// tag value may nest.
const MAX_VALUE_DEPTH: usize = 32;

/// `MAX_COLLECTION_LEN` in the service crate's `src/state/cedar.rs`: the most elements one
/// collection inside an authorization request's payload may carry.
const MAX_COLLECTION_LEN: usize = 1_000;

/// The emulator serving Verified Permissions, over its own engine.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_verifiedpermissions_verifiedpermissions::EmulatedService::new(engine),
    );
    router
}

/// Call one Verified Permissions operation over its awsJson1_0 wire and return
/// `(http status, parsed body)`. The signature is never checked: request authentication is
/// off.
async fn avp(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("verifiedpermissions.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("VerifiedPermissions.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIAEXAMPLE/20260101/{REGION}/verifiedpermissions/aws4_request, \
                 SignedHeaders=host;x-amz-target, Signature=0"
            ),
        )
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("a test request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, required to succeed.
async fn avp_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, parsed) = avp(router, operation, body).await;
    assert_eq!(status, 200, "{operation} failed: {parsed}");
    parsed
}

/// The error code an awsJson1_0 fault carries in `__type`, without its namespace.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit(['#', ':'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `(path, message)` pairs a fault's `fieldList` carries, in wire order.
fn field_list(body: &Value) -> Vec<(String, String)> {
    body.get("fieldList")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|field| {
            (
                field["path"].as_str().unwrap_or_default().to_string(),
                field["message"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// A policy store with validation `OFF` holding one permit: the value under test, read
/// through `read`, equals the Cedar literal `expected`.
async fn store_permitting(router: &MultiServiceRouter, read: &str, expected: &str) -> String {
    let created = avp_ok(
        router,
        "CreatePolicyStore",
        &json!({ "validationSettings": { "mode": "OFF" } }),
    )
    .await;
    let store = created["policyStoreId"]
        .as_str()
        .expect("a minted policyStoreId")
        .to_string();
    let statement = format!("permit(principal, action, resource) when {{ {read} == {expected} }};");
    avp_ok(
        router,
        "CreatePolicy",
        &json!({
            "policyStoreId": store,
            "definition": { "static": { "statement": statement } },
        }),
    )
    .await;
    store
}

/// The entity list of one request: the resource entity, describing the value under test in
/// `member` (`attributes` or `tags`).
fn entities_carrying(member: &str, value: &Value) -> Value {
    json!({ "entityList": [{
        "identifier": { "entityType": RESOURCE_TYPE, "entityId": RESOURCE_ID },
        member: { VALUE_KEY: value },
    }] })
}

/// The two authorization operations that read a caller-supplied `entities` member without a
/// token, each as `(operation, body)` for one store and one entity list.
fn bodies(store: &str, entities: &Value) -> Vec<(&'static str, Value)> {
    let principal = json!({ "entityType": "App::User", "entityId": "alice" });
    let action = json!({ "actionType": "App::Action", "actionId": "view" });
    let resource = json!({ "entityType": RESOURCE_TYPE, "entityId": RESOURCE_ID });
    vec![
        (
            "IsAuthorized",
            json!({
                "policyStoreId": store,
                "principal": principal,
                "action": action,
                "resource": resource,
                "entities": entities,
            }),
        ),
        (
            "BatchIsAuthorized",
            json!({
                "policyStoreId": store,
                "requests": [{
                    "principal": principal,
                    "action": action,
                    "resource": resource,
                }],
                "entities": entities,
            }),
        ),
    ]
}

/// The decision one answer carries, whichever of the two operations answered: a batch
/// answers one result per request it carried.
fn answered_decision(operation: &str, answered: &Value) -> String {
    let decision = match operation {
        "BatchIsAuthorized" => &answered["results"][0]["decision"],
        _ => &answered["decision"],
    };
    decision
        .as_str()
        .unwrap_or_else(|| panic!("{operation} answered no decision: {answered}"))
        .to_string()
}

/// The evaluation errors one answer reports, whichever operation answered.
fn answered_errors(operation: &str, answered: &Value) -> Vec<Value> {
    let errors = match operation {
        "BatchIsAuthorized" => &answered["results"][0]["errors"],
        _ => &answered["errors"],
    };
    errors.as_array().cloned().unwrap_or_default()
}

/// One row of the grammar: a value of one arm, a DIFFERENT value of the same arm, and the
/// Cedar literal the permit compares either of them to.
struct Row {
    /// Which arm of the value grammar the row is about, named in every assertion.
    name: &'static str,
    /// The value that must be permitted.
    value: Value,
    /// Another value of the same arm, which must be denied.
    other: Value,
    /// The Cedar expression the permit compares the value to.
    expected: &'static str,
}

/// Every arm of the value grammar both unions declare
/// (`smithy_query(query="shape", shape="AttributeValue,CedarTagValue")` lists
/// `boolean`, `entityIdentifier`, `long`, `string`, `set`, `record`, `ipaddr`, `decimal`,
/// `datetime` and `duration` on each), plus one nested composition of them, with the Cedar
/// literal each value denotes.
fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "a boolean",
            value: json!({ "boolean": true }),
            other: json!({ "boolean": false }),
            expected: "true",
        },
        Row {
            name: "a long",
            value: json!({ "long": 42 }),
            other: json!({ "long": -7 }),
            expected: "42",
        },
        Row {
            name: "a string",
            value: json!({ "string": "public" }),
            other: json!({ "string": "private" }),
            expected: "\"public\"",
        },
        Row {
            name: "a set",
            value: json!({ "set": [{ "long": 1 }, { "long": 2 }] }),
            other: json!({ "set": [{ "long": 1 }, { "long": 3 }] }),
            expected: "[1, 2]",
        },
        Row {
            name: "a record",
            value: json!({ "record": { "k": { "string": "v" } } }),
            other: json!({ "record": { "k": { "string": "w" } } }),
            expected: "{ k: \"v\" }",
        },
        Row {
            name: "an entity reference",
            value: json!({ "entityIdentifier": { "entityType": "App::User", "entityId": "alice" } }),
            other: json!({ "entityIdentifier": { "entityType": "App::User", "entityId": "bob" } }),
            expected: "App::User::\"alice\"",
        },
        Row {
            name: "an IP address",
            value: json!({ "ipaddr": "10.0.1.5" }),
            other: json!({ "ipaddr": "10.0.1.6" }),
            expected: "ip(\"10.0.1.5\")",
        },
        Row {
            name: "a decimal",
            value: json!({ "decimal": "1.5" }),
            other: json!({ "decimal": "2.5" }),
            expected: "decimal(\"1.5\")",
        },
        Row {
            name: "a datetime",
            value: json!({ "datetime": "2024-01-01T00:00:00Z" }),
            other: json!({ "datetime": "2025-06-01T00:00:00Z" }),
            expected: "datetime(\"2024-01-01T00:00:00Z\")",
        },
        Row {
            name: "a duration",
            value: json!({ "duration": "1h30m" }),
            other: json!({ "duration": "2h" }),
            expected: "duration(\"1h30m\")",
        },
        Row {
            name: "an extension value inside a record inside a set",
            value: json!({ "set": [{ "record": { "addr": { "ipaddr": "10.0.1.5" } } }] }),
            other: json!({ "set": [{ "record": { "addr": { "ipaddr": "10.0.1.6" } } }] }),
            expected: "[{ addr: ip(\"10.0.1.5\") }]",
        },
    ]
}

/// One answer, named by where it came from: the member the value was submitted in and the
/// operation that answered.
#[derive(Debug)]
struct Answer {
    /// `attributes` or `tags`.
    member: &'static str,
    /// The operation that was called.
    operation: &'static str,
    /// What it answered — a decision, or a refusal's reason.
    answered: String,
}

/// RULE: one submitted value denotes the same Cedar value whichever of an entity item's two
/// value-carrying members it arrived in — so every arm of the grammar, and every escape an
/// arm needs, decides an authorization request the same way through `attributes` and
/// through Cedar `tags`, on both operations that read a caller-supplied entity list.
#[tokio::test]
async fn one_value_grammar_decides_an_entitys_attributes_and_its_cedar_tags() {
    let router = build_router();

    for row in rows() {
        let name = row.name;
        let mut stores: Vec<String> = Vec::new();
        for (_, read) in MEMBERS {
            stores.push(store_permitting(&router, read, row.expected).await);
        }
        for (value, expected) in [(&row.value, "ALLOW"), (&row.other, "DENY")] {
            let mut answers: Vec<Answer> = Vec::new();
            for ((member, _), store) in MEMBERS.into_iter().zip(&stores) {
                let entities = entities_carrying(member, value);
                for (operation, body) in bodies(store, &entities) {
                    let answered = avp_ok(&router, operation, &body).await;
                    let errors = answered_errors(operation, &answered);
                    assert!(
                        errors.is_empty(),
                        "case {name:?} as an entity's {member} on {operation} with {value}: \
                         expected the value to evaluate without error, got {errors:?}"
                    );
                    answers.push(Answer {
                        member,
                        operation,
                        answered: answered_decision(operation, &answered),
                    });
                }
            }
            for answer in &answers {
                assert_eq!(
                    answer.answered, expected,
                    "case {name:?} as an entity's {} on {} with {value}: expected \
                     {expected}, got {:?}",
                    answer.member, answer.operation, answer.answered
                );
            }
            // The members are compared with EACH OTHER too: one grammar is one answer,
            // whichever member carried the value and whichever operation read it.
            assert!(
                answers
                    .iter()
                    .all(|answer| answer.answered == answers[0].answered),
                "case {name:?} with {value}: the two members answered differently - \
                 {answers:?}"
            );
        }
    }
}

/// A value nesting `levels` Cedar records deep, in the arm spelling both unions share.
fn nested_value(levels: usize) -> Value {
    let mut value = json!({ "string": "x" });
    for _ in 0..levels {
        value = json!({ "record": { "k": value } });
    }
    value
}

/// A set of `len` long values.
fn set_of(len: usize) -> Value {
    json!({ "set": (0..len).map(|n| json!({ "long": n })).collect::<Vec<Value>>() })
}

/// RULE (the refusing side of the same rule): a value past a bound of the grammar is refused
/// identically whichever member carried it — the same status, the same error code and the
/// same reason — with the pointer naming the member that carried it, so the client is
/// pointed at the part of the body it really sent.
#[tokio::test]
async fn a_value_past_a_bound_is_refused_the_same_on_either_member() {
    let router = build_router();
    let store = store_permitting(&router, ATTRIBUTE_READ, "\"public\"").await;

    let cases: Vec<(&str, Value, String)> = vec![
        (
            "a value nested past the depth bound",
            nested_value(MAX_VALUE_DEPTH + 2),
            format!("the value nests more than {MAX_VALUE_DEPTH} levels deep"),
        ),
        (
            "a set one element past the length bound",
            set_of(MAX_COLLECTION_LEN + 1),
            format!(
                "it carries {} elements, more than the {MAX_COLLECTION_LEN} allowed",
                MAX_COLLECTION_LEN + 1
            ),
        ),
    ];

    for (name, value, reason) in cases {
        let mut refusals: Vec<Answer> = Vec::new();
        for (member, _) in MEMBERS {
            for (operation, body) in bodies(&store, &entities_carrying(member, &value)) {
                let (status, answered) = avp(&router, operation, &body).await;
                assert_eq!(
                    status, 400,
                    "case {name:?} as an entity's {member} on {operation}: expected HTTP 400, \
                     got {status} ({answered})"
                );
                assert_eq!(
                    error_code(&answered),
                    "ValidationException",
                    "case {name:?} as an entity's {member} on {operation}: expected the \
                     ValidationException code, got {answered}"
                );
                let fields = field_list(&answered);
                assert_eq!(
                    fields.len(),
                    1,
                    "case {name:?} as an entity's {member} on {operation}: expected one \
                     fieldList entry, got {fields:?}"
                );
                let (path, message) = fields[0].clone();
                assert_eq!(
                    path,
                    format!("/entities/entityList/0/{member}"),
                    "case {name:?} as an entity's {member} on {operation}: expected the \
                     pointer to name the member that carried the value, got {path:?}"
                );
                assert!(
                    body.pointer(&path).is_some(),
                    "case {name:?} as an entity's {member} on {operation}: the reported path \
                     {path:?} does not resolve against the request body that was sent"
                );
                assert!(
                    message.contains(&reason),
                    "case {name:?} as an entity's {member} on {operation}: expected the reason \
                     to state {reason:?}, got {message:?}"
                );
                refusals.push(Answer {
                    member,
                    operation,
                    answered: message,
                });
            }
        }
        // Everything but the pointer's member is one rule's one answer, so the refusals are
        // compared with each other as well.
        assert!(
            refusals
                .iter()
                .all(|refusal| refusal.answered == refusals[0].answered),
            "case {name:?}: the members were refused with different reasons - {refusals:?}"
        );
    }
}
