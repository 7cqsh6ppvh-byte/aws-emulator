// SPDX-License-Identifier: CC0-1.0

//! The CONSISTENT POINTS a DB CLUSTER keeps: the data it held at each instant a session
//! committed a change, which is what `BacktrackDBCluster` rewinds it to.
//!
//! "Backtracking rewinds the DB cluster to the time you specify" and "if the specified time
//! isn't a consistent time for the DB cluster, Aurora automatically chooses the nearest
//! possible consistent time": everything committed at or before that instant survives the
//! rewind and only what was committed after it is gone. So the cluster has to KEEP the data
//! of each instant its contents changed — exactly as a DB instance's continuous backup keeps
//! a recovery point per commit ([`super::continuous_backup`]) — or a rewind to any instant
//! after the cluster came up could only put back the data it came up with, which is a reset
//! rather than a rewind.
//!
//! What a point IS here: a COPY of the cluster volume, taken by the engine's own online
//! backup ([`super::sql_engine::InstanceDatabase::capture`]) at the instant a session on one
//! of the cluster's endpoints committed. Between two commits the cluster's data does not
//! change, so the copy taken at the last commit at or before an instant is the data the
//! cluster held at that instant. The points live on the cluster's own record
//! ([`crate::state::DbClusterRecord::backtrack_points`]), so they go with the cluster, and
//! they are bounded there two ways: by the cluster's backtrack window and by how many copies
//! one cluster keeps.
//!
//! A cluster with backtracking off keeps none — "to disable backtracking, set this value to
//! 0" leaves no time it can be rewound to — which the record's own writer enforces.
//!
//! A DB cluster is ONE storage behind several doors, so the points do not all arise here: a
//! statement of the cluster's Data API HTTP endpoint commits to that same storage, and the
//! handler of such a statement cannot reach this service's store. The service behind that
//! endpoint therefore keeps the data of each instant it committed at, and a call on the
//! cluster takes those instants over as points of the cluster
//! ([`absorb_data_api_points`]) — which is what makes a rewind to a time written through
//! that door put back the data of THAT time.

use std::sync::Arc;

use super::sql_engine::InstanceDatabase;
use crate::state::{ComAmazonawsRdsAmazonrdsv19State, DbClusterRecord};

/// Record what a session on an endpoint of the DB cluster `region`/`resource_id` has just
/// COMMITTED as a consistent point of that cluster. Does nothing for a cluster that keeps no
/// backtrack window.
///
/// The store's guard is taken only to read whether the cluster keeps points and, at the end,
/// to record one; the COPY itself is engine work, so it runs on a blocking task under the
/// engine's own copy deadline and page ceiling, exactly as the capture a DB cluster snapshot
/// takes does. Nothing of the client's statement depends on its outcome: a copy the engine
/// could not take leaves the cluster with the points it already had, and is recorded in this
/// service's own tracing.
pub async fn record_committed_state(
    state: &::engine::ServiceState<ComAmazonawsRdsAmazonrdsv19State>,
    region: &str,
    resource_id: &str,
    storage: &Arc<InstanceDatabase>,
) {
    let keeps_points = state
        .lock()
        .cluster_by_resource_id(region, resource_id)
        .is_some_and(DbClusterRecord::backtracking_enabled);
    if !keeps_points {
        return;
    }
    // The instant the data reached this state is read HERE, before the copy is awaited: a
    // client that notes the time right after its commit and then backtracks to it must find
    // this point at or before that time.
    let at = crate::state::now_as_wire_timestamp();
    let source = Arc::clone(storage);
    let captured = ::tokio::task::spawn_blocking(move || source.capture()).await;
    let copy = match captured {
        Ok(Ok(copy)) => Arc::new(copy),
        Ok(Err(error)) => {
            ::tracing::info!(
                operation = "DbClusterBacktrackPoint",
                outcome = "not-recorded",
                reason = %error.message,
                "a committed change could not be recorded as a consistent point"
            );
            return;
        }
        Err(error) => {
            ::tracing::info!(
                operation = "DbClusterBacktrackPoint",
                outcome = "not-recorded",
                reason = %error,
                "a committed change could not be recorded as a consistent point"
            );
            return;
        }
    };
    let mut store = state.lock();
    if let Some(record) = store.cluster_by_resource_id_mut(region, resource_id) {
        record.record_backtrack_point_at(at, copy);
    }
}

/// Take over the instants the cluster `region`/`resource_id` held the data of that the
/// service behind its Data API endpoint kept, and keep each as a consistent point of the
/// cluster.
///
/// A statement of that endpoint changes the cluster's one storage, so the instant it
/// committed at is an instant the cluster can be rewound to — but the handler of that
/// statement cannot reach this service's store, so the door that wrote it keeps the data of
/// that instant until a call on the cluster collects it
/// ([`crate::state::take_data_api_consistent_points`]). This is where those points become
/// the cluster's own, which is what makes a rewind to a time a Data API statement wrote at
/// put back the data of THAT time rather than the data of the last instant a session on the
/// cluster's engine endpoints committed.
///
/// `cluster_arn` is how that service holds the cluster (a call addresses it by ARN) and
/// `default_database` the cluster's own `DatabaseName`, which is the database the rows of a
/// statement that named none belong to on the cluster
/// ([`crate::state::data_api_rows::carry_data_api_tables`]).
///
/// Each point is turned into a copy of the cluster's data at that instant, which is engine
/// work: call it with the store UNLOCKED, as the capture above is. A point the engine could
/// not carry is reported in this service's own tracing and left out, so a rewind puts back a
/// time whose data this service really holds.
pub async fn absorb_data_api_points<Eng: Send + Sync + 'static>(
    engine: &Eng,
    state: &::engine::ServiceState<ComAmazonawsRdsAmazonrdsv19State>,
    region: &str,
    resource_id: &str,
    cluster_arn: &str,
    default_database: Option<&str>,
) {
    let taken = crate::state::take_data_api_consistent_points(engine, cluster_arn).await;
    if taken.is_empty() {
        return;
    }
    let keeps_points = state
        .lock()
        .cluster_by_resource_id(region, resource_id)
        .is_some_and(DbClusterRecord::backtracking_enabled);
    if !keeps_points {
        return;
    }
    let default_database = default_database.map(ToString::to_string);
    for point in taken {
        let at = crate::state::wire_timestamp_of(point.at);
        let data = Arc::clone(&point.data);
        let into = default_database.clone();
        let carried = ::tokio::task::spawn_blocking(move || {
            let copy = InstanceDatabase::open().map_err(|error| error.message)?;
            crate::state::data_api_rows::carry_data_api_tables(&data, into.as_deref(), &copy)?;            Ok::<_, String>(Arc::new(copy))
        })
        .await;
        let copy = match carried {
            Ok(Ok(copy)) => copy,
            Ok(Err(reason)) => {
                ::tracing::info!(
                    operation = "DbClusterBacktrackPoint",
                    outcome = "not-recorded",
                    reason = %reason,
                    "an instant the Data API kept could not be carried into a consistent point"
                );
                continue;
            }
            Err(error) => {
                ::tracing::info!(
                    operation = "DbClusterBacktrackPoint",
                    outcome = "not-recorded",
                    reason = %error,
                    "an instant the Data API kept could not be carried into a consistent point"
                );
                continue;
            }
        };
        let mut store = state.lock();
        if let Some(record) = store.cluster_by_resource_id_mut(region, resource_id) {
            record.record_backtrack_point_at(at, copy);
        }
    }
}
