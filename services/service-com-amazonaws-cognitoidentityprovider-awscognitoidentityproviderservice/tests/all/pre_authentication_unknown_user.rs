// SPDX-License-Identifier: CC0-1.0

//! The pre-authentication trigger of a sign-in whose username the pool holds NOBODY under.
//!
//! The rule under test: a pre-authentication trigger "can evaluate and modify user sign-in
//! events" (`LambdaConfigType$PreAuthentication`), and the event is the ATTEMPT — the name
//! the request presented, which the pool either holds a user under or does not. An app
//! client whose `PreventUserExistenceErrors` is `ENABLED` "suppresses messages that might
//! indicate a valid user exists" (`CreateUserPoolClient.PreventUserExistenceErrors`), so
//! such an attempt is not answered as a missing user at all: it reaches the
//! pre-authentication stage for the name presented — the event reporting, through
//! `userNotFound`, that no user is held under it and carrying no user attributes — and the
//! configured function gates it before the attempt is refused as a wrong credential. An app
//! client left on `LEGACY` answers that name with `UserNotFoundException` and reaches no
//! later stage of a sign-in.
//!
//! The suites here:
//!
//! 1. a table over what the rule generalises over — which operation signs in, how the app
//!    client is configured for user-existence errors, whether the pool holds a user under
//!    the name presented, the FORM of that name, the `ClientMetadata` the request assigned
//!    and the pool's Region — asserting both the event the function was handed and the
//!    answer the caller got;
//! 2. that the stage is really a GATE for such an attempt: a function that RAISES refuses
//!    the attempt with the trigger's own failure rather than with the credential refusal,
//!    and a pool configuring no such function invokes nothing and still refuses the
//!    attempt as a wrong credential.
//!
//! The function is a stand-in for AWS Lambda that serves the invocation this service
//! issues and records every event it was handed, so what the assertions read is what this
//! service really sent.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_types::body::SdkBody;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, ErasedServiceDefinition, MultiServiceRouter, OperationContext,
    Service,
};

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// This service's SigV4 signing name, the 4th field of a credential scope.
const SIGNING_NAME: &str = "cognito-idp";

/// The local name of this service's Smithy shape, which is the `X-Amz-Target` prefix a
/// client writes.
const TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService";

/// The emulator's own endpoint, which is what an unsigned client is pointed at.
const EMULATOR_HOST: &str = "127.0.0.1:9297";

/// The credential scope of a request addressed to AWS Lambda, which is what the trigger
/// invocation this service issues carries.
const LAMBDA_SCOPE: &str = "/lambda/aws4_request";

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The one `triggerSource` a pre-authentication event carries.
const PRE_AUTHENTICATION_SOURCE: &str = "PreAuthentication_Authentication";

/// The auth flows every app client below admits, so one client serves every row.
const SIGN_IN_FLOWS: [&str; 3] = [
    "ALLOW_USER_PASSWORD_AUTH",
    "ALLOW_ADMIN_USER_PASSWORD_AUTH",
    "ALLOW_REFRESH_TOKEN_AUTH",
];

/// The username every pool below holds a user under.
const HELD: &str = "held-user";

/// The shared engine every router in one test mounts.
fn engine() -> Arc<engine::InMemoryEngine> {
    Arc::new(engine::InMemoryEngine::new())
}

/// One emulator with this service and the stand-in Lambda mounted over `engine`, and the
/// log of events the stand-in was handed.
fn router(
    engine: &Arc<engine::InMemoryEngine>,
    answers: Answers,
) -> (MultiServiceRouter, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(engine)));
    router.set_request_authentication(false);
    router.register_service(TriggerLambda {
        inner: cognito_idp::EmulatedService::new(Arc::clone(engine)),
        invocation: PreAuthenticationFunction {
            answers,
            seen: Arc::clone(&seen),
        },
    });
    (router, seen)
}

