// SPDX-License-Identifier: CC0-1.0

//! The `DetailedStatus` a stack event carries about the stage of provisioning it reports.
//!
//! `StackEvent$DetailedStatus` is "an optional field that contains information about the
//! detailed status of the stack event", and the model's `DetailedStatus` enum gives it two
//! values: `VALIDATION_FAILED`, which the pre-deployment stage's own failure event carries
//! ([`super::DETAILED_STATUS_VALIDATION_FAILED`]), and [`CONFIGURATION_COMPLETE`].
//!
//! ## The rule this module implements
//!
//! A resource's provisioning is two stages, and CloudFormation reports the boundary between
//! them on a record of its own. Once the configuration the deployment asked for is with the
//! service that owns the resource, the walk records one more `*_IN_PROGRESS` event — reasoned
//! [`super::RESOURCE_EVENTUAL_CONSISTENCY_CHECK`] and carrying `CONFIGURATION_COMPLETE`
//! ([`super::provisioning::ResourceTransition::configured`]) — behind the record that says
//! the work was INITIATED there ([`super::RESOURCE_CREATION_INITIATED`]) and ahead of the
//! `*_COMPLETE` that ends the transition. So a resource whose create an owning service
//! accepted reports: the transition opening, the create initiated, the configuration applied,
//! the resource through. Nothing is configured after that middle record: what the resource
//! then spends time on is becoming consistent in that service.
//!
//! It is the ONE event of a provisioning that carries a detailed status, so a create no
//! owning service accepted has none (nothing was configured), and neither has a removal nor a
//! resource a resumed rollback skipped.
//!
//! So a client that starts dependent work as soon as a resource's configuration is settled
//! has an event to key on, ahead of the completion it would otherwise have to wait for, and
//! the detailed status belongs to the EVENT rather than to a reader of the log: every reader
//! of a recorded event reports the same value for it ([`super::detailed_status_of`]).

/// The `DetailedStatus` of the record that reports a resource's configuration applied, from
/// the model's `DetailedStatus` enum.
pub const CONFIGURATION_COMPLETE: &str = "CONFIGURATION_COMPLETE";
