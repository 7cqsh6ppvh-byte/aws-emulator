// SPDX-License-Identifier: CC0-1.0

//! How a challenge ANSWER is judged: against the session and the challenge it
//! carries before the code it presents, and against the user that session was
//! started for.
//!
//! The rules under test, each on BOTH challenge-response operations
//! (`RespondToAuthChallenge` and `AdminRespondToAuthChallenge`), since the
//! answer is judged by one rule whichever surface carried it:
//!
//! * `ChallengeName` is "the name of the challenge that you are responding to",
//!   so a response that names another challenge than its session is waiting on
//!   is refused by the challenge it NAMED — each challenge's own precondition on
//!   the sign-in — rather than by one shared code/state mismatch.
//! * A session whose user the pool no longer holds is answerable by nobody, so
//!   it is refused as a session this request may not answer with, and not as a
//!   value this service never issued. The software-token calls that take such a
//!   session report the USER that is gone, which is what their own models
//!   declare an error for.
//! * An attribute value a challenge response stores is held to the same
//!   alias-uniqueness rule as every other writer of a user attribute: a
//!   `preferred_username` another user of an alias pool already answers to stays
//!   that user's. How THAT refusal is worded — the directory conflict this path
//!   relays — is asserted in `new_password_alias_conflict_relay`.
//! * The pool's post-authentication trigger gates what the response ANSWERS, so
//!   a response whose trigger does not return mints no tokens.
//!
//! Every pool, app client, user, password and session below is real: they come
//! from `CreateUserPool`, `SetUserPoolMfaConfig`, `CreateUserPoolClient`,
//! `AdminCreateUser`, `AdminSetUserPassword`, `InitiateAuth`,
//! `AdminInitiateAuth`, `AssociateSoftwareToken` and `VerifySoftwareToken`, and
//! each row names the case it asserts.

use std::time::SystemTime;

use serde_json::{json, Map, Value};

use super::software_token_setup::{
    app_client, current_step, dispatch, emulator, error_code, error_message, ok, ok_self_service,
    one_time_password, pool, Emulator, GOOD_PASSWORD,
};

/// The status every refusal below carries: each of these errors is annotated
/// `@httpError` 400 in this service's model.
const REFUSED: u16 = 400;

/// The temporary password an administratively created user is left owing a
/// change of, which is what leaves its first sign-in with a challenge.
const TEMPORARY_PASSWORD: &str = "Temp0rary!2024";

/// The password a `NEW_PASSWORD_REQUIRED` response chooses, satisfying a default
/// pool's policy.
const CHOSEN_PASSWORD: &str = "Ch0sen!Passw0rd";

/// The challenge an administratively created user owes.
const NEW_PASSWORD_REQUIRED: &str = "NEW_PASSWORD_REQUIRED";

/// The challenge a user presenting a registered authenticator's one-time
/// password answers.
const SOFTWARE_TOKEN_MFA: &str = "SOFTWARE_TOKEN_MFA";

/// The `ChallengeResponses` entry a software-token answer carries its one-time
/// password in.
const SOFTWARE_TOKEN_MFA_CODE: &str = "SOFTWARE_TOKEN_MFA_CODE";

/// Which of the two challenge-response operations a row answers on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Surface {
    /// `AdminRespondToAuthChallenge`, which names the pool and is authorized by
    /// IAM credentials.
    Administrative,
    /// `RespondToAuthChallenge`, which names the app client alone.
    SelfService,
}

impl Surface {
    /// The sign-in operation that starts a challenge on this surface.
    fn sign_in(self) -> &'static str {
        match self {
            Self::Administrative => "AdminInitiateAuth",
            Self::SelfService => "InitiateAuth",
        }
    }

    /// The response operation that answers one on this surface.
    fn respond(self) -> &'static str {
        match self {
            Self::Administrative => "AdminRespondToAuthChallenge",
            Self::SelfService => "RespondToAuthChallenge",
        }
    }
}

/// A pool and the one app client every sign-in below runs through.
struct Fixture {
    user_pool_id: String,
    client_id: String,
}