/// Dispatch `operation` with `body`, signed for `region` when one is given and unsigned
/// otherwise, and return the status and JSON response body.
async fn dispatch(
    router: &MultiServiceRouter,
    region: Option<&str>,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let host = match region {
        Some(region) => format!("{SIGNING_NAME}.{region}.amazonaws.com"),
        None => EMULATOR_HOST.to_string(),
    };
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"));
    if let Some(region) = region {
        request = request.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{region}/{SIGNING_NAME}/aws4_request, \
                 SignedHeaders=host;x-amz-date, Signature=0000"
            ),
        );
    }
    let response = router
        .dispatch(
            request
                .body(Bytes::from(body.to_string()))
                .expect("the request is well formed"),
        )
        .await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let payload = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, payload)
}

/// Call `operation` signed for `region`, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, region: &str, operation: &str, body: &Value) -> Value {
    let (status, payload) = dispatch(router, Some(region), operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The wire error code of an error body (`__type`), without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `message` member of a body.
fn message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A Lambda function ARN in `region`, inside `ArnType`'s pattern and length.
fn function_arn(region: &str, name: &str) -> String {
    format!("arn:aws:lambda:{region}:000000000000:function:{name}")
}

/// Create a pool in `region` whose `LambdaConfig` names `trigger` as its
/// pre-authentication function, or configures another trigger when none is given, and
/// return its minted id.
async fn pool(
    router: &MultiServiceRouter,
    region: &str,
    pool_name: &str,
    trigger: Option<&str>,
) -> String {
    let lambda_config = match trigger {
        Some(trigger) => json!({ "PreAuthentication": trigger }),
        // A pool that configures ANOTHER trigger: its `LambdaConfig` is populated, and
        // nothing in it is configured for the sign-in stage.
        None => json!({ "PostConfirmation": function_arn(region, "post-confirm") }),
    };
    let created = ok(
        router,
        region,
        "CreateUserPool",
        &json!({ "PoolName": pool_name, "LambdaConfig": lambda_config }),
    )
    .await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string()
}

/// Create an app client of `user_pool_id` whose `PreventUserExistenceErrors` is `prevents`,
/// and return its minted id.
async fn app_client(
    router: &MultiServiceRouter,
    region: &str,
    user_pool_id: &str,
    prevents: &str,
) -> String {
    let created = ok(
        router,
        region,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "app",
            "ExplicitAuthFlows": SIGN_IN_FLOWS,
            "PreventUserExistenceErrors": prevents,
        }),
    )
    .await;
    created["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {created}"))
        .to_string()
}

/// Create [`HELD`] with an email address and a PERMANENT password, so the user is
/// `CONFIRMED` and can sign in.
async fn held_user(router: &MultiServiceRouter, region: &str, user_pool_id: &str) {
    ok(
        router,
        region,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": HELD,
            "UserAttributes": [{ "Name": "email", "Value": format!("{HELD}@example.test") }],
        }),
    )
    .await;
    ok(
        router,
        region,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": HELD,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
}

/// A stand-in for AWS Lambda that serves the trigger invocation this service issues.
struct TriggerLambda {
    /// The model-derived half of a `Service` is not an author seam, so this stand-in
    /// borrows this service's own. It is never used for dispatch: every request this
    /// stand-in claims is served by the invocation below.
    inner: cognito_idp::EmulatedService<engine::InMemoryEngine>,
    invocation: PreAuthenticationFunction,
}

impl Service for TriggerLambda {
    fn definition(&self) -> &dyn ErasedServiceDefinition {
        self.inner.definition()
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        parts
            .headers
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains(LAMBDA_SCOPE))
    }

    /// Only the INVOCATION route is served by the stand-in function. Amazon Cognito also
    /// READS the function before it invokes it — the record Lambda holds and the
    /// resource-based policy that decides whether the invocation may be made at all — and a
    /// read is not an invocation, so this stand-in neither answers one nor records it.
    fn override_operation(&self, req: &RtRequest) -> Option<&dyn ErasedOperation> {
        req.uri()
            .split('?')
            .next()
            .unwrap_or_default()
            .ends_with("/invocations")
            .then_some(&self.invocation as &dyn ErasedOperation)
    }
}

