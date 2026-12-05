// SPDX-License-Identifier: CC0-1.0

//! Which call of this service handed a stored challenge session out, and which
//! sessions an operation that takes one resolves.
//!
//! A `Session` is not one interchangeable credential: the model says, per
//! operation, which call the session it takes comes from — "the session ID from
//! an `AssociateSoftwareToken` request" (`VerifySoftwareToken.Session`) against
//! "the session ID from a successful sign-in"
//! (`AssociateSoftwareToken.Session`) — so a stored session records the call
//! that issued it ([`SessionIssuer`]) and each operation resolves only the
//! sessions its own member names
//! ([`super::ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::software_token_caller`]).
//! A live session of a DIFFERENT exchange maintains state this call is not part
//! of, so it names no session of this request.

use super::{AuthSession, SessionLookup, SystemTime, VerificationCode};

/// Which call issued a stored session
/// ([`super::AuthSession::issued_by`]).
///
/// Every session in one exchange descends from the sign-in that started it:
/// the sign-in hands the first one out, and each call of a setup the sign-in is
/// waiting on hands the next one out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionIssuer {
    /// A sign-in, or a response to one of the challenges it is waiting on
    /// (`InitiateAuth`, `AdminInitiateAuth`, `RespondToAuthChallenge`,
    /// `AdminRespondToAuthChallenge`): the session that "maintains the state of
    /// authentication requests and challenge responses" (this service's model).
    SignIn,
    /// `AssociateSoftwareToken`: the session a started software-token setup
    /// hands out, which is the one "from an `AssociateSoftwareToken` request"
    /// that a verification of that setup takes
    /// (`VerifySoftwareToken.Session`).
    SoftwareTokenAssociation,
    /// `VerifySoftwareToken`: the session a completed software-token setup hands
    /// out, which "satisfies an `MFA_SETUP` challenge" and is supplied "in your
    /// challenge response" (`VerifySoftwareToken`'s output in this service's
    /// model) rather than to another verification.
    SoftwareTokenVerification,
    /// `SignUp`: the session a registration hands out, which is the one "from a
    /// `SignUp` API request" that a confirmation of that registration takes
    /// (`ConfirmSignUp.Session`). It descends from no sign-in: the exchange it
    /// carries is the registration's own confirmation, and only once that
    /// confirmation has been answered on it is the session one "you can use to
    /// immediately sign in the confirmed user" (`ConfirmSignUp`'s output, both in
    /// this service's model).
    SignUp,
}

/// The stage a session [`SessionIssuer::SignUp`] handed out is waiting on: the
/// registration's own confirmation.
///
/// A session of a SIGN-IN waits on one of the challenges that sign-in serves, which
/// is what a challenge response names and answers; this one waits on `ConfirmSignUp`
/// instead, so the stage is named rather than borrowed from `ChallengeNameType` —
/// no challenge response can name it, because the enumerated type declares no such
/// value.
pub const SIGN_UP_CONFIRMATION_STAGE: &str = "ConfirmSignUp";

/// The stage such a session moves to once the confirmation HAS been answered on it:
/// from then on it is the session an immediate sign-in of the confirmed user
/// continues on (`ConfirmSignUp`'s output, `InitiateAuth.Session`).
pub const SIGN_UP_CONFIRMED_STAGE: &str = "ConfirmSignUpAnswered";

/// The sessions a call whose `Session` is "the session ID from a successful
/// sign-in" (`AssociateSoftwareToken.Session` in this service's model)
/// resolves: every session of that sign-in's exchange, since each one is handed
/// out by a call of the sign-in the first one started and identifies the same
/// user.
pub const SESSIONS_OF_A_SIGN_IN: &[SessionIssuer] = &[
    SessionIssuer::SignIn,
    SessionIssuer::SoftwareTokenAssociation,
    SessionIssuer::SoftwareTokenVerification,
];

