// SPDX-License-Identifier: CC0-1.0

//! Which app client an attempt is observed under, and the account's API usage a served call
//! is counted into.
//!
//! Two rules, both about WHERE a user pool's own observation of a call lands.
//!
//! The first is the `UserPoolClient` dimension of the `AWS/Cognito` counters: it names which
//! app client the attempt ran against, and every attempt has an answer to that — the app
//! client's own id where the pool HAS that client, the administrative value where the call
//! was made with no app client at all (an administrative call is authorized by IAM
//! credentials, so there is no app client for the request to name), and the invalid value
//! where the request named a client id the pool holds no app client for. The id such a
//! request named is never itself a dimension value, so a caller cannot mint series in a
//! pool's namespace by naming ids at it. The rows span what the rule generalises over: which
//! operation terminated the attempt, whether it named an app client the pool has, one it does
//! not, or none at all, which counter the attempt belongs to, and whether it completed, was
//! refused, or registered nobody.
//!
//! The second is the account's API usage, in the reserved `AWS/Usage` namespace: a user pool
//! bounds its API by CATEGORY — the account holds one request-rate limit per category — so
//! every call it serves is counted into the `CallCount` series of the category that operation
//! belongs to, under the usage dimension set, and the calls of every operation in one
//! category add up into one series. The rows span which operations were called, which
//! category they belong to, and how they were answered.
//!
//! Both services are mounted on ONE engine exactly as the assembled emulator mounts them,
//! which is what makes the store the pool writes the one CloudWatch reads.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use service_com_amazonaws_cloudwatch_graniteserviceversion20100801 as cloudwatch;
use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

/// The `X-Amz-Target` prefix of this service, which is its Smithy shape's local name.
const COGNITO_TARGET_PREFIX: &str = "AWSCognitoIdentityProviderService";

/// The `X-Amz-Target` prefix CloudWatch serves its `awsJson1_0` wire under (that crate's
/// OPERATIONS.md "Wire protocol").
const CLOUDWATCH_TARGET_PREFIX: &str = "GraniteServiceVersion20100801";

/// The namespace a user pool's own metrics live in, and the counters an attempt is observed
/// in.
const COGNITO_NAMESPACE: &str = "AWS/Cognito";
const SIGN_IN_SUCCESSES: &str = "SignInSuccesses";
const TOKEN_REFRESH_SUCCESSES: &str = "TokenRefreshSuccesses";
const SIGN_UP_SUCCESSES: &str = "SignUpSuccesses";

/// The dimensions the counters are keyed on.
const USER_POOL: &str = "UserPool";
const USER_POOL_CLIENT: &str = "UserPoolClient";

/// The two `UserPoolClient` values that name no app client id: the one an attempt made with
/// no app client carries, and the one an attempt naming a client the pool does not have
/// carries.
const ADMIN_CLIENT: &str = "Admin";
const INVALID_CLIENT: &str = "Invalid";

/// The namespace an account's API usage is published in, and the metric counting its calls.
const USAGE_NAMESPACE: &str = "AWS/Usage";
const CALL_COUNT: &str = "CallCount";

/// The `Service` dimension a user pool's call counts are published under, and the `Type` and
/// `Class` of an API call count.
const USAGE_SERVICE: &str = "Cognito User Pool";
const USAGE_TYPE: &str = "API";
const USAGE_CLASS: &str = "None";

/// The API categories this suite drives calls of, named as the model spells a `Category`
/// value (`smithy_query(query="doc",shape="LimitDefinitionType",member="Attributes")`).
const USER_AUTHENTICATION: &str = "UserAuthentication";
const USER_CREATION: &str = "UserCreation";

/// A password satisfying a default pool's password policy.
const GOOD_PASSWORD: &str = "Passw0rd!2024";

/// The user the fixture creates and the rows sign in.
const USERNAME: &str = "fixture-user";

