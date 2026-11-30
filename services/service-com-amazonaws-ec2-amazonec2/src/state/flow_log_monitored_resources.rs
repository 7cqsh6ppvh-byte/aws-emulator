// SPDX-License-Identifier: CC0-1.0

//! WHAT a flow log monitors: whether a `ResourceIds` entry is an id of the resource kind the
//! request's `ResourceType` names, and the refusal for one that is not.
//!
//! "The IDs of the resources to monitor" (`CreateFlowLogsRequest$ResourceIds`) and "the type
//! of resource to monitor" (`$ResourceType`) describe ONE resource together: the type says
//! which kind of resource the ids name, so an entry carrying the id of a DIFFERENT kind
//! describes no resource at all — the two members cannot both be honoured. That is a fact of
//! the REQUEST, decided before any store is consulted, so it is refused as a parameter fault
//! ([`flow_log_resource_id_is_not_of_its_type`]) rather than reported as a resource of the
//! named kind that happens to be absent: a caller told its VPC does not exist would create
//! one, while the request it has to repair is the type it asked for.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there.

use super::*;

/// The id PREFIX the resource kind `resource_type` is minted with — a `FlowLogsResourceType`
/// member (`smithy_query(query="shape",shape="FlowLogsResourceType")`) — or `None` for a kind
/// whose ids this service neither mints nor holds.
///
/// Each prefix is the one this crate already mints and reads that resource's ids by, so the
/// form a flow log's monitored resource is held to is the form every other operation of that
/// resource holds it to. The three Cloud WAN members (`CoreNetwork`, `CoreNetworkEdge`,
/// `CoreNetworkAttachment`) name resources of another service, whose id form this model
/// publishes nowhere, so no form is asserted for them and an entry under one of them is left
/// to the resource lookup.
pub fn flow_log_resource_type_id_prefix(resource_type: &str) -> Option<&'static str> {
    match resource_type {
        "VPC" => Some(VPC_ID_PREFIX),
        "Subnet" => Some(SUBNET_ID_PREFIX),
        "NetworkInterface" => Some(NETWORK_INTERFACE_ID_PREFIX),
        "TransitGateway" => Some(TRANSIT_GATEWAY_ID_PREFIX),
        "TransitGatewayAttachment" => Some(TRANSIT_GATEWAY_ATTACHMENT_ID_PREFIX),
        "RegionalNatGateway" => Some(NAT_GATEWAY_ID_PREFIX),
        _ => None,
    }
}

/// Whether `resource_id` is an id of the resource kind `resource_type` names.
///
/// The id has to carry that kind's own prefix and one of the two id forms EC2 issues
/// ([`prefixed_id_is_well_formed`]), which is how every operation of that resource reads one.
/// A kind this service asserts no id form for ([`flow_log_resource_type_id_prefix`]) admits
/// every value here, so nothing is refused on a form that is not published.
pub fn flow_log_resource_id_names_its_type(resource_type: &str, resource_id: &str) -> bool {
    match flow_log_resource_type_id_prefix(resource_type) {
        None => true,
        Some(prefix) => prefixed_id_is_well_formed(prefix, resource_id),
    }
}

/// Refuse a `CreateFlowLogs` whose `ResourceIds` carries an entry that is no id of the kind
/// `ResourceType` names: HTTP 400 [`INVALID_PARAMETER`] — the code EC2 answers a request whose
/// own members cannot be honoured together, which is what a recorded refusal of a monitored
/// resource id given under another resource type carries. That refusal's sentence is the
/// template below: the fixed `Invalid Resource id `, the entry at fault, the fixed
/// ` for resource-type ` and the type the request asked for — so both variable parts come from
/// the request and none of them from any one call.
///
/// The two members the caller has to bring into agreement are the two the sentence names; the
/// echo is bounded the way every refusal of this crate bounds a value the caller chose the
/// length of ([`echoed_resource_id`]).
pub fn flow_log_resource_id_is_not_of_its_type<E>(
    resource_type: &str,
    resource_id: &str,
) -> Scaffolded<E> {
    Scaffolded::service_error(
        INVALID_PARAMETER,
        400,
        format!(
            "Invalid Resource id {id} for resource-type {resource_type}",
            id = echoed_resource_id(resource_id),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An id is read against the kind the request asked for, and nothing else.
    #[test]
    fn a_monitored_resource_id_is_read_against_the_type_the_request_asked_for() {
        // (case, resource type, resource id, whether it names that kind's resource)
        let cases: [(&str, &str, &str, bool); 12] = [
            ("a VPC id under VPC", "VPC", "vpc-0123456789abcdef0", true),
            ("a short-form VPC id under VPC", "VPC", "vpc-01234567", true),
            ("a subnet id under VPC", "VPC", "subnet-0123456789abcdef0", false),
            ("a VPC id under Subnet", "Subnet", "vpc-0123456789abcdef0", false),
            ("a subnet id under Subnet", "Subnet", "subnet-01234567", true),
            (
                "an interface id under NetworkInterface",
                "NetworkInterface",
                "eni-0123456789abcdef0",
                true,
            ),
            (
                "a transit gateway attachment id under TransitGateway",
                "TransitGateway",
                "tgw-attach-0123456789abcdef0",
                false,
            ),
            (
                "a transit gateway attachment id under TransitGatewayAttachment",
                "TransitGatewayAttachment",
                "tgw-attach-0123456789abcdef0",
                true,
            ),
            (
                "a NAT gateway id under RegionalNatGateway",
                "RegionalNatGateway",
                "nat-0123456789abcdef0",
                true,
            ),
            ("no id at all under VPC", "VPC", "vpc-bogus", false),
            ("an empty value under VPC", "VPC", "", false),
            // A kind whose id form this model publishes nowhere: nothing is refused on it.
            (
                "a core network id under CoreNetwork",
                "CoreNetwork",
                "core-network-0123456789abcdef0",
                true,
            ),
        ];
        for (case, resource_type, resource_id, expected) in cases {
            let actual = flow_log_resource_id_names_its_type(resource_type, resource_id);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual} for {resource_id:?}"
            );
        }
    }
}
