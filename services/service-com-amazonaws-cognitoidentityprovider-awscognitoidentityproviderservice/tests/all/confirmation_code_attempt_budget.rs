// SPDX-License-Identifier: CC0-1.0

//! The attempts a user may make at one delivered confirmation code.
//!
//! The rule under test: the attempts are BOUNDED. A sign-up confirmation
//! answered with wrong code after wrong code ends in that budget being spent,
//! and from then on nothing presented is checked against the code at all: the
//! refusal reports the budget that is spent and the remediation that restores it
//! — "resend confirmation code and retry" — as the code not being what the
//! server expected (`CodeMismatchException` is "thrown if the provided code
//! doesn't match what the server was expecting", this service's model) rather
//! than as a code there is none of. A RE-SENT code restarts the budget, and the
//! administrative confirmation, which answers no code at all, confirms the user
//! whatever the budget is at.
//!
//! Every pool, app client, user and code below is real: they come from
//! `CreateUserPool`, `CreateUserPoolClient`, `SignUp`,
//! `ResendConfirmationCode`, `ConfirmSignUp` and `AdminConfirmSignUp`, and the
//! bound is the one the service holds rather than a number written here.

use serde_json::{json, Value};

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use super::software_token_setup::{
    app_client, dispatch, emulator, error_code, error_message, ok, ok_self_service, pool, Emulator,
    GOOD_PASSWORD,
};

/// The status every refusal below carries: `CodeMismatchException` and
/// `ExpiredCodeException` are both annotated `@httpError` 400 in this service's
/// model.
const REFUSED: u16 = 400;

/// The user every row signs up.
const USERNAME: &str = "ada";

/// The address the pool sends that user's confirmation code to.
const EMAIL_ADDRESS: &str = "ada@example.com";

/// The sentence a value that is not the live code is refused with: a code IS
/// there to present, so the remediation is to present the right one.
const CODE_MISMATCH: &str = "Invalid verification code provided, please try again.";

/// The sentence a value presented once the attempt budget is spent is refused
/// with.
const ATTEMPTS_SPENT: &str =
    "Exceed max confirmation code attempts. Please resend confirmation code and retry.";

/// A pool that verifies the email address its users sign up with, and one app
/// client of it.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Create the fixture pool named `name`.
async fn fixture(emulator: &Emulator, name: &str) -> Fixture {
    // A pool that auto-verifies the email address is one that SENDS the sign-up
    // confirmation code to it, which is what leaves a code outstanding for the
    // attempts below to be made against.
    let user_pool_id = pool(
        emulator,
        name,
        json!({ "AutoVerifiedAttributes": ["email"] }),
    )
    .await;
    let client_id = app_client(emulator, &user_pool_id, "sign-up-client", json!({})).await;
    Fixture {
        user_pool_id,
        client_id,
    }
}

/// Sign `USERNAME` up, so a confirmation code is outstanding for it.
async fn sign_up(emulator: &Emulator, fixture: &Fixture) {
    ok_self_service(
        emulator,
        "SignUp",
        &json!({
            "ClientId": &fixture.client_id,
            "Username": USERNAME,
            "Password": GOOD_PASSWORD,
            "UserAttributes": [{ "Name": "email", "Value": EMAIL_ADDRESS }],
        }),
    )
    .await;
}

/// Present `code` as the confirmation code and return the status and answer.
async fn confirm(emulator: &Emulator, fixture: &Fixture, code: &str) -> (u16, Value) {
    dispatch(
        emulator,
        "ConfirmSignUp",
        &json!({
            "ClientId": &fixture.client_id,
            "Username": USERNAME,
            "ConfirmationCode": code,
        }),
        false,
    )
    .await
}

/// The status the pool holds for `USERNAME`.
async fn stored_status(emulator: &Emulator, fixture: &Fixture) -> String {
    let user = ok(
        emulator,
        "AdminGetUser",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": USERNAME }),
    )
    .await;
    user["UserStatus"]
        .as_str()
        .unwrap_or_else(|| panic!("a read reports the stored status: {user}"))
        .to_string()
}

