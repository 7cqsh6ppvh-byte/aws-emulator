// SPDX-License-Identifier: CC0-1.0

//! Which time steps of a user's software token are USED UP for a sign-in, over
//! the wire, driven exactly as an SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.InitiateAuth` / `.AdminInitiateAuth` /
//! `.AssociateSoftwareToken` / `.VerifySoftwareToken` /
//! `.RespondToAuthChallenge` / `.AdminRespondToAuthChallenge` /
//! `.AdminSetUserMFAPreference` / `.GetUser`).
//!
//! The rule under test: **a challenge response is refused `ExpiredCodeException`
//! only for a one-time password whose time step the user's software token can no
//! longer authenticate with — a step one of its sign-ins has already been
//! completed with, or the step a registration proved the key with while the
//! factor that registration enrolled is not in service yet. Putting the factor
//! in service ends the second: the `MFA_SETUP` challenge response that
//! "satisfies an `MFA_SETUP` challenge" (`VerifySoftwareToken.Session` in this
//! service's model) ACTIVATES the registered authenticator, so the first sign-in
//! with it is served for any step of the resynchronisation window, the step the
//! registration was proved with included, while every step a SIGN-IN spent stays
//! used up.**
//!
//! `ExpiredCodeException` "is thrown if a code has expired" and is declared by
//! both challenge-response operations
//! (`smithy_query(query="operation",operation="AdminRespondToAuthChallenge")`),
//! and one step's password authenticating one sign-in is RFC 6238 §5.2's rule
//! for a TOTP verifier ("the verifier MUST NOT accept the second attempt of the
//! OTP generated for the same time step"), the rule the ±1-step
//! resynchronisation window comes from.
//!
//! The rows differ along which pair of operations drives the sign-in (the
//! client-side pair and the administrative pair), along which time step the
//! presented password comes from, and along HOW the factor was enrolled: inside
//! the `MFA_SETUP` challenge of a sign-in, which a challenge response completes,
//! and outside any challenge with the user's own access token, which no
//! `MFA_SETUP` response ever completes.
//!
//! The one-time passwords are computed here from the key the association
//! answered with — the arithmetic an authenticator app provisioned with that key
//! does — so nothing but the service decides whether a code is accepted.
//! Everything else is real: the pool, its app client, the user, the enrolment
//! and every challenge session come from this service's own operations.

use std::time::SystemTime;

use serde_json::{json, Map, Value};

use super::software_token_setup::{
    app_client, current_step, dispatch, emulator, error_code, error_message, ok, ok_self_service,
    one_time_password, pool, Emulator, GOOD_PASSWORD,
};

/// The user every row enrols a factor for and signs in.
const USERNAME: &str = "grace";

/// The `ChallengeNameType` value a user of a pool that requires MFA and holds no
/// factor is answered with, and the one a user with an activated software token
/// is answered with.
const MFA_SETUP: &str = "MFA_SETUP";
const SOFTWARE_TOKEN_MFA: &str = "SOFTWARE_TOKEN_MFA";

/// The `ChallengeResponses` entry the software token's code travels in:
/// `{"SOFTWARE_TOKEN_MFA_CODE": [authenticator_code]}`
/// (`smithy_query(query="doc",shape="AdminRespondToAuthChallengeRequest",member="ChallengeResponses")`).
const CODE_ENTRY: &str = "SOFTWARE_TOKEN_MFA_CODE";

/// Every refusal of this service is answered 400 and names its class in the
/// body, so a row asserting a refusal asserts that status with the code and the
/// sentence.
const REFUSED: u16 = 400;

/// The error class a used-up password earns, and the entirely fixed sentence it
/// carries: nothing of the request or of the stored user is interpolated.
const EXPIRED_CODE: &str = "ExpiredCodeException";
const CODE_ALREADY_USED_MESSAGE: &str = "Your software token has already been used once.";

/// A pool with TOTP MFA offered, one app client, and one user with a permanent
/// password.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Which pair of operations a row drives: the client-side pair, authorized by
/// the app client alone, and the administrative pair, authorized by IAM
/// credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Driver {
    Client,
    Admin,
}

