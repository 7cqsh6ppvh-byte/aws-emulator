// SPDX-License-Identifier: CC0-1.0

//! The resource position of a policy's Cedar statement, end to end over HTTP.
//!
//! Each test drives the service the way the router does: an `http::Request` through
//! [`MultiServiceRouter::dispatch`], so the wire protocol (`restJson1`), the boundary
//! constraint validation and the handlers are all exercised against the one shared engine.
//!
//! The rule under test: **a policy definition whose Cedar statement leaves the RESOURCE
//! position of its scope unconstrained is refused the modelled `ValidationException`
//! (HTTP 400) and stores nothing; a statement that names a resource or restricts the
//! position to a resource type is accepted.** A Cedar scope position written as the bare
//! variable matches every entity there is, so such a policy decides about every resource the
//! engine evaluates — and the policy is "validated during creation against the Cedar schema
//! generated from the Gateway's tools' input schemas"
//! (`smithy_query(query="doc",shape="CreatePolicy")`), which is where that is caught. The
//! same definition is validated on the way in through `UpdatePolicy`, whose own
//! documentation says the new definition "is validated against the Cedar schema before being
//! applied".
//!
//! The rows differ along what the rule generalises over: the EFFECT the statement declares,
//! whether the principal and the action positions are constrained, which of the four Cedar
//! constraint forms the resource position takes (`==`, `is`, `in`, `is … in`), whether a
//! `when` condition follows the scope, how many statements the one text carries, and which
//! member of the `definition` union the statement travels in.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the rows sign for.
const REGION: &str = "us-east-1";

/// The sentence this service refuses an unconstrained resource with. Fixed text, with the
/// resource type a statement of this plane can be constrained to named in it twice: a policy
/// here decides about the gateways of this control plane
/// (`smithy_query(query="doc",shape="CreatePolicy")`).
const WILDCARD_RESOURCE_MESSAGE: &str = "When parsing the policy statement, a wildcard \
     resource was detected. To avoid unexpected behavior changes, please constrain the \
     resource either to a specific AgentCore::Gateway resource or to the AgentCore::Gateway \
     resource type.";

/// `ValidationExceptionReason` for a member of the request that failed validation — the
/// reason this refusal carries (`smithy_query(query="shape",shape="ValidationException")`).
const FIELD_VALIDATION_FAILED: &str = "FieldValidationFailed";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

/// One answer: the HTTP status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Answer {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.us-east-1.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        body: if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        },
    }
}

/// The error code `restJson1` puts in the body's `__type`.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Create a policy engine and hand back its `policyEngineId`.
async fn policy_engine(router: &MultiServiceRouter, name: &str) -> String {
    let created = send(router, "POST", "/policy-engines", Some(&json!({"name": name}))).await;
    assert_eq!(
        created.status, 202,
        "setup: expected HTTP 202 from CreatePolicyEngine, got {} ({})",
        created.status, created.body
    );
    text(&created.body, "policyEngineId")
}

async fn create_policy(router: &MultiServiceRouter, engine: &str, body: &Value) -> Answer {
    send(
        router,
        "POST",
        &format!("/policy-engines/{engine}/policies"),
        Some(body),
    )
    .await
}

async fn get_policy(router: &MultiServiceRouter, engine: &str, policy: &str) -> Answer {
    send(
        router,
        "GET",
        &format!("/policy-engines/{engine}/policies/{policy}"),
        None,
    )
    .await
}

/// The `definition` union member a row's statement travels in: the Cedar policy, or the
/// Dogwood statement beside it (`smithy_query(query="shape",shape="PolicyDefinition")`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Language {
    Cedar,
    Dogwood,
}

impl Language {
    fn definition(self, statement: &str) -> Value {
        match self {
            Self::Cedar => json!({"cedar": {"statement": statement}}),
            Self::Dogwood => json!({"policy": {"statement": statement}}),
        }
    }
}

/// One row: a statement, and whether this service accepts the policy it defines.
struct Row {
    case: &'static str,
    language: Language,
    /// The statement itself. `CedarPolicy$statement` and `PolicyStatement$statement` are both
    /// 35..10000 characters (`smithy_query(query="shape",shape="CedarPolicy,PolicyStatement")`),
    /// so every row here is at least that long.
    statement: &'static str,
    /// Whether the resource position is constrained, and so whether the create is accepted.
    accepted: bool,
}