/// Create a pool named `name` with `extra` merged into the create, and one app
/// client of it.
async fn fixture(emulator: &Emulator, name: &str, extra: Value) -> Fixture {
    let user_pool_id = pool(emulator, name, extra).await;
    let client_id = app_client(emulator, &user_pool_id, "answer-client", json!({})).await;
    Fixture {
        user_pool_id,
        client_id,
    }
}

/// Create `username` in `fixture`'s pool holding `attributes`, owing a change of
/// the temporary password it was created with.
async fn user_owing_a_password_change(
    emulator: &Emulator,
    fixture: &Fixture,
    username: &str,
    attributes: &[(&str, &str)],
) {
    ok(
        emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": fixture.user_pool_id,
            "Username": username,
            "TemporaryPassword": TEMPORARY_PASSWORD,
            "MessageAction": "SUPPRESS",
            "UserAttributes": Value::Array(
                attributes
                    .iter()
                    .map(|(name, value)| json!({ "Name": name, "Value": value }))
                    .collect(),
            ),
        }),
    )
    .await;
}

/// Sign `username` in with `password` on `surface` and return the status and the
/// answer.
async fn sign_in(
    emulator: &Emulator,
    surface: Surface,
    fixture: &Fixture,
    username: &str,
    password: &str,
) -> (u16, Value) {
    let (flow, mut body) = match surface {
        Surface::Administrative => (
            "ADMIN_USER_PASSWORD_AUTH",
            json!({ "UserPoolId": fixture.user_pool_id, "ClientId": fixture.client_id }),
        ),
        Surface::SelfService => ("USER_PASSWORD_AUTH", json!({ "ClientId": fixture.client_id })),
    };
    body["AuthFlow"] = json!(flow);
    body["AuthParameters"] = json!({ "USERNAME": username, "PASSWORD": password });
    dispatch(
        emulator,
        surface.sign_in(),
        &body,
        surface == Surface::Administrative,
    )
    .await
}

/// The `Session` a started challenge is outstanding on, requiring that the
/// sign-in reached the challenge `expected`.
async fn challenge_session(
    emulator: &Emulator,
    surface: Surface,
    fixture: &Fixture,
    username: &str,
    password: &str,
    expected: &str,
    case: &str,
) -> String {
    let (status, payload) = sign_in(emulator, surface, fixture, username, password).await;
    assert_eq!(
        (status, payload["ChallengeName"].as_str()),
        (200, Some(expected)),
        "case {case:?}: the sign-in must be challenged with {expected}, got {status} with {payload}"
    );
    payload["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a challenged sign-in carries a session: {payload}"))
        .to_string()
}

/// Answer `challenge_name` on `surface` with `responses` over `session`, and
/// return the status and the answer.
async fn answer(
    emulator: &Emulator,
    surface: Surface,
    fixture: &Fixture,
    challenge_name: &str,
    session: &str,
    responses: Value,
) -> (u16, Value) {
    let mut body = Map::new();
    if surface == Surface::Administrative {
        body.insert("UserPoolId".to_string(), json!(fixture.user_pool_id));
    }
    body.insert("ClientId".to_string(), json!(fixture.client_id));
    body.insert("ChallengeName".to_string(), json!(challenge_name));
    body.insert("Session".to_string(), json!(session));
    body.insert("ChallengeResponses".to_string(), responses);
    dispatch(
        emulator,
        surface.respond(),
        &Value::Object(body),
        surface == Surface::Administrative,
    )
    .await
}

/// One row of the named-challenge table: a `ChallengeName` a response names
/// while its session waits on another, and the refusal that challenge words.
#[derive(Clone, Copy, Debug)]
struct NamedChallenge {
    /// The `ChallengeNameType` value the response names.
    named: &'static str,
    /// The error code the refusal carries.
    code: &'static str,
    /// The sentence the refusal carries.
    message: &'static str,
    /// Whether the refusal SPENDS the session it was given, so that no further
    /// response can be made on it: a leg this sign-in cannot take ends the
    /// attempt, while a response that carries the wrong authentication state
    /// leaves the challenge answerable.
    spends_the_session: bool,
}

/// The sentence a response whose named challenge has no precondition of its own
/// to report is refused with.
const INVALID_CHALLENGE_STATE: &str = "Invalid code or auth state for the user.";