/// How the stand-in function answers the event it is handed.
#[derive(Clone, Copy, Debug)]
enum Answers {
    /// It RETURNS the event it was handed, which is what a function allowing the sign-in
    /// to continue answers with.
    Returns,
    /// It RAISES, so Lambda reports the invocation as a function error carrying the
    /// exception the function raised.
    Raises,
}

/// The exception the raising stand-in function reports.
const RAISED: &str = "the sign-in is not allowed";

/// The pre-authentication function the stand-in runs: it records every event it is handed
/// and answers it the way its row asked.
struct PreAuthenticationFunction {
    answers: Answers,
    /// Every event this function was handed, in the order it was handed them.
    seen: Arc<Mutex<Vec<Value>>>,
}

impl ErasedOperation for PreAuthenticationFunction {
    fn run<'r>(
        &'r self,
        _svc: &'r dyn Service,
        req: &'r RtRequest,
        _ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        let event: Value = req
            .body()
            .bytes()
            .and_then(|bytes| serde_json::from_slice(bytes).ok())
            .unwrap_or(Value::Null);
        Box::pin(async move {
            self.seen
                .lock()
                .expect("the event log is not poisoned")
                .push(event.clone());
            let answer = match self.answers {
                Answers::Returns => http::Response::builder()
                    .status(200)
                    .body(SdkBody::from(event.to_string())),
                // Lambda signals a function that raised with this header and the error
                // document as the payload.
                Answers::Raises => http::Response::builder()
                    .status(200)
                    .header("x-amz-function-error", "Unhandled")
                    .body(SdkBody::from(
                        json!({ "errorType": "NotAllowed", "errorMessage": RAISED }).to_string(),
                    )),
            };
            RtResponse::try_from(answer.expect("the stand-in answer is well formed"))
                .expect("the stand-in answer is a runtime response")
        })
    }

    /// Served unsigned: the stand-in answers whatever reached it, so no auth scheme of the
    /// borrowed definition is resolved for it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
}

/// Which operation a row signs in through.
#[derive(Clone, Copy, Debug)]
enum SignIn {
    /// `InitiateAuth` with `USER_PASSWORD_AUTH`, which names an app client and no pool.
    Client,
    /// `AdminInitiateAuth` with `ADMIN_USER_PASSWORD_AUTH`, authorized by IAM credentials
    /// rather than by an app client, so its trigger events name no caller client.
    Administrative,
}

impl SignIn {
    /// The operation this sign-in calls.
    fn operation(self) -> &'static str {
        match self {
            Self::Client => "InitiateAuth",
            Self::Administrative => "AdminInitiateAuth",
        }
    }

    /// The request body signing `username` in, with `metadata` assigned when it is not
    /// empty, and whether the request is signed for a Region.
    fn request(
        self,
        region: &str,
        user_pool_id: &str,
        client_id: &str,
        username: &str,
        metadata: &HashMap<String, String>,
    ) -> (Option<String>, Value) {
        let parameters = json!({ "USERNAME": username, "PASSWORD": GOOD_PASSWORD });
        let mut body = match self {
            Self::Client => json!({
                "ClientId": client_id,
                "AuthFlow": "USER_PASSWORD_AUTH",
                "AuthParameters": parameters,
            }),
            Self::Administrative => json!({
                "UserPoolId": user_pool_id,
                "ClientId": client_id,
                "AuthFlow": "ADMIN_USER_PASSWORD_AUTH",
                "AuthParameters": parameters,
            }),
        };
        if !metadata.is_empty() {
            body["ClientMetadata"] = json!(metadata);
        }
        let signed = match self {
            // `InitiateAuth` is `@optionalAuth`: the app client is what authorizes it.
            Self::Client => None,
            Self::Administrative => Some(region.to_string()),
        };
        (signed, body)
    }

    /// What `callerContext.clientId` of an event this operation fired reports: the app
    /// client the request named.
    ///
    /// `callerContext.clientId` is "the ID of the client associated with the user pool", and
    /// BOTH of these operations name a `ClientId` — the `CLIENT_ID_NOT_APPLICABLE`
    /// placeholder is for the operations that name no app client at all (`AdminCreateUser`,
    /// `AdminConfirmSignUp`), which is where `crate::pre_sign_up_trigger` and
    /// `crate::post_confirmation_trigger` assert it.
    fn caller_client(self, client_id: &str) -> String {
        match self {
            Self::Client | Self::Administrative => client_id.to_string(),
        }
    }
}