/// The table: the four Cedar constraint forms the resource position can take, each accepted,
/// against the bare variable in every shape it reaches the service in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the bare resource variable, every position unconstrained",
            language: Language::Cedar,
            statement: "permit(principal, action, resource);",
            accepted: false,
        },
        Row {
            case: "the bare resource variable with a constrained action",
            language: Language::Cedar,
            statement: "permit(principal, action == Action::\"invokeTool\", resource);",
            accepted: false,
        },
        Row {
            case: "the bare resource variable with a constrained principal and a condition",
            language: Language::Cedar,
            statement: "permit(principal == AgentCore::IamEntity::\"caller\", action, resource) \
                        when { context.tool == \"invokeTool\" };",
            accepted: false,
        },
        Row {
            case: "the bare resource variable under the forbid effect",
            language: Language::Cedar,
            statement: "forbid(principal, action == Action::\"invokeTool\", resource);",
            accepted: false,
        },
        Row {
            case: "two statements, the second of which leaves the resource unconstrained",
            language: Language::Cedar,
            statement: "permit(principal, action, resource is AgentCore::Gateway);\n\
                        permit(principal, action, resource);",
            accepted: false,
        },
        Row {
            case: "a resource named by equality",
            language: Language::Cedar,
            statement: "permit(principal, action, resource == AgentCore::Gateway::\"gw-1\");",
            accepted: true,
        },
        Row {
            case: "the resource position restricted to a resource type",
            language: Language::Cedar,
            statement: "permit(principal, action, resource is AgentCore::Gateway);",
            accepted: true,
        },
        Row {
            case: "a resource in a hierarchy",
            language: Language::Cedar,
            statement: "permit(principal, action, resource in AgentCore::Gateway::\"gw-2\");",
            accepted: true,
        },
        Row {
            case: "a resource type inside a hierarchy",
            language: Language::Cedar,
            statement: "permit(principal, action, resource is AgentCore::Gateway in \
                        AgentCore::Gateway::\"gw-3\");",
            accepted: true,
        },
        Row {
            case: "two statements, both constraining the resource",
            language: Language::Cedar,
            statement: "permit(principal, action, resource is AgentCore::Gateway);\n\
                        forbid(principal, action, resource == AgentCore::Gateway::\"gw-4\");",
            accepted: true,
        },
        // The Dogwood member carries a language of its own — "supports temporal conditions and
        // information providers such as guardrails"
        // (`smithy_query(query="doc",shape="PolicyDefinition",member="policy")`) — whose
        // statements are not Cedar policies, so the Cedar scope guard does not read them.
        Row {
            case: "a Dogwood statement, which is not a Cedar policy",
            language: Language::Dogwood,
            statement: "forbid(principal, action, resource) when { tool == \"search\" };",
            accepted: true,
        },
    ]
}

#[tokio::test]
async fn create_refuses_a_statement_whose_resource_is_unconstrained() {
    for (index, row) in rows().into_iter().enumerate() {
        let router = router();
        let case = row.case;
        let engine = policy_engine(&router, &format!("Engine_{index}")).await;
        let definition = row.language.definition(row.statement);
        let name = format!("Policy_{index}");
        let answer = create_policy(
            &router,
            &engine,
            &json!({"name": name, "definition": definition}),
        )
        .await;

        if !row.accepted {
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400 for an unconstrained resource, got {} ({})",
                answer.status, answer.body
            );
            assert_eq!(
                error_code(&answer.body),
                "ValidationException",
                "case {case:?}: expected the modelled ValidationException, got {}",
                answer.body
            );
            assert_eq!(
                text(&answer.body, "message"),
                WILDCARD_RESOURCE_MESSAGE,
                "case {case:?}: expected the wildcard-resource sentence, got {}",
                answer.body
            );
            assert_eq!(
                text(&answer.body, "reason"),
                FIELD_VALIDATION_FAILED,
                "case {case:?}: expected the refused member's reason, got {}",
                answer.body
            );
            // And nothing was stored: the engine holds no policy at all.
            let listed = send(
                &router,
                "GET",
                &format!("/policy-engines/{engine}/policies"),
                None,
            )
            .await;
            let held = listed.body["policies"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default();
            assert_eq!(
                held, 0,
                "case {case:?}: expected the refused create to store nothing, got {}",
                listed.body
            );
            continue;
        }

        assert_eq!(
            answer.status, 202,
            "case {case:?}: expected HTTP 202 for a constrained resource, got {} ({})",
            answer.status, answer.body
        );
        // Round trip: the accepted definition is the one the policy's own read reports.
        let policy_id = text(&answer.body, "policyId");
        let read = get_policy(&router, &engine, &policy_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: expected GetPolicy to answer the created policy, got {} ({})",
            read.status, read.body
        );
        assert_eq!(
            read.body.get("definition"),
            Some(&definition),
            "case {case:?}: expected the stored definition to be the one submitted, got {}",
            read.body
        );
    }
}

