// SPDX-License-Identifier: CC0-1.0

//! Answering a challenge whose continuation its own `ChallengeParameters`
//! carried, driven exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.InitiateAuth` /
//! `.AdminInitiateAuth` / `.RespondToAuthChallenge` /
//! `.AdminRespondToAuthChallenge`).
//!
//! The rule under test: **`Session` is optional on a challenge response
//! (`smithy_query(query="operation",operation="RespondToAuthChallenge")` lists
//! only `ClientId` and `ChallengeName` as required), and which challenge was
//! SERVED decides whether the answer needs one: a challenge served with its
//! `ChallengeParameters` alone — `SRP_B`, `SALT` and `SECRET_BLOCK`, and no
//! `Session` member — carries its continuation in that `SECRET_BLOCK`, so the
//! response that echoes the block in `PASSWORD_CLAIM_SECRET_BLOCK`
//! (`smithy_query(query="doc",shape="RespondToAuthChallengeRequest",member="ChallengeResponses")`:
//! "`DEVICE_PASSWORD_VERIFIER` requires everything that `PASSWORD_VERIFIER`
//! requires, plus `DEVICE_KEY`") answers it with no session token at all, while a
//! challenge the service handed a `Session` out with is still answered on that
//! session.**
//!
//! That is the leg the device chain reaches: `DEVICE_SRP_AUTH` is answered with
//! `DEVICE_PASSWORD_VERIFIER` and no `Session`, so a client holds nothing but the
//! served block when it signs its claim. The same claim derived from another
//! device password proves nothing and is refused `NotAuthorizedException`, a
//! response that echoes no block answers no exchange, and a response that echoes
//! a block this service never served names no exchange to check a claim against.
//! The leg answered WITH the session the sign-in still holds is
//! [`super::device_srp_continuation`]'s subject, so it is not repeated here.
//!
//! Each table row names the case it asserts and every assertion reports the
//! actual value. The rows differ along which pair of operations drives the chain
//! (the client-side pair and the administrative pair) and along the device
//! password the registered verifier is derived from, and the second table along
//! which session-carried challenge is answered without its session.
//!
//! The device half of each exchange is computed from the protocol itself, through
//! the one device half this crate holds ([`super::device_authentication`]), and
//! everything else is real: the pools, app clients, users, software-token
//! enrollments, challenge sessions and devices all come from this service's own
//! operations.

use base64::Engine as _;
use serde_json::{json, Map, Value};

use super::device_authentication::{
    asks_for_device_authentication, challenge_session, claim_signature, continued_challenge,
    fixture, sign_in, Driver, Fixture, Registered, CLAIM_TIMESTAMP, DEVICE_PASSWORD_VERIFIER,
    DEVICE_SRP_AUTH, INCORRECT_CREDENTIALS_MESSAGE, NOT_AUTHORIZED, REFUSED, USERNAME,
};
use super::pre_token_generation_overrides::claims;
use super::software_token_setup::{dispatch, emulator, error_code, error_message, Emulator};

/// The refusal a response that left out an entry its challenge requires earns,
/// and the sentence it carries, whose only variable part is the name of the
/// entry the caller has to add.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The `ChallengeResponses` entry the served block is echoed in, and the entry
/// naming the device, as this service's model spells them
/// (`smithy_query(query="doc",shape="RespondToAuthChallengeRequest",member="ChallengeResponses")`).
const SECRET_BLOCK_RESPONSE: &str = "PASSWORD_CLAIM_SECRET_BLOCK";

/// The challenge a user with an activated software token owes when no device
/// stands in for it (`smithy_query(query="shape",shape="ChallengeNameType")`),
/// which this service hands a `Session` out with.
const SOFTWARE_TOKEN_MFA: &str = "SOFTWARE_TOKEN_MFA";

/// One row of the claim table: which pair of operations drives the chain, the
/// device password the registered verifier is derived from, and a DIFFERENT
/// device password whose claim proves nothing.
struct ClaimCase {
    case: &'static str,
    driver: Driver,
    device_password: &'static str,
    other_password: &'static str,
}

