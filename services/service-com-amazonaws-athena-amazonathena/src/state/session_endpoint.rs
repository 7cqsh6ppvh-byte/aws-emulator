// SPDX-License-Identifier: CC0-1.0

//! The CONNECTION one session serves, and what `GetSessionEndpoint` answers about it.
//!
//! `GetSessionEndpoint` "Gets a connection endpoint and authentication token for a given
//! session Id", and its response carries `$EndpointUrl` ("The endpoint for connecting to the
//! session"), `$AuthToken` ("Authentication token for the connection") and
//! `$AuthTokenExpirationTime` ("Expiration time of the auth token"). So one grant in two
//! parts, composed here from the session's own record:
//!
//! * the ADDRESS of the connection endpoint that session serves ([`session_connection_url`]),
//!   presigned against this emulator's own signer so a caller that follows it reaches the
//!   emulator that answered rather than an address nothing serves — the route that serves it
//!   is `crate::service::session_connection`, which answers the session the connection is for
//!   ([`session_connection_at_address`]) — and valid for as long as the grant is;
//! * the AUTHENTICATOR of that connection
//!   ([`ComAmazonawsAthenaAmazonathenaState::session_connection_auth_token`]), a token of the
//!   connection grant's OWN kind — it resolves as a connection authenticator and as nothing
//!   else, so it is neither a notebook address's token
//!   ([`ComAmazonawsAthenaAmazonathenaState::notebook_auth_token`]) nor usable as one —
//!   together with the instant it stops working ([`session_connection_token_expiry`]).
//!
//! A client CONNECTS to what the call reports, and only a session whose resources are UP has
//! anything to connect to, which is the condition reported before any grant is composed: a
//! session still acquiring them, one shutting down and one whose resources are gone are
//! refused for their STATE, in the sentence Athena words for that class
//! ([`session_endpoint_unavailable`]) — the refusal a caller repairs by waiting or by starting
//! another session. Past that, whether a session has a connection to grant AT ALL follows the
//! engine LINE it was started on ([`session_line_grants_a_connection`]): only one of the two
//! lines this service publishes serves a connection, and a session of the other is refused as
//! a request this service will not act on.
//!
//! Nothing here writes: the token carries everything needed to resolve it and the address is
//! derived from the session the request named, so handing a grant out leaves the store exactly
//! as the next caller would have found it.

use std::time::{Duration, SystemTime};

use super::*;

/// The path segment, on this emulator, the connection endpoint of one session is addressed
/// on — the sibling of the segments that session's user interfaces are addressed on
/// ([`LIVE_UI_PATH`], [`PERSISTENCE_UI_PATH`]), because a connection to the engine behind a
/// session and an interface onto it are different things to open.
pub const SESSION_CONNECTION_PATH: &str = "connect";

/// How long one connection grant is good for: both the validity its address is signed for and
/// the lifetime of the token reported beside it, the two being one grant.
///
/// A CHOSEN bound — Athena publishes no validity for a session's connection endpoint — set to
/// the cadence this service's other grant over a session publishes for refreshing its token
/// ([`NOTEBOOK_AUTH_TOKEN_LIFETIME`]), so a client holding both refreshes them on one cadence.
pub const SESSION_CONNECTION_GRANT_VALIDITY: Duration = NOTEBOOK_AUTH_TOKEN_LIFETIME;

/// The kind of grant over a session a CONNECTION's authenticator is minted under; see
/// [`ComAmazonawsAthenaAmazonathenaState::minted_session_grant`].
const CONNECTION_GRANT_KIND: &str = "connectionauth";

/// The media type the connection endpoint's own answer is served as: the document
/// [`session_connection_at_address`] composes is JSON.
pub const SESSION_CONNECTION_MEDIA_TYPE: &str = "application/json";

/// The presigned address of the connection endpoint the session `session_id` serves, carrying
/// the grant's own authentication token.
///
/// Query-signed by this emulator's own signer for [`SESSION_CONNECTION_GRANT_VALIDITY`], the
/// way this service's other addresses are ([`session_dashboard_url`], [`notebook_url`]): a
/// caller that follows it reaches the emulator that answered — the route that serves it is
/// `crate::service::session_connection` — and the address carries the instant it was signed and
/// how long it stays valid, so it stops working rather than opening a connection for ever.
///
/// The token travels IN the address as well as beside it in the response, because the address
/// is signed over its own query: a client that appended the token afterwards would invalidate
/// that signature, so what a client follows is this address as it was handed out.
///
/// `None` when the request cannot be signed, which the answering call reports as its modelled
/// server error rather than an address that verifies nowhere.
#[must_use]
pub fn session_connection_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    session_id: &str,
    auth_token: &str,
) -> Option<String> {
    let path = session_connection_path(session_id);
    let request = ::smithy_server_runtime::SignedUrlRequest::new(
        ::http::Method::GET,
        ctx.identity().signing_name(),
        &path,
    )
    .query(AUTH_TOKEN_QUERY_FIELD, auth_token);
    match ctx
        .url_signer()
        .sign(request, SESSION_CONNECTION_GRANT_VALIDITY)
    {
        Ok(url) => Some(url.as_str().to_string()),
        Err(error) => {
            ::tracing::warn!(error = ?error, "a session connection URL could not be presigned");
            None
        }
    }
}

