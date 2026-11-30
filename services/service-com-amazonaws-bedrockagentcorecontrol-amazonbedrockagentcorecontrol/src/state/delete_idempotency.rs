// SPDX-License-Identifier: CC0-1.0

//! What an accepted DELETE reported, remembered against the `clientToken` the
//! request carried.
//!
//! Every delete this service models takes `clientToken`, the member the model
//! marks `@idempotencyToken` and documents as "A unique, case-sensitive
//! identifier to ensure idempotency of the request" — spelled out on this
//! service's payment operations as "If this token matches a previous request,
//! the service ignores the request, but doesn't return an error." A delete's
//! own resource is exactly what the call takes away, so the resource cannot be
//! what answers a replay: once it is gone (removed inside the call, or when the
//! span the clock owes its teardown passes) a repeat of the accepted delete has
//! nothing to resolve and is indistinguishable from a delete of an id this
//! account never held.
//!
//! So an accepted delete records what it REPORTED, keyed by the operation and
//! the token and carrying the resource the request addressed, and the operation
//! consults that record before it looks the resource up: a request repeating a
//! token one of its accepted deletes already used, against that same resource,
//! is answered with that first call's response, while a request carrying no
//! token, a token no accepted delete used, or a token used against another
//! resource is served fresh — and a resource this account holds none of is the
//! modelled 404.
//!
//! The record is the operation's own response envelope, so a replay is answered
//! with the first call's values member for member — the ids it echoed and the
//! status and timestamps it reported — rather than with values recomputed
//! against a later clock.

use std::collections::{BTreeMap, VecDeque};

use super::{remember_token, token_key};
use crate::ops::types::{
    DeleteAgentRuntimeEndpointOutput, DeleteAgentRuntimeOutput, DeleteBrowserOutput,
    DeleteBrowserProfileOutput, DeleteCapacityProviderOutput, DeleteCodeInterpreterOutput,
    DeleteHarnessEndpointOutput, DeleteMemoryOutput, DeletePaymentConnectorOutput,
    DeletePaymentManagerOutput,
};

/// The responses one delete operation's accepted calls reported, keyed by
/// `<operation>/<clientToken>`, bounded exactly as every other idempotency
/// record of this service is ([`super::MAX_REMEMBERED_CLIENT_TOKENS`], oldest
/// evicted first). An evicted record is indistinguishable from one whose
/// idempotency window has passed: the next request carrying that token is served
/// as a fresh one.
#[derive(Debug)]
pub struct RememberedDeletes<T> {
    /// `<operation>/<clientToken>` -> what that token's accepted delete was
    /// asked to delete and what it reported.
    reported: BTreeMap<String, Remembered<T>>,
    /// The keys of [`Self::reported`] in the order they were first recorded, so
    /// the oldest record is the one evicted at the ceiling.
    order: VecDeque<String>,
}

/// One accepted delete: the resource the request addressed, and the response it
/// was answered with.
///
/// The resource is kept beside the response because a replay is the SAME
/// request again: a request carrying a token one accepted delete used but
/// addressing another resource asks for a deletion that has not been performed,
/// so it is served fresh rather than answered with what the other resource's
/// delete reported.
#[derive(Debug)]
struct Remembered<T> {
    /// The resource the accepted delete addressed, as the identifiers its path
    /// carried: one id, or the ids of a nested resource joined by `/`.
    addressed: String,
    /// The response that delete was answered with.
    reported: T,
}

impl<T> Default for RememberedDeletes<T> {
    fn default() -> Self {
        Self {
            reported: BTreeMap::new(),
            order: VecDeque::new(),
        }
    }
}

impl<T: Clone> RememberedDeletes<T> {
    /// What a previous request to `operation` carrying this `clientToken`
    /// against the resource `addressed` was answered with, if that token's
    /// accepted delete is still recorded. A request carrying no token is never
    /// a replay: there is nothing for it to match.
    pub fn replayed(
        &self,
        operation: &str,
        client_token: Option<&str>,
        addressed: &str,
    ) -> Option<T> {
        let record = self.reported.get(&token_key(operation, client_token?))?;
        (record.addressed == addressed).then(|| record.reported.clone())
    }

    /// Record what this accepted delete of `addressed` reported, against the
    /// `clientToken` the request carried. The FIRST result a token produced is
    /// the one kept, so every later replay is answered with it; a request
    /// carrying no token records nothing.
    pub fn remember(
        &mut self,
        operation: &str,
        client_token: Option<String>,
        addressed: &str,
        reported: T,
    ) {
        let Some(token) = client_token else {
            return;
        };
        let key = token_key(operation, &token);
        if self.reported.contains_key(&key) {
            return;
        }
        remember_token(
            &mut self.reported,
            &mut self.order,
            key,
            Remembered {
                addressed: addressed.to_string(),
                reported,
            },
        );
    }
}

/// Every delete plane's remembered responses, one record set per operation whose
/// input carries `clientToken`. Held together so a handler reaches its own
/// plane's records the way it reaches any other part of this service's state.
#[derive(Debug, Default)]
pub struct AcceptedDeletes {
    /// `DeleteAgentRuntime`'s accepted calls.
    pub agent_runtimes: RememberedDeletes<DeleteAgentRuntimeOutput>,
    /// `DeleteAgentRuntimeEndpoint`'s accepted calls.
    pub agent_runtime_endpoints: RememberedDeletes<DeleteAgentRuntimeEndpointOutput>,
    /// `DeleteBrowser`'s accepted calls.
    pub browsers: RememberedDeletes<DeleteBrowserOutput>,
    /// `DeleteBrowserProfile`'s accepted calls.
    pub browser_profiles: RememberedDeletes<DeleteBrowserProfileOutput>,
    /// `DeleteCapacityProvider`'s accepted calls.
    pub capacity_providers: RememberedDeletes<DeleteCapacityProviderOutput>,
    /// `DeleteCodeInterpreter`'s accepted calls.
    pub code_interpreters: RememberedDeletes<DeleteCodeInterpreterOutput>,
    /// `DeleteHarnessEndpoint`'s accepted calls.
    pub harness_endpoints: RememberedDeletes<DeleteHarnessEndpointOutput>,
    /// `DeleteMemory`'s accepted calls.
    pub memories: RememberedDeletes<DeleteMemoryOutput>,
    /// `DeletePaymentConnector`'s accepted calls.
    pub payment_connectors: RememberedDeletes<DeletePaymentConnectorOutput>,
    /// `DeletePaymentManager`'s accepted calls.
    pub payment_managers: RememberedDeletes<DeletePaymentManagerOutput>,
}
