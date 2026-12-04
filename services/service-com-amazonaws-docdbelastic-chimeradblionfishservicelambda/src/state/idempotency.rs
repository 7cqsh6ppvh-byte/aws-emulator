// SPDX-License-Identifier: CC0-1.0

//! What this store remembers about the client tokens its cluster writes carry.
//!
//! `CreateCluster` and `UpdateCluster` are the two operations of this service that are
//! modelled `@idempotent` with a `clientToken` member carrying `@idempotencyToken`
//! (`smithy_query(query="operation", operation="CreateCluster,UpdateCluster")`); no other
//! operation of this service has such a member. An SDK fills that member in and REUSES it
//! verbatim when it retries a call whose response it never saw, so the token is how the
//! service recognises a retry: the retry is answered with what the call it repeats
//! produced, instead of acting a second time.
//!
//! The ledger below is that record — the identity of the call it served -> the `clusterArn`
//! that call acted on — and it is what makes a retry of a create answer the cluster that
//! token already minted rather than refusing the name it took, and a retry of an update
//! answer the cluster that token already changed rather than refusing it as a second
//! modification of a cluster whose change is still in flight.
//!
//! A call's identity is everything a lookup tells two calls apart by, so that remembering
//! one call can never overwrite the record of a call a lookup would not answer with it:
//! the operation, the token, and the resource the request ADDRESSED. The operation is part
//! of it because a client token is scoped to the call it was sent on, so the same token on
//! the other operation is a different request; the addressed resource is part of it because
//! a cluster-addressed write is a call about THAT cluster, so the same token addressed to
//! another cluster is likewise a different request — and each of them keeps its own record,
//! so each of them is answered its own retry. The request's remaining members are NOT part
//! of it: the token identifies the CALL this service already served, and the retry is
//! answered with what that call produced, so a caller asking for something else sends a
//! token of its own, as an SDK does for a call it has not yet made.

use super::{
    ClusterRecord, ComAmazonawsDocdbelasticChimeradblionfishservicelambdaState, MAX_CLUSTERS,
};
use crate::ops::types::Cluster;
use std::collections::{BTreeMap, VecDeque};

/// The most served-call records this store keeps at once.
///
/// Both bounds the ledger has are needed, because the keys are caller-chosen and both
/// writes are request-reachable: a record is dropped when the cluster it names is deleted
/// ([`IdempotencyLedger::forget_cluster`]), and past this ceiling the record written
/// longest ago is evicted, so a caller that sends a fresh token per attempt cannot grow the
/// store without limit. One create and a run of updates can each leave a record for a live
/// cluster, so the ceiling is a multiple of [`MAX_CLUSTERS`] rather than equal to it. An
/// evicted token is simply no longer recognised as a retry, which is what a client token
/// does once the service's retention of it lapses.
pub const MAX_REMEMBERED_CLIENT_TOKENS: usize = 8 * MAX_CLUSTERS;

/// The identity of one served call: `(operation, clientToken, the resource the request
/// addressed)`.
///
/// The third component is `None` for a call that addresses no resource of its own — a
/// create names the cluster it is about only in its answer — and `Some(arn)` for a
/// cluster-addressed write, whose retry is a request about that same cluster.
type CallKey = (String, String, Option<String>);

/// The identity of a call to `operation` carrying `token` about `on_cluster`.
fn call_key(operation: &str, token: &str, on_cluster: Option<&str>) -> CallKey {
    (
        operation.to_string(),
        token.to_string(),
        on_cluster.map(str::to_string),
    )
}

/// The identity of each call a client token has served -> the `clusterArn` that call acted
/// on.
#[derive(Debug, Default)]
pub struct IdempotencyLedger {
    by_call: BTreeMap<CallKey, String>,
    /// The order the records were written in, each key held once, so eviction past
    /// [`MAX_REMEMBERED_CLIENT_TOKENS`] drops the record written longest ago.
    order: VecDeque<CallKey>,
}

impl IdempotencyLedger {
    /// The `clusterArn` a previous call to `operation` carrying `token` about `on_cluster`
    /// acted on, if that record is still held.
    pub fn cluster_arn_for(
        &self,
        operation: &str,
        token: &str,
        on_cluster: Option<&str>,
    ) -> Option<&String> {
        self.by_call.get(&call_key(operation, token, on_cluster))
    }

