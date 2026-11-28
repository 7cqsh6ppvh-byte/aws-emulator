// SPDX-License-Identifier: CC0-1.0

//! WHERE a proxy sits in the account's network: the VPC its subnets belong to, and the
//! Availability Zone each of those subnets lies in.
//!
//! A subnet is not this service's resource. A client builds its network with
//! `ec2:CreateVpc`/`ec2:CreateSubnet`, or uses the default VPC Amazon EC2 holds in every
//! Region of the account, and then names those subnets in
//! `CreateProxyRequest$networkConfiguration`. So whether a subnet exists at all, which VPC
//! it belongs to and which zone it lies in are EC2's to say, and this module ASKS — through
//! the one reading of that question this endpoint already has, the Elastic Load Balancing v2
//! resolver (`…elasticloadbalancingv2…::state::network`), which its Classic sibling resolves
//! a load balancer's placement through too. Nothing about a subnet is held or derived here.
//!
//! The three answers it can give, and what each means for a create:
//!
//! * RESOLVED — the proxy is placed in exactly those subnets, reporting the VPC they all
//!   belong to and both identities of each subnet's zone as EC2 reports them;
//! * ABSENT — EC2 says the account holds no subnet for an id the request named, so there is
//!   no placement to store: the create is REFUSED, relaying the sentence EC2 worded about
//!   that id;
//! * UNKNOWN — there was no EC2 to ask. Nothing is known, and nothing is refused on that
//!   silence either: the proxy is created and the members that placement would have filled
//!   are left unreported rather than invented — no VPC, and an empty zone list, which is
//!   what `availabilityZones` being `@required` asks for (a list that is present) without
//!   claiming a zone for a subnet nobody confirmed.
//!
//! The resolution happens ONCE, when the proxy is created, and its result is stored on the
//! proxy — so every later read of that proxy reports the same placement, which is what
//! `GetProxy` and `ListProxies` answering from state means.

use ::smithy_server_runtime::OperationContext;

use crate::ops::types::{
    ProxyNetworkConfiguration, ProxyNetworkUserConfiguration, ProxyVpcConfiguration, SubnetAndZone,
};

use ::service_com_amazonaws_elasticloadbalancingv2_elasticloadbalancing_v10::state::network as elb;

/// The `networkConfiguration` a proxy created with `requested` is stored and reported with,
/// or the sentence the create is refused with when EC2 holds no subnet for an id it named.
///
/// The IP configuration is the one the request submitted — it is the caller's own choice of
/// addressability, not a fact about the account — and the VPC configuration is the requested
/// security groups plus the subnets as EC2 resolved them (see the module docs).
pub async fn resolve_network_configuration(
    ctx: &OperationContext<'_>,
    region: &str,
    requested: &ProxyNetworkUserConfiguration,
) -> Result<ProxyNetworkConfiguration, String> {
    let subnet_ids: Vec<String> = requested
        .vpc_configuration
        .subnets
        .iter()
        .map(|subnet| subnet.subnet_id.clone())
        .collect();

    let resolved = match elb::resolve_subnets(ctx, region, &subnet_ids).await {
        elb::SubnetLookup::Resolved(resolved) => resolved,
        // EC2 named the ids it holds no subnet for; that sentence is what the caller has to
        // act on, so it is relayed rather than restated.
        elb::SubnetLookup::Absent(refusal) => return Err(refusal.reported_message()),
        elb::SubnetLookup::Unknown => return Ok(placement_unknown(requested)),
    };
    // An Availability Zone has two identifiers and only EC2 holds the pairing, so the
    // account-independent one is read from EC2 as well.
    let zone_ids = elb::zone_ids_of_subnets(ctx, region, &subnet_ids).await;
    // What EC2 reported, by subnet id, so the walk below is one lookup per requested subnet
    // rather than a scan of the answer for each of them.
    let reported: ::std::collections::BTreeMap<&str, &elb::SubnetFacts> = resolved
        .iter()
        .map(|facts| (facts.subnet_id.as_str(), facts))
        .collect();

    let mut availability_zones: Vec<SubnetAndZone> = Vec::with_capacity(subnet_ids.len());
    for subnet_id in &subnet_ids {
        let Some(facts) = reported.get(subnet_id.as_str()) else {
            continue;
        };
        // `zoneId` is `@required`, and the two identities name ONE zone: with no id reported
        // the zone is named by the name EC2 did report, and a subnet EC2 reports no zone for
        // at all contributes no entry rather than one naming a zone nobody named.
        let zone_name = facts.availability_zone.clone();
        let Some(zone_id) = zone_ids
            .get(subnet_id)
            .cloned()
            .or_else(|| zone_name.clone())
        else {
            continue;
        };
        availability_zones.push(SubnetAndZone {
            subnet_id: subnet_id.clone(),
            zone_id,
            zone_name,
        });
    }

    Ok(ProxyNetworkConfiguration {
        ip_configuration: requested.ip_configuration.clone(),
        vpc_configuration: ProxyVpcConfiguration {
            vpc_id: common_vpc(&resolved),
            availability_zones,
            security_groups: requested.vpc_configuration.security_groups.clone(),
        },
    })
}

/// The `networkConfiguration` of a proxy created where there was no EC2 to ask: the IP
/// configuration and security groups the request submitted, and nothing about the network
/// the subnets live in — no VPC and no zone, because nothing was learned about either.
fn placement_unknown(requested: &ProxyNetworkUserConfiguration) -> ProxyNetworkConfiguration {
    ProxyNetworkConfiguration {
        ip_configuration: requested.ip_configuration.clone(),
        vpc_configuration: ProxyVpcConfiguration {
            vpc_id: None,
            availability_zones: Vec::new(),
            security_groups: requested.vpc_configuration.security_groups.clone(),
        },
    }
}

/// The VPC every resolved subnet belongs to, or `None` when they do not all belong to one —
/// and `None` when EC2 reported no VPC for any of them.
///
/// A proxy's network interfaces live in the subnets it is placed in and an interface belongs
/// to exactly one VPC, so subnets that do not agree on one name no single VPC the proxy could
/// report. `vpcId` is optional in the model, so it is then left unreported rather than
/// guessed from the first subnet.
fn common_vpc(resolved: &[elb::SubnetFacts]) -> Option<String> {
    let mut reported = resolved
        .iter()
        .filter_map(|subnet| subnet.vpc_id.as_deref());
    let first = reported.next()?;
    reported
        .all(|vpc_id| vpc_id == first)
        .then(|| first.to_string())
}