impl Driver {
    /// The operation that STARTS the sign-in.
    fn initiate(self) -> &'static str {
        match self {
            Self::Client => "InitiateAuth",
            Self::Admin => "AdminInitiateAuth",
        }
    }

    /// The operation that ANSWERS an outstanding challenge.
    fn respond(self) -> &'static str {
        match self {
            Self::Client => "RespondToAuthChallenge",
            Self::Admin => "AdminRespondToAuthChallenge",
        }
    }

    /// Whether this pair is addressed with a credential scope, as an SDK sends
    /// every administrative operation.
    fn signed(self) -> bool {
        self == Self::Admin
    }

    /// The `AuthFlowType` this pair's password sign-in asks for.
    fn auth_flow(self) -> &'static str {
        match self {
            Self::Client => "USER_PASSWORD_AUTH",
            Self::Admin => "ADMIN_USER_PASSWORD_AUTH",
        }
    }

    /// The request body of a password sign-in through this pair.
    fn sign_in_body(self, fixture: &Fixture) -> Value {
        let mut body = Map::new();
        if self == Self::Admin {
            body.insert("UserPoolId".to_string(), json!(fixture.user_pool_id));
        }
        body.insert("ClientId".to_string(), json!(fixture.client_id));
        body.insert("AuthFlow".to_string(), json!(self.auth_flow()));
        body.insert(
            "AuthParameters".to_string(),
            json!({ "USERNAME": USERNAME, "PASSWORD": GOOD_PASSWORD }),
        );
        Value::Object(body)
    }

    /// The request body of a response to `challenge_name` through this pair,
    /// with `responses` merged into the `ChallengeResponses` every challenge
    /// names the user in.
    fn respond_body(
        self,
        fixture: &Fixture,
        challenge_name: &str,
        session: &str,
        responses: Value,
    ) -> Value {
        let mut challenge_responses = Map::new();
        challenge_responses.insert("USERNAME".to_string(), json!(USERNAME));
        if let Some(members) = responses.as_object() {
            for (name, value) in members {
                challenge_responses.insert(name.clone(), value.clone());
            }
        }
        let mut body = Map::new();
        if self == Self::Admin {
            body.insert("UserPoolId".to_string(), json!(fixture.user_pool_id));
        }
        body.insert("ClientId".to_string(), json!(fixture.client_id));
        body.insert("ChallengeName".to_string(), json!(challenge_name));
        body.insert("Session".to_string(), json!(session));
        body.insert(
            "ChallengeResponses".to_string(),
            Value::Object(challenge_responses),
        );
        Value::Object(body)
    }
}

/// What a sign-in or a setup call handed on as its `Session`.
fn session_of(case: &str, payload: &Value) -> String {
    payload["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a session, got {payload}"))
        .to_string()
}

