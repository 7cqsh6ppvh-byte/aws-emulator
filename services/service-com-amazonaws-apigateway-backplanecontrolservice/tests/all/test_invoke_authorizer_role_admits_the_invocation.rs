// SPDX-License-Identifier: CC0-1.0

//! `TestInvokeAuthorizer` against an authorizer whose `authorizerCredentials` names an invoke
//! role: WHICH records decide the invocation, and WHOSE answer the simulation then reports.
//!
//! THE RULE UNDER TEST, one level above the recorded case:
//!
//! > `Authorizer$authorizerCredentials` is "the required credentials as an IAM role for API
//! > Gateway to invoke the authorizer. To specify an IAM role for API Gateway to assume, use
//! > the role's Amazon Resource Name (ARN). To use resource-based permissions on the Lambda
//! > function, specify null" — so the two mechanisms are ALTERNATIVES: an authorizer of either
//! > Lambda type (`TOKEN` or `REQUEST`, both of which "receive the caller's identity" through a
//! > function the authorizer's `authorizerUri` names) that names a role has its function
//! > invoked UNDER that role, and the invocation is made exactly when the permissions IN FORCE
//! > on that role allow `lambda:InvokeFunction` on that function — whatever form states them,
//! > wherever IAM holds the role — beside a trust policy admitting the API Gateway service
//! > principal; the function's own resource-based policy decides nothing for such an
//! > authorizer, and is the only grant for one naming no role. A simulated execution then
//! > reports what the invocation PRODUCED: the function's own `principalId` and
//! > `policyDocument`, with `clientStatus` 0 — "value is 0 if the authorizer succeeded" —
//! > whichever way that document decided the simulated method, and a call whose role admits no
//! > invocation reports no decision at all, at the status of the gateway response a client
//! > would have met.
//!
//! The rows differ along what the rule generalises over: the FORM the role's permission takes
//! (embedded in the role, or in a customer-managed policy attached to it; the exact action on
//! the exact function, a service-wide wildcard, an allow its own policy then denies), WHERE IAM
//! holds the role (at the account root, beneath a path), WHICH Lambda authorizer type names it,
//! and WHAT the invoked function answered (an `Allow` document and a `Deny` one, which are two
//! decisions rather than a decision and a failure). The two rows that pair a function granting
//! `apigateway.amazonaws.com` the invocation with and without a role are what pin the
//! alternatives apart: the grant admits the authorizer naming no role and does nothing at all
//! for the one naming a powerless one.
//!
//! What [`crate::test_invoke_authorizer_invoke_role`] already pins, and this suite does not
//! repeat: which HALF of one role's configuration admits the invocation — its trust
//! relationship, the action its one embedded statement allows and the resource it allows it on
//! — each varied on its own. The harness is read from there rather than written again.
//!
//! Only a cross-service suite can pin this: the api and the authorizer record are API
//! Gateway's, the function, its run and its resource policy are AWS Lambda's, and the role, its
//! trust policy, its embedded policy and the managed policy attached to it are IAM's, all on
//! ONE engine, as `core/router/src/lib.rs` mounts them.

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::time::Instant;

use crate::sns_service_integration::xml_element;
use crate::test_invoke_authorizer_invoke_role::{
    accepted, apigw, emulator, iam, lambda, member, package, trusting, Answered, INVOKE_ACTION,
    LOOK, NOT_ASKED, REGION, SERVICE_PRINCIPAL, SUCCEEDED, WAIT,
};

/// The function every authorizer of the api below names, the execution role a created function
/// carries, and the handler its package declares.
const FUNCTION: &str = "role-admitted-authorizer";
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/lambda-exec";
const HANDLER: &str = "lambda_function.lambda_handler";

/// The header every authorizer below declares as its identity source.
const IDENTITY_HEADER: &str = "Authorization";

/// The two tokens the authorizer's own handler answers differently for: they are the handler's
/// inputs, not values read back from anything.
const ALLOW_TOKEN: &str = "allow-me";
const DENY_TOKEN: &str = "deny-me";

/// The two Lambda authorizer types, each of which IS a function this rule covers.
const TOKEN: &str = "TOKEN";
const REQUEST: &str = "REQUEST";

/// The action the authorizer's returned document is evaluated for, which is what an authorizer
/// "returns an IAM policy" about.
const INVOKE_METHOD_ACTION: &str = "execute-api:Invoke";

