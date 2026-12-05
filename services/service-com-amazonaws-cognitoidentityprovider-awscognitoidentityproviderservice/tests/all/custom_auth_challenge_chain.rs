// SPDX-License-Identifier: CC0-1.0

//! The custom authentication flow: `AuthFlow=CUSTOM_AUTH` and the three challenge triggers
//! it drives.
//!
//! The rule under test: "`CUSTOM_AUTH` — Custom authentication with Lambda triggers"
//! (`InitiateAuth.AuthFlow` and `AdminInitiateAuth.AuthFlow` in this service's model), whose
//! triggers are the three "in the sequence of the custom authentication challenge triggers"
//! (`LambdaConfigType$DefineAuthChallenge`, `$CreateAuthChallenge` and
//! `$VerifyAuthChallengeResponse`). So the POOL decides every step and the service decides
//! none of them: the define function says what the sign-in owes, the create function serves
//! the challenge it named — "the parameters of the challenge are determined by your Lambda
//! function and issued in the `ChallengeParameters` of a challenge response"
//! (`ChallengeName`) — and the verify function judges the answer a response carried, after
//! which the define function is asked again over every leg the sign-in has taken. A define
//! answer that fails the authentication refuses the sign-in on the credential it presented,
//! and one that issues tokens completes it.
//!
//! The suites here:
//!
//! 1. a table over what the rule generalises over — which surface signs in and responds,
//!    whether the respond-time `ClientMetadata` the pool's verify function requires is
//!    assigned, how many custom legs the define function asks for, and what the create
//!    function serves as the challenge's own parameters;
//! 2. the EVENTS the three functions were handed, which is what makes the sequence the
//!    pool's: the trigger sources, the session the define function decides over, the private
//!    parameters the verify function judges against and the answer it was given;
//! 3. a pool that configures no function for a stage the flow reaches, which cannot serve
//!    the flow at all;
//! 4. an app client the flow is not enabled for, including the legacy `ExplicitAuthFlows`
//!    value that enables it.
//!
//! The functions are a stand-in for AWS Lambda that serves the invocations this service
//! issues and records every event it was handed, so what the assertions read is what this
//! service really sent.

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

/// The Region every pool below is created in.
const REGION: &str = "us-east-1";

/// A password satisfying a default pool's password policy, so the user below is `CONFIRMED`
/// and could sign in by other flows too.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The user every sign-in below is for.
const USERNAME: &str = "ada";

/// The `ChallengeNameType` member a custom challenge is served under (`ChallengeName` in
/// this service's model).
const CUSTOM_CHALLENGE: &str = "CUSTOM_CHALLENGE";

/// The `ChallengeResponses` entry a custom challenge's answer travels in.
const ANSWER: &str = "ANSWER";

/// The `ChallengeParameters` entry every challenge of this service reports the user in.
const CHALLENGE_USERNAME: &str = "USERNAME";

/// The answer the stand-in create function keeps as the challenge's private parameter, and
/// the only answer its verify function accepts.
const SECRET_ANSWER: &str = "8";

/// The entry the stand-in verify function requires the RESPOND-time `ClientMetadata` to
/// carry before it accepts any answer at all, and the value that vouches for it.
const VOUCH_ENTRY: &str = "vouch";
const VOUCH_VALUE: &str = "yes";

/// `callerContext.clientId` of an event fired by an operation that names no app client.
const CLIENT_ID_NOT_APPLICABLE: &str = "CLIENT_ID_NOT_APPLICABLE";

/// The `ExplicitAuthFlows` value that enables the custom flow.
const ALLOW_CUSTOM_AUTH: &str = "ALLOW_CUSTOM_AUTH";

/// The shared engine every router in one test mounts.
fn engine() -> Arc<engine::InMemoryEngine> {
    Arc::new(engine::InMemoryEngine::new())
}

/// How the stand-in functions answer the events they are handed.
#[derive(Clone, Copy, Debug)]
struct Behaviour {
    /// How many custom legs the define function asks for before it issues the tokens.
    legs: usize,
    /// Whether the create function serves public parameters of its own beside them.
    serves_parameters: bool,
    /// Whether the pre-authentication function RAISES, which is how a pool gates a sign-in
    /// away before anything of the custom sequence runs.
    pre_authentication_raises: bool,
}

impl Behaviour {
    /// A pool whose functions run the sequence to its end over `legs` legs.
    fn of(legs: usize) -> Self {
        Self {
            legs,
            serves_parameters: true,
            pre_authentication_raises: false,
        }
    }
}

/// The exception the raising pre-authentication function reports.
const RAISED: &str = "the sign-in is not allowed";