/// The rows differ along the pair that drives the chain — the continuation is
/// carried the same way whichever pair serves it — and along the device
/// password, its length and its alphabet, since the exchange the block names is
/// derived from it.
const CLAIM_CASES: &[ClaimCase] = &[
    ClaimCase {
        case: "the client-side pair with a short device password",
        driver: Driver::Client,
        device_password: "pw",
        other_password: "qw",
    },
    ClaimCase {
        case: "the client-side pair with a long device password of mixed bytes",
        driver: Driver::Client,
        device_password: "ΠΡΩΤΟΣ-device-password-0123456789-αβγ-!@#$%^&*()_+-=[]{}|;:,.<>?",
        other_password: "ΠΡΩΤΟΣ-device-password-0123456789-αβγ-!@#$%^&*()_+-=[]{}|;:,.<>",
    },
    ClaimCase {
        case: "the administrative pair",
        driver: Driver::Admin,
        device_password: "another-device-password",
        other_password: "a-third-device-password",
    },
];

#[tokio::test]
async fn the_device_claim_is_answered_with_no_session_at_all() {
    for (index, row) in CLAIM_CASES.iter().enumerate() {
        let emulator = emulator();
        let case = row.case;
        let fixture = fixture(
            &emulator,
            &format!("device-blockonly-pool-{index}"),
            asks_for_device_authentication(),
            row.device_password,
            true,
            Registered::Derived,
            case,
        )
        .await;
        let device_key = fixture.credentials.device_key.clone();

        // The sign-in that presents the device key is answered with the first leg
        // of the device's own chain, on the session it mints; that leg is answered
        // with the second challenge, served with its parameters alone.
        let routed = sign_in(&emulator, row.driver, &fixture, Some(&device_key), case).await;
        let session = challenge_session(case, DEVICE_SRP_AUTH, &routed);
        let served = answer_srp_leg(&emulator, row.driver, &fixture, &session, case).await;
        let parameters = served["ChallengeParameters"].clone();
        let secret_block = parameter(case, &parameters, "SECRET_BLOCK");

        // A claim signed under ANOTHER device password proves nothing, whichever
        // continuation it is presented on.
        let refused = answer_claim(
            &emulator,
            row.driver,
            &fixture,
            &parameters,
            row.other_password,
            case,
        )
        .await;
        assert_eq!(
            refusal(&refused),
            (REFUSED, NOT_AUTHORIZED, INCORRECT_CREDENTIALS_MESSAGE),
            "case {case:?}: a claim from another device password is refused, got {} with {}",
            refused.0,
            refused.1
        );
        assert!(
            refused.1.get("AuthenticationResult").is_none(),
            "case {case:?}: a refused claim comes with no tokens, got {}",
            refused.1
        );

        // A response that echoes NO block answers no such exchange: the entry the
        // challenge requires is the one the refusal names.
        let without_block = answer(
            &emulator,
            row.driver,
            &fixture,
            DEVICE_PASSWORD_VERIFIER,
            None,
            json!({
                "DEVICE_KEY": device_key,
                "TIMESTAMP": CLAIM_TIMESTAMP,
                "PASSWORD_CLAIM_SIGNATURE": "",
            }),
        )
        .await;
        let missing_block_message = format!("Missing required parameter {SECRET_BLOCK_RESPONSE}");
        assert_eq!(
            refusal(&without_block),
            (REFUSED, INVALID_PARAMETER, missing_block_message.as_str()),
            "case {case:?}: a response echoing no block names that entry, got {} with {}",
            without_block.0,
            without_block.1
        );

        // A block this service never served names no exchange, so there is nothing
        // for a claim to be checked against.
        let unserved = answer(
            &emulator,
            row.driver,
            &fixture,
            DEVICE_PASSWORD_VERIFIER,
            None,
            json!({
                "DEVICE_KEY": device_key,
                "TIMESTAMP": CLAIM_TIMESTAMP,
                SECRET_BLOCK_RESPONSE: unserved_block(&secret_block),
                "PASSWORD_CLAIM_SIGNATURE": base64::engine::general_purpose::STANDARD
                    .encode([0_u8; 32]),
            }),
        )
        .await;
        assert_eq!(
            refusal(&unserved),
            (REFUSED, NOT_AUTHORIZED, INCORRECT_CREDENTIALS_MESSAGE),
            "case {case:?}: a block this service never served is refused, got {} with {}",
            unserved.0,
            unserved.1
        );

        // The claim signed under the REGISTERED device password completes the
        // sign-in, presented with no session token at all.
        let (status, payload) = answer_claim(
            &emulator,
            row.driver,
            &fixture,
            &parameters,
            row.device_password,
            case,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the claim completes the sign-in on the block it echoes, got {status} \
             with {payload}"
        );
        assert!(
            payload.get("ChallengeName").is_none(),
            "case {case:?}: a completed sign-in owes no further challenge, got {payload}"
        );
        let access_token = payload["AuthenticationResult"]["AccessToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: the completed chain issues tokens, got {payload}")
            });
        let token_claims = claims(case, "access", access_token);
        assert_eq!(
            token_claims["device_key"].as_str(),
            Some(device_key.as_str()),
            "case {case:?}: the access token states the device that authenticated, got \
             {token_claims}"
        );
        assert_eq!(
            token_claims["username"].as_str(),
            Some(USERNAME),
            "case {case:?}: the access token states the user that signed in, got {token_claims}"
        );

        // The exchange the block named is spent with the sign-in it completed, so
        // the same claim cannot sign in a second time.
        let replayed = answer_claim(
            &emulator,
            row.driver,
            &fixture,
            &parameters,
            row.device_password,
            case,
        )
        .await;
        assert_eq!(
            refusal(&replayed).1,
            NOT_AUTHORIZED,
            "case {case:?}: the completed exchange is not answerable twice, got {} with {}",
            replayed.0,
            replayed.1
        );
        assert!(
            replayed.1.get("AuthenticationResult").is_none(),
            "case {case:?}: the replay comes with no tokens, got {}",
            replayed.1
        );
    }
}

