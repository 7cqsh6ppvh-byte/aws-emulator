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
//! A provisioning whose resource is NOT usable in its owning service the moment that service
//! answers the create is two stages, and CloudFormation reports the boundary between them on a
//! record of its own. Once the configuration the deployment asked for is with that service,
//! the walk records one more `*_IN_PROGRESS` event — reasoned
//! [`super::RESOURCE_EVENTUAL_CONSISTENCY_CHECK`] and carrying `CONFIGURATION_COMPLETE`
//! ([`super::provisioning::ResourceTransition::configured`]) — behind the record that says
//! the work was INITIATED there ([`super::RESOURCE_CREATION_INITIATED`]) and ahead of the
//! `*_COMPLETE` that ends the transition. So such a resource reports: the transition opening,
//! the create initiated, the configuration applied, the resource through. Nothing is
//! configured after that middle record: what the resource then spends time on is becoming
//! consistent in that service.
//!
//! Every OTHER resource's provisioning is the two in-progress records and the terminal one:
//! there is no consistency stage to report, so no record reports its boundary
//! ([`reports_configuration_applied`] is the one reading of which types have one).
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

/// The resource types whose owning service does not hold a created resource usable the moment
/// it answers the create — the types whose provider therefore runs a consistency check after
/// the configuration is with it, which is the stage the configured record reports.
///
/// No model member states which types those are and no event wording is modelled at all, so
/// membership is recorded behaviour, read off the services' own documented consistency: Amazon
/// SQS documents that a queue is not usable the instant `CreateQueue` answers ("after you
/// create a queue, you must wait at least one second after the queue is created to be able to
/// use the queue"), so a queue's provisioning has a consistency stage to report. A type whose
/// create leaves the resource usable — a bucket, a parameter, a log group — has none.
const TYPES_WITH_A_CONSISTENCY_STAGE: &[&str] = &["AWS::SQS::Queue"];

/// Whether a resource of `resource_type` reports its configuration applied on a record of its
/// own, which is also the only record of its provisioning that carries a `DetailedStatus`.
///
/// True for a type whose create leaves the resource becoming consistent in the service that
/// owns it ([`TYPES_WITH_A_CONSISTENCY_STAGE`]); false for every other type, whose
/// provisioning has no such stage and so records nothing about one.
pub fn reports_configuration_applied(resource_type: &str) -> bool {
    TYPES_WITH_A_CONSISTENCY_STAGE.contains(&resource_type)
}
