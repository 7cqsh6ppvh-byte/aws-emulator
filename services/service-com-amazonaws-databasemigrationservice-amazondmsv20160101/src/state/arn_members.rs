// SPDX-License-Identifier: CC0-1.0

//! The ARN-form guard every DMS operation addressed BY an ARN shares, and the one sentence
//! an ARN that names no replication task is refused with.
//!
//! An operation whose required identifier member is "the Amazon Resource Name(ARN) of" a
//! resource is addressed by an ARN, and the models target those members at a bare `String`
//! with no `@pattern` — so the request boundary admits any text at all and reading the ARN
//! FORM is the service's job. The two refusals that reading produces are different
//! refusals: text that is not written as an ARN of this service names nothing DMS could
//! look for, so it is a parameter-value fault attributed to the member; an ARN that IS
//! written as one but matches no record of the account is a resource that does not exist.
//! A caller has to be able to tell "you sent me something that is not an ARN" from "that
//! resource is gone", because only the second is worth retrying or backfilling.
//!
//! One guard and one wording for every operation that reads one, so none of them can drift
//! from the others: an operation differs only in the member name it passes in.

/// The ARN vendor (service namespace) field every ARN this service mints carries:
/// `smithy_query(query="service_info")` -> `awsService.arnNamespace`. An ARN of any other
/// vendor addresses another service's resource, so it names no resource of this one.
pub const ARN_VENDOR: &str = "dms";

/// The model's name for the member that carries a replication task's ARN, shared by every
/// operation addressed by one (`StopReplicationTask`, `StartReplicationTask`,
/// `DeleteReplicationTask`, `DescribeTableStatistics`, …). A refusal names the member as
/// the model spells it, not as the wire lowerCamels it.
pub const REPLICATION_TASK_ARN_MEMBER: &str = "ReplicationTaskArn";

/// What DMS answers a member documented as an ARN whose value is not written as one.
///
/// Fixed text — "Invalid value " and " for " — around two variable parts, both of which
/// come from the request: the value the caller sent, exactly as sent, and the name of the
/// member that carried it. The sentence is a verdict on the REQUEST, so it says nothing
/// about what the account holds.
pub fn invalid_arn_value_message(member: &str, value: &str) -> String {
    format!("Invalid value {value} for {member}")
}

/// What DMS answers a replication-task ARN that is written as one but names no replication
/// task of the account.
///
/// Fixed text — the prefix "Replication Task ARN:" with no space after the colon, and the
/// suffix " does not exist" — around the ARN the request carried, exactly as carried.
/// `StartReplicationTask` words this same verdict differently and states its own sentence
/// in its own handler; every other operation addressed by a replication-task ARN answers
/// this one.
pub fn replication_task_not_found_message(arn: &str) -> String {
    format!("Replication Task ARN:{arn} does not exist")
}

/// Refuse `value` when it is not written as an ARN of this service at all, so an
/// operation's store lookup is only ever reached by a value that could name one of its
/// resources.
///
/// The refusal is a parameter-value fault — HTTP 400 with the error code
/// `InvalidParameterValueException` — which this service's model declares for no
/// operation, so it travels the handler's non-modelled refusal path
/// ([`crate::scaffolded::Scaffolded::invalid_parameter_value`]) rather than being squeezed
/// into the generic validation channel or reported as the absent resource it is not.
///
/// Generic over the operation's modelled error enum, so each operation calls it with its
/// own error channel and the name of its own member.
pub fn check_arn_member<E>(
    member: &str,
    value: &str,
) -> Result<(), crate::scaffolded::Scaffolded<E>> {
    if ::service_common::arn::is_resource_arn_of(value, ARN_VENDOR) {
        return Ok(());
    }
    Err(crate::scaffolded::Scaffolded::invalid_parameter_value(
        invalid_arn_value_message(member, value),
    ))
}