/// One row of the session table: a challenge this service HANDED a `Session` out
/// with, and the entries a response to it carries.
struct SessionCase {
    case: &'static str,
    challenge_name: &'static str,
    device_key_presented: bool,
}

/// The rows differ along which session-carried challenge is answered: the first
/// leg of the device chain, and the factor a sign-in no device stands in for
/// owes.
const SESSION_CASES: &[SessionCase] = &[
    SessionCase {
        case: "the first leg of the device chain",
        challenge_name: DEVICE_SRP_AUTH,
        device_key_presented: true,
    },
    SessionCase {
        case: "the software-token factor of a sign-in no device stands in for",
        challenge_name: SOFTWARE_TOKEN_MFA,
        device_key_presented: false,
    },
];

#[tokio::test]
async fn a_challenge_served_with_a_session_is_still_answered_on_it() {
    let emulator = emulator();
    let label = "a challenge served with a session";
    let fixture = fixture(
        &emulator,
        "device-session-required-pool",
        asks_for_device_authentication(),
        "the-device-password",
        true,
        Registered::Derived,
        label,
    )
    .await;
    let device_key = fixture.credentials.device_key.clone();
    for row in SESSION_CASES {
        let case = row.case;
        let presented = row.device_key_presented.then_some(device_key.as_str());
        let routed = sign_in(&emulator, Driver::Client, &fixture, presented, case).await;
        // The challenge this sign-in is waiting on came with a session of its own.
        let session = challenge_session(case, row.challenge_name, &routed);
        assert!(
            !session.is_empty(),
            "case {case:?}: the served challenge hands out a session, got {routed}"
        );
        let answered = answer(
            &emulator,
            Driver::Client,
            &fixture,
            row.challenge_name,
            None,
            json!({
                "DEVICE_KEY": device_key,
                "SRP_A": fixture.credentials.exchange(case).public_hex(),
                "SOFTWARE_TOKEN_MFA_CODE": "000000",
            }),
        )
        .await;
        assert_eq!(
            refusal(&answered),
            (
                REFUSED,
                INVALID_PARAMETER,
                "Missing required parameter Session"
            ),
            "case {case:?}: a challenge handed out with a session is answered on it, got {} with \
             {}",
            answered.0,
            answered.1
        );
    }
}