/// One emulator with this service and the stand-in Lambda mounted over `engine`, and the log
/// of events the stand-in was handed.
fn router(
    engine: &Arc<engine::InMemoryEngine>,
    behaviour: Behaviour,
) -> (MultiServiceRouter, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(engine)));
    router.set_request_authentication(false);
    router.register_service(TriggerLambda {
        inner: cognito_idp::EmulatedService::new(Arc::clone(engine)),
        invocation: ChallengeFunctions {
            behaviour,
            seen: Arc::clone(&seen),
        },
    });
    (router, seen)
}

/// Dispatch `operation` with `body`, signed for this Region when `signed` and unsigned
/// otherwise, and return the status and JSON response body.
async fn dispatch(
    router: &MultiServiceRouter,
    signed: bool,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let host = if signed {
        format!("{SIGNING_NAME}.{REGION}.amazonaws.com")
    } else {
        EMULATOR_HOST.to_string()
    };
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"));
    if signed {
        request = request.header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{REGION}/{SIGNING_NAME}/aws4_request, \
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

/// Call `operation` signed, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = dispatch(router, true, operation, body).await;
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

/// A Lambda function ARN in this Region, inside `ArnType`'s pattern and length.
fn function_arn(name: &str) -> String {
    format!("arn:aws:lambda:{REGION}:000000000000:function:{name}")
}

/// Which of the three triggers a pool below configures: every one in `configured`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trigger {
    Define,
    Create,
    Verify,
    /// Not one of the three, but the stage every sign-in attempt of a pool reaches before
    /// them: the trigger that "can evaluate and modify user sign-in events".
    PreAuthentication,
}

impl Trigger {
    /// The `LambdaConfig` member this trigger is configured in.
    fn member(self) -> &'static str {
        match self {
            Self::Define => "DefineAuthChallenge",
            Self::Create => "CreateAuthChallenge",
            Self::Verify => "VerifyAuthChallengeResponse",
            Self::PreAuthentication => "PreAuthentication",
        }
    }
}

/// Every trigger of the sequence, which a pool serving the flow configures all of.
const EVERY_TRIGGER: [Trigger; 3] = [Trigger::Define, Trigger::Create, Trigger::Verify];

/// A pool whose `LambdaConfig` configures exactly `configured`, an app client of it whose
/// `ExplicitAuthFlows` are `flows` and whose `PreventUserExistenceErrors` is `prevents`, and
/// the confirmed user every sign-in below is for.
async fn given_pool(
    router: &MultiServiceRouter,
    name: &str,
    configured: &[Trigger],
    flows: &[&str],
    prevents: &str,
) -> (String, String) {
    let mut lambda_config = serde_json::Map::new();
    for trigger in configured {
        lambda_config.insert(
            trigger.member().to_string(),
            json!(function_arn(&format!("{name}-{}", trigger.member()))),
        );
    }
    let created = ok(
        router,
        "CreateUserPool",
        &json!({ "PoolName": name, "LambdaConfig": Value::Object(lambda_config) }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "app",
            "ExplicitAuthFlows": flows,
            "PreventUserExistenceErrors": prevents,
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();
    ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "UserAttributes": [{ "Name": "email", "Value": "ada@example.test" }],
        }),
    )
    .await;
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    (user_pool_id, client_id)
}

/// A stand-in for AWS Lambda that serves the trigger invocations this service issues.
struct TriggerLambda {
    /// The model-derived half of a `Service` is not an author seam, so this stand-in borrows
    /// this service's own. It is never used for dispatch: every request this stand-in claims
    /// is served by the invocation below.
    inner: cognito_idp::EmulatedService<engine::InMemoryEngine>,
    invocation: ChallengeFunctions,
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

    /// Only the INVOCATION route is served by the stand-in. Amazon Cognito also READS the
    /// function before it invokes it, and a read is not an invocation, so this stand-in
    /// neither answers one nor records it.
    fn override_operation(&self, req: &RtRequest) -> Option<&dyn ErasedOperation> {
        req.uri()
            .split('?')
            .next()
            .unwrap_or_default()
            .ends_with("/invocations")
            .then_some(&self.invocation as &dyn ErasedOperation)
    }
}

/// The three challenge functions the stand-in runs, told apart by the `triggerSource` of the
/// event each invocation delivers.
struct ChallengeFunctions {
    behaviour: Behaviour,
    /// Every event these functions were handed, in the order they were handed them.
    seen: Arc<Mutex<Vec<Value>>>,
}

