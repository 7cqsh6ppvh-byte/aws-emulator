// SPDX-License-Identifier: CC0-1.0

//! What a user-pool trigger whose invocation produced NO ANSWER from the function leaves the
//! operation that fired it to report.
//!
//! RULE: an invocation of a pool's configured trigger function that Lambda did not complete —
//! one it refused, one it throttled, and one Amazon Cognito gave up on at its own trigger
//! deadline — is not a function's verdict, so the operation that fired the trigger answers its
//! modelled `UnexpectedLambdaException` ("Amazon Cognito encounters an unexpected exception
//! with Lambda", this service's model, HTTP 400) stating `<Trigger> invocation failed due to
//! error <error>.` — fixed text around the ERROR the invocation failed with, whose variable
//! parts are the `LambdaConfig` member being invoked and the error class Lambda refused it
//! with (or the socket timeout for the deadline). Nothing of the pool's configuration is
//! quoted into it: the function's own ARN is not part of the sentence. A function that RAN and
//! reported an error is a different thing and keeps its own sentence (`<Trigger> failed with
//! error …`, the suites that own that rule).
//!
//! The rows span what the rule generalises over: WHICH `LambdaConfig` member failed — a
//! gating one, a following one and a token generation's — and WHICH class the invocation
//! failed with: the authorization failure of a function whose policy admits this service
//! nothing, the throttle of a function reserving no concurrency at all, and Amazon Cognito's
//! own deadline. The sibling suite `crate::trigger_invoke_permission` owns the policy
//! decision itself; what these rows add is that the SENTENCE is the same template whichever
//! member failed and whichever class failed it.
//!
//! Every row runs against a REAL `python3.12` deployment package: Cognito and Lambda are
//! mounted on one engine, as the assembled emulator mounts them, so a refusal read back here
//! is a refusal this emulator's own Lambda produced. Nothing asserts a value baked into the
//! service: the pool id, the client id and the function ARN all come back from the state the
//! setup calls created.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pre_token_generation_overrides::{
    cognito, grouped_user, ok, pool_with_client, router, running_function, GOOD_PASSWORD,
};
use crate::trigger_invoke_permission::STATEMENT_ID;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// Where Lambda's function resources are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// Where Lambda's concurrency reservation of a function is bound
/// (`smithy_query(query="operation",operation="PutFunctionConcurrency")`).
const CONCURRENCY_FUNCTIONS_URI: &str = "/2017-10-31/functions";

/// The modelled error an operation reports for a trigger invocation that produced no answer.
const UNEXPECTED_LAMBDA: &str = "UnexpectedLambdaException";

/// The class Lambda refuses an invocation no policy in force on the function admits.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// The class Lambda throttles an invocation with: "Lambda returns `TooManyRequestsException`
/// if running the function would cause you to exceed a concurrency limit" (Lambda's `Invoke`).
const TOO_MANY_REQUESTS: &str = "TooManyRequestsException";

/// The error Amazon Cognito reports for an invocation it gave up on at its own trigger
/// deadline, whatever the function's own timeout is.
const SOCKET_TIMEOUT: &str = "Socket timeout while invoking Lambda function";

/// How long the function of the deadline row sleeps: longer than Amazon Cognito's own
/// five-second trigger deadline and shorter than the function's own timeout, so the deadline
/// that ends the invocation is Cognito's.
const SLEEP_SECONDS: u64 = 7;

/// A handler that answers the event it was handed, which is what lets the stage through.
const PASSING_HANDLER: &str = r#"
def lambda_handler(event, context):
    return event
"#;

/// A handler that does not answer inside Amazon Cognito's trigger deadline.
const SLEEPING_HANDLER: &str = r#"
import time


def lambda_handler(event, context):
    time.sleep(SLEEP_SECONDS)
    return event
"#;