/// Answer the `DEVICE_SRP_AUTH` leg on `session`, requiring that it is served,
/// and return the `DEVICE_PASSWORD_VERIFIER` challenge it answers with — which
/// [`continued_challenge`] asserts carries no `Session` of its own.
async fn answer_srp_leg(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    session: &str,
    case: &str,
) -> Value {
    let exchange = fixture.credentials.exchange(case);
    let (status, served) = answer(
        emulator,
        driver,
        fixture,
        DEVICE_SRP_AUTH,
        Some(session),
        json!({
            "DEVICE_KEY": fixture.credentials.device_key,
            "SRP_A": exchange.public_hex(),
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the device's public value is answered with the password challenge, got \
         {status} with {served}"
    );
    continued_challenge(case, DEVICE_PASSWORD_VERIFIER, &served);
    served
}

/// Answer the `DEVICE_PASSWORD_VERIFIER` challenge `parameters` served, with the
/// claim `password` signs and NO `Session` member.
async fn answer_claim(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    parameters: &Value,
    password: &str,
    case: &str,
) -> (u16, Value) {
    let credentials = &fixture.credentials;
    let exchange = credentials.exchange(case);
    let server_public = parameter(case, parameters, "SRP_B");
    let salt = parameter(case, parameters, "SALT");
    let secret_block = parameter(case, parameters, "SECRET_BLOCK");
    let session_key = exchange.session_key(credentials, password, &server_public, &salt);
    let signature = claim_signature(&session_key, credentials, &secret_block, CLAIM_TIMESTAMP);
    answer(
        emulator,
        driver,
        fixture,
        DEVICE_PASSWORD_VERIFIER,
        None,
        json!({
            "DEVICE_KEY": credentials.device_key,
            "TIMESTAMP": CLAIM_TIMESTAMP,
            SECRET_BLOCK_RESPONSE: secret_block,
            "PASSWORD_CLAIM_SIGNATURE": signature,
        }),
    )
    .await
}

/// Answer `challenge_name` with `responses` through `driver`, presenting
/// `session` only where one is given: a request that presents none carries no
/// `Session` member at all, which is what an SDK sends for a challenge the
/// service served without one.
async fn answer(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    challenge_name: &str,
    session: Option<&str>,
    responses: Value,
) -> (u16, Value) {
    let mut challenge_responses = Map::new();
    challenge_responses.insert("USERNAME".to_string(), json!(USERNAME));
    if let Some(entries) = responses.as_object() {
        for (name, value) in entries {
            challenge_responses.insert(name.clone(), value.clone());
        }
    }
    let mut body = Map::new();
    if driver == Driver::Admin {
        body.insert("UserPoolId".to_string(), json!(fixture.user_pool_id));
    }
    body.insert("ClientId".to_string(), json!(fixture.client_id));
    body.insert("ChallengeName".to_string(), json!(challenge_name));
    if let Some(session) = session {
        body.insert("Session".to_string(), json!(session));
    }
    body.insert(
        "ChallengeResponses".to_string(),
        Value::Object(challenge_responses),
    );
    dispatch(
        emulator,
        driver.respond(),
        &Value::Object(body),
        driver.signed(),
    )
    .await
}

/// A block of the same shape as `served` that this service did not serve: the
/// bytes of the served one with every byte replaced, so it is base64 of the same
/// width and names no exchange.
fn unserved_block(served: &str) -> String {
    let standard = base64::engine::general_purpose::STANDARD;
    let bytes = standard.decode(served).expect("the served block is base64");
    standard.encode(vec![0_u8; bytes.len()])
}

/// One `ChallengeParameters` entry the served challenge carried.
fn parameter(case: &str, parameters: &Value, name: &str) -> String {
    parameters[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the challenge serves {name}, got {parameters}"))
        .to_string()
}

/// The status, error code and message of a refused answer.
fn refusal(answered: &(u16, Value)) -> (u16, &str, &str) {
    (
        answered.0,
        error_code(&answered.1),
        error_message(&answered.1),
    )
}
