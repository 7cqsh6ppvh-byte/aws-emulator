// SPDX-License-Identifier: CC0-1.0

//! The sign-in SESSION: the record `GetSession` reports, `ListSessions` enumerates and
//! `BatchRevokeSessions` revokes.
//!
//! A session is what a Sign-In grant OPENS, and every token this service issues is bound to
//! one — `IntrospectOAuth2TokenWithIAMResponse$signinSession` is the claim that names it. So
//! the record is written exactly where a token is
//! ([`ComAmazonawsSigninSigninState::issue_token`]): a token that heads its own chain opens a
//! session, and one minted into an existing chain JOINS that chain's session, which is what
//! refreshes it. Nothing else creates one, so the session a token's claims name is a session
//! the readers of this module resolve.
//!
//! What a session is reported with is read off that record: its status, the identity that
//! owns it, the OAuth 2.0 client that opened it and the resource its tokens are bound to, the
//! instants it was issued at, expires at and was last refreshed at, and the Region it was
//! opened in.

use std::time::SystemTime;

use crate::ops::types::{GetSessionOutput, Session};

use super::{
    ambient_subject, epoch_seconds, random_uuid, signin_session_arn, ComAmazonawsSigninSigninState,
    NewToken,
};

/// `SessionStatus`' `ACTIVE` — "The session is active".
pub const SESSION_STATUS_ACTIVE: &str = "ACTIVE";

/// `SessionStatus`' `REVOKED` — "The session has been revoked".
pub const SESSION_STATUS_REVOKED: &str = "REVOKED";

/// `ClientType`'s `CLI` — "The AWS CLI".
///
/// The clients of the anonymous `/v1/token` endpoint ([`super::DEVTOOLS_CLIENT_IDS`]) are the
/// AWS Sign-In devtools CLI clients, so a session one of them opens is of this type; see
/// [`SigninSession::client_type`] for the clients that are of neither modelled type.
pub const CLIENT_TYPE_CLI: &str = "CLI";

/// The `principalArn` filter that names EVERY identity of an account: `PrincipalArnFilter`
/// admits `arn:aws:iam::{account-id}:*` and is documented "IAM identity ARN, or
/// arn:aws:iam::{account-id}:* for all identities in the account".
const ANY_IDENTITY_SUFFIX: &str = ":*";

/// The resource-type segment an IAM ROLE's ARN carries, which is what says a session's owner
/// is a role rather than a user (`Session$role`: "The IAM role for the session, when the
/// owner is a role").
const ROLE_ARN_SEGMENT: &str = ":role/";

/// The largest page `ListSessions` serves, and the page size it uses when the request names
/// no `maxResults`: `ListSessionsInput$maxResults` is modelled `@range(min: 1, max: 100)`.
pub const SESSION_PAGE_LIMIT: i32 = 100;

/// One sign-in session, as this emulator persists it.
#[derive(Debug, Clone)]
pub struct SigninSession {
    /// The session's own identifier: the last segment of [`Self::session_arn`], and the key
    /// the store holds it under — which is also what a `ListSessions` page resumes at.
    pub session_id: String,
    /// `arn:aws:signin:{region}:{account}:session/{session_id}`, the ARN every operation
    /// names a session by.
    pub session_arn: String,
    /// The IAM identity that owns the session.
    pub principal_arn: String,
    /// The account the owning identity belongs to. A session of another account is not the
    /// caller's to read or revoke.
    pub account_id: String,
    /// The OAuth 2.0 client that opened the session, when the grant that opened it has one.
    pub client_id: Option<String>,
    /// The resource the session's tokens are bound to.
    pub resource: Option<String>,
    /// The Region the session was opened in.
    pub issued_in_region: String,
    /// The user agent of the request that opened the session, or of the last one that
    /// refreshed it (`GetSessionOutput$userAgent`), when the request carried one.
    pub user_agent: Option<String>,
    /// The session this one originated from, for a session opened out of another. Nothing in
    /// this service's surface opens a session out of a session — a grant presents an
    /// IAM signature or an external token, never a session of this emulator — so it is
    /// written only by a store that holds such a chain.
    pub origin_session_arn: Option<String>,
    /// When the session was opened.
    pub issued_at: SystemTime,
    /// When the session expires: the latest expiry of the tokens bound to it, so a session
    /// outlives every token it issued and no live token is bound to an expired session.
    pub expires_at: SystemTime,
    /// When the session was last refreshed — the instant a token was last minted into it.
    pub last_used_at: Option<SystemTime>,
    /// Whether `BatchRevokeSessions` has revoked it. The record is KEPT and flagged rather
    /// than dropped, so a revoked session stays reportable until its lifetime runs out.
    pub revoked: bool,
}