/// A SigV4 `Authorization` whose credential scope names Lambda, which is what routes the
/// request. The signature is never checked here.
fn lambda_authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/lambda/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Lambda `restJson1` call, as its status and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(body) => Bytes::from(body.to_string()),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", lambda_authorization())
        .body(payload)
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code of a Cognito error body (`__type`), without its namespace, and its message.
fn refusal(body: &Value) -> (String, String) {
    (
        body.get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string(),
        body.get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

/// The sentence a trigger whose invocation produced no answer carries — written out here
/// rather than built from the service's own helper, so the wording has something to be wrong
/// about.
fn invocation_failed(trigger: &str, error: &str) -> String {
    format!("{trigger} invocation failed due to error {error}.")
}

/// Take Amazon Cognito's invocation grant off `name`'s resource-based policy, so Lambda
/// refuses the invocation of it as unauthorized.
async fn revoke_cognito_trigger_invoke(router: &MultiServiceRouter, name: &str) {
    let (status, answered) = lambda(
        router,
        "DELETE",
        &format!("{FUNCTIONS_URI}/{name}/policy/{STATEMENT_ID}"),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "RemovePermission({name:?}) must succeed, got {status} with {answered}"
    );
}

/// Reserve `reserved` simultaneous executions for `name`, which is the number of invocations
/// Lambda admits before it throttles them.
async fn reserve_concurrency(router: &MultiServiceRouter, name: &str, reserved: i32) {
    let (status, answered) = lambda(
        router,
        "PUT",
        &format!("{CONCURRENCY_FUNCTIONS_URI}/{name}/concurrency"),
        Some(&json!({ "ReservedConcurrentExecutions": reserved })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "PutFunctionConcurrency({name:?}, {reserved}) must succeed, got {status} with {answered}"
    );
}

/// Release the reservation on `name`, so its invocations are admitted again.
async fn release_concurrency(router: &MultiServiceRouter, name: &str) {
    let (status, answered) = lambda(
        router,
        "DELETE",
        &format!("{CONCURRENCY_FUNCTIONS_URI}/{name}/concurrency"),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "DeleteFunctionConcurrency({name:?}) must succeed, got {status} with {answered}"
    );
}

/// Which `LambdaConfig` member a row fails the invocation of, which is the name the refusal's
/// sentence states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// The trigger that GATES a registration.
    PreSignUp,
    /// The trigger that FOLLOWS a confirmation.
    PostConfirmation,
    /// The trigger that GATES a sign-in.
    PreAuthentication,
    /// The trigger a token generation fires, configured through its own version member.
    PreTokenGeneration,
}

impl Member {
    /// The trigger name a failure of this member states.
    fn trigger(self) -> &'static str {
        match self {
            Self::PreSignUp => "PreSignUp",
            Self::PostConfirmation => "PostConfirmation",
            Self::PreAuthentication => "PreAuthentication",
            Self::PreTokenGeneration => "PreTokenGeneration",
        }
    }

    /// The `LambdaConfig` a pool configures this member with, around `function_arn`.
    fn lambda_config(self, function_arn: &str) -> Value {
        match self {
            Self::PreTokenGeneration => json!({
                "PreTokenGenerationConfig": {
                    "LambdaVersion": "V1_0",
                    "LambdaArn": function_arn,
                },
            }),
            member => json!({ member.trigger(): function_arn }),
        }
    }
}

/// Drive the operation that fires `member`'s trigger in `user_pool_id` for the account
/// `username`, and answer what it responded with.
async fn fire(
    router: &MultiServiceRouter,
    member: Member,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
) -> (u16, Value) {
    match member {
        Member::PreSignUp => {
            cognito(
                router,
                "SignUp",
                &json!({
                    "ClientId": client_id,
                    "Username": username,
                    "Password": GOOD_PASSWORD,
                }),
            )
            .await
        }
        Member::PostConfirmation => {
            // The registration itself fires no trigger in this pool, so the account it
            // leaves behind is what the confirmation below is about.
            ok(
                router,
                "SignUp",
                &json!({
                    "ClientId": client_id,
                    "Username": username,
                    "Password": GOOD_PASSWORD,
                }),
            )
            .await;
            cognito(
                router,
                "AdminConfirmSignUp",
                &json!({ "UserPoolId": user_pool_id, "Username": username }),
            )
            .await
        }
        Member::PreAuthentication | Member::PreTokenGeneration => {
            grouped_user(router, user_pool_id, username).await;
            cognito(
                router,
                "AdminInitiateAuth",
                &json!({
                    "UserPoolId": user_pool_id,
                    "ClientId": client_id,
                    "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
                    "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
                }),
            )
            .await
        }
    }
}

/// RULE: whichever `LambdaConfig` member's invocation Lambda refuses, the refusal names THAT
/// member and the class the invocation failed with, in one template.
#[tokio::test]
async fn an_invocation_lambda_refuses_names_the_trigger_and_the_class() {
    let router = router();
    let name = "unauthorized-trigger";
    let function_arn = running_function(&router, name, PASSING_HANDLER).await;
    // The grant Amazon Cognito's own invocation needs is taken away again, so every row below
    // is an invocation Lambda refuses as unauthorized.
    revoke_cognito_trigger_invoke(&router, name).await;

    let members = [
        Member::PreSignUp,
        Member::PostConfirmation,
        Member::PreAuthentication,
        Member::PreTokenGeneration,
    ];
    for (index, member) in members.into_iter().enumerate() {
        let case = member.trigger();
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("refused-trigger-{index}"),
            member.lambda_config(&function_arn),
        )
        .await;
        let username = format!("subject{index}");
        let (status, answered) =
            fire(&router, member, &user_pool_id, &client_id, &username).await;
        let (code, message) = refusal(&answered);
        assert_eq!(
            (status, code.as_str()),
            (400, UNEXPECTED_LAMBDA),
            "case {case:?}: expected the operation to report an unexpected Lambda failure, \
             got {status} {code:?} with {answered}"
        );
        assert_eq!(
            message,
            invocation_failed(member.trigger(), ACCESS_DENIED),
            "case {case:?}: expected the refusal to name the trigger and the class the \
             invocation failed with, got {message:?}"
        );
    }
}

