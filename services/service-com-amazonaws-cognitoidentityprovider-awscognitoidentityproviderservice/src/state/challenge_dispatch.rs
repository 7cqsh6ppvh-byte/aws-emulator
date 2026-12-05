// SPDX-License-Identifier: CC0-1.0

//! Which challenge a response ANSWERS, and the refusal a response that names a
//! challenge its session is not waiting on earns.
//!
//! `ChallengeName` is "the name of the challenge that you are responding to"
//! (`RespondToAuthChallenge` in this service's model), so the response is
//! dispatched on the challenge it NAMES: each challenge has its own
//! precondition on the sign-in the session maintains the state of, and a
//! response that names one whose precondition the session does not meet is
//! refused by that challenge rather than by one shared sentence. Both
//! challenge-response operations read the rule here, so neither can refuse one
//! response differently from the other.

use super::{
    DEVICE_PASSWORD_VERIFIER_CHALLENGE, DEVICE_SRP_AUTH_CHALLENGE, MFA_SETUP_CHALLENGE,
    PASSWORD_VERIFIER_CHALLENGE, SELECT_MFA_TYPE_CHALLENGE,
};

/// The message a `DEVICE_SRP_AUTH` response owes a sign-in that has not
/// authenticated the user yet.
///
/// Device authentication stands in for the user's second factor — "a remembered
/// device can sign in with device authentication instead of SMS and time-based
/// one-time password (TOTP) factors for multi-factor authentication (MFA)"
/// (`DeviceConfigurationType.ChallengeRequiredOnNewDevice` in this service's
/// model) — so the exchange it starts follows the FIRST factor: a sign-in still
/// waiting on another challenge has authenticated nobody for a device to stand
/// in for. The sentence states that the flow cannot be initiated and the step
/// that is missing, and names nothing the request carried.
pub const DEVICE_SRP_BEFORE_AUTHENTICATION_MESSAGE: &str =
    "Cannot initiate DEVICE_SRP_AUTH flow without first authenticating";

/// The message a `SELECT_MFA_TYPE` response owes a sign-in that is not waiting
/// on a choice between factors.
///
/// That challenge asks a user holding several activated factors which one to
/// present, and the response names it in its `ANSWER`
/// ([`ANSWER_RESPONSE`](super)), so a sign-in already waiting on ONE factor's
/// own challenge has no choice outstanding: the method the answer chooses is
/// not one this sign-in can be challenged over. The sentence states exactly
/// that, in Amazon Cognito's own spelling, and names neither the method chosen
/// nor the challenge the sign-in is waiting on.
pub const CHOSEN_MFA_METHOD_NOT_TRIGGERED_MESSAGE: &str =
    "The chosen MFA method cannnot be triggered.";

/// Why the `ChallengeName` a response names answers no challenge of the stored
/// session it presents ([`challenge_name_refusal`]).
///
/// Each variant is one challenge's own precondition on the sign-in: the
/// operation that asked maps it to a modelled error IT declares, carrying the
/// sentence that challenge words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChallengeNameRefusal {
    /// `MFA_SETUP` named by a response whose session is waiting on another
    /// challenge: that challenge is answered with the registration session a
    /// setup handed out ([`mfa_setup_session_presented`](super)), so a sign-in
    /// that is not waiting for a factor to be set up has no setup for this
    /// response to complete — the session is one this request may not answer
    /// with ([`SESSION_NOT_FOR_THIS_REQUEST_MESSAGE`](super)).
    SessionNotApplicable,
    /// `DEVICE_SRP_AUTH` named by a response whose sign-in has not authenticated
    /// the user yet, so there is no authenticated sign-in for the device to
    /// stand in for ([`DEVICE_SRP_BEFORE_AUTHENTICATION_MESSAGE`]).
    DeviceSrpBeforeAuthentication,
    /// `SELECT_MFA_TYPE` named where no choice between factors is outstanding
    /// ([`CHOSEN_MFA_METHOD_NOT_TRIGGERED_MESSAGE`]).
    ChosenFactorNotTriggerable,
    /// Every other challenge: the state the response carries — the session
    /// beside the challenge it claims to answer — is not the state the server
    /// holds ([`INVALID_CHALLENGE_STATE_MESSAGE`](super)).
    InvalidChallengeState,
}

impl ChallengeNameRefusal {
    /// Whether this refusal SPENDS the session it was given.
    ///
    /// A challenge whose own precondition the sign-in does not meet is a leg
    /// this sign-in cannot take, which ENDS the attempt the response arrived on:
    /// the answer was not a wrong value to correct, so the session carries no
    /// further response and a caller that wants to sign in starts a new sign-in.
    /// A response that merely carries the wrong authentication state leaves the
    /// session standing, so the caller can answer the challenge it really is
    /// waiting on.
    #[must_use]
    pub fn spends_the_session(self) -> bool {
        !matches!(self, Self::InvalidChallengeState)
    }
}

/// Whether the challenge `named` is one this service serves with its
/// continuation in the `SECRET_BLOCK` of its own `ChallengeParameters` instead
/// of in a `Session`, so a response answering it carries the continuation
/// itself and presents no session token.
///
/// `Session` is optional on both challenge-response operations (`SessionType`
/// in this service's model), and it is the challenge that was SERVED which
/// decides whether the answer needs one: the two legs that ask for a password
/// claim — the user's own secure-remote-password verifier and the remembered
/// device's — are served with `SRP_B`, `SALT` and `SECRET_BLOCK` alone, and the
/// response echoes that block in `PASSWORD_CLAIM_SECRET_BLOCK` and signs its
/// claim over it ("respond with `PASSWORD_CLAIM_SIGNATURE`,
/// `PASSWORD_CLAIM_SECRET_BLOCK`, and `TIMESTAMP`", `ChallengeResponses` in
/// this service's model). So the block names the exchange the claim answers,
/// and asking such a response for a session would ask for a value the challenge
/// never handed out. Every other challenge of this service is handed out with a
/// session, which is what its answer presents.
///
/// Both challenge-response operations read the rule here, so neither can demand
/// a session the other does not.
#[must_use]
pub fn challenge_continues_in_secret_block(named: &str) -> bool {
    named == PASSWORD_VERIFIER_CHALLENGE || named == DEVICE_PASSWORD_VERIFIER_CHALLENGE
}

/// Which refusal a response naming the challenge `named` earns, where the
/// stored session it presents is waiting on the challenge `outstanding`
/// instead.
///
/// A PURE classification of the two challenge names: it reads nothing stored
/// and moves nothing, so what the refusal spends is decided by the caller
/// ([`ChallengeNameRefusal::spends_the_session`]).
#[must_use]
pub fn challenge_name_refusal(named: &str, outstanding: &str) -> ChallengeNameRefusal {
    match named {
        MFA_SETUP_CHALLENGE => ChallengeNameRefusal::SessionNotApplicable,
        SELECT_MFA_TYPE_CHALLENGE => ChallengeNameRefusal::ChosenFactorNotTriggerable,
        // The device exchange is INITIATED by this challenge, and a sign-in
        // already waiting on the exchange's second leg has initiated it: that
        // response names a leg the exchange is past, which is the authentication
        // state no longer matching. Every other outstanding challenge is one the
        // sign-in owes BEFORE the device stands in for the user's factor, so
        // there is no authenticated sign-in for the exchange to run over.
        DEVICE_SRP_AUTH_CHALLENGE if outstanding != DEVICE_PASSWORD_VERIFIER_CHALLENGE => {
            ChallengeNameRefusal::DeviceSrpBeforeAuthentication
        }
        _ => ChallengeNameRefusal::InvalidChallengeState,
    }
}
