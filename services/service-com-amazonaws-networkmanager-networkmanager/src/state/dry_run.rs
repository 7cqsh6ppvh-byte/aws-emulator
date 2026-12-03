// SPDX-License-Identifier: CC0-1.0

//! The DRY RUN a core network policy version can have started on it, and how the routes that
//! version would produce compare with the ones the core network holds now.
//!
//! "A dry run calculates the routes that the policy version produces, without applying the
//! policy version to your core network" (`smithy_query query="doc"
//! shape="StartCoreNetworkPolicyDryRun"`), so a dry run writes no topology and moves no
//! version into force: what it records is only THAT a dry run was asked for and when, and
//! every route it is later read for is derived from the version's own stored topology
//! ([`core_network_routes`]) against the core network's current one.

use super::*;

/// The values `DryRunState` enumerates (`smithy_query shape=DryRunState`, mirrored in
/// `ops::types::DRY_RUN_STATE_VALUES`): "PENDING - the dry run is in progress. AVAILABLE -
/// the dry run results are ready. STALE - the dry run no longer reflects the current state of
/// the core network. To get current results, start a new dry run. FAILED - the dry run
/// failed." (`query="doc" shape="CoreNetworkPolicy" member="DryRunState"`).
///
/// FAILED is unreachable here, which is why no constant names it: a dry run calculates the
/// routes of a document that is already stored, and a document that does not pass
/// [`validate_policy_document`] is refused synchronously and never stored, so no dry run of a
/// stored version can fail. `DryRunFailureReason` is reported "only when `DryRunState` is
/// `FAILED`" (same doc) and is therefore never reported either.
pub const DRY_RUN_STATE_PENDING: &str = "PENDING";
/// See [`DRY_RUN_STATE_PENDING`].
pub const DRY_RUN_STATE_AVAILABLE: &str = "AVAILABLE";
/// See [`DRY_RUN_STATE_PENDING`].
pub const DRY_RUN_STATE_STALE: &str = "STALE";

/// The values `DryRunChangeState` enumerates (`smithy_query shape=DryRunChangeState`,
/// mirrored in `ops::types::DRY_RUN_CHANGE_STATE_VALUES`): "how the route changes when the
/// policy version is applied, compared to the current routes of the core network. ADDED - the
/// policy version adds the route. REMOVED - the policy version removes the route. UPDATED -
/// the policy version changes the route. NO_CHANGES - the policy version doesn't change the
/// route." (`query="doc" shape="NetworkRoute" member="DryRunChangeState"`).
pub const DRY_RUN_CHANGE_ADDED: &str = "ADDED";
/// See [`DRY_RUN_CHANGE_ADDED`].
pub const DRY_RUN_CHANGE_REMOVED: &str = "REMOVED";
/// See [`DRY_RUN_CHANGE_ADDED`].
pub const DRY_RUN_CHANGE_UPDATED: &str = "UPDATED";
/// See [`DRY_RUN_CHANGE_ADDED`].
pub const DRY_RUN_CHANGE_NO_CHANGES: &str = "NO_CHANGES";

/// See [`FIELD_CORE_NETWORK_ID`]: the policy version a dry run is started on and its routes
/// are listed for.
pub const FIELD_POLICY_VERSION_ID: &str = "policyVersionId";
/// See [`FIELD_CORE_NETWORK_ID`]: the change states a dry-run route listing selects on.
pub const FIELD_DRY_RUN_CHANGE_STATES: &str = "dryRunChangeStates";

/// The dry run last started on one policy version.
///
/// Like every record of this service the STATE is not a field but a function of what is
/// stored and the clock ([`Self::state_at`]), with the one exception the clock cannot know:
/// a dry run goes STALE when another policy version is put in force
/// ([`CoreNetworkRecord::execute_policy_version`]), which is an event rather than a span, so
/// the instant that happened is recorded.
#[derive(Debug, Clone)]
pub struct PolicyDryRunRecord {
    /// The instant the dry run was asked for.
    pub started_at: SystemTime,
    /// The instant the `PENDING` -> `AVAILABLE` transition the clock owes becomes due: "the
    /// dry run is in the PENDING state when it starts, and changes to AVAILABLE when its
    /// results are ready" (`smithy_query query="doc"
    /// shape="StartCoreNetworkPolicyDryRun"`).
    pub available_at: SystemTime,
    /// The instant this dry run stopped reflecting the core network, or `None` while it still
    /// does.
    pub stale_at: Option<SystemTime>,
    /// The `ClientToken` of the request that started this dry run, kept so a retry of that
    /// request answers this dry run instead of restarting it.
    pub client_token: Option<String>,
}