/// The path segment, on this emulator, the connection endpoint of one session is served at.
/// Decoded, as the signer takes it, and read back by the route that serves it
/// ([`session_in_connection_path`]).
fn session_connection_path(session_id: &str) -> String {
    format!("/{SESSIONS_PATH_PREFIX}/{session_id}/{SESSION_CONNECTION_PATH}/")
}

/// The session whose connection endpoint `segments` are the path of, or `None` when they are
/// the path of no connection endpoint of this service.
///
/// `segments` are the path's segments percent-DECODED, which is the view the signer built the
/// address from; the trailing segment the path ends with is empty.
#[must_use]
pub fn session_in_connection_path(segments: &[String]) -> Option<String> {
    match segments {
        [prefix, session_id, endpoint, tail @ ..]
            if prefix == SESSIONS_PATH_PREFIX
                && endpoint == SESSION_CONNECTION_PATH
                && !session_id.is_empty()
                && tail.iter().all(String::is_empty) =>
        {
            Some(session_id.clone())
        }
        _ => None,
    }
}

/// What the connection endpoint of one session answers a caller that followed its address, or
/// `None` where this emulator serves no connection there.
///
/// Every one of those is answered the same way, so a refusal tells a caller nothing about which
/// it was: an address carrying no connection token this store minted, one minted for ANOTHER
/// session or under another grant over this one, a session this account no longer holds, a
/// session whose resources are not up — which has nothing behind it to connect to — and a
/// session of the engine line whose sessions serve no connection
/// ([`session_line_grants_a_connection`]), exactly as the call that hands the grant out reports.
///
/// What is served is the session the connection is FOR, read out of the one registry every
/// session-addressed operation reads: its id, the workgroup it runs in, the state its resources
/// are in, the engine behind it and the notebook it was started in — so what a client reads at
/// the endpoint cannot disagree with what `GetSession` reports. Nothing is computed here: the
/// work a session runs is submitted through this API's own `StartCalculationExecution` and read
/// back through it.
pub fn session_connection_at_address<Eng: Send + Sync + 'static>(
    engine: &Eng,
    session_id: &str,
    token: &str,
    now: SystemTime,
) -> Option<String> {
    let state = super::service_state(engine)?;
    let store = state.lock();
    if store.session_connection_auth_token_session(token)? != session_id {
        return None;
    }
    let session = store.sessions.session(session_id)?;
    if !session.is_ready_at(now)
        || !session_line_grants_a_connection(session.engine_version.as_deref())
    {
        return None;
    }
    Some(
        ::serde_json::json!({
            "sessionId": session.id,
            "workGroup": session.work_group,
            "state": store.session_state_at(session, now),
            "engineVersion": session.engine_version,
            "notebookId": session.notebook_id,
        })
        .to_string(),
    )
}

/// When the authentication token of a connection grant issued at `now` expires, as
/// `GetSessionEndpointResponse$AuthTokenExpirationTime` reports it.
///
/// An INSTANT, as the member's `Timestamp` type and its own prose ("Expiration time of the
/// auth token") both state — unlike the LIFETIME in seconds the notebook grant's own member
/// carries ([`auth_token_expiration_time`]) — and the instant the address this grant hands out
/// stops verifying at, the two being one grant.
#[must_use]
pub fn session_connection_token_expiry(now: SystemTime) -> ::aws_smithy_types::DateTime {
    reported_time(
        now.checked_add(SESSION_CONNECTION_GRANT_VALIDITY)
            .unwrap_or(now),
    )
}

impl ComAmazonawsAthenaAmazonathenaState {
    /// A FRESH authenticator for a connection to the session `session_id`: a token of the
    /// connection grant's own kind, from the one minting of a grant over a session this
    /// service has ([`Self::minted_session_grant`]).
    ///
    /// Each issue mints another one, and nothing is written — see that minting.
    pub fn session_connection_auth_token(&self, session_id: &str) -> String {
        self.minted_session_grant(CONNECTION_GRANT_KIND, session_id)
    }