/// A `ClientIdType`-shaped id (pattern `^[\w+]+$`, length 1..128) no app client of any pool
/// here is created under.
const UNKNOWN_CLIENT_ID: &str = "nosuchappclient0000";

/// A `SessionType`-shaped value (length 20..4096) no challenge of any pool here issued.
const UNKNOWN_SESSION: &str = "nosuchauthsession0000000";

/// The period a read aggregates into, and how far either side of the calls its window
/// reaches, so the window holds every datapoint whatever minute the calls land in.
const PERIOD_SECS: i64 = 3600;
const WINDOW_SLACK_SECS: f64 = 1_200.0;

/// The `ExplicitAuthFlows` the fixture's app client admits: the client-side password and
/// refresh flows beside the administrative password flow, so one client serves every row.
const FLOWS: [&str; 3] = [
    "ALLOW_USER_PASSWORD_AUTH",
    "ALLOW_REFRESH_TOKEN_AUTH",
    "ALLOW_ADMIN_USER_PASSWORD_AUTH",
];

/// One emulator with this service and CloudWatch mounted on ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(cloudwatch::EmulatedService::new(engine));
    router.set_request_authentication(false);
    router
}

/// Wall-clock now as epoch seconds, the clock a metric window is measured against.
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// Dispatch one `awsJson` call and return its status and JSON body.
async fn json_rpc(
    router: &MultiServiceRouter,
    host: &str,
    signing_name: &str,
    content_type: &str,
    target: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", content_type)
        .header("x-amz-target", target)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/us-east-1/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// One cognito-idp call, as an SDK drives it.
async fn cognito(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    json_rpc(
        router,
        "cognito-idp.us-east-1.amazonaws.com",
        "cognito-idp",
        "application/x-amz-json-1.1",
        &format!("{COGNITO_TARGET_PREFIX}.{operation}"),
        body,
    )
    .await
}

/// The same call, requiring success.
async fn cognito_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = cognito(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// One CloudWatch call, requiring success.
async fn cloudwatch_ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = json_rpc(
        router,
        "monitoring.us-east-1.amazonaws.com",
        "monitoring",
        "application/x-amz-json-1.0",
        &format!("{CLOUDWATCH_TARGET_PREFIX}.{operation}"),
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The `(Sum, SampleCount)` one series reads back as over the window around the calls, or
/// `None` where the read answers no datapoint at all — the read a client watching the series
/// makes.
async fn observed(
    router: &MultiServiceRouter,
    namespace: &str,
    metric: &str,
    dimensions: &[(&str, &str)],
    opened: f64,
) -> Option<(f64, f64)> {
    let dimensions: Vec<Value> = dimensions
        .iter()
        .map(|(name, value)| json!({ "Name": name, "Value": value }))
        .collect();
    let answered = cloudwatch_ok(
        router,
        "GetMetricStatistics",
        &json!({
            "Namespace": namespace,
            "MetricName": metric,
            "Dimensions": dimensions,
            "StartTime": opened - WINDOW_SLACK_SECS,
            "EndTime": now_secs() + WINDOW_SLACK_SECS,
            "Period": PERIOD_SECS,
            "Statistics": ["Sum", "SampleCount"],
        }),
    )
    .await;
    let points = answered
        .get("Datapoints")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if points.is_empty() {
        return None;
    }
    let total = |member: &str| -> f64 {
        points
            .iter()
            .filter_map(|point| point.get(member).and_then(Value::as_f64))
            .sum()
    };
    Some((total("Sum"), total("SampleCount")))
}

/// A created pool with one app client, and one `CONFIRMED` user holding [`GOOD_PASSWORD`]
/// permanently.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// The calls the fixture itself makes of a METERED operation, per category: creating its user
/// is one administrative create, and nothing it does signs anybody in. The rows' own
/// expectations are stated on top of these.
const FIXTURE_CREATION_CALLS: f64 = 1.0;

/// Create the fixture: a pool, one app client admitting [`FLOWS`], and one confirmed user.
async fn given_fixture(router: &MultiServiceRouter) -> Fixture {
    let created = cognito_ok(router, "CreateUserPool", &json!({ "PoolName": "metered" })).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string();
    let created = cognito_ok(
        router,
        "CreateUserPoolClient",
        &json!({
            "UserPoolId": user_pool_id,
            "ClientName": "metered-client",
            "GenerateSecret": false,
            "ExplicitAuthFlows": FLOWS,
        }),
    )
    .await;
    let client_id = created["UserPoolClient"]["ClientId"]
        .as_str()
        .expect("a minted client id")
        .to_string();
    cognito_ok(
        router,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    cognito_ok(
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
    Fixture {
        user_pool_id,
        client_id,
    }
}

/// Which app client a driven call names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// The app client the pool holds.
    Held,
    /// A client id the pool holds no app client for.
    Unheld,
}

/// One call a row drives.
#[derive(Debug, Clone, Copy)]
enum Step {
    /// `AdminCreateUser`, which names no app client at all.
    AdminCreate(&'static str),
    /// `AdminCreateUser` with `MessageAction=RESEND`, which registers nobody.
    ResendInvitation(&'static str),
    /// `SignUp` through the pool's own app client.
    SelfRegister(&'static str),
    /// `AdminInitiateAuth` with the named app client, in the given `AuthFlow`.
    AdminSignIn(Named, &'static str),
    /// `AdminRespondToAuthChallenge` with the named app client.
    AdminRespond(Named),
    /// `InitiateAuth` with the named app client, which models no `UserPoolId`.
    SelfSignIn(Named),
    /// `CreateUserPool`, an operation no API category is stated for here.
    CreateAnotherPool,
}

/// Drive one step against the fixture and answer the status it was served with.
async fn drive(router: &MultiServiceRouter, fixture: &Fixture, step: Step) -> u16 {
    let client_of = |named: Named| match named {
        Named::Held => fixture.client_id.clone(),
        Named::Unheld => UNKNOWN_CLIENT_ID.to_string(),
    };
    let (operation, body) = match step {
        Step::AdminCreate(username) => (
            "AdminCreateUser",
            json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": username,
                "MessageAction": "SUPPRESS",
            }),
        ),
        Step::ResendInvitation(username) => (
            "AdminCreateUser",
            json!({
                "UserPoolId": fixture.user_pool_id,
                "Username": username,
                "MessageAction": "RESEND",
            }),
        ),
        Step::SelfRegister(username) => (
            "SignUp",
            json!({
                "ClientId": fixture.client_id,
                "Username": username,
                "Password": GOOD_PASSWORD,
            }),
        ),
        Step::AdminSignIn(named, flow) => (
            "AdminInitiateAuth",
            json!({
                "UserPoolId": fixture.user_pool_id,
                "ClientId": client_of(named),
                "AuthFlow": flow,
                "AuthParameters": {
                    "USERNAME": USERNAME,
                    "PASSWORD": GOOD_PASSWORD,
                    "REFRESH_TOKEN": UNKNOWN_SESSION,
                },
            }),
        ),
        Step::AdminRespond(named) => (
            "AdminRespondToAuthChallenge",
            json!({
                "UserPoolId": fixture.user_pool_id,
                "ClientId": client_of(named),
                "ChallengeName": "NEW_PASSWORD_REQUIRED",
                "Session": UNKNOWN_SESSION,
                "ChallengeResponses": { "USERNAME": USERNAME, "NEW_PASSWORD": GOOD_PASSWORD },
            }),
        ),
        Step::SelfSignIn(named) => (
            "InitiateAuth",
            json!({
                "ClientId": client_of(named),
                "AuthFlow": "USER_PASSWORD_AUTH",
                "AuthParameters": { "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD },
            }),
        ),
        Step::CreateAnotherPool => ("CreateUserPool", json!({ "PoolName": "another-pool" })),
    };
    let (status, _) = cognito(router, operation, &body).await;
    status
}

/// Which `UserPoolClient` value a row's expectation is about.
#[derive(Debug, Clone, Copy)]
enum Dimension {
    /// The app client the pool holds, by its own minted id.
    HeldClient,
    /// The value for an attempt made with no app client.
    Administrative,
    /// The value for an attempt naming a client the pool does not have.
    Invalid,
    /// The raw id such an attempt named, which is no dimension value at all.
    RawUnheldId,
}

/// What one series must read back as after a row's calls: the counter, the
/// `UserPoolClient` value it is keyed on, and the `(Sum, SampleCount)` it holds — `None`
/// where the series holds no datapoint at all.
type SeriesExpectation = (&'static str, Dimension, Option<(f64, f64)>);

/// One row of the dimension table: the calls it drives, and what each series must read back
/// as afterwards.
struct DimensionRow {
    case: &'static str,
    steps: &'static [Step],
    expected: &'static [SeriesExpectation],
}

/// RULE: the `UserPoolClient` dimension of a counter names WHICH app client the attempt ran
/// against — the client's own id where the pool has it, the administrative value where the
/// call was made with no app client, and the invalid value where it named a client the pool
/// does not have, never the id it named.
#[tokio::test]
async fn the_client_dimension_names_which_app_client_an_attempt_ran_against() {
    let rows: &[DimensionRow] = &[
        DimensionRow {
            case: "two administrative creates",
            steps: &[Step::AdminCreate("first"), Step::AdminCreate("second")],
            // The fixture's own create is an administrative registration of this pool too,
            // so the series holds it beside the row's two.
            expected: &[
                (SIGN_UP_SUCCESSES, Dimension::Administrative, Some((3.0, 3.0))),
                (SIGN_UP_SUCCESSES, Dimension::HeldClient, None),
            ],
        },
        DimensionRow {
            case: "an administrative create beside a self-service registration",
            steps: &[Step::AdminCreate("first"), Step::SelfRegister("registrant")],
            expected: &[
                (SIGN_UP_SUCCESSES, Dimension::Administrative, Some((2.0, 2.0))),
                (SIGN_UP_SUCCESSES, Dimension::HeldClient, Some((1.0, 1.0))),
            ],
        },
        DimensionRow {
            case: "an administrative create the pool refused",
            // The fixture already holds [`USERNAME`], so creating it again is refused —
            // an attempt that registered nobody, which is the zero-valued sample.
            steps: &[Step::AdminCreate("first"), Step::AdminCreate(USERNAME)],
            expected: &[(
                SIGN_UP_SUCCESSES,
                Dimension::Administrative,
                Some((2.0, 3.0)),
            )],
        },
        DimensionRow {
            case: "an invitation sent again to a user that already exists",
            steps: &[
                Step::AdminCreate("invitee"),
                Step::ResendInvitation("invitee"),
            ],
            // The create of that user is its registration, and the resend is no second
            // attempt at it: two creates, two samples, and nothing for the resend.
            expected: &[(
                SIGN_UP_SUCCESSES,
                Dimension::Administrative,
                Some((2.0, 2.0)),
            )],
        },
        DimensionRow {
            case: "an administrative sign-in naming the app client the pool holds",
            steps: &[Step::AdminSignIn(Named::Held, "ADMIN_USER_PASSWORD_AUTH")],
            expected: &[
                (SIGN_IN_SUCCESSES, Dimension::HeldClient, Some((1.0, 1.0))),
                (SIGN_IN_SUCCESSES, Dimension::Invalid, None),
                (SIGN_IN_SUCCESSES, Dimension::Administrative, None),
            ],
        },
        DimensionRow {
            case: "an administrative sign-in naming an app client the pool does not have",
            steps: &[Step::AdminSignIn(Named::Unheld, "ADMIN_USER_PASSWORD_AUTH")],
            expected: &[
                (SIGN_IN_SUCCESSES, Dimension::Invalid, Some((0.0, 1.0))),
                (SIGN_IN_SUCCESSES, Dimension::RawUnheldId, None),
                (SIGN_IN_SUCCESSES, Dimension::HeldClient, None),
            ],
        },
        DimensionRow {
            case: "two such sign-ins beside one through the client the pool holds",
            steps: &[
                Step::AdminSignIn(Named::Unheld, "ADMIN_USER_PASSWORD_AUTH"),
                Step::AdminSignIn(Named::Unheld, "ADMIN_USER_PASSWORD_AUTH"),
                Step::AdminSignIn(Named::Held, "ADMIN_USER_PASSWORD_AUTH"),
            ],
            expected: &[
                (SIGN_IN_SUCCESSES, Dimension::Invalid, Some((0.0, 2.0))),
                (SIGN_IN_SUCCESSES, Dimension::HeldClient, Some((1.0, 1.0))),
                (SIGN_IN_SUCCESSES, Dimension::RawUnheldId, None),
            ],
        },
        DimensionRow {
            case: "a refresh-token exchange naming an app client the pool does not have",
            steps: &[Step::AdminSignIn(Named::Unheld, "REFRESH_TOKEN_AUTH")],
            // The series follows what the call attempted, so an unheld client's refusal
            // lands in the refresh counter under the same dimension value.
            expected: &[
                (
                    TOKEN_REFRESH_SUCCESSES,
                    Dimension::Invalid,
                    Some((0.0, 1.0)),
                ),
                (SIGN_IN_SUCCESSES, Dimension::Invalid, None),
                (TOKEN_REFRESH_SUCCESSES, Dimension::RawUnheldId, None),
            ],
        },
        DimensionRow {
            case: "a challenge response naming an app client the pool does not have",
            steps: &[Step::AdminRespond(Named::Unheld)],
            expected: &[
                (SIGN_IN_SUCCESSES, Dimension::Invalid, Some((0.0, 1.0))),
                (SIGN_IN_SUCCESSES, Dimension::RawUnheldId, None),
            ],
        },
        DimensionRow {
            case: "a client-side sign-in naming an app client no pool has",
            // This operation models no `UserPoolId`, so an id no pool holds a client under
            // names no pool either: there is no pool for the observation to be about.
            steps: &[Step::SelfSignIn(Named::Unheld)],
            expected: &[
                (SIGN_IN_SUCCESSES, Dimension::Invalid, None),
                (SIGN_IN_SUCCESSES, Dimension::RawUnheldId, None),
                (SIGN_IN_SUCCESSES, Dimension::HeldClient, None),
            ],
        },
    ];

    for row in rows {
        let router = emulator();
        let opened = now_secs();
        let fixture = given_fixture(&router).await;
        for step in row.steps {
            drive(&router, &fixture, *step).await;
        }

        for (metric, dimension, expected) in row.expected {
            let value = match dimension {
                Dimension::HeldClient => fixture.client_id.clone(),
                Dimension::Administrative => ADMIN_CLIENT.to_string(),
                Dimension::Invalid => INVALID_CLIENT.to_string(),
                Dimension::RawUnheldId => UNKNOWN_CLIENT_ID.to_string(),
            };
            let found = observed(
                &router,
                COGNITO_NAMESPACE,
                metric,
                &[
                    (USER_POOL, fixture.user_pool_id.as_str()),
                    (USER_POOL_CLIENT, value.as_str()),
                ],
                opened,
            )
            .await;
            assert_eq!(
                found, *expected,
                "case {:?}: expected {metric} under {USER_POOL_CLIENT} {value:?} to read back \
                 {expected:?}, got {found:?}",
                row.case
            );
        }
    }
}

/// One row of the usage table: the calls it drives, and the `Sum` each category's call count
/// must hold afterwards.
struct UsageRow {
    case: &'static str,
    steps: &'static [Step],
    /// `(category, the Sum the category's call count holds)`, the fixture's own calls
    /// included ([`FIXTURE_CREATION_CALLS`]).
    expected: &'static [(&'static str, f64)],
}

/// RULE: every call a user pool serves is counted into this account's `AWS/Usage` call count
/// of the API CATEGORY that operation belongs to — whatever the call was answered — so the
/// calls of every operation in one category add up into one series.
#[tokio::test]
async fn every_served_call_is_counted_into_its_api_categorys_call_count() {
    let rows: &[UsageRow] = &[
        UsageRow {
            case: "three client-side sign-ins",
            steps: &[
                Step::SelfSignIn(Named::Held),
                Step::SelfSignIn(Named::Held),
                Step::SelfSignIn(Named::Held),
            ],
            expected: &[
                (USER_AUTHENTICATION, 3.0),
                (USER_CREATION, FIXTURE_CREATION_CALLS),
            ],
        },
        UsageRow {
            case: "sign-ins the service refused, counted like the ones it completed",
            steps: &[
                Step::SelfSignIn(Named::Unheld),
                Step::AdminSignIn(Named::Unheld, "ADMIN_USER_PASSWORD_AUTH"),
                Step::AdminRespond(Named::Unheld),
            ],
            expected: &[
                (USER_AUTHENTICATION, 3.0),
                (USER_CREATION, FIXTURE_CREATION_CALLS),
            ],
        },
        UsageRow {
            case: "operations of two different categories",
            steps: &[
                Step::AdminCreate("first"),
                Step::SelfRegister("registrant"),
                Step::AdminSignIn(Named::Held, "ADMIN_USER_PASSWORD_AUTH"),
            ],
            expected: &[
                (USER_AUTHENTICATION, 1.0),
                (USER_CREATION, FIXTURE_CREATION_CALLS + 2.0),
            ],
        },
        UsageRow {
            case: "a refresh-token exchange, which authenticates like a sign-in",
            steps: &[Step::AdminSignIn(Named::Held, "REFRESH_TOKEN_AUTH")],
            expected: &[
                (USER_AUTHENTICATION, 1.0),
                (USER_CREATION, FIXTURE_CREATION_CALLS),
            ],
        },
        UsageRow {
            case: "calls of an operation no category here states",
            steps: &[Step::CreateAnotherPool, Step::CreateAnotherPool],
            expected: &[
                (USER_AUTHENTICATION, 0.0),
                (USER_CREATION, FIXTURE_CREATION_CALLS),
            ],
        },
    ];

    for row in rows {
        let router = emulator();
        let opened = now_secs();
        let fixture = given_fixture(&router).await;
        for step in row.steps {
            drive(&router, &fixture, *step).await;
        }

        for (category, expected) in row.expected {
            let found = observed(
                &router,
                USAGE_NAMESPACE,
                CALL_COUNT,
                &usage_dimensions(category),
                opened,
            )
            .await;
            // A category nothing was called in holds no datapoint at all rather than a zero.
            let wanted = (*expected > 0.0).then_some((*expected, *expected));
            assert_eq!(
                found, wanted,
                "case {:?}: expected the {category} call count to read back {wanted:?}, got \
                 {found:?}",
                row.case
            );
        }

        // The `Resource` of a user pool's call count is the CATEGORY, so naming an operation
        // of it selects no series: the calls of a category are one figure, not one per
        // operation.
        for operation in ["InitiateAuth", "AdminInitiateAuth", "AdminCreateUser"] {
            let found = observed(
                &router,
                USAGE_NAMESPACE,
                CALL_COUNT,
                &usage_dimensions(operation),
                opened,
            )
            .await;
            assert_eq!(
                found, None,
                "case {:?}: a call count is published per category, so naming the operation \
                 {operation} must select nothing, got {found:?}",
                row.case
            );
        }
    }
}

/// The usage dimension set one category's call count is published under.
fn usage_dimensions(category: &str) -> [(&'static str, &str); 4] {
    [
        ("Service", USAGE_SERVICE),
        ("Class", USAGE_CLASS),
        ("Type", USAGE_TYPE),
        ("Resource", category),
    ]
}