#[tokio::test]
async fn update_refuses_a_statement_whose_resource_is_unconstrained() {
    // The definition every policy here is created with, which each row then tries to replace:
    // its resource position is constrained, so the create is accepted whatever the row carries.
    const STORED: &str = "permit(principal, action, resource is AgentCore::Gateway);";

    let router = router();
    let engine = policy_engine(&router, "Updated_engine").await;
    let stored = json!({"cedar": {"statement": STORED}});
    let rows = rows();

    // Every policy is created first, so the one span the clock owes them is waited out once
    // rather than once per row.
    let mut policies = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("Updated_{index}");
        let created = create_policy(
            &router,
            &engine,
            &json!({"name": name, "definition": stored}),
        )
        .await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: expected the setup create to be accepted, got {} ({})",
            created.status, created.body
        );
        policies.push(text(&created.body, "policyId"));
    }

    for (row, policy_id) in rows.iter().zip(&policies) {
        let case = row.case;
        // A policy takes a change only once its own create has settled, so the row waits for
        // the status the clock owes rather than for a span.
        poll_until(case, "the created policy to report ACTIVE", || async {
            let read = get_policy(&router, &engine, policy_id).await;
            let status = text(&read.body, "status");
            (status == "ACTIVE", format!("status {status:?}"))
        })
        .await;

        let replacement = row.language.definition(row.statement);
        let answer = send(
            &router,
            "PATCH",
            &format!("/policy-engines/{engine}/policies/{policy_id}"),
            Some(&json!({"definition": replacement})),
        )
        .await;

        if row.accepted {
            assert_eq!(
                answer.status, 202,
                "case {case:?}: expected HTTP 202 for a constrained resource, got {} ({})",
                answer.status, answer.body
            );
            assert_eq!(
                answer.body.get("definition"),
                Some(&replacement),
                "case {case:?}: expected the change to apply, got {}",
                answer.body
            );
            continue;
        }

        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected HTTP 400 for an unconstrained resource, got {} ({})",
            answer.status, answer.body
        );
        assert_eq!(
            error_code(&answer.body),
            "ValidationException",
            "case {case:?}: expected the modelled ValidationException, got {}",
            answer.body
        );
        assert_eq!(
            text(&answer.body, "message"),
            WILDCARD_RESOURCE_MESSAGE,
            "case {case:?}: expected the wildcard-resource sentence, got {}",
            answer.body
        );
        // The stored policy is left exactly as it was: the refused change wrote nothing.
        let read = get_policy(&router, &engine, policy_id).await;
        assert_eq!(
            read.body.get("definition"),
            Some(&stored),
            "case {case:?}: expected the refused change to leave the definition alone, got {}",
            read.body
        );
    }
}

/// Look again until `condition` holds or a generous deadline passes, panicking with `case`
/// and whatever the last look saw.
///
/// What is waited for is a CONDITION the clock makes true — the policy plane's
/// `CREATING` -> `ACTIVE` transition — never an elapsed time, so nothing here sleeps for a
/// span and then asserts.
async fn poll_until<F, Fut>(case: &str, waiting_for: &str, mut look: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = (bool, String)>,
{
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let (held, seen) = look().await;
        if held {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: timed out waiting for {waiting_for}; last saw {seen}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}