    /// The `SessionId` a CONNECTION authenticator was issued for, or `None` for any value this
    /// store did not mint as one: a notebook address's token included, so one grant's token
    /// cannot be presented as the other's.
    pub fn session_connection_auth_token_session(&self, token: &str) -> Option<String> {
        self.session_of_grant(CONNECTION_GRANT_KIND, token)
    }
}

/// Whether a session started on the engine version `engine_version` has a CONNECTION a caller
/// may be granted at all.
///
/// The connection endpoint is the APACHE SPARK line's own surface
/// ([`is_apache_spark_line`]): RECORDED behaviour on both lines this service publishes — a
/// session of that line whose resources are up is handed the grant, while a session of the line
/// Athena runs its notebooks and their calculations on ([`runs_calculations`]) has no connection
/// anybody is authorized to open, however long it has been up and whatever work is in flight on
/// it, and the request is refused as one this service will not act on
/// ([`session_not_authorized`]) rather than answered with an address real Athena never issues
/// for that line.
///
/// So the grant turns on TWO things, and in this order: the session's own readiness, which is
/// what the state refusal above is about ([`session_endpoint_unavailable`]), and then the line
/// it runs on — a session of either line that is not up yet is refused for its STATE, because
/// that is the condition a caller repairs by waiting.
///
/// Read off the engine version the session was STARTED on — the version its workgroup had
/// selected then, which is the same value the FORM of the session's own id was minted from
/// ([`new_session_id`]) — so the answer cannot drift with a later change to the workgroup, and
/// a session whose record names no version (one no Spark workgroup started) grants none.
#[must_use]
pub fn session_line_grants_a_connection(engine_version: Option<&str>) -> bool {
    is_apache_spark_line(engine_version)
}

/// The message a request for the connection endpoint of a session whose resources are not UP
/// is refused with.
///
/// RECORDED wording for that class, which carries the state the session is in as its one
/// variable part: fixed text "Can not generate Session endpoint URL for Session in " plus the
/// state and " state". A session that is not running has nothing to connect to, and that is
/// what Athena says about it — so this operation words the class itself rather than borrowing
/// the sentence the other grant over a session states ([`NOTEBOOK_SESSION_NOT_OPEN`]), which
/// is the recorded wording of THAT operation.
///
/// The state is named as Athena's own session lifecycle names it, which is not always the
/// `SessionState` the API reports ([`session_lifecycle_state`]).
pub fn session_endpoint_unavailable(state: &str) -> String {
    format!(
        "Can not generate Session endpoint URL for Session in {} state",
        session_lifecycle_state(state)
    )
}

/// The name Athena's session LIFECYCLE gives the state a session reporting the `SessionState`
/// `state` is in.
///
/// Only one differs from the API's own name, and the recording is what states it: the session
/// whose resources are still being acquired — "CREATING - The session is being started,
/// including acquiring resources" — is the session being PROVISIONED. Every other state is
/// named by the API's own word for it, which is the name the lifecycle and the API share.
fn session_lifecycle_state(state: &str) -> &str {
    if state == SESSION_STATE_CREATING {
        return "PROVISIONING";
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a session whose resources are not up is refused for the STATE it is in, named as
    /// Athena's own lifecycle names it — which is the API's own word for every state but the
    /// one whose resources are still being acquired.
    #[test]
    fn the_state_refusal_names_the_state_the_session_is_in() {
        // (case, the `SessionState` a read reports, the name the lifecycle gives it)
        let rows = [
            (
                "a session acquiring its resources",
                SESSION_STATE_CREATING,
                "PROVISIONING",
            ),
            (
                "a session shutting down",
                SESSION_STATE_TERMINATING,
                SESSION_STATE_TERMINATING,
            ),
            (
                "a session whose resources are gone",
                SESSION_STATE_TERMINATED,
                SESSION_STATE_TERMINATED,
            ),
            (
                "a session that is still being created",
                SESSION_STATE_CREATED,
                SESSION_STATE_CREATED,
            ),
        ];
        for (case, state, named) in rows {
            let stated = session_endpoint_unavailable(state);
            assert_eq!(
                stated,
                format!("Can not generate Session endpoint URL for Session in {named} state"),
                "case {case:?}: expected the class's own sentence naming {named:?}, got \
                 {stated:?}"
            );
        }
    }
}
