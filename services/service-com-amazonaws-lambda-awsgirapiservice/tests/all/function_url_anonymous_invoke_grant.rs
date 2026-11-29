// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH GRANTS open a `NONE` function URL to the ANONYMOUS public.
//!
//! RULE: a request that arrives at a function URL is performed under two actions — the
//! endpoint's own (`lambda:InvokeFunctionUrl`) and the invocation behind it
//! (`lambda:InvokeFunction`) — and a request nothing authenticated speaks for nobody, so the
//! function's own resource-based policy is the only document in force on it: it is served only
//! while that policy allows the wildcard principal BOTH actions on the qualifier the URL is
//! attached to, and a policy allowing one of them alone refuses it HTTP 403 with the URL
//! authorizer's own document and nothing of the function run. Because the decision is taken
//! per request off the stored policy, taking either grant away closes the URL again on the
//! next request.
//!
//! The rows span what the rule generalises over: WHICH of the two actions the policy grants
//! (neither, each alone, both, the service-wide wildcard action that covers both), which
//! PRINCIPAL each grant names (the wildcard, one named role), which `FunctionUrlAuthType` a
//! grant is scoped to (the one in force, the other one, and no condition at all), and which
//! QUALIFIER the URL is attached to (the unpublished version and an alias). The revocation
//! test then takes each grant away in turn from a URL that was serving, and re-grants it.
//!
//! Every row drives a real HTTP request through the router against a function whose deployment
//! package RUNS, so a refusal that let the handler run, and an admission that answered without
//! it, both fail here. Nothing waits on a clock: the activation the clock owes each function is
//! brought forward instead of slept out.

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{make_activation_due, ROLE};
use crate::function_url_data_plane::{
    control, given_configured_url, grant, router_on, send, statement, Answer, Endpoint,
    AUTHORIZER_FORBIDDEN_MESSAGE, INVOKE_FUNCTION_ACTION, INVOKE_FUNCTION_URL_ACTION,
};
use crate::synchronous_invoke_run::package;

/// Where the function operations are bound (`POST /2015-03-31/functions`), which the policy,
/// version and alias operations hang off.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The account id every emulator ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = "000000000000";

/// The runtime every function below is created with, and the handler its package exposes.
const RUNTIME: &str = "python3.12";
/// See [`RUNTIME`].
const HANDLER: &str = "lambda_function.lambda_handler";

/// What the handler answers, so a served request is visibly served BY THE FUNCTION and a
/// refused one visibly is not.
const SERVED_BODY: &str = "served by the function";

/// The service-wide wildcard action, which the `Action` member admits
/// (`smithy_query(query="shape", shape="Action")`: `(lambda:[*]|lambda:[a-zA-Z]+|[*])`) and
/// which covers every action of this service at once.
const EVERY_LAMBDA_ACTION: &str = "lambda:*";

/// The class a refusal of this endpoint names in `x-amzn-errortype`.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The source of the deployment package every function below runs.
fn handler_source() -> String {
    format!(
        "def lambda_handler(event, context):\n    \
         return {{'statusCode': 200, 'body': '{SERVED_BODY}'}}\n"
    )
}

/// The principal a narrowly scoped grant names: ONE role of this account, never the wildcard.
fn named_role() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/url-caller")
}

/// A statement granting `action` to `principal` with NO `FunctionUrlAuthType` condition on it,
/// which is the grant a client writes when it scopes the permission to no kind of URL.
fn unscoped(sid: &str, action: &str, principal: &str) -> Value {
    json!({
        "StatementId": sid,
        "Action": action,
        "Principal": principal,
    })
}

/// Create the function `name`, bring the activation the CLOCK owes it forward, and answer
/// nothing: the URL each case configures is its own.
async fn given_function(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    name: &str,
) {
    let created = control(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": HANDLER,
            "Timeout": 20,
            "MemorySize": 512,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(&handler_source())),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case:?}: CreateFunction must succeed, got {}",
        created.summary()
    );
    make_activation_due(engine);
}

/// One anonymous GET of `endpoint`, presenting no credential at all.
async fn anonymous(router: &MultiServiceRouter, endpoint: &Endpoint) -> Answer {
    send(router, "GET", &endpoint.host, "/probe", &[], &[]).await
}

