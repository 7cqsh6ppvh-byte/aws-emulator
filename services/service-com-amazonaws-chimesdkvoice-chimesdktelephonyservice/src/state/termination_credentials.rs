// SPDX-License-Identifier: CC0-1.0

//! A Voice Connector's TERMINATION CREDENTIALS: the SIP credential set
//! `PutVoiceConnectorTerminationCredentials` writes,
//! `ListVoiceConnectorTerminationCredentials` reports the user names of, and
//! `DeleteVoiceConnectorTerminationCredentials` removes entries from.
//!
//! The credentials are a SUB-RESOURCE of a Voice Connector ("The SIP credentials used to
//! authenticate requests to an Amazon Chime SDK Voice Connector",
//! `smithy_query(query="shape", shape="Credential")`), reached under that connector's own
//! path (`/voice-connectors/{VoiceConnectorId}/termination/credentials`). They are therefore
//! held ON the connector's record ([`super::VoiceConnectorRecord::termination_credentials`])
//! rather than in a second map keyed by connector id, for the same reason the termination
//! settings beside them are ([`super::TerminationRecord`]): a map beside the connectors would
//! outlive the connector a delete removes, and a later connector minted under a recycled id
//! would inherit credentials nobody wrote for it.
//!
//! A credential is identified by its USER NAME — the only member the API ever reports back
//! (`ListVoiceConnectorTerminationCredentials` answers `Usernames`, and a delete names the
//! user names it removes) — so the set below holds at most one credential per user name, in
//! the order the write that stored them gave. The password is held beside it because it is
//! half of the credential, and no operation of this model reports it: both members are
//! `@sensitive`.

use std::collections::{HashMap, HashSet};

use crate::ops::types::{Credential, NotFoundException};

/// `NotFoundException`'s payload for a READ of a connector's termination credentials whose
/// connector id names no stored connector.
///
/// A not-found refusal of this service is worded for the RESOURCE PATH the request addressed
/// rather than for the service as a whole, so this path has its own sentence — it names the
/// connector it could not resolve and carries the id UNQUOTED, which is neither the top-level
/// connector read's sentence ([`super::voice_connector_not_found`]) nor the termination
/// settings read's ([`super::voice_connector_termination_not_found`]). The fixed text below is
/// the one recorded for this path in the `chime-sdk-voice-voice-connector-not-found-and-list`
/// and `chime-sdk-voice-voice-connector-not-found-errors` traces of the
/// `simparity-wire-aws-v1` corpus; the only variable part is the id the request's URI label
/// carried.
pub fn voice_connector_termination_credentials_not_found(
    voice_connector_id: &str,
) -> NotFoundException {
    super::not_found(format!("Could not find VoiceConnector for {voice_connector_id}"))
}

/// One persisted SIP credential: the user name that identifies it, and the password that
/// authenticates with it.
///
/// From the model: `Credential$Username` is "The RFC2617 compliant user name associated with
/// the SIP credentials, in US-ASCII format" and `Credential$Password` "The RFC2617 compliant
/// password associated with the SIP credentials, in US-ASCII format"
/// (`smithy_query(query="shape", shape="Credential")`). The user name is non-optional here
/// because it is what a stored credential is keyed and reported by; the password stays
/// optional because a request may name a user name without one.
#[derive(Clone, Default)]
pub struct TerminationCredentialRecord {
    pub username: String,
    pub password: Option<String>,
}

/// A stored credential renders as the user name it is keyed by and never as the password it
/// holds, so no formatting of this service's state — a log line, a trace field, a panic
/// message — can put a password anywhere. The user name is the half the API itself reports
/// (`ListVoiceConnectorTerminationCredentials` answers `Usernames`); the password is reported
/// by nothing.
impl ::std::fmt::Debug for TerminationCredentialRecord {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("TerminationCredentialRecord")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

/// One Voice Connector's whole SIP credential set.
///
/// Ordered as the write that stored it gave the credentials, so the user names a read reports
/// are reported in one stable order rather than a hash order that changes between reads.
#[derive(Debug, Clone, Default)]
pub struct TerminationCredentialSet {
    entries: Vec<TerminationCredentialRecord>,
}

impl TerminationCredentialSet {
    /// The set a `PutVoiceConnectorTerminationCredentials` request asks for.
    ///
    /// The write REPLACES the connector's whole credential set — the operation carries one
    /// `Credentials` list and no per-credential patch — so the stored set is exactly what THIS
    /// request named: a request naming no credentials at all leaves the connector with none.
    ///
    /// Two rules follow from a credential being identified by its user name: a request naming
    /// the same user name twice stores the LAST credential given for it (one user name, one
    /// credential), and an entry naming no user name at all — which the model admits, since
    /// `Credential$Username` carries no `@required` — identifies no credential and so stores
    /// nothing. Every user name the member's shape admits is stored as given: `SensitiveString`
    /// declares no `@length` and no `@pattern`
    /// (`smithy_query(query="shape", shape="SensitiveString")`).
    ///
    /// One pass over the request, with the user names already taken held in a hash index, so a
    /// write costs time proportional to the credentials the request carries rather than to
    /// their square: no cost here is the product of two things the request chose. How many
    /// credentials it can carry at all is bounded before this runs, by the request body the
    /// core accepts: a body past that ceiling is answered 413 by the transport and reaches no
    /// handler. The set a write stores REPLACES the one before it, so a connector holds one
    /// request's credentials and not the sum of every request's.
    #[must_use]
    pub fn from_shapes(requested: &[Credential]) -> Self {
        let mut entries: Vec<TerminationCredentialRecord> = Vec::new();
        let mut stored_at: HashMap<&str, usize> = HashMap::new();
        for credential in requested {
            let Some(username) = credential.username.as_deref() else {
                continue;
            };
            let stored = TerminationCredentialRecord {
                username: username.to_string(),
                password: credential.password.clone(),
            };
            match stored_at.get(username).and_then(|at| entries.get_mut(*at)) {
                Some(existing) => *existing = stored,
                None => {
                    stored_at.insert(username, entries.len());
                    entries.push(stored);
                }
            }
        }
        Self { entries }
    }

    /// The user names of the stored credentials, in the order the write gave them — what
    /// `ListVoiceConnectorTerminationCredentials` reports.
    #[must_use]
    pub fn usernames(&self) -> Vec<String> {
        self.entries
            .iter()
            .map(|entry| entry.username.clone())
            .collect()
    }

    /// Remove the credentials the named user names identify, leaving every other credential of
    /// the set where it is — what `DeleteVoiceConnectorTerminationCredentials` does.
    ///
    /// A user name the set does not hold removes nothing: the delete names the credentials it
    /// wants gone, and a set that already holds none of them is already in the asked-for state.
    ///
    /// The user names are taken as a set the caller built from its request before locking the
    /// store, so each stored credential is judged by one hash lookup and this costs time
    /// proportional to the credentials held plus the user names named, never their product.
    pub fn forget(&mut self, usernames: &HashSet<String>) {
        self.entries
            .retain(|entry| !usernames.contains(&entry.username));
    }

    /// The password stored for one user name, or `None` when the set holds no credential for
    /// it. No operation of this model reports a password; this is what lets the service's own
    /// tests see that a write stored the whole credential rather than its user name alone.
    #[must_use]
    pub fn password_of(&self, username: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|entry| entry.username == username)
            .and_then(|entry| entry.password.as_deref())
    }
}