impl SigninSession {
    /// The session's `status`: one of `SessionStatus`' two members, read off the record.
    pub fn status(&self) -> &'static str {
        if self.revoked {
            SESSION_STATUS_REVOKED
        } else {
            SESSION_STATUS_ACTIVE
        }
    }

    /// The `role` member: the owner's ARN when that owner is an IAM role, and nothing when it
    /// is a user, a federated user or the account root — `Session$role` is "The IAM role for
    /// the session, when the owner is a role", so the member is a function of which identity
    /// class the owner's ARN names.
    pub fn role(&self) -> Option<String> {
        self.principal_arn
            .contains(ROLE_ARN_SEGMENT)
            .then(|| self.principal_arn.clone())
    }

    /// The `clientType` member: which kind of OAuth client opened the session.
    ///
    /// `ClientType` declares `CLI` ("The AWS CLI") and `MCP` ("An MCP server"), and the
    /// client is what the member describes — not the resource its tokens are scoped to. The
    /// clients of the anonymous `/v1/token` endpoint are the AWS Sign-In devtools CLI clients
    /// ([`super::DEVTOOLS_CLIENT_IDS`]), so those sessions are `CLI`; every other grant this
    /// service serves authenticates a client that is neither — an IAM principal's signature,
    /// or a token an external issuer minted — so the member is reported for none of them, the
    /// model making it optional.
    pub fn client_type(&self) -> Option<&'static str> {
        let client_id = self.client_id.as_deref()?;
        super::is_known_oauth_client(client_id).then_some(CLIENT_TYPE_CLI)
    }

    /// Whether the session's lifetime has run out at `now`.
    pub fn is_expired(&self, now: SystemTime) -> bool {
        now >= self.expires_at
    }

    /// Whether the session belongs to the identity a request names in `principalArn`, or to
    /// the CALLER when the request names none.
    ///
    /// `PrincipalArnFilter` admits one identity's ARN or `arn:aws:iam::{account-id}:*`, "for
    /// all identities in the account": the wildcard form matches every session of the account
    /// it names, and any other value matches the sessions of exactly that identity. A session
    /// of another identity or another account belongs to neither, which is what makes it
    /// invisible to this caller rather than merely filtered out.
    pub fn is_owned_by(&self, requested: Option<&str>) -> bool {
        let Some(requested) = requested else {
            return self.principal_arn == ambient_subject();
        };
        match wildcard_account(requested) {
            Some(account) => self.account_id == account,
            None => self.principal_arn == requested,
        }
    }

    /// The `Session` summary `ListSessions` reports.
    pub fn to_summary(&self) -> Session {
        Session {
            session_arn: self.session_arn.clone(),
            principal_arn: self.principal_arn.clone(),
            role: self.role(),
            status: Some(self.status().to_string()),
            issued_at: epoch_seconds(self.issued_at),
            expires_at: epoch_seconds(self.expires_at),
            client_id: self.client_id.clone(),
            client_type: self.client_type().map(str::to_string),
            resource: self.resource.clone(),
        }
    }

    /// The details `GetSession` reports: the summary's members plus the four only the single
    /// read declares.
    pub fn to_details(&self) -> GetSessionOutput {
        GetSessionOutput {
            session_arn: self.session_arn.clone(),
            principal_arn: self.principal_arn.clone(),
            role: self.role(),
            status: Some(self.status().to_string()),
            client_id: self.client_id.clone(),
            client_type: self.client_type().map(str::to_string),
            resource: self.resource.clone(),
            issued_at: epoch_seconds(self.issued_at),
            expires_at: epoch_seconds(self.expires_at),
            last_used_at: self.last_used_at.map(epoch_seconds),
            issued_in_region: Some(self.issued_in_region.clone()),
            origin_session_arn: self.origin_session_arn.clone(),
            user_agent: self.user_agent.clone(),
        }
    }
}