/// The whole answer a served request owes: the function's own body, from the run.
fn assert_served(case: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.text()),
        (200, SERVED_BODY.to_string()),
        "case {case:?}: expected the function's own answer, got {}",
        answer.summary()
    );
}

/// The whole answer a refused request owes: the authorizer's `403` document, its class, and
/// nothing of the function's own answer in it.
fn assert_refused(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 403,
        "case {case:?}: expected HTTP 403, got {}",
        answer.summary()
    );
    assert_eq!(
        answer.json(),
        json!({ "Message": AUTHORIZER_FORBIDDEN_MESSAGE }),
        "case {case:?}: expected the authorizer's own refusal document, got {}",
        answer.text()
    );
    assert_eq!(
        answer.header("x-amzn-errortype").as_deref(),
        Some(ACCESS_DENIED),
        "case {case:?}: expected the class {ACCESS_DENIED}, got {:?}",
        answer.header("x-amzn-errortype")
    );
    assert!(
        !answer.text().contains(SERVED_BODY),
        "case {case:?}: expected nothing of the function's own answer, got {}",
        answer.summary()
    );
}

/// One row of the grant table: the statements one function's policy carries, and whether the
/// anonymous caller of its `NONE` URL is served.
struct Row {
    case: &'static str,
    /// The function the row stands up, so each row is decided on its own policy.
    function: &'static str,
    /// The statements `AddPermission` writes before the probe.
    statements: Vec<Value>,
    /// Whether the anonymous request is served by the function.
    served: bool,
}

/// The rows, spanning which actions are granted, to which principal, under which condition.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "no grant at all",
            function: "anon-grant-none",
            statements: Vec::new(),
            served: false,
        },
        Row {
            case: "only the endpoint's own action granted to everyone",
            function: "anon-grant-url-only",
            statements: vec![statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE")],
            served: false,
        },
        Row {
            case: "only the invoke action granted to everyone",
            function: "anon-grant-invoke-only",
            statements: vec![statement("invoke", INVOKE_FUNCTION_ACTION, "*", "NONE")],
            served: false,
        },
        Row {
            case: "both actions granted to everyone for the auth type in force",
            function: "anon-grant-both",
            statements: vec![
                statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
                statement("invoke", INVOKE_FUNCTION_ACTION, "*", "NONE"),
            ],
            served: true,
        },
        Row {
            case: "both actions granted to everyone, the invoke grant scoped to no auth type",
            function: "anon-grant-both-unscoped-invoke",
            statements: vec![
                statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
                unscoped("invoke", INVOKE_FUNCTION_ACTION, "*"),
            ],
            served: true,
        },
        Row {
            case: "every action of this service granted to everyone by the wildcard action",
            function: "anon-grant-wildcard-action",
            statements: vec![statement("all", EVERY_LAMBDA_ACTION, "*", "NONE")],
            served: true,
        },
        Row {
            case: "the endpoint's action to everyone, the invoke action to a named role",
            function: "anon-grant-split-principals",
            statements: vec![
                statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
                statement("invoke", INVOKE_FUNCTION_ACTION, &named_role(), "NONE"),
            ],
            served: false,
        },
        Row {
            case: "both actions to everyone, the invoke grant scoped to the OTHER auth type",
            function: "anon-grant-invoke-other-type",
            statements: vec![
                statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
                statement("invoke", INVOKE_FUNCTION_ACTION, "*", "AWS_IAM"),
            ],
            served: false,
        },
    ]
}

/// RULE: a `NONE` function URL serves the anonymous public exactly while the function's own
/// policy grants the wildcard principal BOTH actions such a request is performed under; one of
/// them alone, a grant naming another principal, and a grant scoped to the other auth type
/// each leave it refused.
#[tokio::test]
async fn an_anonymous_caller_needs_both_the_endpoint_and_the_invoke_grant() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    for row in rows() {
        given_function(&router, &engine, row.case, row.function).await;
        let endpoint =
            given_configured_url(&router, row.function, None, "NONE", &Value::Null).await;
        for statement in &row.statements {
            grant(&router, row.function, None, statement).await;
        }
        let answer = anonymous(&router, &endpoint).await;
        if row.served {
            assert_served(row.case, &answer);
        } else {
            assert_refused(row.case, &answer);
        }
    }
}

