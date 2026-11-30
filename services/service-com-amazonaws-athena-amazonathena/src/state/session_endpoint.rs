// SPDX-License-Identifier: CC0-1.0

//! What `GetSessionEndpoint` answers about one session, and why it hands out no connection.
//!
//! `GetSessionEndpoint` "Gets a connection endpoint and authentication token for a given
//! session Id", and its response carries `$EndpointUrl`, `$AuthToken` and
//! `$AuthTokenExpirationTime`. Athena does not vend that grant to a caller of this API,
//! though: the live interface of a Spark session is reached through the service's own notebook
//! flow, and a request made with a caller's own credentials is refused — RECORDED behaviour,
//! consistently over repeated attempts on a session that is IDLE and running work, so it is
//! not a readiness race. The refusal is the one sentence this service states about a
//! session-addressed request it will not act on
//! ([`session_not_authorized`]), so nothing is minted here and no address is composed.
//!
//! What this module states is the condition reported BEFORE that one: a client connects to a
//! session whose resources are UP, so a session still acquiring them, one shutting down and
//! one whose resources are gone are refused for their STATE, in the sentence Athena words for
//! that class ([`session_endpoint_unavailable`]) — the refusal a caller repairs by waiting or
//! by starting another session rather than by holding different credentials.

use super::*;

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