/// The authorizer's function: it reads the token it was presented — out of the
/// `authorizationToken` a `TOKEN` event carries, and out of the headers a `REQUEST` event
/// describes the method request with — and returns a policy that ALLOWS the simulated method
/// for one token and explicitly DENIES it for every other, publishing which event it was handed
/// so a row that reached it is told from one that did not by the function's own answer.
const HANDLER_SOURCE: &str = r#"
def _presented(event):
    token = event.get("authorizationToken")
    if token is not None:
        return token
    headers = event.get("headers") or {}
    for name, value in headers.items():
        if name.lower() == "authorization":
            return value
    return ""


def lambda_handler(event, context):
    token = _presented(event)
    effect = "Allow" if token == "allow-me" else "Deny"
    return {
        "principalId": "principal-" + (token or "anonymous"),
        "policyDocument": {
            "Version": "2012-10-17",
            "Statement": [
                {
                    "Action": "execute-api:Invoke",
                    "Effect": effect,
                    "Resource": event["methodArn"],
                }
            ],
        },
        "context": {"eventType": event.get("type", "")},
    }
"#;

/// WHERE the permission in force on a row's role is stated: embedded in the role itself, or in a
/// customer-managed policy of the account attached to it. A role is allowed an action by the
/// permissions in force on it, not by one particular way of writing them down.
#[derive(Clone, Copy, Debug)]
enum Grant {
    /// `PutRolePolicy`: the document the role embeds.
    Embedded,
    /// `CreatePolicy` + `AttachRolePolicy`: a document of the account, attached to the role.
    Attached,
}

