// SPDX-License-Identifier: CC0-1.0

//! Which of the triggers a SIGN-IN fires the request's own `ClientMetadata` reaches.
//!
//! THE RULE UNDER TEST, one level above any single trigger:
//!
//! > `ClientMetadata` is "a map of custom key-value pairs that you can provide as input for
//! > any custom workflows that this action triggers", and where the operation's own member
//! > lists the triggers that input reaches, those are the only ones it reaches: "the
//! > `ClientMetadata` value is passed as input to the functions for only the following
//! > triggers: Pre signup, Pre authentication, User migration", while "this request also
//! > invokes the functions for the following triggers, but doesn't pass `ClientMetadata`:
//! > Post authentication, Custom message, Pre token generation, Create auth challenge,
//! > Define auth challenge, Custom email sender, Custom SMS sender"
//! > (`InitiateAuth$ClientMetadata` and `AdminInitiateAuth$ClientMetadata`, this service's
//! > model). So a function on the second list sees no `clientMetadata` in its event whatever
//! > the sign-in's caller assigned, and one on the first sees exactly what was assigned.
//!
//! The first two suites are that rule over the SET of triggers one sign-in can fire — one
//! row per trigger, each row also differing in the `ClientMetadata` the call assigns (none,
//! one pair, two, three) — driven once through each of the two operations the rule names.
//! The third is the counterpart that keeps the rule from collapsing into "a trigger never
//! sees metadata": `RespondToAuthChallenge` and `AdminRespondToAuthChallenge` state no such
//! withholding list, so the post-authentication function of a sign-in THEY complete does see
//! what they assigned.
//!
//! Every row runs a REAL deployment package: Cognito and Lambda are mounted on one engine,
//! as the assembled emulator mounts them, and the pool's trigger names a `python3.12`
//! function whose handler RAISES, quoting the event's own `triggerSource` and the sorted key
//! names of its `request.clientMetadata` (or `none` for an event carrying none). A trigger's
//! error reaches the client inside the refusal of the operation that fired it, so that
//! refusal is where each row reads the metadata the function was actually handed. Nothing
//! asserted here is a value baked into the service: the pool id, the client id, the function
//! ARN and every username come back from the state the setup calls created, and each row's
//! expected key list is computed from the map its own call sent.

use std::io::Write as _;
use std::time::{Duration, Instant};

use base64::Engine as _;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::trigger_source_branching::{cognito, ok, router, GOOD_PASSWORD};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// Where Lambda's `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying Lambda's `Role` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The module and attribute the trigger functions' packages carry their handler as.
const HANDLER: &str = "lambda_function.lambda_handler";

/// How long a wait for a function to report `Active` is given before it is a failure.
/// Generous: the span is the emulator's to choose and nothing here tests it.
const BUDGET: Duration = Duration::from_secs(60);

/// How long a poll waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The password every user below holds, and the one the challenge of the last suite chooses.
const CHOSEN_PASSWORD: &str = "Ch0sen!Passw0rd";

/// What the reporting handler quotes for an event whose `request` carries no
/// `clientMetadata` at all, or an empty one.
const NO_KEYS: &str = "none";

/// The status a trigger that reported an error leaves the operation to answer with.
const REFUSED: u16 = 400;

/// The error class "a user validation exception with the Lambda service" amounts to (this
/// service's model for `UserLambdaValidationException`).
const TRIGGER_REPORTED_ERROR: &str = "UserLambdaValidationException";

/// The handler every observed trigger below runs: it RAISES, quoting the stage it was
/// invoked for and the sorted key names of the `clientMetadata` its event carried — the one
/// channel a trigger's own view of its event reaches a client through.
const REPORTING_SOURCE: &str = r#"
def lambda_handler(event, context):
    request = event.get("request") or {}
    keys = ",".join(sorted((request.get("clientMetadata") or {}).keys())) or "none"
    raise Exception("source=" + event["triggerSource"] + " keys=" + keys)
"#;

/// The handler of the define-auth-challenge function a row that observes the CREATE stage
/// needs: it names a challenge for the sequence to serve, so the create function is reached
/// at all. It reports nothing and is never the function a row reads its event from.
const DEFINING_SOURCE: &str = r#"
def lambda_handler(event, context):
    response = event.get("response") or {}
    response["challengeName"] = "CUSTOM_CHALLENGE"
    response["failAuthentication"] = False
    response["issueTokens"] = False
    event["response"] = response
    return event
"#;