/// The sentence a session this request may not answer with is refused with.
const SESSION_NOT_FOR_THIS_REQUEST: &str = "Invalid session for the user.";

/// The sentence a session a sign-in has already been completed on is refused
/// with.
const SESSION_ALREADY_USED: &str = "Invalid session for the user, session can only be used once.";

/// The rows span the `ChallengeNameType` values a response can name
/// (`smithy_query(query="shape",shape="ChallengeNameType")`): the three whose
/// own precondition on the sign-in the session does not meet, and the rest,
/// which carry the authentication state the response did not match.
const NAMED_CHALLENGES: &[NamedChallenge] = &[
    NamedChallenge {
        named: "MFA_SETUP",
        code: "NotAuthorizedException",
        message: SESSION_NOT_FOR_THIS_REQUEST,
        spends_the_session: true,
    },
    NamedChallenge {
        named: "SELECT_MFA_TYPE",
        code: "NotAuthorizedException",
        message: "The chosen MFA method cannnot be triggered.",
        spends_the_session: true,
    },
    NamedChallenge {
        named: "DEVICE_SRP_AUTH",
        code: "NotAuthorizedException",
        message: "Cannot initiate DEVICE_SRP_AUTH flow without first authenticating",
        spends_the_session: true,
    },
    NamedChallenge {
        named: "SMS_MFA",
        code: "CodeMismatchException",
        message: INVALID_CHALLENGE_STATE,
        spends_the_session: false,
    },
    NamedChallenge {
        named: SOFTWARE_TOKEN_MFA,
        code: "CodeMismatchException",
        message: INVALID_CHALLENGE_STATE,
        spends_the_session: false,
    },
    NamedChallenge {
        named: "EMAIL_OTP",
        code: "CodeMismatchException",
        message: INVALID_CHALLENGE_STATE,
        spends_the_session: false,
    },
    NamedChallenge {
        named: "CUSTOM_CHALLENGE",
        code: "CodeMismatchException",
        message: INVALID_CHALLENGE_STATE,
        spends_the_session: false,
    },
    NamedChallenge {
        named: "DEVICE_PASSWORD_VERIFIER",
        code: "CodeMismatchException",
        message: INVALID_CHALLENGE_STATE,
        spends_the_session: false,
    },
];

/// RULE: a response that names another challenge than its session is waiting on
/// is refused by the challenge it NAMED, each with the precondition that
/// challenge has on the sign-in — and only the challenge that ENDS the sign-in
/// attempt spends the session it was given.
#[tokio::test]
async fn a_named_challenge_is_judged_by_its_own_precondition_on_the_sign_in() {
    for surface in [Surface::Administrative, Surface::SelfService] {
        let emulator = emulator();
        let fixture = fixture(&emulator, "named-challenge-pool", json!({})).await;
        for (index, row) in NAMED_CHALLENGES.iter().enumerate() {
            let case = format!("{:?} answering {}", surface, row.named);
            // One user per row: a row whose refusal spends the session must not
            // leave the next row without one.
            let username = format!("named-{index}");
            user_owing_a_password_change(&emulator, &fixture, &username, &[]).await;
            let session = challenge_session(
                &emulator,
                surface,
                &fixture,
                &username,
                TEMPORARY_PASSWORD,
                NEW_PASSWORD_REQUIRED,
                &case,
            )
            .await;

            let (status, payload) = answer(
                &emulator,
                surface,
                &fixture,
                row.named,
                &session,
                json!({ "USERNAME": &username, "NEW_PASSWORD": CHOSEN_PASSWORD }),
            )
            .await;
            assert_eq!(
                (status, error_code(&payload)),
                (REFUSED, row.code),
                "case {case:?}: expected a {REFUSED} {}, got {status} with {payload}",
                row.code
            );
            let message = error_message(&payload);
            assert_eq!(
                message, row.message,
                "case {case:?}: expected the refusal that challenge words, got {message:?}"
            );

            // What the refusal left the session at: the attempt a leg this
            // sign-in cannot take ends carries no further response, and the
            // authentication-state refusal leaves the challenge answerable.
            let (status, payload) = answer(
                &emulator,
                surface,
                &fixture,
                NEW_PASSWORD_REQUIRED,
                &session,
                json!({ "USERNAME": &username, "NEW_PASSWORD": CHOSEN_PASSWORD }),
            )
            .await;
            if row.spends_the_session {
                assert_eq!(
                    (status, error_code(&payload), error_message(&payload)),
                    (REFUSED, "NotAuthorizedException", SESSION_ALREADY_USED),
                    "case {case:?}: the spent session answers no further response, got {status} \
                     with {payload}"
                );
            } else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the refusal must leave the challenge answerable, got {status} \
                     with {payload}"
                );
                assert!(
                    payload["AuthenticationResult"]["AccessToken"].is_string(),
                    "case {case:?}: the answered challenge completes the sign-in, got {payload}"
                );
            }
        }
    }
}

