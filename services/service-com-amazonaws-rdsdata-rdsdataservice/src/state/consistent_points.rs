// SPDX-License-Identifier: CC0-1.0

//! The CONSISTENT POINTS of a DB cluster this front door committed to: the data the cluster
//! held at each instant a statement here CHANGED it.
//!
//! A DB cluster can be rewound to a time it held the data of — the control plane that owns
//! the cluster takes it back to a consistent time inside the backtrack window the cluster
//! keeps — and nothing can be rewound to data nobody kept. A statement of this API "runs a
//! SQL statement against a database" of the cluster, so it writes the cluster's ONE storage
//! ([`::service_common::cluster_sql_volumes`]), which makes the instant it committed at an
//! instant the cluster can be rewound to; and the data of that instant has to be kept THEN,
//! because once the next statement commits the engine holds only the later state.
//!
//! So each point is a COPY of the cluster's databases, taken by the engine's own backup API
//! where the statement committed ([`Cluster::capture_data`]) — the same copy a snapshot of
//! the cluster carries. The copy holds what every surface of the cluster had committed at
//! that instant, not only what this door wrote: a database of the cluster is one backing
//! that every surface opens a connection onto, so a copy of it is the cluster's data.
//!
//! The points are HANDED OVER to the control plane that owns the cluster
//! ([`ComAmazonawsRdsdataRdsdataserviceState::take_consistent_points`]), which is where a
//! cluster's backtrack window lives: that service keeps the times the cluster can be rewound
//! to, bounds them by the window the cluster was created with and performs the rewind. This
//! side only keeps what would otherwise be lost between two of its calls, which is why the
//! ring here is small and why taking the points LEAVES NONE behind.
//!
//! Nothing is kept for a cluster that keeps NO backtrack window — backtracking off is the
//! documented default — so a client of a cluster that cannot be rewound pays for no copy at
//! all.

use std::sync::Arc;
use std::time::SystemTime;

use super::{CapturedClusterData, Cluster, ComAmazonawsRdsdataRdsdataserviceState};

/// How many consistent points one cluster keeps HERE before the oldest is dropped.
///
/// This is a hand-over buffer, not the cluster's backtrack history: the control plane that
/// owns the cluster keeps that, bounded by the window the cluster was created with and by
/// what it will hold per cluster. What this has to cover is the changes one client makes
/// between two calls to that control plane, and each point holds a copy of the cluster's
/// data in this process, so the oldest is dropped once a cluster holds this many — leaving
/// the most recent instants, which are the ones a client that undoes its last few changes
/// asks to be taken back to.
const MAX_CONSISTENT_POINTS: usize = 8;

/// One consistent point of a cluster: when its data reached this state, and the data.
#[derive(Debug)]
pub struct ConsistentPoint {
    /// The instant the cluster's data reached this state, read where the statement that
    /// changed it committed.
    pub at: SystemTime,
    /// The data itself: a copy of every database the cluster held then, which the holder
    /// reads without changing ([`CapturedClusterData::read_each`]).
    pub data: Arc<CapturedClusterData>,
}

impl Cluster {
    /// Record whether this cluster keeps a backtrack window, as the control plane that owns
    /// it answered — "to disable backtracking, set this value to 0", so a positive window is
    /// a cluster that can be rewound.
    ///
    /// Kept only when that control plane ANSWERED, exactly as every other fact about the
    /// cluster is: a call that reached no owner says nothing about the window. A cluster
    /// whose window has just been turned off keeps no further point, and the points it had
    /// are dropped — there is no time it can be rewound to any more.
    pub(super) fn keeps_backtrack_window(&mut self, window: Option<i64>) {
        let Some(window) = window else {
            return;
        };
        self.keeps_consistent_points = window > 0;
        if !self.keeps_consistent_points {
            self.points.clear();
        }
    }

    /// Keep the data this cluster holds NOW as a consistent point of it, dropping the oldest
    /// once it holds [`MAX_CONSISTENT_POINTS`] of them.
    ///
    /// Called where a statement of this door has just CHANGED one of the cluster's
    /// databases, so the instant is the instant that change became visible to every surface
    /// of the cluster. Nothing is kept for a cluster that keeps no backtrack window, and a
    /// copy the engine could not take leaves the cluster with the points it already had — it
    /// is recorded in this service's own tracing, and no statement of the caller's depends
    /// on it.
    pub(super) fn note_consistent_point(&mut self) {
        if !self.keeps_consistent_points {
            return;
        }
        // The instant is read BEFORE the copy: a client that notes the time right after its
        // statement and then asks to be taken back to it must find this point at or before
        // that time.
        let at = SystemTime::now();
        match self.capture_data() {
            Ok(None) => {}
            Ok(Some(data)) => {
                self.points.push(ConsistentPoint {
                    at,
                    data: Arc::new(data),
                });
                while self.points.len() > MAX_CONSISTENT_POINTS {
                    self.points.remove(0);
                }
            }
            Err(error) => ::tracing::info!(
                operation = "DataApiConsistentPoint",
                outcome = "not-recorded",
                reason = %error.message(),
                "a committed change could not be kept as a consistent point"
            ),
        }
    }

    /// Hand over every consistent point this cluster holds, oldest first, leaving it with
    /// none.
    ///
    /// The holder of a point is the control plane that owns the cluster: it keeps the times
    /// the cluster can be rewound to, so a point that has reached it is no longer this
    /// side's to keep.
    pub(super) fn take_consistent_points(&mut self) -> Vec<ConsistentPoint> {
        ::std::mem::take(&mut self.points)
    }
}

impl ComAmazonawsRdsdataRdsdataserviceState {
    /// Hand over every consistent point this service holds for the cluster `resource_arn`
    /// names, oldest first, leaving it with none.
    ///
    /// This is the hand-off to the control plane that owns the cluster: the data this door
    /// committed at each instant, for that service to keep as times the cluster can be
    /// rewound to. A cluster nothing ran a statement against, and one that keeps no
    /// backtrack window, hand over nothing.
    pub fn take_consistent_points(&mut self, resource_arn: &str) -> Vec<ConsistentPoint> {
        self.clusters
            .get_mut(resource_arn)
            .map(Cluster::take_consistent_points)
            .unwrap_or_default()
    }
}