/// What the sign-in of a row must answer.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// The tokens of a completed sign-in.
    SignedIn,
    /// A refusal: the modelled error code and the sentence it states.
    Refused(&'static str, &'static str),
}

/// One row of the event table.
struct Row {
    case: &'static str,
    region: &'static str,
    sign_in: SignIn,
    /// The app client's `PreventUserExistenceErrors`.
    prevents: &'static str,
    /// The name the sign-in presents: [`HELD`] for the user the pool holds, and anything
    /// else for a name it holds nobody under.
    username: &'static str,
    /// The `ClientMetadata` the request assigns.
    metadata: &'static [(&'static str, &'static str)],
    answer: Answer,
    /// What the pre-authentication event must report as `userNotFound`, or `None` when the
    /// attempt must reach the trigger at all.
    event: Option<bool>,
}

#[tokio::test]
async fn a_sign_in_fires_the_pre_authentication_trigger_for_the_name_it_presents() {
    let rows: [Row; 8] = [
        Row {
            case: "a password sign-in of a name the pool holds nobody under, existence errors \
                   prevented",
            region: "us-east-1",
            sign_in: SignIn::Client,
            prevents: "ENABLED",
            username: "nobody-here",
            metadata: &[],
            answer: Answer::Refused("NotAuthorizedException", "Incorrect username or password."),
            event: Some(true),
        },
        Row {
            case: "an administrative sign-in of a name the pool holds nobody under, existence \
                   errors prevented",
            region: "eu-west-1",
            sign_in: SignIn::Administrative,
            prevents: "ENABLED",
            username: "nobody-here-either",
            metadata: &[("source", "console")],
            answer: Answer::Refused("NotAuthorizedException", "Incorrect username or password."),
            event: Some(true),
        },
        Row {
            case: "a password sign-in of an email-shaped name the pool holds nobody under",
            region: "ap-southeast-2",
            sign_in: SignIn::Client,
            prevents: "ENABLED",
            username: "someone@example.test",
            metadata: &[("tenant", "acme"), ("source", "app")],
            answer: Answer::Refused("NotAuthorizedException", "Incorrect username or password."),
            event: Some(true),
        },
        Row {
            case: "a password sign-in of the user the pool holds, existence errors prevented",
            region: "us-east-1",
            sign_in: SignIn::Client,
            prevents: "ENABLED",
            username: HELD,
            metadata: &[],
            answer: Answer::SignedIn,
            event: Some(false),
        },
        Row {
            case: "an administrative sign-in of the user the pool holds, existence errors \
                   prevented",
            region: "eu-central-1",
            sign_in: SignIn::Administrative,
            prevents: "ENABLED",
            username: HELD,
            metadata: &[("flow", "console")],
            answer: Answer::SignedIn,
            event: Some(false),
        },
        Row {
            case: "a password sign-in of a name the pool holds nobody under, existence errors \
                   not prevented",
            region: "us-west-2",
            sign_in: SignIn::Client,
            prevents: "LEGACY",
            username: "nobody-here",
            metadata: &[],
            answer: Answer::Refused("UserNotFoundException", "User does not exist."),
            event: None,
        },
        Row {
            case: "an administrative sign-in of a name the pool holds nobody under, existence \
                   errors not prevented",
            region: "us-west-2",
            sign_in: SignIn::Administrative,
            prevents: "LEGACY",
            username: "nobody-here-either",
            metadata: &[],
            answer: Answer::Refused("UserNotFoundException", "User does not exist."),
            event: None,
        },
        Row {
            case: "a password sign-in of the user the pool holds, existence errors not prevented",
            region: "ca-central-1",
            sign_in: SignIn::Client,
            prevents: "LEGACY",
            username: HELD,
            metadata: &[],
            answer: Answer::SignedIn,
            event: Some(false),
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let Row {
            case,
            region,
            sign_in,
            prevents,
            username,
            metadata,
            answer,
            event: expected_event,
        } = row;
        let engine = engine();
        let (router, seen) = router(&engine, Answers::Returns);
        let trigger = function_arn(region, &format!("pre-auth-{index}"));
        let user_pool_id = pool(
            &router,
            region,
            &format!("presented{index}"),
            Some(&trigger),
        )
        .await;
        let client_id = app_client(&router, region, &user_pool_id, prevents).await;
        held_user(&router, region, &user_pool_id).await;

        let assigned: HashMap<String, String> = metadata
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
            .collect();
        let (signed, body) =
            sign_in.request(region, &user_pool_id, &client_id, username, &assigned);
        let (status, payload) = dispatch(
            &router,
            signed.as_deref(),
            sign_in.operation(),
            &body,
        )
        .await;

        match answer {
            Answer::SignedIn => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the sign-in to stand, got {status} with {payload}"
                );
                assert!(
                    payload["AuthenticationResult"]["AccessToken"].is_string(),
                    "case {case:?}: expected the minted tokens, got {payload}"
                );
            }
            Answer::Refused(code, stated) => {
                assert_eq!(
                    (status, error_code(&payload).as_str()),
                    (400, code),
                    "case {case:?}: expected the {code} refusal, got {status} with {payload}"
                );
                assert_eq!(
                    message(&payload),
                    stated,
                    "case {case:?}: expected the refusal's own sentence, got {payload}"
                );
                assert!(
                    payload.get("AuthenticationResult").is_none(),
                    "case {case:?}: a refused sign-in mints no token, got {payload}"
                );
            }
        }

        let events = seen.lock().expect("the event log is not poisoned").clone();
        let Some(user_not_found) = expected_event else {
            assert!(
                events.is_empty(),
                "case {case:?}: expected no pre-authentication invocation, got {events:?}"
            );
            continue;
        };
        assert_eq!(
            events.len(),
            1,
            "case {case:?}: expected exactly one pre-authentication invocation, got {events:?}"
        );
        let event = &events[0];
        assert_eq!(
            event["triggerSource"],
            json!(PRE_AUTHENTICATION_SOURCE),
            "case {case:?}: expected the documented trigger source, got {event}"
        );
        assert_eq!(
            event["userName"],
            json!(username),
            "case {case:?}: expected the name the sign-in presented, got {event}"
        );
        assert_eq!(
            event["userPoolId"],
            json!(user_pool_id),
            "case {case:?}: expected the created pool's id, got {event}"
        );
        assert_eq!(
            event["region"],
            json!(region),
            "case {case:?}: expected the pool's own Region, got {event}"
        );
        assert_eq!(
            event["callerContext"]["clientId"],
            json!(sign_in.caller_client(&client_id)),
            "case {case:?}: expected the caller's client id, got {event}"
        );
        assert_eq!(
            event["request"]["userNotFound"],
            json!(user_not_found),
            "case {case:?}: expected userNotFound to report whether the pool holds the name, \
             got {event}"
        );
        if user_not_found {
            assert_eq!(
                event["request"]["userAttributes"],
                json!({}),
                "case {case:?}: a name no user is stored under has no attributes, got {event}"
            );
        } else {
            assert_eq!(
                event["request"]["userAttributes"]["email"],
                json!(format!("{HELD}@example.test")),
                "case {case:?}: expected the stored user's attributes, got {event}"
            );
        }
        let carried = event["request"].get("validationData").cloned();
        if assigned.is_empty() {
            assert!(
                carried.is_none(),
                "case {case:?}: a request that assigned no ClientMetadata carries no \
                 validation data, got {event}"
            );
        } else {
            assert_eq!(
                carried,
                Some(json!(assigned)),
                "case {case:?}: expected the assigned ClientMetadata as validation data, got \
                 {event}"
            );
        }
    }
}