    /// Record that `operation` carrying `token` about `on_cluster` acted on `cluster_arn`,
    /// evicting the record written longest ago once the ceiling is reached.
    ///
    /// A record already held under that same identity is the same call's, so rewriting it
    /// replaces it and takes its place at the back of the eviction queue rather than
    /// leaving a second entry for the one key: `order` and the map hold the same keys, so
    /// the ceiling bounds the records and not the writes.
    pub fn remember(
        &mut self,
        operation: &str,
        token: &str,
        on_cluster: Option<&str>,
        cluster_arn: &str,
    ) {
        let key = call_key(operation, token, on_cluster);
        if self
            .by_call
            .insert(key.clone(), cluster_arn.to_string())
            .is_some()
        {
            self.order.retain(|held| held != &key);
        }
        self.order.push_back(key);
        while self.order.len() > MAX_REMEMBERED_CLIENT_TOKENS {
            if let Some(oldest) = self.order.pop_front() {
                self.by_call.remove(&oldest);
            }
        }
    }

    /// Drop every record naming `cluster_arn` or addressed to it: the cluster is gone, so
    /// the tokens that named it are reclaimed with it and are free to serve a later call.
    pub fn forget_cluster(&mut self, cluster_arn: &str) {
        self.by_call.retain(|(_, _, addressed), named| {
            named != cluster_arn && addressed.as_deref() != Some(cluster_arn)
        });
        let held = &self.by_call;
        self.order.retain(|key| held.contains_key(key));
    }

    /// How many records are held.
    pub fn len(&self) -> usize {
        self.by_call.len()
    }

    /// Whether no record is held.
    pub fn is_empty(&self) -> bool {
        self.by_call.is_empty()
    }
}

impl ComAmazonawsDocdbelasticChimeradblionfishservicelambdaState {
    /// The cluster a previous call to `operation` carrying `client_token` produced, when
    /// this store still holds it — the answer a RETRY of that call is owed.
    ///
    /// `None` when the request carries no token, when no call of that operation has
    /// carried it, or when the cluster it named has since been deleted: all three are
    /// requests this service has not served before, so the caller's call is carried out
    /// rather than answered from the ledger.
    ///
    /// `on_cluster` is the cluster the request addresses, which the cluster-addressed
    /// `UpdateCluster` passes so a token remembered against another cluster does not answer
    /// a request about this one; a create addresses no cluster yet and passes `None`. It is
    /// part of the record's key, so looking one call up never reaches — and remembering one
    /// call never overwrites — the record of a call about another cluster.
    ///
    /// The cluster is projected from the STORED record, exactly as the call being retried
    /// projected it, and no status is moved and nothing is written: a retry is the first
    /// call's answer repeated, and materialising a transition the clock owes is the
    /// reporting operations' job ([`ClusterRecord::settle_reported`]).
    pub fn replayed_cluster(
        &self,
        operation: &str,
        client_token: Option<&str>,
        on_cluster: Option<&str>,
    ) -> Option<Cluster> {
        let cluster_arn = self
            .client_tokens
            .cluster_arn_for(operation, client_token?, on_cluster)?;
        self.clusters.get(cluster_arn).map(ClusterRecord::as_cluster)
    }

    /// Remember that `operation` carrying `client_token` about `on_cluster` acted on
    /// `cluster_arn`, so a retry of that call is recognised. A request that carried no token
    /// records nothing.
    ///
    /// `on_cluster` is the cluster the request addressed, exactly as
    /// [`replayed_cluster`](Self::replayed_cluster) is given it: the record is written under
    /// the identity the retry will be looked up by.
    pub fn remember_client_token(
        &mut self,
        operation: &str,
        client_token: Option<&str>,
        on_cluster: Option<&str>,
        cluster_arn: &str,
    ) {
        if let Some(token) = client_token {
            self.client_tokens
                .remember(operation, token, on_cluster, cluster_arn);
        }
    }

    /// Drop every client-token record naming `cluster_arn`, which deleting that cluster
    /// does: see [`IdempotencyLedger::forget_cluster`].
    pub fn forget_client_tokens_of(&mut self, cluster_arn: &str) {
        self.client_tokens.forget_cluster(cluster_arn);
    }
}