impl PolicyDryRunRecord {
    /// This dry run's state as of `now`: [`DRY_RUN_STATE_STALE`] once the core network has
    /// moved under it — which no later waiting undoes — then [`DRY_RUN_STATE_PENDING`] until
    /// the transition the clock owes falls due, and [`DRY_RUN_STATE_AVAILABLE`] after it.
    pub fn state_at(&self, now: SystemTime) -> &'static str {
        if self.stale_at.is_some() {
            DRY_RUN_STATE_STALE
        } else if now < self.available_at {
            DRY_RUN_STATE_PENDING
        } else {
            DRY_RUN_STATE_AVAILABLE
        }
    }

    /// Whether this dry run's results are ready as of `now`, which is the one state the
    /// listing of its routes requires: "before you call this operation, use
    /// `StartCoreNetworkPolicyDryRun` to start a dry run of the policy version, and wait for
    /// the dry run to reach the AVAILABLE state" (`smithy_query query="doc"
    /// shape="ListCoreNetworkDryRunRoutes"`).
    pub fn is_available(&self, now: SystemTime) -> bool {
        self.state_at(now) == DRY_RUN_STATE_AVAILABLE
    }

    /// When this dry run's state was last updated, as of `now`: the start, the instant it
    /// went stale, or the transition to `AVAILABLE` once that has fallen due. DERIVED from the
    /// stored instants, so a read reports a current `DryRunUpdatedAt` without writing one.
    pub fn updated_at(&self, now: SystemTime) -> SystemTime {
        match self.stale_at {
            Some(stale) => stale,
            None if now >= self.available_at => self.available_at,
            None => self.started_at,
        }
    }
}

/// A comparable rendering of ONE destination a route is reached through: every member the
/// destination carries, in a fixed order.
///
/// The modelled `NetworkRouteDestination` carries no equality of its own, and what makes two
/// renderings of a route the SAME route reached the same way is that every destination member
/// agrees — the attachment, the transit gateway attachment, the segment or group, the edge
/// and the resource — so the comparison is over exactly those members and over nothing else.
fn destination_signature(destination: &NetworkRouteDestination) -> String {
    [
        destination.core_network_attachment_id.as_deref(),
        destination.transit_gateway_attachment_id.as_deref(),
        destination.segment_name.as_deref(),
        destination.network_function_group_name.as_deref(),
        destination.edge_location.as_deref(),
        destination.resource_type.as_deref(),
        destination.resource_id.as_deref(),
    ]
    .map(|member| member.unwrap_or_default())
    .join("\u{1f}")
}

/// A comparable rendering of one ROUTE of a table: its type and the destinations it is
/// reached through ([`destination_signature`]), in the order the table holds them.
///
/// This is what tells [`DRY_RUN_CHANGE_NO_CHANGES`] from [`DRY_RUN_CHANGE_UPDATED`]: a route
/// the version produces exactly as the core network already holds it is unchanged, and one
/// that differs in its type or in any destination is changed. The prefix is not part of it —
/// it is the key the two tables are compared BY — so a route reaching a different set of
/// attachments under the same prefix is reported as changed rather than as two routes.
pub fn route_signature(
    route_type: &str,
    destinations: &[NetworkRouteDestination],
) -> String {
    let mut parts: Vec<String> = destinations.iter().map(destination_signature).collect();
    parts.sort();
    format!("{route_type}\u{1e}{}", parts.join("\u{1d}"))
}

/// How the route of one prefix changes when the policy version is applied: `held` is the
/// signature the core network's table carries for it now and `produced` the one the version's
/// table carries, each `None` where that table holds no route for the prefix at all.
///
/// Both absent cannot arise: the prefix is only compared because one of the two tables holds
/// it, and the caller walks exactly the prefixes they hold between them. It answers
/// [`DRY_RUN_CHANGE_NO_CHANGES`] for that case anyway rather than inventing a state, since
/// nothing changes for a route neither table holds.
pub fn dry_run_change_state(held: Option<&String>, produced: Option<&String>) -> &'static str {
    match (held, produced) {
        (None, Some(_)) => DRY_RUN_CHANGE_ADDED,
        (Some(_), None) => DRY_RUN_CHANGE_REMOVED,
        (Some(before), Some(after)) if before != after => DRY_RUN_CHANGE_UPDATED,
        _ => DRY_RUN_CHANGE_NO_CHANGES,
    }
}
