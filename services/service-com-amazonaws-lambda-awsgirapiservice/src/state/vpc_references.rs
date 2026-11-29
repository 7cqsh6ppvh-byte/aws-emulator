// SPDX-License-Identifier: CC0-1.0

//! Whether the subnets and security groups a function's VPC configuration NAMES are
//! references Amazon EC2 can resolve at all.
//!
//! "To connect a function to a VPC, Lambda creates an elastic network interface for each
//! subnet in your function's VPC configuration" ([`VpcConfig`](crate::ops::types::VpcConfig)):
//! before Lambda can create anything it has to READ those resources, and it reads them the
//! only way anything reads them — from EC2, the service that owns subnets and security groups
//! (`service_common::network`). A reference EC2 refuses to read is a configuration that can
//! never be stood up, so the call that WRITES the configuration settles it first, before
//! anything is persisted, and relays what EC2 answered:
//!
//! ```text
//! Error occurred while DescribeSubnets. EC2 Error Code: InvalidSubnetID.NotFound. \
//! EC2 Error Message: The subnet ID 'subnet-00000000000000000' does not exist
//! ```
//!
//! Fixed text apart from the three parts EC2 decides — the read Lambda made, the code EC2
//! answered and EC2's own sentence, which names the value from the request. Neither half is
//! the message on its own: the sentence without the clause is EC2's refusal passed off as this
//! service's own, and the clause without the sentence names nothing the caller sent. The
//! refusal is Lambda's modelled `InvalidParameterValueException` (400), which is what makes a
//! mistyped reference a permanent input error rather than something a client retries.
//!
//! ORDER. The questions are asked in EC2's own order, which is the order the answers carry
//! information in: a value EC2 cannot READ as an id of its kind names no resource of ANY
//! account, so every reference is judged on that first — EC2 answers `Invalid<Kind>.Malformed`
//! for one before it looks any id up — and only then is each remaining reference looked up in
//! the account's own inventory, the subnets the interfaces would be placed in before the
//! groups those interfaces would carry.
//!
//! Nothing is refused on evidence this emulator does not have: an engine carrying no EC2
//! inventory resolves nothing and refuses nothing, exactly as the placement of the interfaces
//! themselves does ([`super::vpc_interfaces`]). A configuration that attaches the function to
//! nothing — no member, or the empty lists that "remove the function's VPC configuration" —
//! names no reference and is never refused for one.
//!
//! LOCKING. The EC2 store's guard is taken for the resolution and dropped before returning,
//! after this service's own; the order is the one [`super::vpc_interfaces`] states.

use ::service_com_amazonaws_ec2_amazonec2::scaffolded::Scaffolded as Ec2Refusal;
use ::service_com_amazonaws_ec2_amazonec2::state as ec2;

use crate::ops::types::VpcConfig;

/// The EC2 read that resolves the subnets a configuration names.
const DESCRIBE_SUBNETS: &str = "DescribeSubnets";

/// The EC2 read that resolves the security groups a configuration names.
const DESCRIBE_SECURITY_GROUPS: &str = "DescribeSecurityGroups";

