// SPDX-License-Identifier: CC0-1.0

//! What a user-pool trigger whose configured function DOES NOT EXIST leaves the operation
//! that fired it to report.
//!
//! RULE: Amazon Cognito invokes a trigger's function as its own service principal, so the
//! only document that can admit the invocation is that function's resource-based policy — and
//! a function that is not there carries none, so no document admits this service the invoking
//! action and the invocation is an AUTHORIZATION failure rather than a resolution one. The
//! operation that fired the trigger answers its modelled `UnexpectedLambdaException` ("this
//! exception is thrown when Amazon Cognito encounters an unexpected exception with Lambda",
//! this service's model, HTTP 400) stating `<Trigger> invocation failed due to error
//! AccessDeniedException.`, with the `LambdaConfig` member's name as the only variable part:
//! nothing of the pool's configuration is quoted into it — not the function's ARN, and no
//! version qualifier.
//!
//! The rows span what the rule generalises over:
//!
//! * WHICH `LambdaConfig` member names the absent function — a member that GATES its
//!   operation, one that FOLLOWS its outcome, the one a token generation fires through its own
//!   version member, and the post-authentication member the recorded case used — each with its
//!   own pool, so the sentence names the member the pool configured;
//! * HOW the function comes to be absent — a name nothing was ever created under, that same
//!   name with a version qualifier and with an alias qualifier, and a function that WAS
//!   created and then deleted.
//!
//! The deleted row is also the control: the very same sign-in against the very same pool is
//! SERVED while the function exists and refused once Lambda no longer holds it, so what the
//! refusal reports is the state Lambda is in and not something baked into this service. The
//! sibling suite `crate::trigger_invocation_failure_class` owns the other classes the same
//! template carries (a throttle, Amazon Cognito's own deadline), and
//! `crate::trigger_invoke_permission` owns the policy decision itself.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pre_token_generation_overrides::{
    cognito, grouped_user, ok, pool_with_client, router, running_function, GOOD_PASSWORD,
};

/// The Region every request below is signed for, which is the Region the functions and the
/// pools are created in.
const REGION: &str = "us-east-1";

/// Where Lambda's function resources are bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The modelled error an operation reports for a trigger invocation that produced no answer.
const UNEXPECTED_LAMBDA: &str = "UnexpectedLambdaException";

/// The class an invocation no policy in force on the function admits is refused with, which a
/// function nothing created can never have one of.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// A handler that answers the event it was handed, which is what lets a gated stage through.
const PASSING_HANDLER: &str = r#"
def lambda_handler(event, context):
    return event
"#;

/// The sentence a trigger whose invocation produced no answer carries — written out here
/// rather than built from the service's own helper, so the wording has something to be wrong
/// about.
fn invocation_failed(trigger: &str, error: &str) -> String {
    format!("{trigger} invocation failed due to error {error}.")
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

/// A function ARN in the account and Region this emulator mints them in, naming `resource`
/// (a function name, optionally followed by a `:<version-or-alias>` qualifier).
///
/// Built from the emulator's own account rather than a literal, and well formed for
/// `LambdaConfigType`'s ARN pattern, which admits a qualifier segment.
fn function_arn(resource: &str) -> String {
    format!(
        "arn:aws:lambda:{REGION}:{account}:function:{resource}",
        account = engine::emulator_account_id()
    )
}

/// Delete the function `name` from Lambda, so nothing holds it any more.
async fn delete_function(router: &MultiServiceRouter, name: &str) {
    let request = http::Request::builder()
        .method("DELETE")
        .uri(format!("{FUNCTIONS_URI}/{name}"))
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/lambda/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::new())
        .expect("the test request is well formed");
    let status = router.dispatch(request).await.status().as_u16();
    assert!(
        (200..300).contains(&status),
        "DeleteFunction({name:?}) must succeed, got {status}"
    );
}

/// Which `LambdaConfig` member a row names the absent function in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// The trigger that GATES a registration.
    PreSignUp,
    /// The trigger that FOLLOWS a confirmation.
    PostConfirmation,
    /// The trigger that GATES a sign-in.
    PreAuthentication,
    /// The trigger a COMPLETED sign-in fires before its tokens — the member the recorded
    /// case configured.
    PostAuthentication,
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
            Self::PostAuthentication => "PostAuthentication",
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
        Member::PreAuthentication | Member::PostAuthentication | Member::PreTokenGeneration => {
            grouped_user(router, user_pool_id, username).await;
            sign_in(router, user_pool_id, client_id, username).await
        }
    }
}

