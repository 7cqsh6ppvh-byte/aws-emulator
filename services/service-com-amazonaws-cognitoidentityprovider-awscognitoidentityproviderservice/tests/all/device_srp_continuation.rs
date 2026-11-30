// SPDX-License-Identifier: CC0-1.0

//! The CONTINUATION of a multi-leg challenge chain over one `Session`, driven
//! exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.InitiateAuth` /
//! `.AdminInitiateAuth` / `.RespondToAuthChallenge` /
//! `.AdminRespondToAuthChallenge`).
//!
//! The rule under test: **a `Session` "maintains the state of authentication
//! requests and challenge responses"
//! (`smithy_query(query="doc",shape="RespondToAuthChallengeRequest",member="Session")`)
//! across every challenge of ONE sign-in, so a response that answers one leg and
//! serves the next challenge WITHOUT handing out a `Session` of its own leaves the
//! sign-in answerable on the value it was already minted with; the session is
//! spent — and a replay of it refused `NotAuthorizedException` — only once a
//! response has completed the sign-in on it and produced an
//! `AuthenticationResult`.** The chain this exercises is device
//! authentication, whose two `ChallengeNameType` members run in sequence —
//! `DEVICE_SRP_AUTH` and then `DEVICE_PASSWORD_VERIFIER`
//! (`smithy_query(query="shape",shape="ChallengeNameType")`) — and whose second
//! challenge is served with `ChallengeParameters` alone.
//!
//! Each table row names the case it asserts and every assertion reports the
//! actual value. The rows differ along which pair of operations drives the chain
//! (the client-side pair and the administrative pair) and along the device
//! password the registered verifier is derived from, so the continuation is
//! asserted over a set of exchanges rather than over one.
//!
//! The device half of each exchange is computed from the protocol itself, through
//! the one device half this crate holds ([`super::device_authentication`]), and
//! everything else is real: the pools, app clients, users, software-token
//! enrollments, challenge sessions and devices all come from this service's own
//! operations.

use serde_json::{json, Value};

use super::device_authentication::{
    asks_for_device_authentication, challenge_session, claim_signature, continued_challenge,
    fixture, sign_in, Driver, Fixture, Registered, CLAIM_TIMESTAMP, DEVICE_PASSWORD_VERIFIER,
    DEVICE_SRP_AUTH, INCORRECT_CREDENTIALS_MESSAGE, NOT_AUTHORIZED, REFUSED,
};
use super::software_token_setup::{dispatch, emulator, error_code, error_message, Emulator};

/// The sentence a session whose sign-in has already been COMPLETED earns, which
/// is entirely fixed text.
const SESSION_ALREADY_USED_MESSAGE: &str =
    "Invalid session for the user, session can only be used once.";

/// The refusal a response naming a challenge its own session is not waiting on
/// earns: `ChallengeName` is "the name of the challenge that you are responding
/// to"
/// (`smithy_query(query="doc",shape="RespondToAuthChallengeRequest",member="ChallengeName")`),
/// so the state the response carries is not the state the server holds.
const CODE_MISMATCH: &str = "CodeMismatchException";
const INVALID_CHALLENGE_STATE_MESSAGE: &str = "Invalid code or auth state for the user.";

/// One row of the continuation table: which pair of operations drives the chain,
/// the device password the verifier is derived from, and a DIFFERENT device
/// password whose claim proves nothing.
struct ContinuationCase {
    case: &'static str,
    driver: Driver,
    device_password: &'static str,
    other_password: &'static str,
}

/// The rows differ along the pair that drives the chain — the continuation is the
/// same continuation whichever pair carries it — and along the device password,
/// its length and its alphabet, since the exchange the session carries is derived
/// from it.
const CONTINUATION_CASES: &[ContinuationCase] = &[
    ContinuationCase {
        case: "the client-side pair with a short device password",
        driver: Driver::Client,
        device_password: "pw",
        other_password: "qw",
    },
    ContinuationCase {
        case: "the client-side pair with a long device password of mixed bytes",
        driver: Driver::Client,
        device_password: "ΠΡΩΤΟΣ-device-password-0123456789-αβγ-!@#$%^&*()_+-=[]{}|;:,.<>?",
        other_password: "ΠΡΩΤΟΣ-device-password-0123456789-αβγ-!@#$%^&*()_+-=[]{}|;:,.<>",
    },
    ContinuationCase {
        case: "the administrative pair",
        driver: Driver::Admin,
        device_password: "another-device-password",
        other_password: "a-third-device-password",
    },
];

