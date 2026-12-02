// SPDX-License-Identifier: CC0-1.0

//! The security groups on a mount target's NETWORK INTERFACE: how many of them one
//! interface may carry, and the two modelled refusals of a list that cannot go on it.
//!
//! A mount target is reached through an elastic network interface, and the groups a request
//! names are attached to THAT interface — so what bounds the list is not this service's own
//! quota but the account's Amazon VPC "Security groups per network interface" quota, which
//! is ADJUSTABLE ("Either delete some security groups or request that the account quota be
//! raised"). It is therefore read out of the store the service that owns quotas answers
//! `GetServiceQuota` from, where an applied increase is recorded, rather than being a number
//! this service decides; where that store cannot be reached the published AWS default is
//! what the quota is in force at.
//!
//! The modelled list bound (`SecurityGroups`, `@length 0..100`) is the API ceiling the
//! request walk already applies; it is not the quota, which is smaller and is the reason
//! `SecurityGroupLimitExceeded` exists.
//!
//! WHICH groups the account has is Amazon EC2's answer, asked in
//! [`super::unknown_security_group`]; the sentence a group it holds none of is refused with
//! lives here, beside the quota's, so every operation that takes a mount target's
//! `SecurityGroups` refuses with the same two statements.

use crate::ops::types::{SecurityGroupLimitExceeded, SecurityGroupNotFound};

/// The Service Quotas service code the account's Amazon VPC quotas are published under.
const VPC_QUOTA_SERVICE_CODE: &str = "vpc";

/// The `QuotaCode` of "Security groups per network interface" — "the maximum number of
/// security groups per network interface" — in the account's Amazon VPC quotas.
const SECURITY_GROUPS_PER_INTERFACE_QUOTA: &str = "L-2AFB9258";

/// The value that quota is in force at where this emulator cannot read the account's own:
/// an engine with no Service Quotas store mounted, or one whose catalog does not publish the
/// row. It is AWS's published DEFAULT value for the same quota ("Security groups per network
/// interface: 5", Amazon VPC Quotas), so the ceiling is the account's wherever the account
/// can be asked and the published default otherwise.
const SECURITY_GROUPS_PER_INTERFACE_DEFAULT: usize = 5;

/// How many security groups ONE elastic network interface of this account may carry in
/// `region`: the value the account's "Security groups per network interface" quota is in
/// force at. A value below one would leave no interface configurable at all, so the floor
/// is one group.
pub fn security_groups_per_interface<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
) -> usize {
    let applied = ::service_com_amazonaws_servicequotas_servicequotasv20190624::state::service_state(
        engine,
    )
    .and_then(|quotas| {
        quotas.lock().applied_value(
            region,
            VPC_QUOTA_SERVICE_CODE,
            SECURITY_GROUPS_PER_INTERFACE_QUOTA,
            None,
        )
    });
    applied
        .filter(|value| value.is_finite() && *value >= 1.0)
        .map_or(SECURITY_GROUPS_PER_INTERFACE_DEFAULT, |value| {
            value as usize
        })
}

/// The sentence `SecurityGroupLimitExceeded` carries. The whole statement is FIXED text: it
/// names neither the request's groups nor the limit in force, so it is the same sentence
/// whatever the account's quota is and whatever the request asked for.
const SECURITY_GROUP_LIMIT_EXCEEDED_MESSAGE: &str =
    "The maximum number of security groups per interface has been reached.";

/// The modelled refusal of a request that names more security groups for one mount target's
/// network interface than [`security_groups_per_interface`] allows.
///
/// Every operation that takes a mount target's `SecurityGroups` refuses with this one
/// sentence, and refuses BEFORE it writes anything, so the set in effect stays the set the
/// last accepted request left.
pub fn security_group_limit_exceeded() -> SecurityGroupLimitExceeded {
    SecurityGroupLimitExceeded {
        error_code: "SecurityGroupLimitExceeded".to_string(),
        message: Some(SECURITY_GROUP_LIMIT_EXCEEDED_MESSAGE.to_string()),
    }
}

/// The modelled refusal of a request naming a security group the account's network holds
/// none of for this mount target: "Returned if one of the specified security groups doesn't
/// exist in the subnet's virtual private cloud (VPC)."
///
/// The statement's only variable part is the identifier the REQUEST named, which is the one
/// the caller has to be told about; the group is named in the same words the owner of
/// security groups states an identifier it holds nothing for in.
pub fn security_group_not_found(group_id: &str) -> SecurityGroupNotFound {
    SecurityGroupNotFound {
        error_code: "SecurityGroupNotFound".to_string(),
        message: Some(format!("The security group '{group_id}' does not exist")),
    }
}