/// The sentence Lambda refuses a configuration with whose references EC2 would not resolve,
/// or `None` when every reference resolves — or when nothing of the kind can be shown (see
/// the module docs).
///
/// A READ of EC2's inventory: it decides, and changes nothing about this function. The caller
/// refuses with the modelled `InvalidParameterValueException` and persists nothing, which is
/// what makes the refusal and the attachment the only two outcomes of such a request.
#[must_use]
pub fn unresolvable_vpc_config<Eng: Send + Sync + 'static>(
    engine: &Eng,
    region: &str,
    vpc_config: &VpcConfig,
) -> Option<String> {
    let subnet_ids = super::vpc_interfaces::attached_subnets(Some(vpc_config)).unwrap_or_default();
    let group_ids = super::vpc_interfaces::security_group_ids(Some(vpc_config));
    if subnet_ids.is_empty() && group_ids.is_empty() {
        return None;
    }
    let state = ec2::service_state(engine)?;
    let mut store = state.lock();
    // The ambient default network of this Region, materialised exactly as EC2's own reads
    // materialise it, so this resolution answers what `DescribeSubnets` and
    // `DescribeSecurityGroups` would answer rather than a narrower account.
    store.ensure_default_network(region);

    // A value EC2 cannot read as a security group id at all — outside the printed id form, or
    // a long-form id whose obfuscated identifier EC2 never issued
    // (`ComAmazonawsEc2Amazonec2State::security_group_id_is_readable`) — names no group of any
    // account, so it is answered before any lookup.
    if let Some(unreadable) = group_ids
        .iter()
        .find(|group_id| !store.security_group_id_is_readable(group_id))
    {
        return relayed(
            DESCRIBE_SECURITY_GROUPS,
            ec2::invalid_group_id_malformed(unreadable),
        );
    }
    // Then the lookups, in the account's inventory for THIS Region: a subnet belongs to one
    // VPC, which belongs to one Region, and EC2 is reached through a regional endpoint.
    if let Some(unknown) = subnet_ids.iter().find(|subnet_id| {
        store
            .subnets
            .get(subnet_id.as_str())
            .is_none_or(|subnet| !store.vpc_is_in_region(subnet.vpc_id.as_deref(), region))
    }) {
        return relayed(DESCRIBE_SUBNETS, ec2::invalid_subnet_id_not_found(unknown));
    }
    if let Some(unknown) = group_ids.iter().find(|group_id| {
        store
            .security_groups
            .get(group_id.as_str())
            .is_none_or(|group| !store.vpc_is_in_region(group.vpc_id.as_deref(), region))
    }) {
        return relayed(
            DESCRIBE_SECURITY_GROUPS,
            ec2::invalid_group_not_found(unknown),
        );
    }
    None
}

/// Lambda's sentence around the refusal `refusal` that EC2 answered the read `call` with.
///
/// The code and the sentence are EC2's own, built by EC2's own refusal — so the relayed text
/// cannot drift from what a client calling EC2 directly would be told — and `None` for a
/// refusal that carries no code at all, which none of the three EC2 builders used here is.
fn relayed(call: &str, refusal: Ec2Refusal<()>) -> Option<String> {
    let Ec2Refusal::ServiceError(error) = refusal else {
        return None;
    };
    Some(format!(
        "Error occurred while {call}. EC2 Error Code: {}. EC2 Error Message: {}",
        error.code, error.message
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The relayed sentence is fixed text around the read Lambda made and the code and
    /// sentence EC2 answered — one row per refusal this resolution can relay, each built from
    /// EC2's own refusal of a value from the request.
    #[test]
    fn the_relayed_sentence_states_the_read_the_code_and_ec2s_own_sentence() {
        // (case, the read, EC2's refusal of it, the code and sentence it carries)
        let rows: Vec<(&str, &str, Ec2Refusal<()>, &str, String)> = vec![
            (
                "a value that is no security group id at all",
                DESCRIBE_SECURITY_GROUPS,
                ec2::invalid_group_id_malformed("sg-not-an-id"),
                "InvalidGroupId.Malformed",
                "Invalid id: \"sg-not-an-id\"".to_string(),
            ),
            (
                "a subnet the account does not have",
                DESCRIBE_SUBNETS,
                ec2::invalid_subnet_id_not_found("subnet-00000000000000001"),
                "InvalidSubnetID.NotFound",
                "The subnet ID 'subnet-00000000000000001' does not exist".to_string(),
            ),
            (
                "a group the account does not have",
                DESCRIBE_SECURITY_GROUPS,
                ec2::invalid_group_not_found("sg-00000000000000001"),
                "InvalidGroup.NotFound",
                "The security group 'sg-00000000000000001' does not exist".to_string(),
            ),
        ];
        for (case, call, refusal, code, sentence) in rows {
            let expected = format!(
                "Error occurred while {call}. EC2 Error Code: {code}. EC2 Error Message: \
                 {sentence}"
            );
            let stated = relayed(call, refusal);
            assert_eq!(
                stated,
                Some(expected.clone()),
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}