#[tokio::test]
async fn the_trigger_gates_a_sign_in_of_a_name_the_pool_holds_nobody_under() {
    // (case, how the pool configures the stage, how the function answers, the operation,
    //  the error code and the sentence the attempt is refused with)
    //
    // Every row presents the SAME unheld name to a client that hides user existence, so the
    // configured function is the only thing that can decide the answer.
    let rows: [(&str, bool, Answers, SignIn, &str, String); 4] = [
        (
            "a password sign-in whose pre-authentication function raises",
            true,
            Answers::Raises,
            SignIn::Client,
            "UserLambdaValidationException",
            format!("PreAuthentication failed with error {RAISED}."),
        ),
        (
            "an administrative sign-in whose pre-authentication function raises",
            true,
            Answers::Raises,
            SignIn::Administrative,
            "UserLambdaValidationException",
            format!("PreAuthentication failed with error {RAISED}."),
        ),
        (
            "a password sign-in on a pool configuring no pre-authentication function",
            false,
            Answers::Returns,
            SignIn::Client,
            "NotAuthorizedException",
            "Incorrect username or password.".to_string(),
        ),
        (
            "an administrative sign-in on a pool configuring no pre-authentication function",
            false,
            Answers::Returns,
            SignIn::Administrative,
            "NotAuthorizedException",
            "Incorrect username or password.".to_string(),
        ),
    ];

    let region = "us-east-1";
    let unheld = "nobody-under-this-name";
    for (index, (case, configures, answers, sign_in, code, stated)) in rows.into_iter().enumerate()
    {
        let engine = engine();
        let (router, seen) = router(&engine, answers);
        let trigger = function_arn(region, &format!("gating-{index}"));
        let user_pool_id = pool(
            &router,
            region,
            &format!("gated{index}"),
            configures.then_some(trigger.as_str()),
        )
        .await;
        let client_id = app_client(&router, region, &user_pool_id, "ENABLED").await;
        held_user(&router, region, &user_pool_id).await;

        let (signed, body) = sign_in.request(
            region,
            &user_pool_id,
            &client_id,
            unheld,
            &HashMap::new(),
        );
        let (status, payload) =
            dispatch(&router, signed.as_deref(), sign_in.operation(), &body).await;
        assert_eq!(
            (status, error_code(&payload).as_str()),
            (400, code),
            "case {case:?}: expected the {code} refusal, got {status} with {payload}"
        );
        assert_eq!(
            message(&payload),
            stated,
            "case {case:?}: expected the refusal this stage leaves, got {payload}"
        );
        let events = seen.lock().expect("the event log is not poisoned").clone();
        let fired = events.len();
        if configures {
            assert_eq!(
                fired, 1,
                "case {case:?}: expected the attempt to reach the configured function, got \
                 {events:?}"
            );
            assert_eq!(
                events[0]["request"]["userNotFound"],
                json!(true),
                "case {case:?}: expected the event to report the name as unheld, got {}",
                events[0]
            );
        } else {
            assert_eq!(
                fired, 0,
                "case {case:?}: a pool configuring no such function invokes nothing, got \
                 {events:?}"
            );
        }
    }
}
