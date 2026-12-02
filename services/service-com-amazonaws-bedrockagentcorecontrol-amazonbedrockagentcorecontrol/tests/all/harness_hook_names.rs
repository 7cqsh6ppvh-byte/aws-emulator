// SPDX-License-Identifier: CC0-1.0

//! The HOOK NAMES one harness may hold: `CreateHarness` and `UpdateHarness` refuse a hook
//! list that carries one name twice, and the stored harness is left as it was.
//!
//! THE RULE, driven end to end over the wire path (a `restJson1` request through the
//! multi-service router into the mounted service): a hook's NAME is what identifies it in
//! every decision a harness invocation reports for it (`HarnessHookEvent$name` on
//! `InvokeHarness`'s stream, source `smithy_query(query="shape",
//! shape="HarnessHookEvent,HarnessHook")`), so one harness holds at most one hook per name —
//! across the WHOLE list, not per point of the agent loop, because the name identifies the
//! hook of the harness rather than the point it is attached to. A list that repeats one is
//! refused with the modelled `ValidationException` (400), and nothing is created or changed.
//!
//! `HarnessHooks` is `@uniqueItems` with `@length(max: 20)`, which makes two IDENTICAL hooks
//! a wire-level refusal; this rule is about two DIFFERENT hooks sharing one name, which the
//! model's own constraints admit.
//!
//! The refusal STATES that rule and names the hook name the request repeated: the sentence
//! around the name is fixed and the name itself is read off the request's own hook list, so
//! a client matching on the refusal reads the same text whichever name was repeated.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The Region every row signs for.
const REGION: &str = "us-east-1";

/// A role ARN inside `RoleArn`'s pattern.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/HarnessRole";

/// Function ARNs inside `HarnessLambdaFunctionArn`'s pattern
/// `^arn:aws(-[^:]+)?:lambda:[a-z0-9-]+:[0-9]{12}:function:.+$` — two of them, so two hooks
/// sharing a name are two DIFFERENT hooks rather than one repeated item.
const FIRST_HOOK_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:first-hook";
const SECOND_HOOK_ARN: &str = "arn:aws:lambda:us-east-1:000000000000:function:second-hook";

/// The error code a refused request carries.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The fixed text of the refusal, up to the repeated hook name it ends with.
const HOOK_NAMES_UNIQUE: &str = "Lifecycle hook names must be unique within a harness: ";

/// A hook name of the longest form the member admits (`HarnessHookName`, `@length(1..64)`
/// with `@pattern(^[a-zA-Z0-9_-]+$)`, source `smithy_query(query="shape",
/// shape="HarnessHookName")`), so the rule is read on a name the issue did not cite and on
/// the published upper bound of the member the name is carried in.
const LONGEST_HOOK_NAME: &str =
    "hook-64-chars-long_0123456789_0123456789_0123456789_0123456789ab";

/// One answer: the status, the error code and the parsed body.
struct Answer {
    status: u16,
    code: String,
    body: Value,
}

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/bedrock-agentcore/\
         aws4_request, SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> Answer {
    let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", format!("bedrock-agentcore-control.{REGION}.amazonaws.com"));
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        code: response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string(),
        body: if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        },
    }
}

/// One `lambda` hook target: the function it invokes, with the defaults the model gives the
/// rest (`timeoutSeconds` 60, `failureMode` `deny`).
fn lambda_target(arn: &str) -> Value {
    json!({"lambda": {"arn": arn}})
}

/// A hook of `event` named `name`, pointed at `arn`.
fn hook(event: &str, name: &str, arn: &str) -> Value {
    json!({event: {"name": name, "target": lambda_target(arn)}})
}

