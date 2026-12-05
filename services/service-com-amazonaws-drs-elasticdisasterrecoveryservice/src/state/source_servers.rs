// SPDX-License-Identifier: CC0-1.0

//! The Source Server resource as the operations that NAME one resolve it: a source
//! server is named by its ARN (`SourceServerARN`, the resource part
//! `source-server/{sourceServerID}`), and the store is keyed by the id that ARN
//! carries, so the reading that turns a named server into the stored server it
//! addresses lives here, once.
//!
//! A source server is addressed by its ARN IN FULL — the stored server's own ARN has
//! to equal the one the request named — so a stored server's id under another
//! partition, Region or account addresses nothing here. That is the same reading every
//! other resource of this service is addressed by (`crate::state::recovery_plans`,
//! `crate::state::tags`), and it is why the refusal below says the servers it names
//! were not found OR not accessible: a server of another account is one this request
//! cannot reach, not one that does not exist.
//!
//! The refusal is built here too ([`not_found_message`]), so every operation that
//! names source servers reports the same text for the same class of failure.

use super::tags::TaggedResource;
use super::{ComAmazonawsDrsElasticdisasterrecoveryserviceState, SourceServerRecord};

/// The `sourceServerID` `server_arn` names, or `None` for a value that names no source
/// server of this service.
///
/// The ARN is read through the one parse of this service's resource ARNs
/// ([`TaggedResource::in_arn`]), so a source-server ARN is spelled out in one place.
pub fn id_from_arn(server_arn: &str) -> Option<&str> {
    match TaggedResource::in_arn(server_arn) {
        Some(TaggedResource::SourceServer(id)) => Some(id),
        _ => None,
    }
}

/// The fixed text of the refusal a request naming source servers this account does not
/// hold is answered with, followed by the ids it could not resolve.
///
/// The text itself names nothing of the request: what the caller has to act on is WHICH
/// servers could not be resolved, which [`not_found_message`] appends.
pub const NOT_FOUND_MESSAGE_PREFIX: &str = "Source servers not found or not accessible: ";

/// How that message separates the ids it reports.
const ID_SEPARATOR: &str = ", ";

/// The whole message for a request naming the source servers `unresolved_ids`, none of
/// which this account holds: [`NOT_FOUND_MESSAGE_PREFIX`] and then those ids, in the
/// order the request named them.
///
/// The ONE place that message is built, so every operation that resolves source servers
/// reports one and the same refusal for a server it could not resolve.
pub fn not_found_message(unresolved_ids: &[String]) -> String {
    format!(
        "{NOT_FOUND_MESSAGE_PREFIX}{}",
        unresolved_ids.join(ID_SEPARATOR)
    )
}

impl ComAmazonawsDrsElasticdisasterrecoveryserviceState {
    /// The stored source server `server_arn` addresses, or `None` for an ARN this
    /// account holds no source server for.
    ///
    /// The ONE reading an operation handed a source-server ARN performs: the id the ARN
    /// carries is what the store is keyed by, and the stored server's own ARN has to
    /// equal the one named in full.
    pub fn source_server(&self, server_arn: &str) -> Option<&SourceServerRecord> {
        id_from_arn(server_arn)
            .and_then(|id| self.source_servers.get(id))
            .filter(|server| server.arn == server_arn)
    }

    /// The source servers `server_arns` names that this account holds none of, each as
    /// the `sourceServerID` its ARN carries — the ids [`not_found_message`] reports.
    ///
    /// The order is the order the request named them in, and an ARN named more than
    /// once is reported once: the answer is the SET of servers that could not be
    /// resolved, which is what the caller has to act on. A value carrying no source
    /// server id at all is reported as the request wrote it, so the refusal always names
    /// what it could not resolve.
    pub fn unresolved_source_servers<'a>(
        &self,
        server_arns: impl IntoIterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut unresolved: Vec<String> = Vec::new();
        for server_arn in server_arns {
            if self.source_server(server_arn).is_some() {
                continue;
            }
            let named = id_from_arn(server_arn).unwrap_or(server_arn).to_string();
            if !unresolved.contains(&named) {
                unresolved.push(named);
            }
        }
        unresolved
    }
}