impl ChallengeFunctions {
    /// The event this invocation answers with: the one it was handed, with the half this
    /// trigger fills in amended the way the function decided.
    fn answer(&self, event: &Value) -> Value {
        let mut answered = event.clone();
        let source = event["triggerSource"].as_str().unwrap_or_default();
        let request = &event["request"];
        let response = match source {
            // The gate every sign-in attempt passes before the custom sequence runs: this
            // function allows it by returning the event as it was handed.
            "PreAuthentication_Authentication" => json!({}),
            "DefineAuthChallenge_Authentication" => {
                let session = request["session"].as_array().cloned().unwrap_or_default();
                let last_passed = session
                    .last()
                    .and_then(|leg| leg["challengeResult"].as_bool())
                    .unwrap_or(false);
                if session.is_empty() {
                    // Nothing has been asked yet, so the first custom challenge is owed.
                    json!({ "challengeName": CUSTOM_CHALLENGE })
                } else if !last_passed {
                    // The verify function rejected the answer, so this sign-in is over.
                    json!({ "failAuthentication": true })
                } else if session.len() >= self.behaviour.legs {
                    json!({ "issueTokens": true })
                } else {
                    json!({ "challengeName": CUSTOM_CHALLENGE })
                }
            }
            "CreateAuthChallenge_Authentication" => {
                let leg = request["session"].as_array().map_or(0, Vec::len) + 1;
                let public = if self.behaviour.serves_parameters {
                    json!({ "question": format!("4 + 4? (leg {leg})"), "leg": leg.to_string() })
                } else {
                    json!({})
                };
                json!({
                    "publicChallengeParameters": public,
                    "privateChallengeParameters": { "answer": SECRET_ANSWER },
                    "challengeMetadata": format!("LEG-{leg}"),
                })
            }
            "VerifyAuthChallengeResponse_Authentication" => {
                let expected = request["privateChallengeParameters"]["answer"]
                    .as_str()
                    .unwrap_or_default();
                let given = request["challengeAnswer"].as_str().unwrap_or_default();
                // The answer counts only where the RESPOND-time metadata vouches for it,
                // which is this pool's own rule and not the service's.
                let vouched = request["clientMetadata"][VOUCH_ENTRY].as_str()
                    == Some(VOUCH_VALUE);
                json!({ "answerCorrect": !expected.is_empty() && given == expected && vouched })
            }
            other => panic!("the stand-in was handed an unexpected trigger source {other:?}"),
        };
        answered["response"] = response;
        answered
    }
}

impl ErasedOperation for ChallengeFunctions {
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
            let raises = self.behaviour.pre_authentication_raises
                && event["triggerSource"] == json!("PreAuthentication_Authentication");
            let response = if raises {
                // Lambda signals a function that raised with this header and the error
                // document as the payload.
                http::Response::builder()
                    .status(200)
                    .header("x-amz-function-error", "Unhandled")
                    .body(SdkBody::from(
                        json!({ "errorType": "NotAllowed", "errorMessage": RAISED }).to_string(),
                    ))
                    .expect("the stand-in answer is well formed")
            } else {
                let answered = self.answer(&event);
                http::Response::builder()
                    .status(200)
                    .body(SdkBody::from(answered.to_string()))
                    .expect("the stand-in answer is well formed")
            };
            RtResponse::try_from(response).expect("the stand-in answer is a runtime response")
        })
    }

    /// Served unsigned: the stand-in answers whatever reached it, so no auth scheme of the
    /// borrowed definition is resolved for it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        Some(&[])
    }
}

/// Which surface a row signs in and responds through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    /// `InitiateAuth` / `RespondToAuthChallenge`, which name an app client and no pool and
    /// are authorized by that app client.
    Client,
    /// `AdminInitiateAuth` / `AdminRespondToAuthChallenge`, authorized by IAM credentials,
    /// so their trigger events name no caller client.
    Administrative,
}

impl Surface {
    /// Whether this surface's requests are signed for a Region.
    fn signed(self) -> bool {
        self == Self::Administrative
    }

    /// The operation that starts the sign-in.
    fn initiate(self) -> &'static str {
        match self {
            Self::Client => "InitiateAuth",
            Self::Administrative => "AdminInitiateAuth",
        }
    }

    /// The operation that answers a challenge.
    fn respond(self) -> &'static str {
        match self {
            Self::Client => "RespondToAuthChallenge",
            Self::Administrative => "AdminRespondToAuthChallenge",
        }
    }

    /// The body that starts the custom sign-in.
    fn initiate_body(self, user_pool_id: &str, client_id: &str) -> Value {
        let mut body = json!({
            "ClientId": client_id,
            "AuthFlow": "CUSTOM_AUTH",
            "AuthParameters": { "USERNAME": USERNAME },
        });
        if self.signed() {
            body["UserPoolId"] = json!(user_pool_id);
        }
        body
    }

    /// The body that answers the challenge `challenge_name` on `session`, assigning the
    /// respond-time metadata when `vouches`.
    fn respond_body(
        self,
        user_pool_id: &str,
        client_id: &str,
        challenge_name: &str,
        session: &str,
        vouches: bool,
    ) -> Value {
        let mut body = json!({
            "ClientId": client_id,
            "ChallengeName": challenge_name,
            "Session": session,
            "ChallengeResponses": { CHALLENGE_USERNAME: USERNAME, ANSWER: SECRET_ANSWER },
        });
        if self.signed() {
            body["UserPoolId"] = json!(user_pool_id);
        }
        if vouches {
            body["ClientMetadata"] = json!({ VOUCH_ENTRY: VOUCH_VALUE });
        }
        body
    }

    /// What `callerContext.clientId` of an event this surface fired reports.
    fn caller_client(self, client_id: &str) -> String {
        match self {
            Self::Client => client_id.to_string(),
            Self::Administrative => CLIENT_ID_NOT_APPLICABLE.to_string(),
        }
    }
}

