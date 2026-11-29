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
//! The ledger below is that record — `(operation, clientToken)` -> the `clusterArn` the
//! call it served acted on — and it is what makes a retry of a create answer the cluster
//! that token already minted rather than refusing the name it took, and a retry of an
//! update answer the cluster that token already changed rather than refusing it as a
//! second modification of a cluster whose change is still in flight.
//!
//! The operation is part of the key because a client token is scoped to the call it was
//! sent on: the same token on the other operation is a different request. The request's
//! other members are NOT part of it — the token identifies the CALL this service already
//! served, and the retry is answered with what that call produced — so a caller asking for
//! something else sends a token of its own, as an SDK does for a call it has not yet made.

use super::{
    ClusterRecord, ComAmazonawsDocdbelasticChimeradblionfishservicelambdaState, MAX_CLUSTERS,
};
use crate::ops::types::Cluster;
use std::collections::{BTreeMap, VecDeque};

/// The most `(operation, clientToken)` records this store keeps at once.
///
/// Both bounds the ledger has are needed, because the keys are caller-chosen and both
/// writes are request-reachable: a record is dropped when the cluster it names is deleted
/// ([`IdempotencyLedger::forget_cluster`]), and past this ceiling the oldest record is
/// evicted, so a caller that sends a fresh token per attempt cannot grow the store without
/// limit. One create and a run of updates can each leave a record for a live cluster, so
/// the ceiling is a multiple of [`MAX_CLUSTERS`] rather than equal to it. An evicted token
/// is simply no longer recognised as a retry, which is what a client token does once the
/// service's retention of it lapses.
pub const MAX_REMEMBERED_CLIENT_TOKENS: usize = 8 * MAX_CLUSTERS;

/// `(operation, clientToken)` -> the `clusterArn` the call that first carried the token
/// acted on.
#[derive(Debug, Default)]
pub struct IdempotencyLedger {
    by_token: BTreeMap<(String, String), String>,
    /// The order the records were first written in, so eviction past
    /// [`MAX_REMEMBERED_CLIENT_TOKENS`] drops the oldest.
    order: VecDeque<(String, String)>,
}

impl IdempotencyLedger {
    /// The `clusterArn` a previous call to `operation` carrying `token` acted on, if that
    /// record is still held.
    pub fn cluster_arn_for(&self, operation: &str, token: &str) -> Option<&String> {
        self.by_token
            .get(&(operation.to_string(), token.to_string()))
    }

    /// Record that `operation` carrying `token` acted on `cluster_arn`, evicting the
    /// oldest record once the ceiling is reached.
    pub fn remember(&mut self, operation: &str, token: &str, cluster_arn: &str) {
        let key = (operation.to_string(), token.to_string());
        if self
            .by_token
            .insert(key.clone(), cluster_arn.to_string())
            .is_none()
        {
            self.order.push_back(key);
        }
        while self.order.len() > MAX_REMEMBERED_CLIENT_TOKENS {
            if let Some(oldest) = self.order.pop_front() {
                self.by_token.remove(&oldest);
            }
        }
    }

    /// Drop every record naming `cluster_arn`: the cluster is gone, so the tokens that
    /// named it are reclaimed with it and are free to serve a later call.
    pub fn forget_cluster(&mut self, cluster_arn: &str) {
        self.by_token.retain(|_, named| named != cluster_arn);
        let held = &self.by_token;
        self.order.retain(|key| held.contains_key(key));
    }

    /// How many records are held.
    pub fn len(&self) -> usize {
        self.by_token.len()
    }

    /// Whether no record is held.
    pub fn is_empty(&self) -> bool {
        self.by_token.is_empty()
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
    /// `on_cluster` restricts the record to one cluster, which the cluster-addressed
    /// `UpdateCluster` passes so a token remembered against another cluster does not answer
    /// a request about this one; a create addresses no cluster yet and passes `None`.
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
        let cluster_arn = self.client_tokens.cluster_arn_for(operation, client_token?)?;
        if on_cluster.is_some_and(|requested| requested != cluster_arn) {
            return None;
        }
        self.clusters.get(cluster_arn).map(ClusterRecord::as_cluster)
    }

    /// Remember that `operation` carrying `client_token` acted on `cluster_arn`, so a retry
    /// of that call is recognised. A request that carried no token records nothing.
    pub fn remember_client_token(
        &mut self,
        operation: &str,
        client_token: Option<&str>,
        cluster_arn: &str,
    ) {
        if let Some(token) = client_token {
            self.client_tokens.remember(operation, token, cluster_arn);
        }
    }

    /// Drop every client-token record naming `cluster_arn`, which deleting that cluster
    /// does: see [`IdempotencyLedger::forget_cluster`].
    pub fn forget_client_tokens_of(&mut self, cluster_arn: &str) {
        self.client_tokens.forget_cluster(cluster_arn);
    }
}