/// RULE: the decision is taken per request off the STORED policy, so taking either of the two
/// grants away closes the URL again on the very next request — however often that request is
/// repeated — and granting it back opens the same published address with no re-create.
#[tokio::test]
async fn revoking_either_grant_closes_the_url_on_the_next_request() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "anon-grant-revoked";
    given_function(&router, &engine, "the revocation series", function).await;
    let endpoint = given_configured_url(&router, function, None, "NONE", &Value::Null).await;

    // (the statement id, the statement it writes, the case taking it away stands for)
    let grants = [
        (
            "url",
            statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
            "the wildcard grant of the endpoint's own action taken away",
        ),
        (
            "invoke",
            statement("invoke", INVOKE_FUNCTION_ACTION, "*", "NONE"),
            "the wildcard grant of the invoke action taken away",
        ),
    ];
    for (_, document, _) in &grants {
        grant(&router, function, None, document).await;
    }

    for (revoked, document, case) in &grants {
        assert_served(
            &format!("{case}: before the revocation"),
            &anonymous(&router, &endpoint).await,
        );
        let removed = control(
            &router,
            "DELETE",
            &format!("{FUNCTIONS_URI}/{function}/policy/{revoked}"),
            &Value::Null,
        )
        .await;
        assert_eq!(
            removed.status, 204,
            "case {case:?}: RemovePermission({revoked:?}) must succeed, got {}",
            removed.summary()
        );
        // Three consecutive requests: the refusal is the state of the policy and not one
        // answer the endpoint happened to give.
        for attempt in 1..=3 {
            let answer = anonymous(&router, &endpoint).await;
            assert_refused(
                &format!("{case}: request {attempt} after the revocation"),
                &answer,
            );
        }
        // Granted back: the SAME published address serves again, with no re-create.
        grant(&router, function, None, document).await;
        assert_served(
            &format!("{case}: granted back again"),
            &anonymous(&router, &endpoint).await,
        );
    }
}

/// RULE: the policy that decides is the one of the QUALIFIER the URL is attached to, so an
/// alias-attached URL needs both grants on the ALIAS — a pair of grants made at the function
/// level admits nobody through it.
#[tokio::test]
async fn an_alias_attached_url_needs_both_grants_on_the_alias() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);
    let function = "anon-grant-alias";
    let case = "an alias-attached URL";
    given_function(&router, &engine, case, function).await;
    let published = control(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/versions"),
        &Value::Null,
    )
    .await;
    assert_eq!(
        published.status, 201,
        "case {case:?}: PublishVersion must succeed, got {}",
        published.summary()
    );
    let version = published
        .json()
        .get("Version")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: PublishVersion must answer a Version, got {}",
                published.summary()
            )
        });
    let alias = control(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{function}/aliases"),
        &json!({ "Name": "live", "FunctionVersion": version }),
    )
    .await;
    assert_eq!(
        alias.status, 201,
        "case {case:?}: CreateAlias must succeed, got {}",
        alias.summary()
    );
    let endpoint =
        given_configured_url(&router, function, Some("live"), "NONE", &Value::Null).await;

    // Both grants, at the FUNCTION level: the alias the URL is attached to carries neither.
    for statement in [
        statement("url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
        statement("invoke", INVOKE_FUNCTION_ACTION, "*", "NONE"),
    ] {
        grant(&router, function, None, &statement).await;
    }
    assert_refused(
        &format!("{case}: both grants made at the function level"),
        &anonymous(&router, &endpoint).await,
    );

    // The endpoint's own action on the alias: still short of the invoke grant there.
    grant(
        &router,
        function,
        Some("live"),
        &statement("alias-url", INVOKE_FUNCTION_URL_ACTION, "*", "NONE"),
    )
    .await;
    assert_refused(
        &format!("{case}: only the endpoint's action granted on the alias"),
        &anonymous(&router, &endpoint).await,
    );

    // Both on the alias: served, by the function.
    grant(
        &router,
        function,
        Some("live"),
        &statement("alias-invoke", INVOKE_FUNCTION_ACTION, "*", "NONE"),
    )
    .await;
    assert_served(
        &format!("{case}: both actions granted on the alias"),
        &anonymous(&router, &endpoint).await,
    );
}