/// The account a `principalArn` filter names when it is the account-wide form
/// `arn:aws:iam::{account-id}:*`, or `None` for a filter naming one identity.
fn wildcard_account(requested: &str) -> Option<&str> {
    requested
        .strip_suffix(ANY_IDENTITY_SUFFIX)?
        .rsplit(':')
        .next()
}

/// Which sessions a `ListSessions` request asks for, beside the identity that owns them:
/// every filter the model declares, "combined with a logical AND" as that operation states.
#[derive(Debug, Clone, Default)]
pub struct SessionQuery {
    /// `status`: returns only sessions with this status.
    pub status: Option<String>,
    /// `clientId`: returns only sessions created by this OAuth client.
    pub client_id: Option<String>,
    /// `issuedAfter`: returns only sessions created AT OR AFTER this time, in Unix epoch
    /// seconds.
    pub issued_after: Option<i64>,
    /// `issuedBefore`: returns only sessions created BEFORE this time, in Unix epoch seconds.
    pub issued_before: Option<i64>,
}

impl SessionQuery {
    /// Whether `session` passes every filter the request carries. A filter the request omits
    /// restricts nothing.
    pub fn admits(&self, session: &SigninSession) -> bool {
        if self
            .status
            .as_deref()
            .is_some_and(|status| status != session.status())
        {
            return false;
        }
        if self
            .client_id
            .as_deref()
            .is_some_and(|client_id| session.client_id.as_deref() != Some(client_id))
        {
            return false;
        }
        let issued_at = epoch_seconds(session.issued_at);
        if self.issued_after.is_some_and(|after| issued_at < after) {
            return false;
        }
        if self.issued_before.is_some_and(|before| issued_at >= before) {
            return false;
        }
        true
    }
}

/// Whether `token` is a `ListSessions` pagination token this service could have issued: the
/// session id a page resumes at, in the canonical form this emulator mints one in.
///
/// `NextToken` is modelled `^[-a-zA-Z0-9+=/_]*$`, far wider than the ids this service mints,
/// so this is what separates a token the caller got from a page of this operation from one it
/// invented. The id of a session that has expired or been purged meanwhile stays issuable,
/// which is what lets a page still be served after the session its token named is gone.
pub fn is_session_page_token(token: &str) -> bool {
    ::emulator_telemetry::SessionId::new(token).is_ok_and(|parsed| parsed.as_str() == token)
}

/// The id the ARN `session_arn` names a session by: the last segment of
/// `arn:aws:signin:{region}:{account}:session/{session_id}`, which is the key the store
/// holds the record under — so an ARN resolves to a record without scanning the store. A
/// value carrying no such segment names no session.
fn session_id_in(session_arn: &str) -> Option<&str> {
    let (_, session_id) = session_arn.rsplit_once('/')?;
    (!session_id.is_empty()).then_some(session_id)
}

impl ComAmazonawsSigninSigninState {
    /// The session `session_arn` names at `now`, whether it is active or revoked.
    ///
    /// A session past its own expiry is NOT one: the sign-in it stands for is over, so no
    /// reader reports it — the record itself is reclaimed by the next mint
    /// ([`ComAmazonawsSigninSigninState::purge_expired_sessions`]), never by a read.
    pub fn session(&self, session_arn: &str, now: SystemTime) -> Option<&SigninSession> {
        let session = self.sessions.get(session_id_in(session_arn)?)?;
        // The whole ARN still has to agree: the id is only where the record is held, and a
        // session answers for the one ARN it was opened under.
        (session.session_arn == session_arn && !session.is_expired(now)).then_some(session)
    }

    /// One page of the sessions owned by `requested` that `query` admits, in session-id
    /// order, resuming at `next_token`: the summaries and the token of the page after it.
    ///
    /// The order is the store's own total order over session ids, which is what a pagination
    /// token indexes into: a page resumes at the first id AT OR AFTER the token, so a page is
    /// still served when the session the token named is gone.
    pub fn sessions_page(
        &self,
        requested: Option<&str>,
        query: &SessionQuery,
        next_token: Option<&str>,
        page_size: usize,
        now: SystemTime,
    ) -> (Vec<Session>, Option<String>) {
        let mut items = Vec::with_capacity(page_size.min(self.sessions.len()));
        let mut after = None;
        for (session_id, session) in &self.sessions {
            if next_token.is_some_and(|token| session_id.as_str() < token) {
                continue;
            }
            // An expired session is over, so it is no more listed than it is readable.
            if session.is_expired(now) || !session.is_owned_by(requested) || !query.admits(session)
            {
                continue;
            }
            if items.len() == page_size {
                after = Some(session_id.clone());
                break;
            }
            items.push(session.to_summary());
        }
        (items, after)
    }

