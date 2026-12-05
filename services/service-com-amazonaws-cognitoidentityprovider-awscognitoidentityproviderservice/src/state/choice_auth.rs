// SPDX-License-Identifier: CC0-1.0

//! Choice-based sign-in: which first authentication factor a `USER_AUTH` flow
//! presents, and what the response that answers the challenge presenting it
//! proves.
//!
//! "`USER_AUTH` — The entry point for choice-based authentication"
//! (`InitiateAuth.AuthFlow` in this service's model), whose `AuthParameters` are
//! "`USERNAME` (required)" and "`PREFERRED_CHALLENGE`. If you don't provide a
//! value for `PREFERRED_CHALLENGE`, Amazon Cognito responds with the
//! `AvailableChallenges` parameter that specifies the available sign-in methods"
//! (`InitiateAuth.AuthParameters`). So the sign-in either serves the challenge
//! the request ASKED for, or asks the caller to choose with `SELECT_CHALLENGE`
//! and lists what it may choose between.
//!
//! The flow is enabled by `ALLOW_USER_AUTH` alone: it "covers username-password,
//! secure remote password (SRP), passwordless, and passkey authentication. This
//! authentiation flow can do username-password and SRP authentication without
//! other `ExplicitAuthFlows` permitting them. For example users can complete an
//! SRP challenge through `USER_AUTH` without the flow `USER_SRP_AUTH` being
//! active for the app client" (`CreateUserPoolClient.ExplicitAuthFlows`), so a
//! challenge of this flow is served to an app client that enables no other one.
//!
//! Each challenge is answered with what the model documents for it
//! (`ChallengeResponses`): `PASSWORD` with the password itself, `PASSWORD_SRP`
//! with "the initial SRP secret as `SRP_A`" — which is answered with the
//! `PASSWORD_VERIFIER` challenge the user's own secure-remote-password exchange
//! serves ([`super::user_srp_auth`]) — and a one-time-password factor by
//! delivering the code and asking for it back. A response to `SELECT_CHALLENGE`
//! names the challenge it is answering in its `ANSWER` and carries that
//! challenge's own entries beside it.
//!
//! One concern of [`super`]'s store, in its own file: both sign-in operations and
//! both challenge-response operations reach the rules here as `crate::state::…`,
//! so no two of them can offer or judge a different set of factors.

use super::*;

/// `ChallengeNameType`'s entry point of choice-based authentication: the
/// challenge that asks the caller WHICH factor to present, listed in the
/// response's `AvailableChallenges`.
pub const SELECT_CHALLENGE: &str = "SELECT_CHALLENGE";

/// `ChallengeNameType`'s password challenge: `"ChallengeName": "PASSWORD",
/// "ChallengeResponses": {"USERNAME": "[username]", "PASSWORD": "[password]"}`
/// (`ChallengeResponses` in this service's model).
pub const PASSWORD_CHALLENGE: &str = "PASSWORD";

/// `ChallengeNameType`'s secure-remote-password challenge: `"ChallengeName":
/// "PASSWORD_SRP", "ChallengeResponses": {"USERNAME": "[username]", "SRP_A":
/// "[SRP_A]"}` (`ChallengeResponses` in this service's model).
pub const PASSWORD_SRP_CHALLENGE: &str = "PASSWORD_SRP";

/// `ChallengeNameType`'s SMS one-time-password challenge.
pub const SMS_OTP_CHALLENGE: &str = "SMS_OTP";

/// `ChallengeNameType`'s passkey challenge.
pub const WEB_AUTHN_CHALLENGE: &str = "WEB_AUTHN";

/// The `ChallengeResponses` entry the password challenge is answered with.
pub const PASSWORD_RESPONSE: &str = "PASSWORD";

/// The `AuthParameters` entry a `USER_AUTH` request names the challenge it wants
/// in: "`PREFERRED_CHALLENGE`. If you don't provide a value for
/// `PREFERRED_CHALLENGE`, Amazon Cognito responds with the `AvailableChallenges`
/// parameter" (`InitiateAuth.AuthParameters` in this service's model).
pub const PREFERRED_CHALLENGE_PARAMETER: &str = "PREFERRED_CHALLENGE";