/// The sessions a call whose `Session` is "the session ID from an
/// `AssociateSoftwareToken` request" (`VerifySoftwareToken.Session` in this
/// service's model) resolves: only the session an association handed out, which
/// is what carries the private key the presented code is checked against.
pub const SESSIONS_OF_AN_ASSOCIATION: &[SessionIssuer] =
    &[SessionIssuer::SoftwareTokenAssociation];

/// Why the `Session` a challenge response presents answers no challenge of THIS
/// request
/// ([`super::ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::challenge_session`]).
///
/// The two facts a caller is told apart here are a value this service never
/// issued at all and a session it DID issue that this request may not answer
/// with: the first says nothing resolves the value, the second says the session
/// cannot be used by the client and user the request presents. The remaining two
/// are states of a session this request may answer with — one its own earlier
/// response already answered, and one whose validity window has closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChallengeSessionRefusal {
    /// This service never issued the presented value, so it resolves no
    /// challenge at all.
    NeverIssued,
    /// It was issued for another app client — of this pool or of another — or
    /// for another user than the response names, so the session is bound to a
    /// sign-in this request is not part of.
    BoundElsewhere,
    /// It was issued for a user that may no longer sign in at all — one the pool
    /// has deactivated, and one it no longer holds at all — so the challenge it
    /// maintains the state of is answerable by nobody.
    UserCannotSignIn,
    /// The sign-in the session maintained the state of is already over: it was
    /// completed on this session, or continued on a session of its own.
    AlreadyAnswered,
    /// The session's validity window has closed.
    Expired,
}

impl super::ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState {
    /// Resolve the `Session` a challenge response for the app client `client_id`
    /// of the pool `user_pool_id` presents, as of `now`.
    ///
    /// The ONE rule both challenge-response operations resolve a session by, so
    /// neither can word a refusal the other does not. Its steps are the
    /// session's BINDING before the session's state: the value has to resolve to
    /// a stored session at all ([`ChallengeSessionRefusal::NeverIssued`]), that
    /// session has to have been issued for the app client the request names
    /// ([`resolve_challenge_session`]) and for a user that may still sign in
    /// ([`ChallengeSessionRefusal::UserCannotSignIn`]) — a deactivated user's
    /// outstanding challenge is answerable by nobody, and so is the challenge of
    /// a user the pool no longer holds, each told so without anything about the
    /// user — and only then do the session's own states decide.
    ///
    /// A REPORTING resolution: it moves nothing but the expiry sweep every read
    /// of the session store owes ([`Self::session`]), so no refusal spends the
    /// session it resolved.
    pub fn challenge_session(
        &mut self,
        token: &str,
        user_pool_id: &str,
        client_id: &str,
        now: SystemTime,
    ) -> Result<AuthSession, ChallengeSessionRefusal> {
        let session = resolve_challenge_session(self.session(token, now), user_pool_id, client_id)?;
        let signs_in = self
            .pool(user_pool_id)
            .and_then(|pool| pool.user(&session.username))
            .is_some_and(|user| user.enabled);
        if !signs_in {
            return Err(ChallengeSessionRefusal::UserCannotSignIn);
        }
        Ok(session)
    }

    /// Resolve the `Session` a confirmation of a registration presents: "the
    /// optional session ID from a `SignUp` API request" (`ConfirmSignUp.Session` in
    /// this service's model), for the app client `client_id` of the pool
    /// `user_pool_id` and the user `username`, as of `now`.
    ///
    /// Answers the session only where the presented value resolves to one THIS
    /// registration's `SignUp` handed out ([`SessionIssuer::SignUp`]) and is still
    /// outstanding inside its validity window: the member is OPTIONAL and carries
    /// the option of an immediate sign-in rather than the confirmation itself —
    /// which is decided by the code the request presents — so a value naming no such
    /// session offers that option and nothing else.
    ///
    /// A REPORTING resolution, like every other read of the session store: it moves
    /// nothing but the expiry sweep that store owes at this instant
    /// ([`Self::session`]).
    pub fn sign_up_session(
        &mut self,
        token: &str,
        user_pool_id: &str,
        client_id: &str,
        username: &str,
        now: SystemTime,
    ) -> Option<AuthSession> {
        let session = match self.session(token, now) {
            SessionLookup::Found(session) => session,
            SessionLookup::Expired(_) | SessionLookup::Spent(_) | SessionLookup::Unknown => {
                return None
            }
        };
        let of_this_registration = session.issued_by == SessionIssuer::SignUp
            && session.user_pool_id == user_pool_id
            && session.client_id == client_id
            && session.username == username;
        of_this_registration.then_some(session)
    }