/// The name one stored hook carries, whichever point of the agent loop it is attached to.
fn hook_name(hook: &Value) -> String {
    hook.as_object()
        .and_then(|members| members.values().next())
        .and_then(|configured| configured.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A `CreateHarness` body carrying `hooks`.
fn create_body(name: &str, hooks: &Value) -> Value {
    json!({
        "harnessName": name,
        "executionRoleArn": ROLE_ARN,
        "model": {"bedrockModelConfig": {"modelId": "amazon.nova-pro-v1:0"}},
        "hooks": hooks,
    })
}

/// RULE: a hook list that carries one name twice is refused, and no harness is created;
/// one whose names are all distinct is created with every hook it carried.
#[tokio::test]
async fn create_refuses_a_hook_list_that_repeats_a_name() {
    let router = router();
    assert_eq!(
        LONGEST_HOOK_NAME.len(),
        64,
        "case \"the longest-name row\": expected the member's published upper bound, got {}",
        LONGEST_HOOK_NAME.len()
    );

    // (case, the hook list, the name it repeats — `None` for a list that repeats none)
    //
    // The rows span the class the rule generalises over: two hooks of the SAME point under
    // one name, two hooks of DIFFERENT points under one name, a repeat that is not the
    // first pair of the list, a repeated name of another form (the longest `HarnessHookName`
    // admits), a list whose names differ only in case (two names, not one), and the lists a
    // harness may hold.
    let rows: Vec<(&str, Value, Option<&str>)> = vec![
        (
            "two hooks of one point sharing a name",
            json!([
                hook("beforeInvocation", "screen", FIRST_HOOK_ARN),
                hook("beforeInvocation", "screen", SECOND_HOOK_ARN),
            ]),
            Some("screen"),
        ),
        (
            "two hooks of different points sharing a name",
            json!([
                hook("beforeInvocation", "gate", FIRST_HOOK_ARN),
                hook("beforeToolCall", "gate", SECOND_HOOK_ARN),
            ]),
            Some("gate"),
        ),
        (
            "a repeat later in the list",
            json!([
                hook("beforeInvocation", "screen", FIRST_HOOK_ARN),
                hook("afterInvocation", "audit", FIRST_HOOK_ARN),
                hook("afterToolCall", "screen", SECOND_HOOK_ARN),
            ]),
            Some("screen"),
        ),
        (
            "a repeated name of the longest form the member admits",
            json!([
                hook("beforeInvocation", LONGEST_HOOK_NAME, FIRST_HOOK_ARN),
                hook("afterInvocation", LONGEST_HOOK_NAME, SECOND_HOOK_ARN),
            ]),
            Some(LONGEST_HOOK_NAME),
        ),
        (
            "names differing only in case",
            json!([
                hook("beforeInvocation", "screen", FIRST_HOOK_ARN),
                hook("beforeInvocation", "Screen", SECOND_HOOK_ARN),
            ]),
            None,
        ),
        (
            "one hook alone",
            json!([hook("beforeInvocation", "screen", FIRST_HOOK_ARN)]),
            None,
        ),
        (
            "four hooks, one per point, all named apart",
            json!([
                hook("beforeInvocation", "screen", FIRST_HOOK_ARN),
                hook("afterInvocation", "audit", FIRST_HOOK_ARN),
                hook("beforeToolCall", "guard", SECOND_HOOK_ARN),
                hook("afterToolCall", "record", SECOND_HOOK_ARN),
            ]),
            None,
        ),
        ("no hooks at all", json!([]), None),
    ];
    for (index, (case, hooks, repeated)) in rows.into_iter().enumerate() {
        let name = format!("harness{index}");
        let expected_hooks = hooks.as_array().map(Vec::len).unwrap_or_default();
        let answer = send(&router, "POST", "/harnesses", Some(&create_body(&name, &hooks))).await;
        if let Some(repeated_name) = repeated {
            assert_eq!(
                (answer.status, answer.code.as_str()),
                (400, VALIDATION_EXCEPTION),
                "case {case:?}: expected the modelled validation refusal, got {} {} with {}",
                answer.status,
                answer.code,
                answer.body
            );
            // The refusal STATES the rule and names the repeated hook name the REQUEST
            // carried, and nothing else of the request.
            assert_eq!(
                answer.body.get("message").and_then(Value::as_str),
                Some(format!("{HOOK_NAMES_UNIQUE}{repeated_name}").as_str()),
                "case {case:?}: expected the refusal to state the rule and name \
                 {repeated_name:?}, got {}",
                answer.body
            );
            // Nothing was created: the NAME is still free, which a second create under it
            // proves by succeeding.
            let freed = send(
                &router,
                "POST",
                "/harnesses",
                Some(&create_body(&name, &json!([]))),
            )
            .await;
            assert_eq!(
                freed.status, 201,
                "case {case:?}: a refused create must leave the harness name free, got {} \
                 with {}",
                freed.status, freed.body
            );
            continue;
        }
        assert_eq!(
            answer.status, 201,
            "case {case:?}: expected the create to be served, got {} with {}",
            answer.status, answer.body
        );
        let reported = answer
            .body
            .pointer("/harness/hooks")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            reported, expected_hooks,
            "case {case:?}: expected the {expected_hooks} hook(s) the request carried, got \
             {}",
            answer.body
        );
    }
}

/// RULE: the same check holds for the list an UPDATE would replace the stored one with, and
/// a refused update changes nothing.
#[tokio::test]
async fn update_refuses_a_hook_list_that_repeats_a_name_and_changes_nothing() {
    let router = router();
    let created = send(
        &router,
        "POST",
        "/harnesses",
        Some(&create_body(
            "updatedharness",
            &json!([hook("beforeInvocation", "screen", FIRST_HOOK_ARN)]),
        )),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "setup: CreateHarness must succeed, got {} with {}",
        created.status, created.body
    );
    let harness_id = created
        .body
        .pointer("/harness/harnessId")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("setup: the create reports a harnessId, got {}", created.body))
        .to_string();

    // (case, the hook list the update carries, the name it repeats)
    let rows: Vec<(&str, Value, Option<&str>)> = vec![
        (
            "an update repeating a name",
            json!([
                hook("beforeToolCall", "guard", FIRST_HOOK_ARN),
                hook("afterToolCall", "guard", SECOND_HOOK_ARN),
            ]),
            Some("guard"),
        ),
        (
            "an update repeating another name, of the longest form the member admits",
            json!([
                hook("beforeInvocation", LONGEST_HOOK_NAME, FIRST_HOOK_ARN),
                hook("afterInvocation", LONGEST_HOOK_NAME, SECOND_HOOK_ARN),
            ]),
            Some(LONGEST_HOOK_NAME),
        ),
        (
            "an update whose names are distinct",
            json!([
                hook("beforeToolCall", "guard", FIRST_HOOK_ARN),
                hook("afterToolCall", "record", SECOND_HOOK_ARN),
            ]),
            None,
        ),
    ];
    for (case, hooks, repeated) in rows {
        let before = send(&router, "GET", &format!("/harnesses/{harness_id}"), None).await;
        let held = before.body.pointer("/harness/hooks").cloned();
        let answer = send(
            &router,
            "PATCH",
            &format!("/harnesses/{harness_id}"),
            Some(&json!({"hooks": hooks})),
        )
        .await;
        let after = send(&router, "GET", &format!("/harnesses/{harness_id}"), None).await;
        let now_held = after.body.pointer("/harness/hooks").cloned();
        if let Some(name) = repeated {
            assert_eq!(
                (answer.status, answer.code.as_str()),
                (400, VALIDATION_EXCEPTION),
                "case {case:?}: expected the modelled validation refusal, got {} {} with {}",
                answer.status,
                answer.code,
                answer.body
            );
            // The same sentence a refused CREATE is answered with: the rule, then the name
            // the request repeated.
            assert_eq!(
                answer.body.get("message").and_then(Value::as_str),
                Some(format!("{HOOK_NAMES_UNIQUE}{name}").as_str()),
                "case {case:?}: expected the refusal to state the rule and name {name:?}, got \
                 {}",
                answer.body
            );
            assert_eq!(
                now_held, held,
                "case {case:?}: a refused update must change nothing, got {now_held:?} where \
                 {held:?} was held"
            );
            continue;
        }
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the update to be served, got {} with {}",
            answer.status, answer.body
        );
        // The stored hooks are the ones the update carried, named by the hook names the
        // list stated (the model's own `@default`s for a target's `timeoutSeconds` and
        // `failureMode` are filled in beside them).
        let names: Vec<String> = now_held
            .as_ref()
            .and_then(Value::as_array)
            .map(|held| held.iter().map(hook_name).collect())
            .unwrap_or_default();
        assert_eq!(
            names,
            vec!["guard".to_string(), "record".to_string()],
            "case {case:?}: expected the hook list the update carried, got {now_held:?}"
        );
    }
}