/// A SigV4 `Authorization` whose credential scope names `service`, which is what routes the
/// request. The signature is never checked here.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One REST call to Lambda, answering its status and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &Value,
) -> (u16, Value) {
    let payload = if body.is_null() {
        Bytes::new()
    } else {
        Bytes::from(body.to_string())
    };
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("lambda"))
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

/// A .zip deployment package holding `source` as the module the handler names.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("lambda_function.py", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// Create the trigger function `name` running `source`, wait until Lambda reports it
/// `Active`, grant Amazon Cognito the invocation, and answer the ARN Lambda minted for it.
async fn trigger_function(router: &MultiServiceRouter, name: &str, source: &str) -> String {
    let (status, created) = lambda(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": ROLE,
            "Runtime": "python3.12",
            "Handler": HANDLER,
            "Timeout": 10,
            "Code": { "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(source)) },
        }),
    )
    .await;
    assert_eq!(
        status, 201,
        "CreateFunction {name:?} must answer 201, got {status} with {created}"
    );
    let arn = created["FunctionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateFunction must mint an ARN, got {created}"))
        .to_string();

    // An invocation only reaches a function Lambda reports as active, so the condition is
    // waited FOR rather than waited out.
    let deadline = Instant::now() + BUDGET;
    loop {
        let (_, read) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &Value::Null,
        )
        .await;
        if read["State"].as_str() == Some("Active") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the trigger function {name:?} never became Active: {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }

    // Amazon Cognito invokes a trigger as its OWN service principal, so the function's
    // resource-based policy has to admit it — written through the one spelling of that grant
    // this crate has (`crate::trigger_invoke_permission`, the suite that owns the rule).
    crate::trigger_invoke_permission::grant_cognito_trigger_invoke(router, REGION, name).await;
    arn
}

/// Which pair of operations drives a row: the self-service pair, authorized by the app
/// client alone, and the administrative pair, authorized by IAM credentials. The rule names
/// both sign-ins, so every row runs through each.
#[derive(Clone, Copy, Debug)]
enum Driver {
    SelfService,
    Administrative,
}

impl Driver {
    /// The operation that STARTS a sign-in on this surface.
    fn initiate(self) -> &'static str {
        match self {
            Self::SelfService => "InitiateAuth",
            Self::Administrative => "AdminInitiateAuth",
        }
    }

    /// The operation that ANSWERS an outstanding challenge on it.
    fn respond(self) -> &'static str {
        match self {
            Self::SelfService => "RespondToAuthChallenge",
            Self::Administrative => "AdminRespondToAuthChallenge",
        }
    }

    /// The `AuthFlowType` value this surface's password sign-in asks for.
    fn password_flow(self) -> &'static str {
        match self {
            Self::SelfService => "USER_PASSWORD_AUTH",
            Self::Administrative => "ADMIN_USER_PASSWORD_AUTH",
        }
    }
}

/// Which trigger of the sign-in a row observes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Observed {
    PreAuthentication,
    UserMigration,
    PostAuthentication,
    PreTokenGeneration,
    DefineAuthChallenge,
    CreateAuthChallenge,
    CustomMessage,
}

impl Observed {
    /// The `LambdaConfig` this trigger is configured through, with `reporting` as the
    /// function that reports its event and `defining` as the define-auth-challenge function
    /// a row observing the create stage needs to get past.
    fn lambda_config(self, reporting: &str, defining: &str) -> Value {
        match self {
            Self::PreAuthentication => json!({ "PreAuthentication": reporting }),
            Self::UserMigration => json!({ "UserMigration": reporting }),
            Self::PostAuthentication => json!({ "PostAuthentication": reporting }),
            Self::PreTokenGeneration => json!({ "PreTokenGeneration": reporting }),
            Self::DefineAuthChallenge => json!({ "DefineAuthChallenge": reporting }),
            Self::CreateAuthChallenge => json!({
                "DefineAuthChallenge": defining,
                "CreateAuthChallenge": reporting,
            }),
            Self::CustomMessage => json!({ "CustomMessage": reporting }),
        }
    }

