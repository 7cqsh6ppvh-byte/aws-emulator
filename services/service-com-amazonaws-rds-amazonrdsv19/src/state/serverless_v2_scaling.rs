// SPDX-License-Identifier: CC0-1.0

//! The Aurora Serverless v2 scaling configuration a DB cluster REPORTS, built from the one a
//! request asked for.
//!
//! `ServerlessV2ScalingConfigurationInfo` is not the request's configuration echoed back: its
//! `SecondsUntilAutoPause` is "only shown when the minimum capacity for the cluster is set to 0
//! ACUs. Changing the minimum capacity to a nonzero value removes this property. If you later
//! change the minimum capacity back to 0 ACUs, this property is reset to its default value unless
//! you specify it again … The default is 300 seconds." So the member a cluster reports follows its
//! MINIMUM CAPACITY:
//!
//! * a minimum of 0 ACUs — the auto-pause feature — reports the idle period the cluster will
//!   really apply: the one the request named, else the service default
//!   ([`super::DEFAULT_SECONDS_UNTIL_AUTO_PAUSE`]);
//! * any higher minimum, including a request that named none at all, reports no such member,
//!   because a cluster that never scales to zero never pauses.
//!
//! One reading for every operation that stores such a configuration — the create, the
//! modification and the restores — so a client reading its own cluster back learns the idle period
//! the service applies rather than whether it happened to type one in.

use crate::ops::types::{ServerlessV2ScalingConfiguration, ServerlessV2ScalingConfigurationInfo};

use super::serverless_capacity::{MIN_RUNNING_CAPACITY, PAUSED_CAPACITY};

/// Whether a cluster whose configuration names `min_capacity` can PAUSE at all: auto-pause is the
/// feature a cluster asks for by scaling down to zero capacity, and a configuration that names no
/// minimum leaves the cluster at the smallest capacity a running Serverless v2 instance holds,
/// which is above zero.
#[must_use]
pub fn serverless_v2_auto_pause_applies(min_capacity: Option<f64>) -> bool {
    min_capacity.unwrap_or(MIN_RUNNING_CAPACITY) <= PAUSED_CAPACITY
}

/// The configuration a MODIFICATION leaves the cluster with: the members the request states,
/// over the ones the cluster carries now.
///
/// A modification states what it CHANGES — `ServerlessV2ScalingConfiguration` is "the scaling
/// properties of the DB cluster" and each of its members is optional — so a rescale that names
/// one capacity leaves the other where it is, and the cluster is held to, and reports, the pair
/// it really ends up with rather than a configuration with the unmentioned half dropped.
///
/// The idle period is carried over the same way, which is what makes the member's documented
/// reset rule hold: a minimum above zero shows no idle period at all
/// ([`reported_serverless_v2_scaling`]), so there is none to carry over, and a rescale back to 0
/// ACUs that names none starts again from the service default.
#[must_use]
pub fn merged_serverless_v2_scaling(
    current: Option<&ServerlessV2ScalingConfigurationInfo>,
    asked: &ServerlessV2ScalingConfiguration,
) -> ServerlessV2ScalingConfiguration {
    ServerlessV2ScalingConfiguration {
        min_capacity: asked
            .min_capacity
            .or_else(|| current.and_then(|carried| carried.min_capacity)),
        max_capacity: asked
            .max_capacity
            .or_else(|| current.and_then(|carried| carried.max_capacity)),
        seconds_until_auto_pause: asked
            .seconds_until_auto_pause
            .or_else(|| current.and_then(|carried| carried.seconds_until_auto_pause)),
    }
}

/// The configuration a cluster configured with `asked` reports for itself.
///
/// The capacities are the request's own; the idle period is the one the cluster will really apply,
/// which is a member of the report only for a cluster that can pause (this module's rule).
#[must_use]
pub fn reported_serverless_v2_scaling(
    asked: &ServerlessV2ScalingConfiguration,
) -> ServerlessV2ScalingConfigurationInfo {
    ServerlessV2ScalingConfigurationInfo {
        min_capacity: asked.min_capacity,
        max_capacity: asked.max_capacity,
        seconds_until_auto_pause: serverless_v2_auto_pause_applies(asked.min_capacity).then(|| {
            asked
                .seconds_until_auto_pause
                .unwrap_or(super::DEFAULT_SECONDS_UNTIL_AUTO_PAUSE)
        }),
    }
}
