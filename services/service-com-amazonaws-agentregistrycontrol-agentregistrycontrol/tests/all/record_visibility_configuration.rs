// SPDX-License-Identifier: CC0-1.0

//! A registry's record visibility configuration, driven over HTTP through the real router so
//! every assertion reads the bytes a client would.
//!
//! The rule under test: the configuration a registry holds is addressed by a REVISION. A
//! read reports the configuration in force together with its revision and any change that
//! has not taken effect yet (`smithy_query(query="shape",
//! shape="RecordVisibilityConfigurationState")`), a change may name that revision as a
//! precondition — "pass it as `revision` in a `put` or `delete` to apply the change only if
//! the configuration hasn't changed since you read it", with `NO_CONFIG` standing for a
//! registry that holds none — and a precondition that does not hold refuses the whole
//! request with the modelled `ConflictException` (errorKind client, httpError 409). A change
//! omitting the revision is applied unconditionally; `NO_CONFIG` on a delete "fails with a
//! `ValidationException`" (httpError 400); and the configuration itself is "a stringified
//! JSON object" (`smithy_query(query="shape",
//! shape="RecordVisibilityConfigurationDocument")`), so a document that is not one is
//! refused as well.
//!
//! Each test asserts the rule over a TABLE whose rows differ along what it generalises over:
//! the shape and size of the configuration document, which revision a change names (the one
//! in force, a stale one, `NO_CONFIG`, none at all), which member of the change union the
//! request carries, and whether the registry holds a configuration to begin with.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region in the test's SigV4 credential scope.
const REGION: &str = "us-west-2";

/// A signed-looking request, so the router resolves this service's signing name
/// (`agent-registry`). The signature itself is never checked: the test router runs with
/// authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTAGENTREGISTRY/20260101/us-west-2/agent-registry/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

/// How long a wait for a transition the clock owes may take before the test gives up.
/// Generous on purpose: the test waits for the CONDITION, so a loaded or slow host only
/// polls more times.
const TRANSITION_DEADLINE: Duration = Duration::from_secs(30);

/// How long the poll loop pauses between two looks at the registry.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The revision a precondition names when it expects the registry to hold no configuration,
/// as `RecordVisibilityConfigurationRevision`'s own pattern (`^([0-9]+|NO_CONFIG)$`) admits
/// it.
const NO_CONFIG: &str = "NO_CONFIG";

/// One HTTP answer, reduced to what these tests assert on.
struct Reply {
    status: u16,
    body: Value,
    /// The wire error code (`x-amzn-errortype`), present only on a failure.
    error_code: Option<String>,
}

impl Reply {
    fn field(&self, name: &str) -> &Value {
        &self.body[name]
    }

    fn str_field(&self, name: &str) -> &str {
        self.body[name].as_str().unwrap_or_default()
    }

    fn message(&self) -> &str {
        self.str_field("message")
    }

    /// The record visibility configuration state this answer reports.
    fn visibility(&self) -> &Value {
        self.field("recordVisibilityConfigurationState")
    }

    /// The document in force, or `None` where this answer reports none.
    fn current_document(&self) -> Option<&str> {
        self.visibility()["current"]["document"].as_str()
    }

    /// The revision of the configuration in force, or `None` where there is none.
    fn current_revision(&self) -> Option<&str> {
        self.visibility()["current"]["revision"].as_str()
    }
}

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_agentregistrycontrol_agentregistrycontrol::EmulatedService::new(
            engine,
        ),
    );
    router
}

async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Reply {
    let payload = match &body {
        Some(value) => bytes::Bytes::from(serde_json::to_vec(value).expect("serializable body")),
        None => bytes::Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://agent-registry-control.{REGION}.amazonaws.com{path}"
        ))
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(payload)
        .expect("a valid request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.rsplit('#').next().unwrap_or(value).to_string());
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Reply {
        status,
        body,
        error_code,
    }
}