/// Build a [`Fixture`] in a pool named `name` whose MFA mode is `mfa` and that
/// offers the software token as an MFA method.
async fn pool_with_mfa(emulator: &Emulator, name: &str, mfa: &str) -> Fixture {
    let user_pool_id = pool(emulator, name, json!({})).await;
    ok(
        emulator,
        "SetUserPoolMfaConfig",
        &json!({
            "UserPoolId": user_pool_id,
            "MfaConfiguration": mfa,
            "SoftwareTokenMfaConfiguration": { "Enabled": true },
        }),
    )
    .await;
    let client_id = app_client(emulator, &user_pool_id, "activation-client", json!({})).await;
    ok(
        emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": user_pool_id,
            "Username": USERNAME,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    ok(
        emulator,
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

/// Enrol the user's software token INSIDE the `MFA_SETUP` challenge of a sign-in
/// through `driver`, completing that sign-in with the challenge response that
/// activates the factor. Answers the key the association minted and the time
/// step the registration's own password belonged to.
async fn enrolled_through_the_setup_challenge(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    case: &str,
) -> (String, u64) {
    let (status, started) = dispatch(
        emulator,
        driver.initiate(),
        &driver.sign_in_body(fixture),
        driver.signed(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {} must be served, got {status} with {started}",
        driver.initiate()
    );
    assert_eq!(
        started["ChallengeName"].as_str(),
        Some(MFA_SETUP),
        "case {case:?}: a user holding no factor owes the {MFA_SETUP} challenge, got {started}"
    );
    let challenge_session = session_of(case, &started);

    let associated = ok_self_service(
        emulator,
        "AssociateSoftwareToken",
        &json!({ "Session": challenge_session }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the association reports a key, got {associated}"))
        .to_string();
    let association_session = session_of(case, &associated);

    let registration_step = current_step(SystemTime::now());
    let verified = ok_self_service(
        emulator,
        "VerifySoftwareToken",
        &json!({
            "Session": association_session,
            "UserCode": one_time_password(&secret_code, registration_step),
        }),
    )
    .await;
    assert_eq!(
        verified["Status"].as_str(),
        Some("SUCCESS"),
        "case {case:?}: the presented password registers the authenticator, got {verified}"
    );
    let setup_session = session_of(case, &verified);

    let (status, completed) = dispatch(
        emulator,
        driver.respond(),
        &driver.respond_body(fixture, MFA_SETUP, &setup_session, json!({})),
        driver.signed(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the setup response must complete the sign-in, got {status} with {completed}"
    );
    assert!(
        completed["AuthenticationResult"]["AccessToken"].is_string(),
        "case {case:?}: the completed setup issues tokens, got {completed}"
    );
    (secret_code, registration_step)
}

/// Enrol the user's software token OUTSIDE any challenge — with the access token
/// of a sign-in that owed no factor — and activate it through the MFA
/// preference, so no `MFA_SETUP` response ever completes this enrolment.
/// Answers the key and the registration's own time step.
async fn enrolled_with_an_access_token(
    emulator: &Emulator,
    fixture: &Fixture,
    case: &str,
) -> (String, u64) {
    let signed_in = ok_self_service(
        emulator,
        "InitiateAuth",
        &Driver::Client.sign_in_body(fixture),
    )
    .await;
    let access_token = signed_in["AuthenticationResult"]["AccessToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: a sign-in owing no factor issues a token, got {signed_in}")
        })
        .to_string();
    let associated = ok_self_service(
        emulator,
        "AssociateSoftwareToken",
        &json!({ "AccessToken": access_token }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the association reports a key, got {associated}"))
        .to_string();
    let registration_step = current_step(SystemTime::now());
    let verified = ok_self_service(
        emulator,
        "VerifySoftwareToken",
        &json!({
            "AccessToken": access_token,
            "UserCode": one_time_password(&secret_code, registration_step),
        }),
    )
    .await;
    assert_eq!(
        verified["Status"].as_str(),
        Some("SUCCESS"),
        "case {case:?}: the presented password registers the authenticator, got {verified}"
    );
    ok(
        emulator,
        "AdminSetUserMFAPreference",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": USERNAME,
            "SoftwareTokenMfaSettings": { "Enabled": true, "PreferredMfa": true },
        }),
    )
    .await;
    (secret_code, registration_step)
}

/// Start a sign-in through `driver` and return the session of the software-token
/// challenge it is answered with.
async fn software_token_challenge(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    case: &str,
) -> String {
    let (status, payload) = dispatch(
        emulator,
        driver.initiate(),
        &driver.sign_in_body(fixture),
        driver.signed(),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: {} must be served, got {status} with {payload}",
        driver.initiate()
    );
    assert_eq!(
        payload["ChallengeName"].as_str(),
        Some(SOFTWARE_TOKEN_MFA),
        "case {case:?}: the activated factor must be challenged, got {payload}"
    );
    session_of(case, &payload)
}

/// Present the password of the time step `step` for the outstanding
/// software-token challenge `session`.
async fn present(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    session: &str,
    secret_code: &str,
    step: u64,
) -> (u16, Value) {
    dispatch(
        emulator,
        driver.respond(),
        &driver.respond_body(
            fixture,
            SOFTWARE_TOKEN_MFA,
            session,
            json!({ CODE_ENTRY: one_time_password(secret_code, step) }),
        ),
        driver.signed(),
    )
    .await
}

/// Which step of the resynchronisation window the sign-in of a row presents,
/// stated as the offset from the step the registration was proved with: the
/// registration's own step, and the step after it.
const PRESENTED_OFFSETS: [u64; 2] = [0, 1];

/// Both pairs of operations every row can be driven through.
const DRIVERS: [Driver; 2] = [Driver::Client, Driver::Admin];

/// A factor enrolled INSIDE an `MFA_SETUP` challenge is in service once the
/// challenge response activated it, so the first sign-in with it is served for
/// every step of the window — the step the registration was proved with
/// included — and the access token it answers resolves the enrolling user.
#[tokio::test]
async fn the_activation_releases_the_step_the_registration_was_proved_with() {
    for driver in DRIVERS {
        for offset in PRESENTED_OFFSETS {
            let emulator = emulator();
            let case = format!(
                "the registration's step +{offset} presented to {}",
                driver.respond()
            );
            let fixture = pool_with_mfa(
                &emulator,
                &format!("activation-pool-{}-{offset}", driver.respond()),
                "ON",
            )
            .await;
            let (secret_code, registration_step) =
                enrolled_through_the_setup_challenge(&emulator, driver, &fixture, &case).await;

            let session = software_token_challenge(&emulator, driver, &fixture, &case).await;
            let (status, payload) = present(
                &emulator,
                driver,
                &fixture,
                &session,
                &secret_code,
                registration_step + offset,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the first sign-in with the activated factor must be served, got \
                 {status} with {payload}"
            );
            let access_token = payload["AuthenticationResult"]["AccessToken"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the completed sign-in issues tokens, got {payload}")
                })
                .to_string();
            let read = ok_self_service(
                &emulator,
                "GetUser",
                &json!({ "AccessToken": access_token }),
            )
            .await;
            assert_eq!(
                read["Username"].as_str(),
                Some(USERNAME),
                "case {case:?}: the issued token must resolve the enrolled user, got {read}"
            );
        }
    }
}

/// A step a SIGN-IN spent stays used up: the activated factor's own single-use
/// record accumulates from the sign-ins it completes, so replaying the step that
/// first sign-in was served for is refused `ExpiredCodeException` with its fixed
/// sentence, the challenge stays outstanding, and the next step completes it.
#[tokio::test]
async fn a_step_a_sign_in_spent_is_used_up_for_the_activated_factor() {
    for driver in DRIVERS {
        let emulator = emulator();
        let case = format!("replaying the step a sign-in spent to {}", driver.respond());
        let fixture = pool_with_mfa(
            &emulator,
            &format!("spent-step-pool-{}", driver.respond()),
            "ON",
        )
        .await;
        let (secret_code, registration_step) =
            enrolled_through_the_setup_challenge(&emulator, driver, &fixture, &case).await;

        // The first sign-in with the activated factor is served for the
        // registration's own step, and SPENDS that step by completing.
        let session = software_token_challenge(&emulator, driver, &fixture, &case).await;
        let (status, payload) = present(
            &emulator,
            driver,
            &fixture,
            &session,
            &secret_code,
            registration_step,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first sign-in must be served, got {status} with {payload}"
        );

        let next = software_token_challenge(&emulator, driver, &fixture, &case).await;
        let (status, payload) = present(
            &emulator,
            driver,
            &fixture,
            &next,
            &secret_code,
            registration_step,
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, EXPIRED_CODE, CODE_ALREADY_USED_MESSAGE),
            "case {case:?}: the step the last sign-in spent is used up, got {status} with {payload}"
        );
        assert!(
            payload.get("AuthenticationResult").is_none(),
            "case {case:?}: a refused response issues no tokens, got {payload}"
        );

        // The refusal left the challenge standing, so the next step completes
        // that very session.
        let (status, completed) = present(
            &emulator,
            driver,
            &fixture,
            &next,
            &secret_code,
            registration_step + 1,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: an unspent step must still answer that session, got {status} with \
             {completed}"
        );
        assert!(
            completed["AuthenticationResult"]["AccessToken"].is_string(),
            "case {case:?}: the completed sign-in issues tokens, got {completed}"
        );
    }
}

/// An enrolment NO `MFA_SETUP` response completes keeps its registration's step
/// charged: the factor the user activated through its MFA preference was never
/// put in service by a challenge response, so the step the registration was
/// proved with is refused `ExpiredCodeException` at the sign-in, while the step
/// after it signs the user in.
#[tokio::test]
async fn an_enrolment_outside_a_setup_challenge_keeps_charging_its_registration_s_step() {
    for driver in DRIVERS {
        let emulator = emulator();
        let case = format!(
            "the registration's step after an access-token enrolment, presented to {}",
            driver.respond()
        );
        // The pool asks for a factor only where the user activated one, which is
        // what lets the first sign-in complete and hand out the access token the
        // enrolment is authorized with.
        let fixture = pool_with_mfa(
            &emulator,
            &format!("access-token-enrolment-pool-{}", driver.respond()),
            "OPTIONAL",
        )
        .await;
        let (secret_code, registration_step) =
            enrolled_with_an_access_token(&emulator, &fixture, &case).await;

        let session = software_token_challenge(&emulator, driver, &fixture, &case).await;
        let (status, payload) = present(
            &emulator,
            driver,
            &fixture,
            &session,
            &secret_code,
            registration_step,
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, EXPIRED_CODE, CODE_ALREADY_USED_MESSAGE),
            "case {case:?}: the registration's step is still charged, got {status} with {payload}"
        );
        assert!(
            payload.get("AuthenticationResult").is_none(),
            "case {case:?}: a refused response issues no tokens, got {payload}"
        );

        let (status, completed) = present(
            &emulator,
            driver,
            &fixture,
            &session,
            &secret_code,
            registration_step + 1,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the step after the registration's must sign the user in, got {status} \
             with {completed}"
        );
        assert!(
            completed["AuthenticationResult"]["AccessToken"].is_string(),
            "case {case:?}: the completed sign-in issues tokens, got {completed}"
        );
    }
}