/// RULE: a function reserving no concurrency at all throttles the invocation, which is the
/// throttle's own class in the same sentence — and releasing the reservation lets the very
/// same call through, so what the refusal reported was the invocation and not the function.
#[tokio::test]
async fn a_throttled_invocation_names_the_throttles_own_class() {
    let router = router();
    let name = "throttled-trigger";
    let function_arn = running_function(&router, name, PASSING_HANDLER).await;
    let (user_pool_id, client_id) = pool_with_client(
        &router,
        "throttled-trigger-pool",
        json!({ "PreSignUp": function_arn }),
    )
    .await;

    // Nothing may run: "the number of simultaneous executions to reserve for the function"
    // (Lambda's `PutFunctionConcurrency`) is zero, so the invocation is throttled instead of
    // reaching the function.
    reserve_concurrency(&router, name, 0).await;
    let case = "a trigger function reserving no concurrency";
    let throttled = "throttled-registrant";
    let (status, answered) = cognito(
        &router,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": throttled,
            "Password": GOOD_PASSWORD,
        }),
    )
    .await;
    let (code, message) = refusal(&answered);
    assert_eq!(
        (status, code.as_str()),
        (400, UNEXPECTED_LAMBDA),
        "case {case:?}: expected the registration to be refused as an unexpected Lambda \
         failure, got {status} {code:?} with {answered}"
    );
    assert_eq!(
        message,
        invocation_failed("PreSignUp", TOO_MANY_REQUESTS),
        "case {case:?}: expected the refusal to name the throttle's own class, got {message:?}"
    );
    // The trigger GATES the registration, so the throttled call registered nobody.
    let (status, read) = cognito(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": throttled }),
    )
    .await;
    assert_ne!(
        status, 200,
        "case {case:?}: expected the throttled registration to store no account, got {read}"
    );

    // Released, the same registration is served.
    release_concurrency(&router, name).await;
    let case = "the same function once the reservation is released";
    let served = "released-registrant";
    let (status, answered) = cognito(
        &router,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": served,
            "Password": GOOD_PASSWORD,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the registration to be served, got {status} with {answered}"
    );
}

/// RULE: an invocation Amazon Cognito gave up on at its own trigger deadline carries the
/// socket timeout in that same sentence, whatever the function's own timeout allows.
#[tokio::test]
async fn an_invocation_past_cognitos_deadline_reports_the_socket_timeout() {
    let router = router();
    let name = "stalling-trigger";
    let source = SLEEPING_HANDLER.replace("SLEEP_SECONDS", &SLEEP_SECONDS.to_string());
    let function_arn = running_function(&router, name, &source).await;
    let (user_pool_id, client_id) = pool_with_client(
        &router,
        "stalling-trigger-pool",
        json!({ "PreSignUp": function_arn }),
    )
    .await;

    let case = "a trigger function that does not answer inside the trigger deadline";
    let username = "stalled-registrant";
    let (status, answered) = cognito(
        &router,
        "SignUp",
        &json!({
            "ClientId": client_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
        }),
    )
    .await;
    let (code, message) = refusal(&answered);
    assert_eq!(
        (status, code.as_str()),
        (400, UNEXPECTED_LAMBDA),
        "case {case:?}: expected the registration to be refused as an unexpected Lambda \
         failure, got {status} {code:?} with {answered}"
    );
    assert_eq!(
        message,
        invocation_failed("PreSignUp", SOCKET_TIMEOUT),
        "case {case:?}: expected the refusal to report the invocation's own timeout, got \
         {message:?}"
    );
    let (status, read) = cognito(
        &router,
        "AdminGetUser",
        &json!({ "UserPoolId": user_pool_id, "Username": username }),
    )
    .await;
    assert_ne!(
        status, 200,
        "case {case:?}: expected the stalled registration to store no account, got {read}"
    );
}