/// A pool that requires MFA over a software token, with one user enrolled in it
/// and signed in once.
struct Enrolled {
    fixture: Fixture,
    username: String,
    /// The private key the user's authenticator was provisioned with, which is
    /// what emits the one-time password a sign-in presents.
    secret_code: String,
}

/// The username every enrolled fixture holds.
const ENROLLED_USERNAME: &str = "ada";

/// Enrol one user of a fresh pool in software-token MFA, through the operations
/// that own it: the pool activates the factor, the sign-in is challenged to set
/// one up, the association mints the key, the verification registers the
/// authenticator and the challenge response completes the sign-in.
async fn enrolled(emulator: &Emulator, name: &str) -> Enrolled {
    let user_pool_id = pool(emulator, name, json!({})).await;
    ok(
        emulator,
        "SetUserPoolMfaConfig",
        &json!({
            "UserPoolId": &user_pool_id,
            "MfaConfiguration": "ON",
            "SoftwareTokenMfaConfiguration": { "Enabled": true },
        }),
    )
    .await;
    let client_id = app_client(emulator, &user_pool_id, "enrolled-client", json!({})).await;
    let fixture = Fixture {
        user_pool_id,
        client_id,
    };
    ok(
        emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": ENROLLED_USERNAME,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    ok(
        emulator,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": ENROLLED_USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    let case = format!("enrolling in {name}");
    // The pool requires a factor this user has none of, so the sign-in is
    // challenged to set one up.
    let setup = challenge_session(
        emulator,
        Surface::SelfService,
        &fixture,
        ENROLLED_USERNAME,
        GOOD_PASSWORD,
        "MFA_SETUP",
        &case,
    )
    .await;
    let associated = ok_self_service(
        emulator,
        "AssociateSoftwareToken",
        &json!({ "Session": setup }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the association reports a key: {associated}"))
        .to_string();
    let association_session = associated["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the association carries its session: {associated}"))
        .to_string();
    let verified = ok_self_service(
        emulator,
        "VerifySoftwareToken",
        &json!({
            "Session": association_session,
            "UserCode": one_time_password(&secret_code, current_step(SystemTime::now())),
        }),
    )
    .await;
    let verification_session = verified["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the verification carries its session: {verified}"))
        .to_string();
    let (status, payload) = answer(
        emulator,
        Surface::SelfService,
        &fixture,
        "MFA_SETUP",
        &verification_session,
        json!({ "USERNAME": ENROLLED_USERNAME }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the registered authenticator answers the setup challenge, got {status} \
         with {payload}"
    );
    Enrolled {
        fixture,
        username: ENROLLED_USERNAME.to_string(),
        secret_code,
    }
}

/// RULE: a challenge session whose user the pool no longer holds is answerable
/// by nobody, so the response is refused as a session this request may not
/// answer with — and the named challenge's own precondition is judged against
/// that session all the same.
#[tokio::test]
async fn a_challenge_session_of_a_deleted_user_is_refused_as_one_nobody_can_answer() {
    for surface in [Surface::Administrative, Surface::SelfService] {
        let case = format!("{surface:?} answering for a deleted user");
        let emulator = emulator();
        let user = enrolled(&emulator, "dead-session-pool").await;
        // A second sign-in is challenged over the factor the user now holds.
        let session = challenge_session(
            &emulator,
            surface,
            &user.fixture,
            &user.username,
            GOOD_PASSWORD,
            SOFTWARE_TOKEN_MFA,
            &case,
        )
        .await;
        ok(
            &emulator,
            "AdminDeleteUser",
            &json!({
                "UserPoolId": &user.fixture.user_pool_id,
                "Username": &user.username,
            }),
        )
        .await;

        let (status, payload) = answer(
            &emulator,
            surface,
            &user.fixture,
            SOFTWARE_TOKEN_MFA,
            &session,
            json!({
                "USERNAME": &user.username,
                SOFTWARE_TOKEN_MFA_CODE: one_time_password(
                    &user.secret_code,
                    current_step(SystemTime::now()) + 1,
                ),
            }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload), error_message(&payload)),
            (
                REFUSED,
                "NotAuthorizedException",
                SESSION_NOT_FOR_THIS_REQUEST
            ),
            "case {case:?}: expected the session nobody can answer, got {status} with {payload}"
        );
    }
}

/// RULE: the software-token calls that take a session resolve the user it was
/// started for, so a session whose user the pool no longer holds is refused for
/// the USER that is gone — each in the error its own model declares for one.
#[tokio::test]
async fn a_software_token_setup_session_of_a_deleted_user_reports_the_user_that_is_gone() {
    let emulator = emulator();
    let user_pool_id = pool(&emulator, "dead-setup-pool", json!({})).await;
    ok(
        &emulator,
        "SetUserPoolMfaConfig",
        &json!({
            "UserPoolId": &user_pool_id,
            "MfaConfiguration": "ON",
            "SoftwareTokenMfaConfiguration": { "Enabled": true },
        }),
    )
    .await;
    let client_id = app_client(&emulator, &user_pool_id, "setup-client", json!({})).await;
    let fixture = Fixture {
        user_pool_id,
        client_id,
    };
    ok(
        &emulator,
        "AdminCreateUser",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": ENROLLED_USERNAME,
            "MessageAction": "SUPPRESS",
        }),
    )
    .await;
    ok(
        &emulator,
        "AdminSetUserPassword",
        &json!({
            "UserPoolId": &fixture.user_pool_id,
            "Username": ENROLLED_USERNAME,
            "Password": GOOD_PASSWORD,
            "Permanent": true,
        }),
    )
    .await;
    let case = "a setup session whose user was deleted";
    let sign_in_session = challenge_session(
        &emulator,
        Surface::SelfService,
        &fixture,
        ENROLLED_USERNAME,
        GOOD_PASSWORD,
        "MFA_SETUP",
        case,
    )
    .await;
    let associated = ok_self_service(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "Session": &sign_in_session }),
    )
    .await;
    let secret_code = associated["SecretCode"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the association reports a key: {associated}"))
        .to_string();
    let association_session = associated["Session"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the association carries its session: {associated}"))
        .to_string();

    ok(
        &emulator,
        "AdminDeleteUser",
        &json!({ "UserPoolId": &fixture.user_pool_id, "Username": ENROLLED_USERNAME }),
    )
    .await;

    // The verification takes "the session ID from an `AssociateSoftwareToken`
    // request", which this is: the session resolves and the user it was started
    // for is what is gone, so the refusal reports that user.
    let (status, payload) = dispatch(
        &emulator,
        "VerifySoftwareToken",
        &json!({
            "Session": &association_session,
            "UserCode": one_time_password(&secret_code, current_step(SystemTime::now()) + 1),
        }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSED, "UserNotFoundException", "User does not exist."),
        "case {case:?}: the verification must report the user that is gone, got {status} with \
         {payload}"
    );

    // The association takes "the session ID from a successful sign-in", which
    // the sign-in's own session is. It models no `UserNotFoundException`, so the
    // user that is gone is reported as the resource that cannot be found.
    let (status, payload) = dispatch(
        &emulator,
        "AssociateSoftwareToken",
        &json!({ "Session": &sign_in_session }),
        false,
    )
    .await;
    assert_eq!(
        (status, error_code(&payload), error_message(&payload)),
        (REFUSED, "ResourceNotFoundException", "User does not exist."),
        "case {case:?}: the association must report the user that is gone, got {status} with \
         {payload}"
    );
}

/// One row of the alias table: the `preferred_username` a `NEW_PASSWORD_REQUIRED`
/// response submits, and whether the pool already holds it for somebody else.
#[derive(Clone, Copy, Debug)]
struct AliasCase {
    /// What this row asserts.
    case: &'static str,
    /// The value the response submits for `preferred_username`.
    submitted: &'static str,
    /// Whether the response is refused for the alias another user holds.
    taken: bool,
}

/// The name the other user of the alias pool answers to.
const TAKEN_ALIAS: &str = "already-taken";

/// The rows differ along WHETHER the submitted value is one the pool already
/// resolves to another user, and over the shape of a free value.
const ALIAS_CASES: &[AliasCase] = &[
    AliasCase {
        case: "a preferred_username another user of the alias pool already holds",
        submitted: TAKEN_ALIAS,
        taken: true,
    },
    AliasCase {
        case: "a preferred_username nobody holds",
        submitted: "free-name",
        taken: false,
    },
    AliasCase {
        case: "another free preferred_username, of a different shape",
        submitted: "Ada.Lovelace-1815",
        taken: false,
    },
];

/// RULE: a value a challenge response stores for an alias attribute of the pool
/// is held to the same uniqueness rule as every other writer of a user
/// attribute — a value the pool already resolves to another user stays that
/// user's, and the response is refused rather than leaving two users answering
/// to one name.
#[tokio::test]
async fn a_new_password_response_cannot_take_an_alias_another_user_holds() {
    for surface in [Surface::Administrative, Surface::SelfService] {
        let emulator = emulator();
        // A pool that ALIASES `preferred_username`, which is what makes a value
        // stored for it a name its holder answers to.
        let fixture = fixture(
            &emulator,
            "alias-answer-pool",
            json!({ "AliasAttributes": ["preferred_username"] }),
        )
        .await;
        // The user that already answers to the alias.
        user_owing_a_password_change(
            &emulator,
            &fixture,
            "holder",
            &[("preferred_username", TAKEN_ALIAS)],
        )
        .await;

        for (index, row) in ALIAS_CASES.iter().enumerate() {
            let case = format!("{:?}: {}", surface, row.case);
            let username = format!("claimant-{index}");
            user_owing_a_password_change(&emulator, &fixture, &username, &[]).await;
            let session = challenge_session(
                &emulator,
                surface,
                &fixture,
                &username,
                TEMPORARY_PASSWORD,
                NEW_PASSWORD_REQUIRED,
                &case,
            )
            .await;
            let (status, payload) = answer(
                &emulator,
                surface,
                &fixture,
                NEW_PASSWORD_REQUIRED,
                &session,
                json!({
                    "USERNAME": &username,
                    "NEW_PASSWORD": CHOSEN_PASSWORD,
                    "userAttributes.preferred_username": row.submitted,
                }),
            )
            .await;
            if row.taken {
                assert_eq!(
                    (status, error_code(&payload)),
                    (REFUSED, "AliasExistsException"),
                    "case {case:?}: expected the alias collision, got {status} with {payload}"
                );
                // Worded as the conflict the directory that enforces the
                // uniqueness of a pool's names raised, which that suite asserts
                // in full.
                super::new_password_alias_conflict_relay::relayed_request_id(
                    error_message(&payload),
                    &case,
                );
                // Nothing was written: the user still owes the password change,
                // so the same session still answers its challenge.
                let stored = ok(
                    &emulator,
                    "AdminGetUser",
                    &json!({
                        "UserPoolId": &fixture.user_pool_id,
                        "Username": &username,
                    }),
                )
                .await;
                assert_eq!(
                    stored["UserStatus"].as_str(),
                    Some("FORCE_CHANGE_PASSWORD"),
                    "case {case:?}: a refused response writes nothing, got {stored}"
                );
            } else {
                assert_eq!(
                    status, 200,
                    "case {case:?}: a free alias must be stored, got {status} with {payload}"
                );
                assert!(
                    payload["AuthenticationResult"]["AccessToken"].is_string(),
                    "case {case:?}: the answered challenge completes the sign-in, got {payload}"
                );
                let stored = ok(
                    &emulator,
                    "AdminGetUser",
                    &json!({
                        "UserPoolId": &fixture.user_pool_id,
                        "Username": &username,
                    }),
                )
                .await;
                let held = stored["UserAttributes"]
                    .as_array()
                    .unwrap_or_else(|| panic!("case {case:?}: a read renders attributes: {stored}"))
                    .iter()
                    .any(|attribute| {
                        attribute["Name"] == json!("preferred_username")
                            && attribute["Value"] == json!(row.submitted)
                    });
                assert!(
                    held,
                    "case {case:?}: the stored user must hold the alias it took, got {stored}"
                );
            }
        }
    }
}

/// RULE: the pool's post-authentication trigger gates what a completed sign-in
/// ANSWERS — a trigger whose function cannot be reached refuses the call with
/// the modelled Lambda error and mints no tokens — and it gates every operation
/// that completes a sign-in, the challenge responses among them.
#[tokio::test]
async fn a_post_authentication_trigger_that_fails_mints_no_tokens() {
    for surface in [Surface::Administrative, Surface::SelfService] {
        let emulator = emulator();
        // No Lambda is mounted on this emulator, so the configured function
        // answers nothing: the invocation reaches no function at all.
        let fixture = fixture(
            &emulator,
            "post-auth-pool",
            json!({
                "LambdaConfig": {
                    "PostAuthentication":
                        "arn:aws:lambda:us-east-1:000000000000:function:post-auth",
                }
            }),
        )
        .await;

        // The sign-in that completes on the credential alone.
        ok(
            &emulator,
            "AdminCreateUser",
            &json!({
                "UserPoolId": &fixture.user_pool_id,
                "Username": "signing-in",
                "MessageAction": "SUPPRESS",
            }),
        )
        .await;
        ok(
            &emulator,
            "AdminSetUserPassword",
            &json!({
                "UserPoolId": &fixture.user_pool_id,
                "Username": "signing-in",
                "Password": GOOD_PASSWORD,
                "Permanent": true,
            }),
        )
        .await;
        let case = format!("{surface:?} completing a sign-in");
        let (status, payload) =
            sign_in(&emulator, surface, &fixture, "signing-in", GOOD_PASSWORD).await;
        assert_eq!(
            (status, error_code(&payload)),
            (REFUSED, "UnexpectedLambdaException"),
            "case {case:?}: expected the sign-in to be refused, got {status} with {payload}"
        );
        let message = error_message(&payload);
        assert!(
            message.starts_with("PostAuthentication "),
            "case {case:?}: the refusal must name the trigger that failed, got {message:?}"
        );
        assert!(
            payload["AuthenticationResult"].is_null(),
            "case {case:?}: a refused sign-in mints no tokens, got {payload}"
        );

        // And the sign-in a CHALLENGE RESPONSE completes.
        let username = "answering";
        user_owing_a_password_change(&emulator, &fixture, username, &[]).await;
        let case = format!("{surface:?} completing a challenge response");
        let session = challenge_session(
            &emulator,
            surface,
            &fixture,
            username,
            TEMPORARY_PASSWORD,
            NEW_PASSWORD_REQUIRED,
            &case,
        )
        .await;
        let (status, payload) = answer(
            &emulator,
            surface,
            &fixture,
            NEW_PASSWORD_REQUIRED,
            &session,
            json!({ "USERNAME": username, "NEW_PASSWORD": CHOSEN_PASSWORD }),
        )
        .await;
        assert_eq!(
            (status, error_code(&payload)),
            (REFUSED, "UnexpectedLambdaException"),
            "case {case:?}: expected the response to be refused, got {status} with {payload}"
        );
        let message = error_message(&payload);
        assert!(
            message.starts_with("PostAuthentication "),
            "case {case:?}: the refusal must name the trigger that failed, got {message:?}"
        );
        assert!(
            payload["AuthenticationResult"].is_null(),
            "case {case:?}: a refused response mints no tokens, got {payload}"
        );
    }
}