    /// Advance the stored session `token` to the challenge `challenge_name` that
    /// follows the one it was just answered on — answered with `code` where that
    /// challenge DELIVERS one — and report the session as it now stands, or
    /// `None` when this service holds no session for the value.
    ///
    /// A sign-in that owes several challenges in a row is ONE exchange: the
    /// response that answers an intermediate leg and serves the next challenge
    /// WITHOUT handing out a session of its own leaves the sign-in waiting on the
    /// value it already minted, so the stored session keeps its token and its
    /// validity window and only the challenge it is waiting on moves. It stays
    /// OUTSTANDING: the one-use refusal
    /// ([`super::SESSION_ALREADY_USED_MESSAGE`]) is due to a session a sign-in
    /// has already been completed on, which is what [`Self::end_session`] marks,
    /// so a leg that leaves the next challenge answerable does not spend it.
    pub fn continue_session(
        &mut self,
        token: &str,
        challenge_name: &str,
        code: Option<VerificationCode>,
    ) -> Option<AuthSession> {
        // A session whose sign-in is already over advances to nothing: the
        // callers resolve the session before answering on it
        // ([`Self::challenge_session`]), and the invariant stays here so the one
        // place that owns advancement cannot revive a spent record.
        let stored = self
            .auth_sessions
            .get_mut(token)
            .filter(|stored| !stored.spent)?;
        stored.challenge_name = challenge_name.to_string();
        stored.code = code;
        Some(stored.clone())
    }
}

/// Resolve the `Session` a challenge response for the app client `client_id` of
/// the pool `user_pool_id` presents, as `lookup` found it.
///
/// A challenge session is issued FOR one app client of one pool and one user, so
/// resolving it has two steps that owe different refusals. A value this service
/// never issued resolves no challenge at all
/// ([`ChallengeSessionRefusal::NeverIssued`]); a session it DID issue that
/// belongs to another app client — of this pool or of another one — is bound to
/// a sign-in this request is not part of, whatever state that session is in
/// ([`ChallengeSessionRefusal::BoundElsewhere`]) — the refusal a response naming
/// another user than the session was started for earns too, and the one every
/// operation of the software-token flow gives a session another exchange handed
/// out. Only once the session is this request's do its own states decide: one an
/// earlier response answered, and one past its validity window.
///
/// A PURE classification: it moves nothing, so no refusal spends the session it
/// resolved.
pub fn resolve_challenge_session(
    lookup: SessionLookup,
    user_pool_id: &str,
    client_id: &str,
) -> Result<AuthSession, ChallengeSessionRefusal> {
    let (session, state) = match lookup {
        SessionLookup::Found(session) => (session, None),
        SessionLookup::Expired(session) => (session, Some(ChallengeSessionRefusal::Expired)),
        SessionLookup::Spent(session) => (session, Some(ChallengeSessionRefusal::AlreadyAnswered)),
        SessionLookup::Unknown => return Err(ChallengeSessionRefusal::NeverIssued),
    };
    // The session was issued for ONE app client of ONE pool: presented under
    // any other it maintains the state of a sign-in this request is not part
    // of, whether that app client belongs to the pool the request names or to
    // another one.
    if session.user_pool_id != user_pool_id || session.client_id != client_id {
        return Err(ChallengeSessionRefusal::BoundElsewhere);
    }
    match state {
        Some(refusal) => Err(refusal),
        None => Ok(session),
    }
}