/// One row of the flow table.
struct Row {
    case: &'static str,
    surface: Surface,
    /// How many custom legs the pool's define function asks for.
    legs: usize,
    /// Whether the create function serves public parameters of its own.
    serves_parameters: bool,
    /// Whether the responses assign the respond-time metadata the verify function requires.
    vouches: bool,
}

#[tokio::test]
async fn a_custom_sign_in_is_decided_served_and_judged_by_the_pools_own_functions() {
    // The rows differ along the surface, the number of legs the pool asks for, what the
    // create function serves and whether the answer is vouched for.
    let rows: [Row; 8] = [
        Row {
            case: "one vouched leg on the client surface",
            surface: Surface::Client,
            legs: 1,
            serves_parameters: true,
            vouches: true,
        },
        Row {
            case: "one vouched leg on the administrative surface",
            surface: Surface::Administrative,
            legs: 1,
            serves_parameters: true,
            vouches: true,
        },
        Row {
            case: "an answer with no respond-time metadata on the client surface",
            surface: Surface::Client,
            legs: 1,
            serves_parameters: true,
            vouches: false,
        },
        Row {
            case: "an answer with no respond-time metadata on the administrative surface",
            surface: Surface::Administrative,
            legs: 1,
            serves_parameters: true,
            vouches: false,
        },
        Row {
            case: "two vouched legs on the client surface",
            surface: Surface::Client,
            legs: 2,
            serves_parameters: true,
            vouches: true,
        },
        Row {
            case: "three vouched legs on the administrative surface",
            surface: Surface::Administrative,
            legs: 3,
            serves_parameters: true,
            vouches: true,
        },
        Row {
            case: "a create function that serves no parameters of its own",
            surface: Surface::Client,
            legs: 1,
            serves_parameters: false,
            vouches: true,
        },
        Row {
            case: "a create function that serves no parameters, administratively",
            surface: Surface::Administrative,
            legs: 2,
            serves_parameters: false,
            vouches: true,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let Row {
            case,
            surface,
            legs,
            serves_parameters,
            vouches,
        } = row;
        let engine = engine();
        let (router, _seen) = router(
            &engine,
            Behaviour {
                legs,
                serves_parameters,
                pre_authentication_raises: false,
            },
        );
        let (user_pool_id, client_id) = given_pool(
            &router,
            &format!("custom{index}"),
            &EVERY_TRIGGER,
            &[ALLOW_CUSTOM_AUTH],
            "LEGACY",
        )
        .await;

        // The sign-in itself: the challenge the define function named, carrying the
        // parameters the create function served beside the user it is for.
        let started = ok(
            &router,
            surface.initiate(),
            &surface.initiate_body(&user_pool_id, &client_id),
        )
        .await;
        assert_eq!(
            started["ChallengeName"].as_str(),
            Some(CUSTOM_CHALLENGE),
            "case {case:?}: expected the challenge the define function named, got {started}"
        );
        assert!(
            started["AuthenticationResult"].is_null(),
            "case {case:?}: expected no tokens while a challenge is outstanding, got {started}"
        );
        let mut session = started["Session"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a session, got {started}"))
            .to_string();
        let served = &started["ChallengeParameters"];
        assert_eq!(
            served[CHALLENGE_USERNAME].as_str(),
            Some(USERNAME),
            "case {case:?}: expected the challenge to report the user, got {started}"
        );
        assert_eq!(
            served["question"].is_string(),
            serves_parameters,
            "case {case:?}: expected the create function's own parameters to be reported \
             exactly where it served them, got {started}"
        );
        assert!(
            served["answer"].is_null(),
            "case {case:?}: the private parameters must never reach the caller, got {started}"
        );

        // Every leg but the last is answered and leaves the next challenge outstanding.
        for leg in 1..legs {
            let next = ok(
                &router,
                surface.respond(),
                &surface.respond_body(
                    &user_pool_id,
                    &client_id,
                    CUSTOM_CHALLENGE,
                    &session,
                    vouches,
                ),
            )
            .await;
            assert_eq!(
                next["ChallengeName"].as_str(),
                Some(CUSTOM_CHALLENGE),
                "case {case:?}: expected leg {leg} to leave the next challenge outstanding, \
                 got {next}"
            );
            session = next["Session"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: expected leg {leg} to carry a session, got {next}")
                })
                .to_string();
        }

        // The last leg: the tokens the define function issued, or the refusal it decided.
        let (status, answered) = dispatch(
            &router,
            surface.signed(),
            surface.respond(),
            &surface.respond_body(
                &user_pool_id,
                &client_id,
                CUSTOM_CHALLENGE,
                &session,
                vouches,
            ),
        )
        .await;
        if vouches {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the sign-in to complete, got {status} with {answered}"
            );
            assert!(
                answered["AuthenticationResult"]["AccessToken"]
                    .as_str()
                    .is_some_and(|token| !token.is_empty()),
                "case {case:?}: expected the minted tokens, got {answered}"
            );
            assert!(
                answered["ChallengeName"].is_null(),
                "case {case:?}: expected no challenge once the tokens are issued, got {answered}"
            );
        } else {
            assert_eq!(
                (status, error_code(&answered), message(&answered)),
                (
                    400,
                    "NotAuthorizedException".to_string(),
                    "Incorrect username or password.".to_string()
                ),
                "case {case:?}: expected the define function's refusal of the credential, \
                 got {status} with {answered}"
            );
        }
    }
}