    /// How a failure of this trigger names it, which is the fixed first word of the refusal.
    fn trigger(self) -> &'static str {
        match self {
            Self::PreAuthentication => "PreAuthentication",
            Self::UserMigration => "UserMigration",
            Self::PostAuthentication => "PostAuthentication",
            Self::PreTokenGeneration => "PreTokenGeneration",
            Self::DefineAuthChallenge => "DefineAuthChallenge",
            Self::CreateAuthChallenge => "CreateAuthChallenge",
            Self::CustomMessage => "CustomMessage",
        }
    }

    /// The `triggerSource` the event of this stage carries, as Amazon Cognito documents the
    /// sources of each trigger: its name and the stage that reached it, which for every
    /// trigger a sign-in fires is the authentication.
    fn trigger_source(self) -> String {
        match self {
            Self::PreTokenGeneration => "TokenGeneration_Authentication".to_string(),
            other => format!("{}_Authentication", other.trigger()),
        }
    }

    /// Whether the sign-in's `ClientMetadata` is "passed as input to the functions for" this
    /// trigger — the allow-list of `InitiateAuth$ClientMetadata` and
    /// `AdminInitiateAuth$ClientMetadata`: Pre signup, Pre authentication, User migration.
    fn is_passed_the_metadata(self) -> bool {
        matches!(self, Self::PreAuthentication | Self::UserMigration)
    }

    /// Whether the sign-in that reaches this stage presents a name the pool holds NO user
    /// under: the migrate-user trigger is reached for exactly that name.
    fn signs_in_an_unknown_name(self) -> bool {
        self == Self::UserMigration
    }

    /// Whether reaching this stage needs the user to owe a SECOND FACTOR, which is what
    /// makes the sign-in issue the message whose trigger this is.
    fn needs_a_second_factor(self) -> bool {
        self == Self::CustomMessage
    }

    /// Whether this stage is reached by the custom authentication sequence rather than by a
    /// password flow.
    fn is_custom_auth(self) -> bool {
        matches!(self, Self::DefineAuthChallenge | Self::CreateAuthChallenge)
    }
}

/// One row: the trigger it observes and the `ClientMetadata` its sign-in assigns.
struct Row {
    case: &'static str,
    observed: Observed,
    metadata: &'static [(&'static str, &'static str)],
}

/// The rows span the triggers one sign-in can fire — the two the member passes the metadata
/// to and every one it withholds it from — and, across them, the shape of the metadata
/// itself: none assigned, one pair, two, three.
const ROWS: &[Row] = &[
    Row {
        case: "the pre-authentication trigger of the sign-in itself",
        observed: Observed::PreAuthentication,
        metadata: &[("origin", "kiosk"), ("shift", "night")],
    },
    Row {
        case: "that same trigger for a sign-in that assigned no ClientMetadata at all",
        observed: Observed::PreAuthentication,
        metadata: &[],
    },
    Row {
        case: "the migrate-user trigger of a sign-in naming a user the pool does not hold",
        observed: Observed::UserMigration,
        metadata: &[("tenant", "acme")],
    },
    Row {
        case: "the post-authentication trigger of the completed sign-in",
        observed: Observed::PostAuthentication,
        metadata: &[("origin", "kiosk"), ("shift", "night")],
    },
    Row {
        case: "the pre-token-generation trigger of the tokens it mints",
        observed: Observed::PreTokenGeneration,
        metadata: &[("first", "1"), ("second", "2"), ("third", "3")],
    },
    Row {
        case: "the define-auth-challenge trigger of a custom sign-in",
        observed: Observed::DefineAuthChallenge,
        metadata: &[("zone", "north")],
    },
    Row {
        case: "the create-auth-challenge trigger that serves the challenge it named",
        observed: Observed::CreateAuthChallenge,
        metadata: &[("zone", "north")],
    },
    Row {
        case: "the custom message trigger of the second factor the sign-in sends",
        observed: Observed::CustomMessage,
        metadata: &[("medium", "sms")],
    },
];

/// The `ClientMetadata` member a row's call carries, or `Value::Null` for a row that assigns
/// none at all.
fn metadata(pairs: &[(&str, &str)]) -> Value {
    if pairs.is_empty() {
        return Value::Null;
    }
    let mut members = serde_json::Map::new();
    for (name, value) in pairs {
        members.insert((*name).to_string(), json!(value));
    }
    Value::Object(members)
}