/// The challenges that present the first authentication factor `factor`, in the
/// order a sign-in offers them.
///
/// `AuthFactorType` names the FACTOR a user is configured for, while
/// `ChallengeNameType` names the challenge that presents it, and the password
/// factor is presented by two of them: "available challenges are `PASSWORD`,
/// `PASSWORD_SRP`, `EMAIL_OTP`, `SMS_OTP`, and `WEB_AUTHN`"
/// (`ChallengeResponses` in this service's model) — the password sent in the
/// response, or the secure-remote-password exchange that sends no password at
/// all. The SRP form is offered first, since it is the one that carries no
/// password over the wire. A factor that presents no first-factor challenge —
/// the software token, which "can only be used as an MFA factor"
/// (`ConfiguredUserAuthFactors`) — offers none.
#[must_use]
pub fn first_auth_challenges_of(factor: &str) -> &'static [&'static str] {
    match factor {
        PASSWORD_AUTH_FACTOR => &[PASSWORD_SRP_CHALLENGE, PASSWORD_CHALLENGE],
        EMAIL_OTP_AUTH_FACTOR => &[EMAIL_OTP_CHALLENGE],
        SMS_OTP_AUTH_FACTOR => &[SMS_OTP_CHALLENGE],
        WEB_AUTHN_AUTH_FACTOR => &[WEB_AUTHN_CHALLENGE],
        _ => &[],
    }
}

/// The `ChallengeParameters` of a challenge whose one-time password was
/// DELIVERED: the medium it travelled over and the stored address it went to,
/// masked, which is how this API reports every code it sent.
///
/// Every challenge of this service that delivers a code reports it here — the
/// first-factor challenge a sign-in serves itself, the one a `SELECT_CHALLENGE`
/// response starts, and the MFA factors ([`mfa_challenge_parameters`]) — so one
/// delivered code is reported the same way whichever call delivered it.
#[must_use]
pub fn delivered_code_challenge_parameters(code: &VerificationCode) -> HashMap<String, String> {
    let mut challenge_parameters = HashMap::new();
    if let Some(delivery) = code.delivery_details() {
        if let Some(medium) = delivery.delivery_medium {
            challenge_parameters.insert(CODE_DELIVERY_DELIVERY_MEDIUM.to_string(), medium);
        }
        if let Some(destination) = delivery.destination {
            challenge_parameters.insert(CODE_DELIVERY_DESTINATION.to_string(), destination);
        }
    }
    challenge_parameters
}

impl UserPool {
    /// The challenges `user` may choose between in a choice-based sign-in of this
    /// pool, as the `AvailableChallenges` of a `SELECT_CHALLENGE` response lists
    /// them: "this response parameter lists the available authentication
    /// challenges that users can select from in choice-based authentication"
    /// (`InitiateAuth.AvailableChallenges` in this service's model).
    ///
    /// A challenge is offered when the USER is set up to present the factor
    /// behind it ([`User::configures_auth_factor`]) and the POOL admits that
    /// factor as a first one — `SignInPolicyType.AllowedFirstAuthFactors` being
    /// "the sign-in methods that a user pool supports as the first factor"
    /// ([`UserPool::allows_first_auth_factor`]) — so the list is what this user
    /// really can sign in with here, in the order the model declares the factors
    /// in ([`AUTH_FACTOR_ORDER`]).
    ///
    /// A PURE read of the stored pool and user.
    #[must_use]
    pub fn available_first_auth_challenges(&self, user: &User) -> Vec<String> {
        AUTH_FACTOR_ORDER
            .iter()
            .filter(|factor| {
                user.configures_auth_factor(factor) && self.allows_first_auth_factor(factor)
            })
            .flat_map(|factor| first_auth_challenges_of(factor))
            .map(|challenge| (*challenge).to_string())
            .collect()
    }
}