#[tokio::test]
async fn the_device_chain_runs_to_its_tokens_on_the_session_the_sign_in_minted() {
    for (index, row) in CONTINUATION_CASES.iter().enumerate() {
        let emulator = emulator();
        let case = row.case;
        let fixture = fixture(
            &emulator,
            &format!("device-continuation-pool-{index}"),
            asks_for_device_authentication(),
            row.device_password,
            true,
            Registered::Derived,
            case,
        )
        .await;
        let device_key = fixture.credentials.device_key.clone();

        // The sign-in that presents the device key is answered with the first leg
        // of the device's own chain, on the session it mints.
        let routed = sign_in(&emulator, row.driver, &fixture, Some(&device_key), case).await;
        let session = challenge_session(case, DEVICE_SRP_AUTH, &routed);

        // The first leg is answered with the SECOND challenge, served with its
        // parameters alone: no `Session` of its own comes with it.
        let served = answer_srp_leg(&emulator, row.driver, &fixture, &session, case).await;
        let parameters = served["ChallengeParameters"].clone();

        // The session ADVANCED rather than being retired: the leg it already
        // answered is no longer the challenge it is waiting on, and the response
        // that names it is refused on the challenge state rather than as a
        // session that can only be used once.
        let replayed_leg = answer(
            &emulator,
            row.driver,
            &fixture,
            DEVICE_SRP_AUTH,
            &session,
            json!({
                "DEVICE_KEY": device_key,
                "SRP_A": fixture.credentials.exchange(case).public_hex(),
            }),
        )
        .await;
        assert_eq!(
            refusal(&replayed_leg),
            (REFUSED, CODE_MISMATCH, INVALID_CHALLENGE_STATE_MESSAGE),
            "case {case:?}: the answered leg is no longer the outstanding challenge, got {} with \
             {}",
            replayed_leg.0,
            replayed_leg.1
        );

        // A claim signed under ANOTHER device password proves nothing, and leaves
        // the challenge outstanding on the same session.
        let refused = answer_claim(
            &emulator,
            row.driver,
            &fixture,
            &session,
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

        // The claim signed under the REGISTERED device password completes the
        // sign-in on that same session.
        let (status, payload) = answer_claim(
            &emulator,
            row.driver,
            &fixture,
            &session,
            &parameters,
            row.device_password,
            case,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the claim completes the sign-in on the session it was challenged on, \
             got {status} with {payload}"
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
        assert!(
            !access_token.is_empty(),
            "case {case:?}: the completed chain issues a non-empty access token, got {payload}"
        );

        // The sign-in has been completed on the session, so THAT is what spends
        // it: the same claim cannot sign in a second time.
        let replayed = answer_claim(
            &emulator,
            row.driver,
            &fixture,
            &session,
            &parameters,
            row.device_password,
            case,
        )
        .await;
        assert_eq!(
            refusal(&replayed),
            (REFUSED, NOT_AUTHORIZED, SESSION_ALREADY_USED_MESSAGE),
            "case {case:?}: a session a sign-in completed on is used once, got {} with {}",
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

#[tokio::test]
async fn a_device_leg_serves_its_second_challenge_with_no_session_of_its_own() {
    for (index, row) in CONTINUATION_CASES.iter().enumerate() {
        let emulator = emulator();
        let case = row.case;
        let fixture = fixture(
            &emulator,
            &format!("device-continuation-shape-pool-{index}"),
            asks_for_device_authentication(),
            row.device_password,
            true,
            Registered::Derived,
            case,
        )
        .await;
        let device_key = fixture.credentials.device_key.clone();
        let routed = sign_in(&emulator, row.driver, &fixture, Some(&device_key), case).await;
        let session = challenge_session(case, DEVICE_SRP_AUTH, &routed);
        let served = answer_srp_leg(&emulator, row.driver, &fixture, &session, case).await;
        // The entries the second challenge is answered through, and nothing that
        // hands out another continuation.
        for entry in ["SRP_B", "SALT", "SECRET_BLOCK"] {
            let value = served["ChallengeParameters"][entry].as_str();
            assert!(
                value.is_some_and(|value| !value.is_empty()),
                "case {case:?}: the challenge serves {entry}, got {served}"
            );
        }
        assert_eq!(
            served.get("Session"),
            None,
            "case {case:?}: the served challenge carries no Session member, got {served}"
        );
    }
}

/// Answer the `DEVICE_SRP_AUTH` leg on `session`, requiring that it is served,
/// and return the `DEVICE_PASSWORD_VERIFIER` challenge it answers with.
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
        session,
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

/// Answer the `DEVICE_PASSWORD_VERIFIER` challenge `parameters` served, on
/// `session`, with the claim `password` signs.
async fn answer_claim(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    session: &str,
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
        session,
        json!({
            "DEVICE_KEY": credentials.device_key,
            "TIMESTAMP": CLAIM_TIMESTAMP,
            "PASSWORD_CLAIM_SECRET_BLOCK": secret_block,
            "PASSWORD_CLAIM_SIGNATURE": signature,
        }),
    )
    .await
}

/// Answer `challenge_name` on `session` with `responses`, through `driver`.
async fn answer(
    emulator: &Emulator,
    driver: Driver,
    fixture: &Fixture,
    challenge_name: &str,
    session: &str,
    responses: Value,
) -> (u16, Value) {
    dispatch(
        emulator,
        driver.respond(),
        &driver.respond_body(fixture, challenge_name, session, responses),
        driver.signed(),
    )
    .await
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