/// Percent-encode a path segment the way an SDK encodes a non-greedy `@httpLabel`.
fn encode_label(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn id_of(arn: &str) -> &str {
    arn.rsplit('/').next().unwrap_or(arn)
}

async fn create_registry(router: &MultiServiceRouter, body: Value) -> Reply {
    call(router, "POST", "/registries", Some(body)).await
}

async fn get_registry(router: &MultiServiceRouter, identifier: &str) -> Reply {
    call(
        router,
        "GET",
        &format!("/registries/{}", encode_label(identifier)),
        None,
    )
    .await
}

async fn update_registry(router: &MultiServiceRouter, identifier: &str, body: Value) -> Reply {
    call(
        router,
        "PATCH",
        &format!("/registries/{}", encode_label(identifier)),
        Some(body),
    )
    .await
}

/// Look at a registry until it reports `wanted`, and answer the reply that did. The wait is
/// on the CONDITION — a transition the clock owes — never on a fixed span.
async fn registry_reaching(
    router: &MultiServiceRouter,
    case: &str,
    registry: &str,
    wanted: &str,
) -> Reply {
    let started = Instant::now();
    loop {
        let reply = get_registry(router, registry).await;
        if reply.str_field("status") == wanted {
            return reply;
        }
        assert!(
            started.elapsed() < TRANSITION_DEADLINE,
            "case {case:?}: the registry never reached {wanted}, last answer {} {:?}",
            reply.status,
            reply.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create a registry from `body` and wait for the creation the clock owes. Returns its id.
async fn ready_registry(router: &MultiServiceRouter, case: &str, body: Value) -> String {
    let created = create_registry(router, body).await;
    assert_eq!(
        created.status, 202,
        "case {case:?}: CreateRegistry answers 202, got {} {:?}",
        created.status, created.body
    );
    let registry_id = id_of(created.str_field("registryArn")).to_string();
    registry_reaching(router, case, &registry_id, "READY").await;
    registry_id
}

/// Apply `change` and wait for the asynchronous update that carries it, asserting on the way
/// that the answer reports the change as the one that has not taken effect yet. Returns the
/// settled read.
async fn applied(
    router: &MultiServiceRouter,
    case: &str,
    registry_id: &str,
    change: Value,
    expected_pending: Value,
) -> Reply {
    let accepted = update_registry(
        router,
        registry_id,
        json!({ "recordVisibilityConfiguration": change }),
    )
    .await;
    assert_eq!(
        accepted.status, 202,
        "case {case:?}: UpdateRegistry answers 202, got {} {:?}",
        accepted.status, accepted.body
    );
    assert_eq!(
        accepted.visibility()["pending"],
        expected_pending,
        "case {case:?}: the answer reports the change that has not taken effect yet, got {:?}",
        accepted.body
    );
    let settled = registry_reaching(router, case, registry_id, "READY").await;
    assert!(
        settled.visibility()["pending"].is_null(),
        "case {case:?}: a settled registry carries no pending change, got {:?}",
        settled.body
    );
    settled
}

/// The sentence a change whose revision is not the one in force is refused with: fixed text
/// whose variable parts are the revision the request named and the one in force.
fn revision_mismatch_message(named: &str, in_force: &str) -> String {
    format!(
        "The record visibility configuration revision {named} does not match the revision in \
         force, {in_force}."
    )
}

/// The sentence a delete made under the precondition that there is nothing to delete is
/// refused with.
fn no_config_delete_message() -> String {
    format!("{NO_CONFIG} is not a revision a record visibility configuration delete accepts.")
}

/// The sentence a document that parses as some other JSON value is refused with.
fn not_an_object_message() -> &'static str {
    "recordVisibilityConfiguration is not a JSON object"
}

/// The lead-in of the sentence a document that is not JSON at all is refused with. What
/// follows it is the reading of where the parse stopped, which is the tree's shared wording
/// and not this service's.
const NOT_JSON_LEAD_IN: &str = "recordVisibilityConfiguration is not valid JSON: ";

fn assert_conflict(case: &str, reply: &Reply, message: &str) {
    assert_eq!(
        reply.status, 409,
        "case {case:?}: expected the modelled 409, got {} {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code.as_deref(),
        Some("ConflictException"),
        "case {case:?}: expected ConflictException, got {:?}",
        reply.error_code
    );
    assert_eq!(
        reply.message(),
        message,
        "case {case:?}: expected {message:?}, got {:?}",
        reply.message()
    );
}

fn assert_validation(case: &str, reply: &Reply) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected the modelled 400, got {} {:?}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code.as_deref(),
        Some("ValidationException"),
        "case {case:?}: expected ValidationException, got {:?}",
        reply.error_code
    );
}

/// The documents these tests put in force. Rows differ along the shape and the size of the
/// JSON object the member carries: the smallest object there is, a flat one, a nested one
/// with a list in it, and one whose values are non-ASCII.
fn documents() -> [&'static str; 4] {
    [
        "{}",
        r#"{"default":"DENY"}"#,
        r#"{"default":"DENY","grants":[{"principal":"arn:aws:iam::123456789012:role/reader","records":["*"]}]}"#,
        r#"{"description":"équipe – accès limité","default":"ALLOW"}"#,
    ]
}

#[tokio::test]
async fn a_record_visibility_configuration_moves_to_a_new_revision_with_every_change() {
    let router = router();
    // One registry per row, so each row walks the whole series — created with a
    // configuration, replaced, removed and put back — over a document of its own shape.
    for (index, document) in documents().into_iter().enumerate() {
        let case = &format!("document {index}: {document}");
        let registry_id = ready_registry(
            &router,
            case,
            json!({
                "name": format!("visibility-series-{index}"),
                "recordVisibilityConfiguration": document,
            }),
        )
        .await;

        // The configuration a create supplied is in force, at the registry's first revision,
        // with nothing pending.
        let created = get_registry(&router, &registry_id).await;
        assert_eq!(
            created.current_document(),
            Some(document),
            "case {case:?}: the created registry reports the document it was created with, got \
             {:?}",
            created.body
        );
        let first = created
            .current_revision()
            .expect("a configuration in force has a revision")
            .to_string();
        assert!(
            first.chars().all(|c| c.is_ascii_digit()) && !first.is_empty(),
            "case {case:?}: a revision in force is a number, got {first:?}"
        );
        assert!(
            created.visibility()["pending"].is_null(),
            "case {case:?}: a create leaves no pending change, got {:?}",
            created.body
        );

        // A put naming the revision in force replaces the whole configuration and moves it
        // to a new revision.
        let replacement = r#"{"default":"ALLOW"}"#;
        let replaced = applied(
            &router,
            case,
            &registry_id,
            json!({ "put": { "document": replacement, "revision": first } }),
            json!({ "change": "PUT", "document": replacement }),
        )
        .await;
        assert_eq!(
            replaced.current_document(),
            Some(replacement),
            "case {case:?}: the put replaces the whole configuration, got {:?}",
            replaced.body
        );
        let second = replaced
            .current_revision()
            .expect("a configuration in force has a revision")
            .to_string();
        assert_ne!(
            second, first,
            "case {case:?}: a change moves the configuration to another revision, both are \
             {second:?}"
        );

        // A delete naming the revision in force removes the configuration, which leaves the
        // registry reporting none.
        let removed = applied(
            &router,
            case,
            &registry_id,
            json!({ "delete": { "revision": second } }),
            json!({ "change": "DELETE" }),
        )
        .await;
        assert!(
            removed.visibility().is_null(),
            "case {case:?}: a registry with no configuration and no pending change reports no \
             configuration state at all, got {:?}",
            removed.body
        );

        // And a registry that holds none takes a configuration again under the one
        // precondition that describes it.
        let restored = applied(
            &router,
            case,
            &registry_id,
            json!({ "put": { "document": document, "revision": NO_CONFIG } }),
            json!({ "change": "PUT", "document": document }),
        )
        .await;
        assert_eq!(
            restored.current_document(),
            Some(document),
            "case {case:?}: the registry holds the configuration put back into it, got {:?}",
            restored.body
        );
        let third = restored
            .current_revision()
            .expect("a configuration in force has a revision")
            .to_string();
        // A revision is never reused: a precondition naming one the configuration stood at
        // before cannot pass again.
        assert!(
            ![first.as_str(), second.as_str()].contains(&third.as_str()),
            "case {case:?}: the revision {third:?} repeats an earlier one ({first:?}, {second:?})"
        );
    }
}

#[tokio::test]
async fn a_registry_created_without_a_configuration_reports_none() {
    let case = "a registry created without a record visibility configuration";
    let router = router();
    let registry_id = ready_registry(&router, case, json!({ "name": "visibility-absent" })).await;
    let read = get_registry(&router, &registry_id).await;
    assert!(
        read.visibility().is_null(),
        "case {case:?}: a registry with no configuration reports no configuration state, got {:?}",
        read.body
    );

    // An update that names no change leaves it that way: the member is omitted, so there is
    // nothing to apply.
    let updated = update_registry(&router, &registry_id, json!({ "description": { "optionalValue": "left alone" } })).await;
    assert_eq!(
        updated.status, 202,
        "case {case:?}: UpdateRegistry answers 202, got {} {:?}",
        updated.status, updated.body
    );
    assert!(
        updated.visibility().is_null(),
        "case {case:?}: an update naming no change reports no configuration state, got {:?}",
        updated.body
    );
    let settled = registry_reaching(&router, case, &registry_id, "READY").await;
    assert!(
        settled.visibility().is_null(),
        "case {case:?}: and the registry still holds none, got {:?}",
        settled.body
    );

    // A delete made unconditionally on a registry that holds no configuration removes
    // nothing and is accepted: there is no precondition for it to fail.
    let deleted = applied(
        &router,
        case,
        &registry_id,
        json!({ "delete": {} }),
        json!({ "change": "DELETE" }),
    )
    .await;
    assert!(
        deleted.visibility().is_null(),
        "case {case:?}: the registry still holds no configuration, got {:?}",
        deleted.body
    );
}

/// One row of the precondition table: whether the registry starts with a configuration, the
/// change to attempt, and how the attempt is refused.
struct Refusal {
    case: &'static str,
    /// Create the registry holding this document first.
    held: Option<&'static str>,
    /// The `recordVisibilityConfiguration` member of the update, with `{revision}` standing
    /// for the revision in force.
    change: fn(&str) -> Value,
    /// The status the refusal carries: 409 for a precondition that does not hold, 400 for a
    /// change this service does not perform at all.
    status: u16,
    /// The message the refusal carries, given the revision in force.
    message: fn(&str) -> String,
}

#[tokio::test]
async fn a_change_whose_precondition_does_not_hold_changes_nothing() {
    let router = router();
    let held = r#"{"default":"DENY"}"#;
    // Rows differ along which member of the change union is named, which revision it names
    // (`NO_CONFIG` against a registry that holds one, a revision no configuration ever stood
    // at, a numeric revision against a registry that holds none) and which class of refusal
    // that is.
    let rows = vec![
        Refusal {
            case: "a put under NO_CONFIG against a registry that holds a configuration",
            held: Some(held),
            change: |_| json!({ "put": { "document": "{}", "revision": NO_CONFIG } }),
            status: 409,
            message: |in_force| revision_mismatch_message(NO_CONFIG, in_force),
        },
        Refusal {
            case: "a put naming a revision the configuration never stood at",
            held: Some(held),
            change: |_| json!({ "put": { "document": "{}", "revision": "987654" } }),
            status: 409,
            message: |in_force| revision_mismatch_message("987654", in_force),
        },
        Refusal {
            case: "a delete naming a revision the configuration never stood at",
            held: Some(held),
            change: |_| json!({ "delete": { "revision": "987654" } }),
            status: 409,
            message: |in_force| revision_mismatch_message("987654", in_force),
        },
        Refusal {
            case: "a delete under NO_CONFIG",
            held: Some(held),
            change: |_| json!({ "delete": { "revision": NO_CONFIG } }),
            status: 400,
            message: |_| no_config_delete_message(),
        },
        Refusal {
            case: "a delete under NO_CONFIG against a registry that holds none",
            held: None,
            change: |_| json!({ "delete": { "revision": NO_CONFIG } }),
            status: 400,
            message: |_| no_config_delete_message(),
        },
        Refusal {
            case: "a put naming a numeric revision against a registry that holds none",
            held: None,
            change: |_| json!({ "put": { "document": "{}", "revision": "1" } }),
            status: 409,
            message: |in_force| revision_mismatch_message("1", in_force),
        },
        Refusal {
            case: "a delete naming a numeric revision against a registry that holds none",
            held: None,
            change: |_| json!({ "delete": { "revision": "1" } }),
            status: 409,
            message: |in_force| revision_mismatch_message("1", in_force),
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let case = row.case;
        let mut body = json!({ "name": format!("visibility-precondition-{index}") });
        if let Some(document) = row.held {
            body["recordVisibilityConfiguration"] = json!(document);
        }
        let registry_id = ready_registry(&router, case, body).await;

        let before = get_registry(&router, &registry_id).await;
        // The revision in force is the one a read reports, or `NO_CONFIG` for a registry
        // that holds no configuration — which is the value the service's own refusal quotes.
        let in_force = before
            .current_revision()
            .unwrap_or(NO_CONFIG)
            .to_string();

        let refused = update_registry(
            &router,
            &registry_id,
            json!({
                "name": format!("renamed-{index}"),
                "recordVisibilityConfiguration": (row.change)(&in_force),
            }),
        )
        .await;
        let message = (row.message)(&in_force);
        if row.status == 409 {
            assert_conflict(case, &refused, &message);
        } else {
            assert_validation(case, &refused);
            assert_eq!(
                refused.message(),
                message,
                "case {case:?}: expected {message:?}, got {:?}",
                refused.message()
            );
        }

        // The refusal applies NOTHING: the registry is the registry it was, down to the name
        // the same request asked to change.
        let after = get_registry(&router, &registry_id).await;
        assert_eq!(
            after.body, before.body,
            "case {case:?}: the refused change left the registry changed, {:?} became {:?}",
            before.body, after.body
        );
    }
}

#[tokio::test]
async fn a_configuration_document_that_is_not_a_json_object_is_refused() {
    let router = router();
    // Rows differ along what the document is instead of a JSON object: text that is not JSON
    // at all, and each other kind of JSON value. The documents are the member's own form —
    // "a stringified JSON object" — so every row is a string on the wire.
    let rows: [(&str, &str, bool); 8] = [
        ("text that is not JSON", "not a configuration", false),
        ("an object left open", "{\"default\":", false),
        ("a bare word where a value belongs", "{\"default\": DENY}", false),
        ("a JSON list", "[\"DENY\"]", true),
        ("a JSON string", "\"DENY\"", true),
        ("a JSON number", "42", true),
        ("a JSON boolean", "true", true),
        ("a JSON null", "null", true),
    ];

    for (index, (row, document, parses)) in rows.into_iter().enumerate() {
        let case = &format!("a create carrying {row}");
        let name = format!("visibility-document-{index}");
        let refused = create_registry(
            &router,
            json!({ "name": name, "recordVisibilityConfiguration": document }),
        )
        .await;
        assert_validation(case, &refused);
        if parses {
            assert_eq!(
                refused.message(),
                not_an_object_message(),
                "case {case:?}: expected {:?}, got {:?}",
                not_an_object_message(),
                refused.message()
            );
        } else {
            assert!(
                refused.message().starts_with(NOT_JSON_LEAD_IN),
                "case {case:?}: expected a message opening {NOT_JSON_LEAD_IN:?}, got {:?}",
                refused.message()
            );
        }

        // The refused create stored nothing — not even the name, which a registry holds
        // exclusively: the same name is free for a create this service does accept.
        let accepted = ready_registry(
            &router,
            case,
            json!({ "name": name, "recordVisibilityConfiguration": "{}" }),
        )
        .await;

        // The same document is refused the same way inside a change, so one operation cannot
        // store a document the other refuses.
        let case = &format!("a put carrying {row}");
        let update = update_registry(
            &router,
            &accepted,
            json!({ "recordVisibilityConfiguration": { "put": { "document": document } } }),
        )
        .await;
        assert_validation(case, &update);
        if parses {
            assert_eq!(
                update.message(),
                not_an_object_message(),
                "case {case:?}: expected {:?}, got {:?}",
                not_an_object_message(),
                update.message()
            );
        } else {
            assert!(
                update.message().starts_with(NOT_JSON_LEAD_IN),
                "case {case:?}: expected a message opening {NOT_JSON_LEAD_IN:?}, got {:?}",
                update.message()
            );
        }
        let after = get_registry(&router, &accepted).await;
        assert_eq!(
            after.current_document(),
            Some("{}"),
            "case {case:?}: the refused put left the configuration in force alone, got {:?}",
            after.body
        );
    }
}