/// One statement of such a document: its effect, its action and the resource it names, where
/// [`FUNCTION_RESOURCE`] stands for the authorizer function's own ARN.
type Statement = (&'static str, &'static str, &'static str);

/// The placeholder a row's statement names the authorizer function's own ARN by, resolved once
/// the function is created.
const FUNCTION_RESOURCE: &str = "{function}";

/// A role of this account: the name and the path IAM holds it under, the principal its trust
/// policy admits, where its permission is stated and what that permission says.
#[derive(Debug)]
struct RoleSpec {
    name: &'static str,
    path: &'static str,
    trusts: &'static str,
    grant: Grant,
    statements: &'static [Statement],
}

/// What one row's authorizer names as its `authorizerCredentials`.
#[derive(Debug)]
enum Credentials {
    /// The role it names, held as [`RoleSpec`] describes.
    Role(RoleSpec),
    /// No credentials at all — "to use resource-based permissions on the Lambda function,
    /// specify null" — so the FUNCTION's own policy is the only grant.
    None,
}

/// What a simulation of one row's authorizer owes.
#[derive(Debug)]
enum Owed {
    /// The invocation was made, so the function's own return value is the report: this is the
    /// `Effect` of the document it returned for the row's token.
    Decided { effect: &'static str },
    /// The role admits no invocation, so there is no decision at all and the log says which
    /// reading withheld the call.
    NotAsked,
}

/// One row: how its authorizer is wired, what the request presents and what the simulation owes.
#[derive(Debug)]
struct Row {
    case: &'static str,
    /// The `name` the row's own authorizer is created with, and its `type`.
    name: &'static str,
    kind: &'static str,
    credentials: Credentials,
    /// Whether the FUNCTION's resource policy grants `apigateway.amazonaws.com` the invocation
    /// for this row's authorizer, which an authorizer naming a role is not admitted by.
    function_grant: bool,
    /// The value the simulated request carries at the authorizer's identity source.
    presented: &'static str,
    owed: Owed,
}

/// Every row: the forms a role's permission can take, the places IAM can hold it, both Lambda
/// authorizer types, and the two documents the invoked function answers with — beside the
/// function grant that admits only the authorizer naming no role.
const ROWS: &[Row] = &[
    Row {
        case: "a managed policy attached to the role allows the invocation of this function",
        name: "attached-policy-grant",
        kind: TOKEN,
        credentials: Credentials::Role(RoleSpec {
            name: "apigw-attached-invoker",
            path: "/",
            trusts: SERVICE_PRINCIPAL,
            grant: Grant::Attached,
            statements: &[("Allow", INVOKE_ACTION, FUNCTION_RESOURCE)],
        }),
        function_grant: false,
        presented: ALLOW_TOKEN,
        owed: Owed::Decided { effect: "Allow" },
    },
    Row {
        case: "an embedded service-wide wildcard action, on the token the function denies",
        name: "wildcard-action-grant",
        kind: TOKEN,
        credentials: Credentials::Role(RoleSpec {
            name: "apigw-wildcard-invoker",
            path: "/",
            trusts: SERVICE_PRINCIPAL,
            grant: Grant::Embedded,
            statements: &[("Allow", "lambda:*", "*")],
        }),
        function_grant: false,
        presented: DENY_TOKEN,
        owed: Owed::Decided { effect: "Deny" },
    },
    Row {
        case: "a REQUEST authorizer under a role IAM holds beneath a path",
        name: "request-authorizer-under-a-path",
        kind: REQUEST,
        credentials: Credentials::Role(RoleSpec {
            name: "apigw-path-held-invoker",
            path: "/service-role/",
            trusts: SERVICE_PRINCIPAL,
            grant: Grant::Embedded,
            statements: &[("Allow", INVOKE_ACTION, FUNCTION_RESOURCE)],
        }),
        function_grant: false,
        presented: ALLOW_TOKEN,
        owed: Owed::Decided { effect: "Allow" },
    },
    Row {
        case: "a role whose own policy denies the invocation it also allows",
        name: "denied-by-its-own-policy",
        kind: TOKEN,
        credentials: Credentials::Role(RoleSpec {
            name: "apigw-self-denied-invoker",
            path: "/",
            trusts: SERVICE_PRINCIPAL,
            grant: Grant::Embedded,
            statements: &[
                ("Allow", INVOKE_ACTION, "*"),
                ("Deny", INVOKE_ACTION, FUNCTION_RESOURCE),
            ],
        }),
        function_grant: false,
        presented: ALLOW_TOKEN,
        owed: Owed::NotAsked,
    },
    Row {
        case: "a powerless role, on a function that grants this authorizer the invocation",
        name: "powerless-role-on-a-granting-function",
        kind: TOKEN,
        credentials: Credentials::Role(RoleSpec {
            name: "apigw-powerless-invoker",
            path: "/",
            trusts: SERVICE_PRINCIPAL,
            grant: Grant::Embedded,
            statements: &[("Allow", "logs:PutLogEvents", "*")],
        }),
        function_grant: true,
        presented: ALLOW_TOKEN,
        owed: Owed::NotAsked,
    },
    Row {
        case: "no credentials at all, on that same granting function",
        name: "granted-without-a-role",
        kind: TOKEN,
        credentials: Credentials::None,
        function_grant: true,
        presented: ALLOW_TOKEN,
        owed: Owed::Decided { effect: "Allow" },
    },
];

/// An identity-based document stating `statements`, with `{function}` resolved to `function_arn`.
fn document(statements: &[Statement], function_arn: &str) -> String {
    let stated: Vec<Value> = statements
        .iter()
        .map(|(effect, action, resource)| {
            let resource = if *resource == FUNCTION_RESOURCE {
                function_arn
            } else {
                resource
            };
            json!({ "Effect": effect, "Action": action, "Resource": resource })
        })
        .collect();
    json!({ "Version": "2012-10-17", "Statement": stated }).to_string()
}

/// Hold the row's role through IAM's OWN API — its trust policy and its permission are records
/// IAM answers for, not values this suite asserts against itself — and answer the ARN IAM
/// reports it under, which is the value the authorizer then names.
async fn held_role(
    router: &MultiServiceRouter,
    case: &str,
    spec: &RoleSpec,
    function_arn: &str,
) -> String {
    let name = spec.name;
    let created = iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name),
            ("Path", spec.path),
            ("AssumeRolePolicyDocument", &trusting(spec.trusts)),
        ],
    )
    .await;
    let role_arn = xml_element(&created, "Arn")
        .unwrap_or_else(|| panic!("setup {case:?}: CreateRole answered no Arn: {created}"));
    let stated = document(spec.statements, function_arn);
    match spec.grant {
        Grant::Embedded => {
            iam(
                router,
                "PutRolePolicy",
                &[
                    ("RoleName", name),
                    ("PolicyName", "invoke-the-authorizer"),
                    ("PolicyDocument", &stated),
                ],
            )
            .await;
        }
        Grant::Attached => {
            let policy_name = format!("{name}-invoke");
            let created = iam(
                router,
                "CreatePolicy",
                &[
                    ("PolicyName", &policy_name),
                    ("PolicyDocument", &stated),
                ],
            )
            .await;
            let policy_arn = xml_element(&created, "Arn").unwrap_or_else(|| {
                panic!("setup {case:?}: CreatePolicy answered no Arn: {created}")
            });
            iam(
                router,
                "AttachRolePolicy",
                &[("RoleName", name), ("PolicyArn", &policy_arn)],
            )
            .await;
        }
    }
    role_arn
}