/// What a response to a challenge of the choice-based sign-in ANSWERED.
#[derive(Debug, Clone)]
pub enum AnsweredChoice {
    /// The user's PASSWORD is proved, and this is what the sign-in still owes
    /// ([`ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::sign_in_after_password`]),
    /// exactly as a sign-in that sent the password directly owes it.
    Password(PasswordVerified),
    /// The secure-remote-password exchange is served: the
    /// `ChallengeParameters` of the `PASSWORD_VERIFIER` challenge that asks for
    /// the claim, whose continuation is already held
    /// ([`ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::start_user_srp_exchange`]).
    PasswordVerifier {
        challenge_parameters: HashMap<String, String>,
    },
    /// A one-time password was DELIVERED, so the challenge that asks for it back
    /// is outstanding: its name, what it reports about the delivery, and the code
    /// itself, which the calling operation hands to the pool's own sender.
    Delivered {
        challenge_name: String,
        challenge_parameters: HashMap<String, String>,
        code: VerificationCode,
    },
}

/// Why a response to a challenge of the choice-based sign-in does not answer it.
/// The operation that carried the response maps each one to a modelled error IT
/// declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceRefusal {
    /// A `ChallengeResponses` entry the challenge requires and the response did
    /// not carry, named by that entry.
    MissingResponse(&'static str),
    /// The credential the response presented is not the one stored for the user
    /// the challenge was served for.
    IncorrectCredentials,
    /// The response names a challenge that is none of the choice-based sign-in's
    /// own, or one this user and pool do not offer as a first factor.
    NotAnAvailableChallenge(String),
    /// The `SRP_A` the response presented is no public value of the exchange's
    /// group ([`INVALID_SRP_A_MESSAGE`]).
    InvalidPublicValue,
    /// The factor is one this user cannot be sent a code for: a one-time
    /// password needs a VERIFIED address to be delivered to.
    NoVerifiedDestination(&'static str),
    /// The challenge is one this emulator does not serve yet, named by it.
    Unserved(String),
}

impl ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState {
    /// Answer the challenge of the choice-based sign-in that `session` is waiting
    /// on, with `responses`, as of `now`.
    ///
    /// Which challenge the response is answering is the one the SESSION is
    /// waiting on — except on the `SELECT_CHALLENGE` entry point, where the
    /// response names it: `"ChallengeName": "SELECT_CHALLENGE",
    /// "ChallengeResponses": {"USERNAME": "[username]", "ANSWER": "[Challenge
    /// name]"}` (`ChallengeResponses` in this service's model). The challenge it
    /// names has to be one this user really can present here
    /// ([`UserPool::available_first_auth_challenges`]), so a choice outside the
    /// offered set answers nothing.
    ///
    /// What each challenge writes is its own: the password challenge writes
    /// nothing at all (it CHECKS the stored password), the secure-remote-password
    /// challenge holds the exchange it served, and a one-time-password challenge
    /// mints the code it delivered — which the caller stores on the session that
    /// carries the challenge. A refused response writes nothing.
    pub fn answer_choice_challenge(
        &mut self,
        session: &AuthSession,
        responses: &HashMap<String, String>,
        now: SystemTime,
    ) -> Result<AnsweredChoice, ChoiceRefusal> {
        // On the entry point the response NAMES the challenge it answers; every
        // other challenge of this flow is the one its session is waiting on.
        let presented = if session.challenge_name == SELECT_CHALLENGE {
            presented_entry(responses, ANSWER_RESPONSE)?.to_string()
        } else {
            session.challenge_name.clone()
        };
        // Read everything the answer is judged against under this one borrow:
        // the factor the named challenge presents, and whether this pool and
        // this user offer it at all.
        let (device_key, session_validity) = {
            let pool = self
                .pool(&session.user_pool_id)
                .ok_or(ChoiceRefusal::IncorrectCredentials)?;
            let user = pool
                .user(&session.username)
                .ok_or(ChoiceRefusal::IncorrectCredentials)?;
            if !pool
                .available_first_auth_challenges(user)
                .contains(&presented)
            {
                return Err(ChoiceRefusal::NotAnAvailableChallenge(presented));
            }
            (
                responses.get(DEVICE_KEY_ENTRY).cloned(),
                pool.clients
                    .get(&session.client_id)
                    .map(UserPoolClient::auth_session_validity),
            )
        };

        match presented.as_str() {
            // "`PASSWORD`: Respond with the user's password as `PASSWORD`"
            // (`ChallengeResponses`): the credential itself, checked against the
            // stored one, and a sign-in that proves it owes what every other
            // proved password owes.
            PASSWORD_CHALLENGE => {
                let password = presented_entry(responses, PASSWORD_RESPONSE)?.to_string();
                let holds_password = self
                    .pool(&session.user_pool_id)
                    .and_then(|pool| pool.user(&session.username))
                    .is_some_and(|user| user.password.as_deref() == Some(password.as_str()));
                if !holds_password {
                    return Err(ChoiceRefusal::IncorrectCredentials);
                }
                let owed = self
                    .sign_in_after_password(
                        &session.user_pool_id,
                        &session.username,
                        device_key.as_deref(),
                        now,
                    )
                    .ok_or(ChoiceRefusal::IncorrectCredentials)?;
                Ok(AnsweredChoice::Password(owed))
            }
            // "`PASSWORD_SRP`: Respond with the initial SRP secret as `SRP_A`"
            // (`ChallengeResponses`): the exchange this service serves for the
            // user's own password is what that secret starts, and the
            // `PASSWORD_VERIFIER` challenge it answers with is the leg that
            // carries the claim.
            PASSWORD_SRP_CHALLENGE => {
                let client_public = presented_entry(responses, SRP_A_RESPONSE)?.to_string();
                let client_id = session.client_id.clone();
                let expires_at = session_validity.map_or(session.expires_at, |validity| {
                    now + validity
                });
                let served = {
                    let pool = self
                        .pool(&session.user_pool_id)
                        .ok_or(ChoiceRefusal::IncorrectCredentials)?;
                    let user = pool
                        .user(&session.username)
                        .ok_or(ChoiceRefusal::IncorrectCredentials)?;
                    serve_user_srp(pool, user, &client_id, &client_public, expires_at)
                        .ok_or(ChoiceRefusal::InvalidPublicValue)?
                };
                // The claim is checked against the values THIS exchange served,
                // and the block it served is what the response names it by.
                self.start_user_srp_exchange(now, served.exchange);
                Ok(AnsweredChoice::PasswordVerifier {
                    challenge_parameters: served.challenge_parameters,
                })
            }
            // "For `SMS_OTP` and `EMAIL_OTP`, respond with the username and
            // answer. Your user pool will send a code for the user to submit in
            // the next challenge response" (`ChallengeResponses`): answering the
            // choice is what SENDS the code, so the challenge that asks for it
            // back is what this answer is served.
            EMAIL_OTP_CHALLENGE => {
                let destination = self
                    .pool(&session.user_pool_id)
                    .and_then(|pool| pool.user(&session.username))
                    .and_then(|user| user.verified_destination_of(EMAIL_ATTRIBUTE))
                    .ok_or(ChoiceRefusal::NoVerifiedDestination(EMAIL_ATTRIBUTE))?;
                let code = VerificationCode::issued_email_otp(EMAIL_ATTRIBUTE, &destination, now);
                Ok(AnsweredChoice::Delivered {
                    challenge_name: EMAIL_OTP_CHALLENGE.to_string(),
                    challenge_parameters: delivered_code_challenge_parameters(&code),
                    code,
                })
            }
            // Every other offered challenge needs something this emulator does
            // not perform yet, so it says so rather than answering a sign-in
            // nothing checked.
            other => Err(ChoiceRefusal::Unserved(other.to_string())),
        }
    }
}

/// The value of the `ChallengeResponses` entry `entry`, or the refusal naming it
/// as missing — an entry carrying no text carries no value, so it is the same
/// missing entry as one that is not there.
fn presented_entry<'r>(
    responses: &'r HashMap<String, String>,
    entry: &'static str,
) -> Result<&'r str, ChoiceRefusal> {
    responses
        .get(entry)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .ok_or(ChoiceRefusal::MissingResponse(entry))
}