/// One admin sign-in of `username`, which is the call the recorded case made.
async fn sign_in(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
) -> (u16, Value) {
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

/// Assert that `answered` is the refusal an absent trigger function earns, and that it quotes
/// nothing of the pool's configuration.
fn assert_absent_function_refusal(
    case: &str,
    trigger: &str,
    configured_arn: &str,
    status: u16,
    answered: &Value,
) {
    let (code, message) = refusal(answered);
    assert_eq!(
        (status, code.as_str()),
        (400, UNEXPECTED_LAMBDA),
        "case {case:?}: expected the operation to report an unexpected Lambda failure, got \
         {status} {code:?} with {answered}"
    );
    assert_eq!(
        message,
        invocation_failed(trigger, ACCESS_DENIED),
        "case {case:?}: expected the refusal to name the trigger and the authorization \
         failure the invocation was refused with, got {message:?}"
    );
    assert!(
        !message.contains("arn:") && !message.contains(configured_arn),
        "case {case:?}: expected the refusal to quote none of the pool's configuration, got \
         {message:?}"
    );
    assert!(
        !message.contains('$'),
        "case {case:?}: expected the refusal to carry no version qualifier, got {message:?}"
    );
}

/// RULE: whichever `LambdaConfig` member names a function nothing created, the operation that
/// fires it reports the authorization failure and names THAT member.
#[tokio::test]
async fn an_absent_trigger_function_is_refused_as_unauthorized_whichever_member_names_it() {
    let router = router();
    let members = [
        Member::PreSignUp,
        Member::PostConfirmation,
        Member::PreAuthentication,
        Member::PostAuthentication,
        Member::PreTokenGeneration,
    ];
    for (index, member) in members.into_iter().enumerate() {
        let case = member.trigger();
        // A name nothing was ever created under, one per row, so no row can be served by
        // another row's function.
        let absent = function_arn(&format!("never-created-{index}"));
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("absent-trigger-{index}"),
            member.lambda_config(&absent),
        )
        .await;
        let username = format!("subject{index}");
        let (status, answered) = fire(&router, member, &user_pool_id, &client_id, &username).await;
        assert_absent_function_refusal(case, member.trigger(), &absent, status, &answered);
    }
}

/// RULE: HOW the configured function comes to be absent does not change the class — a name
/// nothing was created under, that name carrying a version or an alias qualifier, and a
/// function a delete took away are one refusal.
#[tokio::test]
async fn every_form_of_an_absent_function_is_the_same_authorization_failure() {
    let router = router();
    // (case, the ARN the pool's PostAuthentication member names)
    let rows = [
        (
            "a name nothing was ever created under",
            function_arn("never-created-plain"),
        ),
        (
            "that same name with a version qualifier",
            function_arn("never-created-qualified:1"),
        ),
        (
            "that same name with an alias qualifier",
            function_arn("never-created-aliased:live"),
        ),
    ];
    for (index, (case, absent)) in rows.into_iter().enumerate() {
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("absent-form-{index}"),
            json!({ "PostAuthentication": absent }),
        )
        .await;
        let username = format!("formed{index}");
        grouped_user(&router, &user_pool_id, &username).await;
        let (status, answered) = sign_in(&router, &user_pool_id, &client_id, &username).await;
        assert_absent_function_refusal(case, "PostAuthentication", &absent, status, &answered);
    }
}

/// RULE: the same sign-in through the same pool is SERVED while the trigger's function
/// exists and refused as unauthorized once Lambda no longer holds it, so the refusal reports
/// the state Lambda is in.
#[tokio::test]
async fn a_deleted_trigger_function_turns_a_served_sign_in_into_the_same_refusal() {
    let router = router();
    let name = "deleted-trigger";
    let function_arn = running_function(&router, name, PASSING_HANDLER).await;
    let (user_pool_id, client_id) = pool_with_client(
        &router,
        "deleted-trigger-pool",
        json!({ "PostAuthentication": function_arn.clone() }),
    )
    .await;
    grouped_user(&router, &user_pool_id, "persistent").await;

    let case = "a trigger function Lambda holds and runs";
    let (status, answered) = sign_in(&router, &user_pool_id, &client_id, "persistent").await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the sign-in to be served, got {status} with {answered}"
    );
    assert!(
        answered["AuthenticationResult"]["AccessToken"].is_string(),
        "case {case:?}: expected the served sign-in to mint tokens, got {answered}"
    );

    delete_function(&router, name).await;
    let case = "the same function once a delete took it away";
    let (status, answered) = sign_in(&router, &user_pool_id, &client_id, "persistent").await;
    assert_absent_function_refusal(case, "PostAuthentication", &function_arn, status, &answered);
    assert!(
        answered.get("AuthenticationResult").is_none(),
        "case {case:?}: expected the refused sign-in to mint no tokens, got {answered}"
    );
}