#[tokio::test]
async fn the_three_functions_are_handed_the_events_of_their_own_stages() {
    // Both surfaces, because the event's `callerContext.clientId` is what they differ in.
    for (case, surface) in [
        ("the client surface", Surface::Client),
        ("the administrative surface", Surface::Administrative),
    ] {
        let engine = engine();
        let (router, seen) = router(&engine, Behaviour::of(2));
        let (user_pool_id, client_id) = given_pool(
            &router,
            "events",
            &EVERY_TRIGGER,
            &[ALLOW_CUSTOM_AUTH],
            "LEGACY",
        )
        .await;
        let started = ok(
            &router,
            surface.initiate(),
            &surface.initiate_body(&user_pool_id, &client_id),
        )
        .await;
        let session = started["Session"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a session, got {started}"))
            .to_string();
        ok(
            &router,
            surface.respond(),
            &surface.respond_body(&user_pool_id, &client_id, CUSTOM_CHALLENGE, &session, true),
        )
        .await;

        let events = seen.lock().expect("the event log is not poisoned").clone();
        let sources: Vec<String> = events
            .iter()
            .map(|event| event["triggerSource"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            sources,
            vec![
                // The sign-in asks what it owes, then has that challenge served.
                "DefineAuthChallenge_Authentication",
                "CreateAuthChallenge_Authentication",
                // The response has the answer judged, then asks what is owed next, and the
                // next challenge is served in turn.
                "VerifyAuthChallengeResponse_Authentication",
                "DefineAuthChallenge_Authentication",
                "CreateAuthChallenge_Authentication",
            ],
            "case {case:?}: expected the sequence's own order, got {sources:?}"
        );
        for event in &events {
            assert_eq!(
                event["userName"].as_str(),
                Some(USERNAME),
                "case {case:?}: every event names the account the stage is about, got {event}"
            );
            assert_eq!(
                event["userPoolId"].as_str(),
                Some(user_pool_id.as_str()),
                "case {case:?}: every event names the pool the trigger is configured on, \
                 got {event}"
            );
            assert_eq!(
                event["callerContext"]["clientId"].as_str(),
                Some(surface.caller_client(&client_id).as_str()),
                "case {case:?}: the event reports the caller this surface has, got {event}"
            );
            assert_eq!(
                event["request"]["userNotFound"],
                json!(false),
                "case {case:?}: the pool holds this user, got {event}"
            );
            assert!(
                event["request"]["userAttributes"]["email"].is_string(),
                "case {case:?}: every event carries the stored user's attributes, got {event}"
            );
        }

        // The first define event decides over a sign-in that has taken no leg; the create
        // event it leads to names the challenge that answer asked for.
        assert_eq!(
            events[0]["request"]["session"],
            json!([]),
            "case {case:?}: the starting sign-in has taken no leg, got {}",
            events[0]
        );
        assert_eq!(
            events[1]["request"]["challengeName"].as_str(),
            Some(CUSTOM_CHALLENGE),
            "case {case:?}: the create function is asked for the challenge the define \
             function named, got {}",
            events[1]
        );

        // The verify event judges the answer the response carried against the private
        // parameters the create function kept, with the respond-time metadata beside them.
        let verify = &events[2];
        assert_eq!(
            verify["request"]["challengeAnswer"].as_str(),
            Some(SECRET_ANSWER),
            "case {case:?}: the verify function is handed the answer the response carried, \
             got {verify}"
        );
        assert_eq!(
            verify["request"]["privateChallengeParameters"],
            json!({ "answer": SECRET_ANSWER }),
            "case {case:?}: the verify function is handed what the create function kept, \
             got {verify}"
        );
        assert_eq!(
            verify["request"]["clientMetadata"][VOUCH_ENTRY].as_str(),
            Some(VOUCH_VALUE),
            "case {case:?}: the verify function is handed the RESPOND-time metadata, \
             got {verify}"
        );
        assert!(
            verify["request"]["session"].is_null(),
            "case {case:?}: the verify stage judges one answer, so it carries no session, \
             got {verify}"
        );

        // The second define event decides over the leg that has now been taken, with the
        // judgement it earned and the metadata the create function recorded for it.
        assert_eq!(
            events[3]["request"]["session"],
            json!([{
                "challengeName": CUSTOM_CHALLENGE,
                "challengeResult": true,
                "challengeMetadata": "LEG-1",
            }]),
            "case {case:?}: the define function decides over every leg taken, got {}",
            events[3]
        );
    }
}

#[tokio::test]
async fn a_pool_that_configures_no_function_for_a_stage_cannot_serve_the_flow() {
    // One row per trigger of the sequence left unconfigured, which is what the rule
    // generalises over: a stage with no function decides, serves or judges nothing.
    for (case, missing) in [
        ("no define function", Trigger::Define),
        ("no create function", Trigger::Create),
        ("no verify function", Trigger::Verify),
    ] {
        let engine = engine();
        let (router, _seen) = router(&engine, Behaviour::of(1));
        let configured: Vec<Trigger> = EVERY_TRIGGER
            .into_iter()
            .filter(|trigger| *trigger != missing)
            .collect();
        let (user_pool_id, client_id) = given_pool(
            &router,
            "partial",
            &configured,
            &[ALLOW_CUSTOM_AUTH],
            "LEGACY",
        )
        .await;

        let surface = Surface::Administrative;
        let (status, started) = dispatch(
            &router,
            surface.signed(),
            surface.initiate(),
            &surface.initiate_body(&user_pool_id, &client_id),
        )
        .await;
        // The verify function is only reached by a RESPONSE, so a pool missing it serves the
        // challenge and refuses the answer; the other two are reached by the sign-in itself.
        let refused = if missing == Trigger::Verify {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the challenge to be served, got {status} with {started}"
            );
            let session = started["Session"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a session, got {started}"))
                .to_string();
            dispatch(
                &router,
                surface.signed(),
                surface.respond(),
                &surface.respond_body(
                    &user_pool_id,
                    &client_id,
                    CUSTOM_CHALLENGE,
                    &session,
                    true,
                ),
            )
            .await
        } else {
            (status, started)
        };
        let (status, payload) = refused;
        assert_eq!(
            (status, error_code(&payload), message(&payload)),
            (
                400,
                "InvalidParameterException".to_string(),
                "Custom auth lambda trigger is not configured for the user pool.".to_string()
            ),
            "case {case:?}: expected the flow to be refused as unconfigured, got {status} \
             with {payload}"
        );
        assert!(
            !message(&payload).contains(missing.member()),
            "case {case:?}: the refusal names no trigger at all, got {payload}"
        );
    }
}

#[tokio::test]
async fn the_flow_is_served_only_where_the_app_client_enables_it() {
    // (case, the app client's `ExplicitAuthFlows`, whether the flow is enabled) — the
    // current value, the legacy value documented beside it, and a client configured for
    // other flows only.
    let rows: [(&str, &[&str], bool); 3] = [
        ("the current value", &[ALLOW_CUSTOM_AUTH], true),
        ("the legacy value", &["CUSTOM_AUTH_FLOW_ONLY"], true),
        (
            "an app client configured for other flows only",
            &["ALLOW_USER_PASSWORD_AUTH", "ALLOW_ADMIN_USER_PASSWORD_AUTH"],
            false,
        ),
    ];
    for (case, flows, enabled) in rows {
        for (surface_case, surface, refusal) in [
            (
                "the client surface",
                Surface::Client,
                "CUSTOM_AUTH is not enabled for the client.",
            ),
            (
                "the administrative surface",
                Surface::Administrative,
                "Auth flow not enabled for this client",
            ),
        ] {
            let engine = engine();
            let (router, _seen) = router(&engine, Behaviour::of(1));
            let (user_pool_id, client_id) =
                given_pool(&router, "flows", &EVERY_TRIGGER, flows, "LEGACY").await;
            let (status, payload) = dispatch(
                &router,
                surface.signed(),
                surface.initiate(),
                &surface.initiate_body(&user_pool_id, &client_id),
            )
            .await;
            if enabled {
                assert_eq!(
                    (status, payload["ChallengeName"].as_str()),
                    (200, Some(CUSTOM_CHALLENGE)),
                    "case {case:?} on {surface_case:?}: expected the flow to be served, \
                     got {status} with {payload}"
                );
            } else {
                assert_eq!(
                    (status, error_code(&payload), message(&payload)),
                    (
                        400,
                        "InvalidParameterException".to_string(),
                        refusal.to_string()
                    ),
                    "case {case:?} on {surface_case:?}: expected the flow to be refused, \
                     got {status} with {payload}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_sign_in_cannot_be_challenged_without_limit() {
    // A define function that NEVER issues the tokens asks for another custom challenge for
    // as long as the service lets it, and each answered leg is one more entry in a store the
    // caller grows — so the sign-in is ended rather than challenged forever.
    let engine = engine();
    let (router, _seen) = router(&engine, Behaviour::of(usize::MAX));
    let (user_pool_id, client_id) = given_pool(
        &router,
        "endless",
        &EVERY_TRIGGER,
        &[ALLOW_CUSTOM_AUTH],
        "LEGACY",
    )
    .await;
    let surface = Surface::Administrative;
    let started = ok(
        &router,
        surface.initiate(),
        &surface.initiate_body(&user_pool_id, &client_id),
    )
    .await;
    let mut session = started["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a session, got {started}"))
        .to_string();

    // Generous room: the bound is the emulator's, and this loop only has to reach it.
    let mut legs = 0_usize;
    let refusal = loop {
        let (status, payload) = dispatch(
            &router,
            surface.signed(),
            surface.respond(),
            &surface.respond_body(
                &user_pool_id,
                &client_id,
                CUSTOM_CHALLENGE,
                &session,
                true,
            ),
        )
        .await;
        if status != 200 {
            break payload;
        }
        legs += 1;
        assert!(
            legs < 1_000,
            "case \"a define function that never issues tokens\": the sign-in must be \
             ended by a bound, but it was still being challenged after {legs} legs"
        );
        session = payload["Session"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case \"a define function that never issues tokens\": leg {legs} must \
                     carry a session, got {payload}"
                )
            })
            .to_string();
    };
    assert_eq!(
        (error_code(&refusal), message(&refusal)),
        (
            "NotAuthorizedException".to_string(),
            "Incorrect username or password.".to_string()
        ),
        "case \"a define function that never issues tokens\": expected the sign-in to be \
         refused once it is over, got {refusal} after {legs} legs"
    );
    // The session the bound ended carries no further response either.
    let (status, replayed) = dispatch(
        &router,
        surface.signed(),
        surface.respond(),
        &surface.respond_body(&user_pool_id, &client_id, CUSTOM_CHALLENGE, &session, true),
    )
    .await;
    assert_ne!(
        status, 200,
        "case \"a replay of the ended session\": expected the session to carry no further \
         response, got {replayed}"
    );
}

#[tokio::test]
async fn a_name_the_pool_holds_nobody_under_reaches_no_function() {
    // A challenge of this flow is served to, and answered for, a stored user, so a name the
    // pool holds nobody under is refused before any function of the pool is invoked. The
    // rows differ along the app client's `PreventUserExistenceErrors`, which decides WHICH
    // refusal, and along the surface that asked.
    let rows: [(&str, &str, Surface, &str, &str); 4] = [
        (
            "existence errors prevented, on the client surface",
            "ENABLED",
            Surface::Client,
            "NotAuthorizedException",
            "Incorrect username or password.",
        ),
        (
            "existence errors prevented, on the administrative surface",
            "ENABLED",
            Surface::Administrative,
            "NotAuthorizedException",
            "Incorrect username or password.",
        ),
        (
            "existence errors not prevented, on the client surface",
            "LEGACY",
            Surface::Client,
            "UserNotFoundException",
            "User does not exist.",
        ),
        (
            "existence errors not prevented, on the administrative surface",
            "LEGACY",
            Surface::Administrative,
            "UserNotFoundException",
            "User does not exist.",
        ),
    ];
    for (case, prevents, surface, code, text) in rows {
        let engine = engine();
        let (router, seen) = router(&engine, Behaviour::of(1));
        let (user_pool_id, client_id) = given_pool(
            &router,
            "absent",
            &EVERY_TRIGGER,
            &[ALLOW_CUSTOM_AUTH],
            prevents,
        )
        .await;
        let mut body = surface.initiate_body(&user_pool_id, &client_id);
        body["AuthParameters"] = json!({ "USERNAME": "nobody-here" });
        let (status, payload) =
            dispatch(&router, surface.signed(), surface.initiate(), &body).await;
        assert_eq!(
            (status, error_code(&payload), message(&payload)),
            (400, code.to_string(), text.to_string()),
            "case {case:?}: expected the refusal this app client words, got {status} \
             with {payload}"
        );
        assert!(
            seen.lock()
                .expect("the event log is not poisoned")
                .is_empty(),
            "case {case:?}: a name the pool holds nobody under must reach no function, \
             got {:?}",
            seen.lock().expect("the event log is not poisoned")
        );
    }
}

#[tokio::test]
async fn the_pre_authentication_trigger_gates_a_custom_sign_in() {
    // The stage every sign-in attempt reaches before anything else: a function that allows
    // it is invoked FIRST and the sequence then runs, and one that raises leaves the attempt
    // refused with that trigger's own failure and no function of the sequence invoked.
    let configured = [
        Trigger::PreAuthentication,
        Trigger::Define,
        Trigger::Create,
        Trigger::Verify,
    ];
    for (case, raises) in [
        ("a function that allows the sign-in", false),
        ("a function that raises", true),
    ] {
        let engine = engine();
        let (router, seen) = router(
            &engine,
            Behaviour {
                legs: 1,
                serves_parameters: true,
                pre_authentication_raises: raises,
            },
        );
        let surface = Surface::Administrative;
        let (user_pool_id, client_id) = given_pool(
            &router,
            "gated",
            &configured,
            &[ALLOW_CUSTOM_AUTH],
            "LEGACY",
        )
        .await;
        let (status, payload) = dispatch(
            &router,
            surface.signed(),
            surface.initiate(),
            &surface.initiate_body(&user_pool_id, &client_id),
        )
        .await;
        let sources: Vec<String> = seen
            .lock()
            .expect("the event log is not poisoned")
            .iter()
            .map(|event| event["triggerSource"].as_str().unwrap_or_default().to_string())
            .collect();
        if raises {
            assert_eq!(
                (status, error_code(&payload), message(&payload)),
                (
                    400,
                    "UserLambdaValidationException".to_string(),
                    format!("PreAuthentication failed with error {RAISED}.")
                ),
                "case {case:?}: expected the gate's own failure, got {status} with {payload}"
            );
            assert_eq!(
                sources,
                vec!["PreAuthentication_Authentication"],
                "case {case:?}: a gated-away attempt must reach no function of the \
                 sequence, got {sources:?}"
            );
        } else {
            assert_eq!(
                (status, payload["ChallengeName"].as_str()),
                (200, Some(CUSTOM_CHALLENGE)),
                "case {case:?}: expected the challenge to be served, got {status} \
                 with {payload}"
            );
            assert_eq!(
                sources,
                vec![
                    "PreAuthentication_Authentication",
                    "DefineAuthChallenge_Authentication",
                    "CreateAuthChallenge_Authentication",
                ],
                "case {case:?}: expected the gate before the sequence, got {sources:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_response_that_carries_no_answer_answers_no_custom_challenge() {
    // The rule: the pool's verify function judges the answer, so the response has to carry
    // one — under the entry every answered challenge of this service carries its answer in.
    let engine = engine();
    let (router, seen) = router(&engine, Behaviour::of(1));
    let (user_pool_id, client_id) = given_pool(
        &router,
        "noanswer",
        &EVERY_TRIGGER,
        &[ALLOW_CUSTOM_AUTH],
        "LEGACY",
    )
    .await;
    let surface = Surface::Administrative;
    let started = ok(
        &router,
        surface.initiate(),
        &surface.initiate_body(&user_pool_id, &client_id),
    )
    .await;
    let session = started["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a session, got {started}"))
        .to_string();
    let invoked = seen.lock().expect("the event log is not poisoned").len();

    let (status, payload) = dispatch(
        &router,
        surface.signed(),
        surface.respond(),
        &json!({
            "UserPoolId": user_pool_id,
            "ClientId": client_id,
            "ChallengeName": CUSTOM_CHALLENGE,
            "Session": session,
            "ChallengeResponses": { CHALLENGE_USERNAME: USERNAME },
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), message(&payload)),
        (
            400,
            "InvalidParameterException".to_string(),
            format!("Missing required parameter {ANSWER}")
        ),
        "case \"a response carrying no answer\": expected the missing entry to be named, \
         got {status} with {payload}"
    );
    assert_eq!(
        seen.lock().expect("the event log is not poisoned").len(),
        invoked,
        "case \"a response carrying no answer\": a malformed response reaches no function"
    );

    // The challenge is still outstanding, so a corrected response answers it.
    let answered = ok(
        &router,
        surface.respond(),
        &surface.respond_body(&user_pool_id, &client_id, CUSTOM_CHALLENGE, &session, true),
    )
    .await;
    assert!(
        answered["AuthenticationResult"]["AccessToken"].is_string(),
        "case \"a corrected response\": expected the minted tokens, got {answered}"
    );
}