/// The key list the handler quotes for `pairs`: their names in sorted order, and [`NO_KEYS`]
/// for a map with nothing in it.
fn quoted_keys(pairs: &[(&str, &str)]) -> String {
    if pairs.is_empty() {
        return NO_KEYS.to_string();
    }
    let mut names: Vec<&str> = pairs.iter().map(|(name, _)| *name).collect();
    names.sort_unstable();
    names.join(",")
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

/// A pool whose `LambdaConfig` is `lambda_config`, with an app client admitting every flow
/// these suites drive, and — when `second_factor` — a text-message factor on offer.
async fn pool_with_client(
    router: &MultiServiceRouter,
    name: &str,
    lambda_config: Value,
    second_factor: bool,
) -> (String, String) {
    let created = ok(
        router,
        "CreateUserPool",
        &json!({ "PoolName": name, "LambdaConfig": lambda_config }),
    )
    .await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPool must mint an id, got {created}"))
        .to_string();
    if second_factor {
        ok(
            router,
            "SetUserPoolMfaConfig",
            &json!({ "UserPoolId": user_pool_id, "MfaConfiguration": "OPTIONAL" }),
        )
        .await;
    }
    let client = ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": format!("{name}-app"),
            "ExplicitAuthFlows": [
                "ALLOW_USER_PASSWORD_AUTH",
                "ALLOW_ADMIN_USER_PASSWORD_AUTH",
                "ALLOW_CUSTOM_AUTH",
                "ALLOW_REFRESH_TOKEN_AUTH",
            ],
        }),
    )
    .await;
    let client_id = client["UserPoolClient"]["ClientId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateUserPoolClient must mint a client id, got {client}"))
        .to_string();
    (user_pool_id, client_id)
}

/// Store `username` as a CONFIRMED user of `user_pool_id` holding [`GOOD_PASSWORD`] and a
/// verified address and number, activating its text-message factor when `second_factor`.
/// No message is sent by the setup itself ("set to `SUPPRESS` to suppress sending the
/// message", `AdminCreateUser$MessageAction`), so every invocation a row observes is the one
/// its own sign-in made.
async fn confirmed_user(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    username: &str,
    second_factor: bool,
) {
    ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "MessageAction": "SUPPRESS",
            "UserAttributes": [
                { "Name": "email", "Value": format!("{username}@example.test") },
                { "Name": "email_verified", "Value": "true" },
                { "Name": "phone_number", "Value": "+15555550123" },
                { "Name": "phone_number_verified", "Value": "true" },
            ],
        }),
    )
    .await;
    ok(
        router,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": username,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    if second_factor {
        ok(
            router,
            "AdminSetUserMFAPreference",
            &json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "SMSMfaSettings": { "Enabled": true, "PreferredMfa": true },
            }),
        )
        .await;
    }
}

/// The sign-in body `driver` sends for `row`: the flow the observed stage is reached
/// through, the user it names, and the row's own `ClientMetadata`.
fn sign_in_body(driver: Driver, row: &Row, user_pool_id: &str, client_id: &str, username: &str) -> Value {
    let mut auth_parameters = json!({ "USERNAME": username });
    if !row.observed.is_custom_auth() {
        auth_parameters["PASSWORD"] = json!(GOOD_PASSWORD);
    }
    let flow = if row.observed.is_custom_auth() {
        "CUSTOM_AUTH"
    } else {
        driver.password_flow()
    };
    let mut body = json!({
        "ClientId": client_id,
        "AuthFlow": flow,
        "AuthParameters": auth_parameters,
    });
    if matches!(driver, Driver::Administrative) {
        body["UserPoolId"] = json!(user_pool_id);
    }
    let assigned = metadata(row.metadata);
    if !assigned.is_null() {
        body["ClientMetadata"] = assigned;
    }
    body
}

/// Drive every row of [`ROWS`] through `driver` and assert what each observed trigger was
/// handed.
async fn the_allow_list_holds_for(driver: Driver) {
    let router = router();
    let reporting = trigger_function(
        &router,
        &format!("metadata-reporter-{}", driver.initiate()),
        REPORTING_SOURCE,
    )
    .await;
    let defining = trigger_function(
        &router,
        &format!("challenge-definer-{}", driver.initiate()),
        DEFINING_SOURCE,
    )
    .await;

    for (index, row) in ROWS.iter().enumerate() {
        let case = format!("{} through {}", row.case, driver.initiate());
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("allow-list-{}-{index}", driver.initiate()),
            row.observed.lambda_config(&reporting, &defining),
            row.observed.needs_a_second_factor(),
        )
        .await;
        let username = format!("signer{index}");
        if !row.observed.signs_in_an_unknown_name() {
            confirmed_user(
                &router,
                &user_pool_id,
                &username,
                row.observed.needs_a_second_factor(),
            )
            .await;
        }

        let (status, answered) = cognito(
            &router,
            driver.initiate(),
            &sign_in_body(driver, row, &user_pool_id, &client_id, &username),
        )
        .await;

        // The function RAN and reported an error, which is what the operation answers as
        // its own modelled Lambda validation failure, naming the trigger that failed.
        assert_eq!(
            (status, error_code(&answered)),
            (REFUSED, TRIGGER_REPORTED_ERROR.to_string()),
            "case {case:?}: expected the sign-in to report the trigger's own failure, got \
             {status} with {answered}"
        );
        let expected = match row.observed.is_passed_the_metadata() {
            true => quoted_keys(row.metadata),
            false => NO_KEYS.to_string(),
        };
        assert_eq!(
            message(&answered),
            format!(
                "{} failed with error source={} keys={expected}.",
                row.observed.trigger(),
                row.observed.trigger_source()
            ),
            "case {case:?}: expected the function to have been handed keys {expected:?}, got \
             {answered}"
        );
        assert!(
            answered.get("AuthenticationResult").is_none(),
            "case {case:?}: a refused sign-in mints no tokens, got {answered}"
        );
    }
}