    /// Revoke the session `session_arn` names, for a request that names `requested` as the
    /// identity that owns it, and answer whether it is a session this caller has.
    ///
    /// Revoking a session revokes the tokens bound to it: the session can no longer be
    /// refreshed, and a token minted in it is no longer one introspection reports as active.
    /// Revoking a session that is ALREADY revoked succeeds and changes nothing, which is what
    /// `BatchRevokeSessions` documents.
    pub fn revoke_session(
        &mut self,
        session_arn: &str,
        requested: Option<&str>,
        now: SystemTime,
    ) -> bool {
        let found = session_id_in(session_arn)
            .and_then(|session_id| self.sessions.get_mut(session_id))
            .filter(|session| {
                session.session_arn == session_arn
                    && !session.is_expired(now)
                    && session.is_owned_by(requested)
            });
        let Some(session) = found else {
            return false;
        };
        session.revoked = true;
        for token in self.oauth_tokens.values_mut() {
            if token.session_arn == session_arn {
                token.revoked = true;
            }
        }
        true
    }

    /// Reclaims every session past its own lifetime.
    ///
    /// A session expires no sooner than the last token bound to it
    /// ([`SigninSession::expires_at`]), so an expired session holds no live token and
    /// dropping it orphans nothing. This is what bounds the session store: it grows by at
    /// most one record per token minted, and the tokens themselves are bounded by
    /// [`super::OAUTH_TOKEN_QUOTA`].
    pub fn purge_expired_sessions(&mut self, now: SystemTime) {
        self.sessions.retain(|_, session| !session.is_expired(now));
    }

    /// Open a session for a token that heads its own chain, and answer its ARN.
    ///
    /// The owner is the identity this emulator attributes the request to
    /// ([`ambient_subject`]), and the session lasts as long as the token being minted in it.
    pub(crate) fn open_session(
        &mut self,
        new: &NewToken,
        expires_at: SystemTime,
        now: SystemTime,
    ) -> String {
        let session_id = random_uuid();
        let session_arn = signin_session_arn(&new.region, &session_id);
        let session = SigninSession {
            session_id: session_id.clone(),
            session_arn: session_arn.clone(),
            principal_arn: ambient_subject(),
            account_id: ::engine::emulator_account_id().to_string(),
            client_id: new.client_id.clone(),
            resource: Some(new.resource.clone()),
            issued_in_region: new.region.clone(),
            user_agent: new.user_agent.clone(),
            origin_session_arn: None,
            issued_at: now,
            expires_at,
            // Opened, not yet refreshed: `lastUsedAt` is "The time the session was last
            // refreshed", which has not happened to a session being opened.
            last_used_at: None,
            revoked: false,
        };
        self.sessions.insert(session_id, session);
        session_arn
    }

    /// Record that a token was minted into the session `session_arn` names: the session was
    /// refreshed at `now`, it lasts at least as long as that token, and the user agent of the
    /// request that refreshed it is the one it reports.
    ///
    /// A REVOKED session is left alone — it "can no longer be refreshed"
    /// (`BatchRevokeSessions`) — and so is an ARN this store holds no session for, which is
    /// what a token seeded straight into the store can name.
    pub(crate) fn join_session(
        &mut self,
        session_arn: &str,
        expires_at: SystemTime,
        now: SystemTime,
        user_agent: Option<String>,
    ) {
        let found = session_id_in(session_arn)
            .and_then(|session_id| self.sessions.get_mut(session_id))
            .filter(|session| session.session_arn == session_arn && !session.revoked);
        let Some(session) = found else {
            return;
        };
        session.last_used_at = Some(now);
        session.expires_at = session.expires_at.max(expires_at);
        if user_agent.is_some() {
            session.user_agent = user_agent;
        }
    }
}