/// Create the authorizer's function and answer its ARN, once Lambda reports it `Active`.
///
/// It carries NO resource policy of its own: the grant a row asks for is added for that row's
/// own authorizer ([`grant`]), so a row naming a role is decided by the role alone.
async fn active_function(router: &MultiServiceRouter) -> String {
    let (status, created) = lambda(
        router,
        "POST",
        "/2015-03-31/functions",
        Some(json!({
            "FunctionName": FUNCTION,
            "Role": EXECUTION_ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": 10,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(package(HANDLER_SOURCE)),
            },
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup CreateFunction: expected HTTP 201, got {status} with {created}"
    );
    let arn = member("CreateFunction", &created, "FunctionArn");
    // The span a created function spends coming up is AWS Lambda's own, so this waits on the
    // CONDITION — looking again until the function reports `Active` — rather than on a span.
    let giving_up_at = Instant::now() + WAIT;
    loop {
        let (_, configuration) = lambda(
            router,
            "GET",
            &format!("/2015-03-31/functions/{FUNCTION}/configuration"),
            None,
        )
        .await;
        if configuration.get("State").and_then(Value::as_str) == Some("Active") {
            return arn;
        }
        assert!(
            Instant::now() < giving_up_at,
            "setup CreateFunction: the function never became Active, last read {configuration}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Grant `apigateway.amazonaws.com` the invocation of the function through the FUNCTION's own
/// resource policy, narrowed by `aws:SourceArn` to ONE authorizer of the api.
async fn grant(router: &MultiServiceRouter, case: &str, api: &str, authorizer: &str) {
    let (status, granted) = lambda(
        router,
        "POST",
        &format!("/2015-03-31/functions/{FUNCTION}/policy"),
        Some(json!({
            "StatementId": format!("apigateway-invoke-{authorizer}"),
            "Action": INVOKE_ACTION,
            "Principal": SERVICE_PRINCIPAL,
            "SourceArn": format!(
                "arn:aws:execute-api:{REGION}:{account}:{api}/authorizers/{authorizer}",
                account = engine::emulator_account_id(),
            ),
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "setup {case:?}: AddPermission expected HTTP 201, got {status} with {granted}"
    );
}

/// Simulate `authorizer` of `api` for a request presenting `token` at the identity source every
/// authorizer below declares — the call a client makes to test an authorizer.
async fn simulate(
    router: &MultiServiceRouter,
    api: &str,
    authorizer: &str,
    token: &str,
) -> Answered {
    apigw(
        router,
        "POST",
        &format!("/restapis/{api}/authorizers/{authorizer}"),
        Some(json!({
            "pathWithQueryString": "/orders",
            "headers": { IDENTITY_HEADER: token },
        })),
    )
    .await
}

/// The `Statement` member `name` of the policy document the simulation reported, or the empty
/// text where it reported no policy at all.
fn policy_member(reported: &Value, name: &str) -> String {
    reported
        .get("policy")
        .and_then(Value::as_str)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .map(|policy| policy["Statement"][0][name].clone())
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The single value the simulation published under `key` of its authorization response.
fn published(reported: &Value, key: &str) -> Option<String> {
    reported
        .get("authorization")
        .and_then(|values| values.get(key))
        .and_then(Value::as_array)
        .and_then(|values| values.first())
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// RULE: an authorizer naming an invoke role is invoked UNDER that role — so the permissions in
/// force on the role admit the invocation however they are stated and wherever IAM holds it,
/// the function's own resource policy decides nothing for it, and what the simulation reports is
/// the invoked function's own answer.
#[tokio::test]
async fn an_authorizer_is_invoked_under_the_role_its_record_names() {
    let router = emulator();
    let function_arn = active_function(&router).await;
    let authorizer_uri = format!(
        "arn:aws:apigateway:{REGION}:lambda:path/2015-03-31/functions/{function_arn}/invocations"
    );
    let api = accepted(
        &router,
        "CreateRestApi",
        "POST",
        "/restapis",
        Some(json!({ "name": "authorizer-role-admission-api" })),
        201,
    )
    .await;
    let api = member("CreateRestApi", &api, "id");

    for row in ROWS {
        let case = row.case;
        let credentials = match &row.credentials {
            Credentials::Role(spec) => {
                Some(held_role(&router, case, spec, &function_arn).await)
            }
            Credentials::None => None,
        };
        let mut request = json!({
            "name": row.name,
            "type": row.kind,
            "authorizerUri": authorizer_uri,
            "identitySource": format!("method.request.header.{IDENTITY_HEADER}"),
            // Nothing is held between two simulations, which is what a simulation does anyway;
            // stated so no row can be answered out of a result held for another.
            "authorizerResultTtlInSeconds": 0,
        });
        if let Some(credentials) = &credentials {
            request["authorizerCredentials"] = json!(credentials);
        }
        let created = accepted(
            &router,
            case,
            "POST",
            &format!("/restapis/{api}/authorizers"),
            Some(request),
            201,
        )
        .await;
        let authorizer = member(case, &created, "id");
        // The record the simulation executes, read back through the control plane's own reader,
        // so what the rows differ in is a stored configuration a client can see.
        let read = accepted(
            &router,
            case,
            "GET",
            &format!("/restapis/{api}/authorizers/{authorizer}"),
            None,
            200,
        )
        .await;
        assert_eq!(
            read.get("authorizerCredentials").and_then(Value::as_str),
            credentials.as_deref(),
            "case {case:?}: expected GetAuthorizer to report the stored credentials, got {read}"
        );
        if row.function_grant {
            grant(&router, case, &api, &authorizer).await;
        }

        let answered = simulate(&router, &api, &authorizer, row.presented).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected the simulation to be answered HTTP 200, got {} with {:?}",
            answered.status,
            answered.text()
        );
        let reported = answered.json();
        let log = reported
            .get("log")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        match row.owed {
            Owed::Decided { effect } => {
                assert_eq!(
                    reported.get("clientStatus").and_then(Value::as_i64),
                    Some(SUCCEEDED),
                    "case {case:?}: expected clientStatus {SUCCEEDED} for an authorizer that \
                     produced a decision, got {reported}"
                );
                assert_eq!(
                    reported.get("principalId").and_then(Value::as_str),
                    Some(format!("principal-{}", row.presented).as_str()),
                    "case {case:?}: expected the principal the invoked function named, got \
                     {reported}"
                );
                assert_eq!(
                    (
                        policy_member(&reported, "Effect"),
                        policy_member(&reported, "Action")
                    ),
                    (effect.to_string(), INVOKE_METHOD_ACTION.to_string()),
                    "case {case:?}: expected the document the function returned, got {reported}"
                );
                // The event the function was handed, as the function itself published it: a
                // `REQUEST` authorizer's run is told from a `TOKEN` authorizer's by the
                // document each type is invoked with rather than by this suite's say-so.
                assert_eq!(
                    published(&reported, "eventType"),
                    Some(row.kind.to_string()),
                    "case {case:?}: expected the function's own published event type, got \
                     {reported}"
                );
                assert!(
                    log.contains(&format!("of type {} for the simulated request", row.kind)),
                    "case {case:?}: expected the log to name the type that was started, got \
                     {log:?}"
                );
                // A document that DENIES the simulated method is a decision too: the
                // authorizer succeeded, and the log carries the refusal a client would have met.
                let denied = effect == "Deny";
                assert_eq!(
                    log.contains(
                        "Answered through this API's ACCESS_DENIED gateway response: the client \
                         would have received HTTP 403"
                    ),
                    denied,
                    "case {case:?}: expected the refused leg reported={denied}, got {log:?}"
                );
                assert_eq!(
                    log.contains("Successfully completed execution"),
                    !denied,
                    "case {case:?}: expected the completed leg reported={}, got {log:?}",
                    !denied
                );
            }
            Owed::NotAsked => {
                assert_eq!(
                    reported.get("clientStatus").and_then(Value::as_i64),
                    Some(NOT_ASKED),
                    "case {case:?}: expected clientStatus {NOT_ASKED} for an authorizer whose \
                     role admits no invocation, got {reported}"
                );
                assert_eq!(
                    (
                        reported.get("principalId").and_then(Value::as_str),
                        reported.get("policy").and_then(Value::as_str),
                    ),
                    (None, None),
                    "case {case:?}: expected no return value at all from an authorizer that was \
                     never invoked, got {reported}"
                );
                assert_eq!(
                    published(&reported, "eventType"),
                    None,
                    "case {case:?}: expected nothing published by a function that never ran, got \
                     {reported}"
                );
                // WHICH reading withheld the call, naming the role the api's own record carries
                // and the function it is not allowed to invoke.
                let role_arn = credentials.clone().unwrap_or_default();
                assert!(
                    log.contains(&format!(
                        "Execution failed due to configuration error: the role {role_arn} the \
                         api names for this call is allowed no {INVOKE_ACTION} on {function_arn}"
                    )),
                    "case {case:?}: expected the log to say the role admits no invocation, got \
                     {log:?}"
                );
                assert!(
                    log.contains(
                        "Answered through this API's AUTHORIZER_CONFIGURATION_ERROR gateway \
                         response: the client would have received HTTP 500"
                    ),
                    "case {case:?}: expected the configuration-error response in the log, got \
                     {log:?}"
                );
            }
        }
    }
}