/// Spend the whole attempt budget with wrong codes, asserting what each attempt
/// answers: every attempt before the last reports the code that did not match,
/// and the one that spends the budget reports the budget.
async fn spend_the_budget(emulator: &Emulator, fixture: &Fixture, round: &str) {
    for attempt in 1..=cognito_idp::state::MAX_CODE_ATTEMPTS {
        let case = format!("{round}: attempt {attempt}");
        // A value of the form `ConfirmationCodeType` admits (`^[\S]+$`) that no
        // six-digit code can be, so no attempt can match by accident.
        let (status, payload) = confirm(emulator, fixture, &format!("wrong-code-{attempt}")).await;
        let expected = if attempt == cognito_idp::state::MAX_CODE_ATTEMPTS {
            ATTEMPTS_SPENT
        } else {
            CODE_MISMATCH
        };
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, "CodeMismatchException", expected),
            "case {case:?}: expected the refusal to report {expected:?}, got {status} with \
             {payload}"
        );
    }
}

/// RULE: a user's attempts at one delivered confirmation code are bounded; past
/// the bound nothing presented is checked against the code, and a re-sent code
/// restarts the budget.
#[tokio::test]
async fn repeated_wrong_confirmation_codes_spend_the_attempt_budget() {
    let emulator = emulator();
    let fixture = fixture(&emulator, "attempt-budget-pool").await;
    sign_up(&emulator, &fixture).await;

    spend_the_budget(&emulator, &fixture, "the first code").await;

    // Past the bound every further value answers the spent budget, whatever it
    // is: the code is not read at all.
    for (index, presented) in ["another-wrong-code", "000000"].iter().enumerate() {
        let case = format!("a further attempt {index} past the bound");
        let (status, payload) = confirm(&emulator, &fixture, presented).await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (REFUSED, "CodeMismatchException", ATTEMPTS_SPENT),
            "case {case:?}: expected the spent budget, got {status} with {payload}"
        );
    }
    // And nothing was confirmed: the account still owes its confirmation.
    let status = stored_status(&emulator, &fixture).await;
    assert_eq!(
        status, "UNCONFIRMED",
        "a spent budget confirms nobody, got {status}"
    );

    // A RE-SENT code restarts the budget: the remediation the refusal asks for
    // is the one that works, so the attempts are made and reported from the
    // start again.
    ok_self_service(
        &emulator,
        "ResendConfirmationCode",
        &json!({ "ClientId": &fixture.client_id, "Username": USERNAME }),
    )
    .await;
    spend_the_budget(&emulator, &fixture, "the re-sent code").await;
}

/// RULE: the administrative confirmation answers no code, so a user whose
/// confirmation-code attempts are spent is still confirmed by it — and the
/// confirmation is what a later read reports.
#[tokio::test]
async fn an_administrative_confirmation_confirms_a_user_whose_attempts_are_spent() {
    let emulator = emulator();
    let fixture = fixture(&emulator, "admin-confirm-pool").await;
    sign_up(&emulator, &fixture).await;
    spend_the_budget(&emulator, &fixture, "the delivered code").await;

    ok(
        &emulator,
        "AdminConfirmSignUp",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": USERNAME }),
    )
    .await;
    let status = stored_status(&emulator, &fixture).await;
    assert_eq!(
        status, "CONFIRMED",
        "the administrative confirmation confirms the user, got {status}"
    );

    // The account is confirmed, so the self-service confirmation has nothing
    // left to confirm — which is a statement about the account's STATUS rather
    // than about the attempts it spent.
    let (status, payload) = confirm(&emulator, &fixture, "wrong-code-after").await;
    assert_eq!(
        (status, error_code(&payload)),
        (REFUSED, "NotAuthorizedException"),
        "a confirmed account is not one a code confirms again, got {status} with {payload}"
    );
    let message = error_message(&payload);
    assert_eq!(
        message, "User cannot be confirmed. Current status is CONFIRMED",
        "the refusal reports the status the account is in, got {message:?}"
    );
}
