// SPDX-License-Identifier: CC0-1.0

//! Where this service applies the published FORM of a resource NAME: to the calls that
//! CREATE a resource under one, and not to the calls that LOOK ONE UP.
//!
//! RULE under test: **`NamespaceName` and `WorkgroupName` are `@pattern("^[a-z0-9-]+$")`
//! `@length(3..64)`, and a value outside that PATTERN is refused as invalid input by the
//! calls that create a resource under the name — naming the member and quoting the
//! constraint un-anchored — while a call that looks a resource up by that name (the read,
//! the update and the delete addressed by it) answers the modelled
//! `ResourceNotFoundException` the name resolves to, worded from the name the request asked
//! for, exactly as it answers a well-formed name it holds nothing under. Every other
//! refusal of that same member — a value outside its LENGTH bounds, the required member
//! absent — keeps the constraint refusal whichever call raised it.**
//!
//! The rows differ along what the rule generalises over: the CALL (three per resource, a
//! read, an update and a delete, plus the two creates), the RESOURCE the name addresses (a
//! namespace and the workgroup that serves one), the form of the refused name (upper-case
//! characters, an underscore, a dot, a space, a character outside the alphabet altogether),
//! and the constraint class broken (the pattern, each length bound, absence, and the
//! pattern together with a length bound).
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: RedshiftServerless.<Operation>` and an awsJson1_1 body — so the boundary
//! validator, the protocol codec and the handler all take part, exactly as they do for an
//! SDK client.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header scoped to this service: it is what routes the request
/// here. Signatures are not verified in these tests (authentication is off).
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTEST/20260101/us-east-1/redshift-serverless/aws4_request, \
     SignedHeaders=host, Signature=deadbeef";

/// The status this service answers a resource-NAME refusal with, and the status the
/// boundary validator answers a constraint refusal with — the same 400, which is why every
/// row below is judged on the error CODE and the message beside it.
const REFUSAL_STATUS: u16 = 400;

/// The modelled error a name that resolves to nothing takes, and the one a value outside a
/// declared constraint takes.
const NOT_FOUND: &str = "ResourceNotFoundException";
const VALIDATION: &str = "ValidationException";

/// The constraint clause the boundary validator states for a value outside its member's
/// `@pattern`, with the expression un-anchored as this service states it.
const PATTERN_CLAUSE: &str = "Member must satisfy regular expression pattern: [a-z0-9-]+";

/// One emulator with an empty store, carrying this service and the owner of secrets beside
/// it the way the assembled emulator mounts them (a namespace whose admin password this
/// service manages holds those credentials in a secret of that service).
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_redshiftserverless_redshiftserverless::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(engine),
    );
    router
}

/// Call `operation` with `body`; answer its HTTP status and parsed JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("RedshiftServerless.{operation}"))
        .header("authorization", AUTHORIZATION)
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// The error shape name out of an awsJson error envelope, with any namespace prefix
/// dropped.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("")
        .split('#')
        .next_back()
        .unwrap_or("")
        .to_string()
}

/// The `message` of an error envelope.
fn error_message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// How this service words a namespace name it holds nothing under, and a workgroup name it
/// holds nothing under. Restated here from the recorded refusals so the suite pins the
/// wording rather than reading it back out of the crate it is testing.
fn namespace_not_found(name: &str) -> String {
    format!("Serverless namespace {name} not found.")
}

fn workgroup_not_found(name: &str) -> String {
    format!("Serverless workgroup {name} not found.")
}

/// The names outside the published alphabet every row is driven with: one form of refused
/// value per entry, all of them inside the member's length bounds so that the FORM is the
/// only thing broken.
const OUTSIDE_THE_FORM: &[(&str, &str)] = &[
    ("upper-case characters", "retail-BAD-analytics"),
    ("an underscore", "retail_analytics"),
    ("a dot", "retail.analytics"),
    ("a space", "retail analytics"),
    ("a character outside the alphabet", "retail+analytics"),
];

/// A well-formed name no resource is held under, which is the answer every row above is
/// held to.
const ABSENT_BUT_WELL_FORMED: &str = "retail-analytics-absent";

/// One call that looks a resource up by name: the operation, the member its name travels
/// in, the other members the request carries, and how this service words a miss.
struct Lookup {
    operation: &'static str,
    member: &'static str,
    extra: fn() -> Value,
    worded: fn(&str) -> String,
}

/// No member beside the name.
fn nothing_else() -> Value {
    json!({})
}

/// What an update carries beside the name: one member it may change, so the request is a
/// real update rather than a no-op.
fn an_updated_namespace_member() -> Value {
    json!({ "logExports": ["userlog"] })
}

fn an_updated_workgroup_member() -> Value {
    json!({ "baseCapacity": 64 })
}

/// The six calls this service answers by LOOKING a resource UP under the name it was given.
fn lookups() -> Vec<Lookup> {
    vec![
        Lookup {
            operation: "GetNamespace",
            member: "namespaceName",
            extra: nothing_else,
            worded: namespace_not_found,
        },
        Lookup {
            operation: "UpdateNamespace",
            member: "namespaceName",
            extra: an_updated_namespace_member,
            worded: namespace_not_found,
        },
        Lookup {
            operation: "DeleteNamespace",
            member: "namespaceName",
            extra: nothing_else,
            worded: namespace_not_found,
        },
        Lookup {
            operation: "GetWorkgroup",
            member: "workgroupName",
            extra: nothing_else,
            worded: workgroup_not_found,
        },
        Lookup {
            operation: "UpdateWorkgroup",
            member: "workgroupName",
            extra: an_updated_workgroup_member,
            worded: workgroup_not_found,
        },
        Lookup {
            operation: "DeleteWorkgroup",
            member: "workgroupName",
            extra: nothing_else,
            worded: workgroup_not_found,
        },
    ]
}

/// The request one lookup makes for `name`: its name member, plus whatever else that call
/// carries.
fn request_for(lookup: &Lookup, name: &str) -> Value {
    let mut body = (lookup.extra)();
    body[lookup.member] = Value::String(name.to_string());
    body
}

/// A call that looks a resource up by name answers the modelled not-found for a name
/// outside the form its member publishes, worded from the name the request asked for —
/// the same answer it gives a well-formed name it holds nothing under.
#[tokio::test]
async fn a_lookup_under_a_name_outside_its_published_form_answers_the_miss() {
    let router = emulator();
    for lookup in lookups() {
        let operation = lookup.operation;
        // The answer the same call gives a well-formed name nothing is held under, which is
        // what a name outside the published form is held to.
        let (status, body) = call(
            &router,
            operation,
            request_for(&lookup, ABSENT_BUT_WELL_FORMED),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str(), error_message(&body)),
            (
                REFUSAL_STATUS,
                NOT_FOUND,
                (lookup.worded)(ABSENT_BUT_WELL_FORMED)
            ),
            "case {operation:?} on a well-formed absent name: got {status} with {body}"
        );
        for (case, name) in OUTSIDE_THE_FORM {
            let (status, body) = call(&router, operation, request_for(&lookup, name)).await;
            assert_eq!(
                (status, error_code(&body).as_str(), error_message(&body)),
                (REFUSAL_STATUS, NOT_FOUND, (lookup.worded)(name)),
                "case {operation:?} on a name carrying {case}: expected the lookup's own \
                 miss, got {status} with {body}"
            );
        }
    }
}

/// One call that CREATES a resource under the name it was given: the operation, the member
/// that name travels in, and the rest of the request it carries.
type Create = (&'static str, &'static str, fn() -> Value);

/// The other half of the rule: a call that CREATES a resource under the name refuses the
/// same names as invalid input, naming the member and quoting the constraint.
#[tokio::test]
async fn a_create_refuses_a_name_outside_its_published_form() {
    let router = emulator();
    // `CreateWorkgroup` names the namespace it serves, which is well formed in every row so
    // that the judged name is the one under test.
    let creates: &[Create] = &[
        ("CreateNamespace", "namespaceName", nothing_else),
        ("CreateWorkgroup", "workgroupName", || {
            json!({ "namespaceName": "retail-analytics" })
        }),
    ];
    for (operation, member, extra) in creates {
        for (case, name) in OUTSIDE_THE_FORM {
            let mut body = extra();
            body[*member] = Value::String((*name).to_string());
            let (status, answered) = call(&router, operation, body).await;
            let message = error_message(&answered);
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (REFUSAL_STATUS, VALIDATION),
                "case {operation:?} on a name carrying {case}: expected the constraint \
                 refusal, got {status} with {answered}"
            );
            assert!(
                message.contains(PATTERN_CLAUSE),
                "case {operation:?} on a name carrying {case}: expected the clause \
                 {PATTERN_CLAUSE:?}, got {message:?}"
            );
            assert!(
                message.contains(&format!("Value '{name}' at '{member}'")),
                "case {operation:?} on a name carrying {case}: expected the member and the \
                 value to be named, got {message:?}"
            );
        }
    }
}

/// Every OTHER refusal of the same member keeps the constraint refusal, whichever call
/// raised it: a value outside its length bounds, the required member absent, and a value
/// outside its length bounds AND its form at once — none of which leaves a name a lookup
/// could be given.
#[tokio::test]
async fn another_refusal_of_the_same_member_keeps_the_constraint_wording() {
    let router = emulator();
    // (case, the name stated, the clause the refusal must carry) — the bounds are the
    // member's published `@length(3..64)`, probed one character short of the floor and one
    // past the ceiling.
    let rows: &[(&str, Option<String>, &str)] = &[
        (
            "one character short of the published floor",
            Some("ab".to_string()),
            "Member must have length greater than or equal to 3",
        ),
        (
            "one character past the published ceiling",
            Some("a".repeat(65)),
            "Member must have length less than or equal to 64",
        ),
        (
            "a name both under the floor and outside the form",
            Some("AB".to_string()),
            "Member must have length greater than or equal to 3",
        ),
        ("the required name absent", None, "Member must not be null"),
    ];
    for lookup in lookups() {
        let operation = lookup.operation;
        for (case, name, clause) in rows {
            let body = match name {
                Some(name) => request_for(&lookup, name),
                None => (lookup.extra)(),
            };
            let (status, answered) = call(&router, operation, body).await;
            let message = error_message(&answered);
            assert_eq!(
                (status, error_code(&answered).as_str()),
                (REFUSAL_STATUS, VALIDATION),
                "case {operation:?} with {case}: expected the constraint refusal, got \
                 {status} with {answered}"
            );
            assert!(
                message.contains(clause),
                "case {operation:?} with {case}: expected the clause {clause:?}, got \
                 {message:?}"
            );
        }
    }
}

/// A name every condition admits is served by the handler behind the rule: the resource is
/// created, read back, updated and deleted under it, and the read then reports the miss.
#[tokio::test]
async fn a_well_formed_name_is_still_served_by_the_handler() {
    let router = emulator();
    let namespace = "retail-analytics";
    let workgroup = "retail-compute";

    let (status, body) = call(
        &router,
        "CreateNamespace",
        json!({ "namespaceName": namespace, "dbName": "analytics" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateNamespace: expected 200, got {status} with {body}"
    );

    let (status, body) = call(
        &router,
        "CreateWorkgroup",
        json!({ "workgroupName": workgroup, "namespaceName": namespace }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateWorkgroup: expected 200, got {status} with {body}"
    );

    // Each lookup of each resource, under the name it was created with.
    let served: &[(&str, Value)] = &[
        ("GetNamespace", json!({ "namespaceName": namespace })),
        (
            "UpdateNamespace",
            json!({ "namespaceName": namespace, "logExports": ["userlog"] }),
        ),
        ("GetWorkgroup", json!({ "workgroupName": workgroup })),
        (
            "UpdateWorkgroup",
            json!({ "workgroupName": workgroup, "baseCapacity": 64 }),
        ),
        ("DeleteWorkgroup", json!({ "workgroupName": workgroup })),
        ("DeleteNamespace", json!({ "namespaceName": namespace })),
    ];
    for (operation, request) in served {
        let (status, body) = call(&router, operation, request.clone()).await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected the handler to serve the call, got {status} with \
             {body}"
        );
    }

    // ...and once the resources are gone, the same reads report the miss from the store.
    let (status, body) = call(&router, "GetNamespace", json!({ "namespaceName": namespace })).await;
    assert_eq!(
        (status, error_code(&body).as_str(), error_message(&body)),
        (REFUSAL_STATUS, NOT_FOUND, namespace_not_found(namespace)),
        "case \"GetNamespace after the delete\": got {status} with {body}"
    );
    let (status, body) = call(&router, "GetWorkgroup", json!({ "workgroupName": workgroup })).await;
    assert_eq!(
        (status, error_code(&body).as_str(), error_message(&body)),
        (REFUSAL_STATUS, NOT_FOUND, workgroup_not_found(workgroup)),
        "case \"GetWorkgroup after the delete\": got {status} with {body}"
    );
}