#[tokio::test]
async fn initiate_auth_passes_its_client_metadata_only_to_the_triggers_its_member_lists() {
    the_allow_list_holds_for(Driver::SelfService).await;
}

#[tokio::test]
async fn admin_initiate_auth_passes_its_client_metadata_only_to_the_triggers_its_member_lists() {
    the_allow_list_holds_for(Driver::Administrative).await;
}

#[tokio::test]
async fn a_challenge_response_does_pass_its_client_metadata_to_the_post_authentication_trigger() {
    let router = router();
    let reporting = trigger_function(&router, "metadata-reporter-respond", REPORTING_SOURCE).await;

    for driver in [Driver::SelfService, Driver::Administrative] {
        let case = format!("a sign-in completed by {}", driver.respond());
        let (user_pool_id, client_id) = pool_with_client(
            &router,
            &format!("respond-metadata-{}", driver.respond()),
            json!({ "PostAuthentication": reporting }),
            false,
        )
        .await;
        // A user an administrator created with a TEMPORARY password owes a password change,
        // so the sign-in itself only answers the challenge — it completes nothing and fires
        // no post-authentication trigger — and the response below is what completes it.
        let username = "challenged";
        ok(
            &router,
            "AdminCreateUser",
            &json!({
                "UserPoolId": user_pool_id,
                "Username": username,
                "MessageAction": "SUPPRESS",
                "TemporaryPassword": GOOD_PASSWORD,
                "UserAttributes": [
                    { "Name": "email", "Value": format!("{username}@example.test") },
                ],
            }),
        )
        .await;
        let mut started = json!({
            "ClientId": client_id,
            "AuthFlow": driver.password_flow(),
            "AuthParameters": { "USERNAME": username, "PASSWORD": GOOD_PASSWORD },
        });
        if matches!(driver, Driver::Administrative) {
            started["UserPoolId"] = json!(user_pool_id);
        }
        let challenge = ok(&router, driver.initiate(), &started).await;
        assert_eq!(
            challenge["ChallengeName"],
            json!("NEW_PASSWORD_REQUIRED"),
            "case {case:?}: the sign-in must owe the password change, got {challenge}"
        );
        let session = challenge["Session"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the challenge must carry a session"))
            .to_string();

        let assigned: &[(&str, &str)] = &[("origin", "kiosk"), ("shift", "night")];
        let mut response = json!({
            "ClientId": client_id,
            "ChallengeName": "NEW_PASSWORD_REQUIRED",
            "Session": session,
            "ChallengeResponses": { "USERNAME": username, "NEW_PASSWORD": CHOSEN_PASSWORD },
            "ClientMetadata": metadata(assigned),
        });
        if matches!(driver, Driver::Administrative) {
            response["UserPoolId"] = json!(user_pool_id);
        }
        let (status, answered) = cognito(&router, driver.respond(), &response).await;
        assert_eq!(
            (status, error_code(&answered)),
            (REFUSED, TRIGGER_REPORTED_ERROR.to_string()),
            "case {case:?}: expected the response to report the trigger's own failure, got \
             {status} with {answered}"
        );
        // This operation's `ClientMetadata` states no withheld trigger, so the function of
        // the stage it reached is handed what it assigned.
        assert_eq!(
            message(&answered),
            format!(
                "PostAuthentication failed with error source=PostAuthentication_Authentication \
                 keys={}.",
                quoted_keys(assigned)
            ),
            "case {case:?}: expected the assigned keys to reach the trigger, got {answered}"
        );
    }
}
