// SPDX-License-Identifier: CC0-1.0

//! THE HOP: placing the elastic network interface a DB INSTANCE answers on, in the service
//! that OWNS network interfaces.
//!
//! A DB instance is placed in a DB subnet group — the one the request named, its DB cluster's,
//! or the account's `default` group — and a DB instance placed in one is ON the account's
//! network: it holds an address of a subnet of that group, and that address is what the DNS of
//! the group's VPC answers the instance's own endpoint name with
//! ([`super::vpc_instance_names`]).
//!
//! A network interface is not a resource of this service: it is Amazon EC2's. So it is CREATED
//! THERE, over the same in-process callback the subnets of a DB subnet group are resolved
//! through ([`super::ec2_subnets`], whose client builder this module shares) — an interface
//! this service only named would hold no address of the account's network, answer no
//! `DescribeNetworkInterfaces`, and give the instance's endpoint name nothing to resolve to.
//!
//! What a create places is ONE interface, in the subnet of the group that lies in the zone the
//! instance was placed in ([`placement_subnet`]), carrying the instance's own
//! `VpcSecurityGroupIds` so the groups the caller named really govern its traffic. The ADDRESS
//! it holds is the OWNER's to assign out of the subnet's range — "if you don't specify an IPv4
//! address, Amazon EC2 selects one for you from the subnet's IPv4 CIDR range"
//! (`CreateNetworkInterfaceRequest$PrivateIpAddress`) — and the create reads it back off the
//! answer, so the address this service reports is one that subnet really has free and two
//! instances in one subnet are given two different ones. The VPC is read off the same answer:
//! it is the VPC the instance's names are answered inside, and a placement EC2 could not
//! resolve leaves the instance with none recorded rather than with one this service chose.
//!
//! The interface exists FOR the instance, so the delete that takes the instance away releases
//! it again ([`release_instance_interface`]) — in the same owner, over the same hop — which is
//! what lets the caller take its own subnets and VPC away afterwards.
//!
//! Called with this service's store RELEASED, so no guard is held across the hop. A hop that
//! could not be made is evidence of nothing and gates no create: the instance keeps the
//! placement the request named and simply holds no interface in that subnet.

/// The network interface Amazon EC2 created for one DB instance, as EC2 reported it.
#[derive(Debug, Clone)]
pub struct VpcNetworkInterface {
    /// `NetworkInterface$NetworkInterfaceId`: the id the teardown releases.
    pub interface_id: String,
    /// `NetworkInterface$PrivateIpAddress` — the address EC2 assigned out of the subnet's
    /// range, which is the address the instance's endpoint name is answered with inside the
    /// VPC.
    pub private_address: String,
    /// `NetworkInterface$VpcId`: the VPC the instance's DB subnet group sits in, which is the
    /// VPC its endpoint name is answered inside.
    pub vpc_id: String,
}

/// The description the network interface of a DB instance carries: a sentence naming the
/// service that created it and the instance that answers on it, which is what a client
/// reconciling an instance against the owner of network interfaces recognises it by.
///
/// The identifier is the STORED instance's, never a value read off the request, so no
/// caller-supplied text reaches another service's record unfolded.
#[must_use]
pub fn instance_interface_description(identifier: &str) -> String {
    format!("RDS created network interface for DB instance {identifier}")
}

/// How many of an instance's `VpcSecurityGroupIds` one placement carries: the ceiling the owner
/// of network interfaces holds ONE interface's group list to, so the work of this hop is bounded
/// by this constant rather than by the length of list a caller sent — and a list longer than
/// that is not carried further, since the owner refuses a placement naming more groups than an
/// interface may hold and the instance would then be left with no interface at all.
const MAX_INTERFACE_SECURITY_GROUPS: usize = 5;

/// The subnet of `group` a DB instance placed in the Availability Zone `zone` holds its
/// interface in: the group's subnet that lies in that zone, and otherwise the first subnet the
/// group names.
///
/// A DB instance sits in exactly one subnet of its group, and the zone it reports is the zone
/// of that subnet ([`super::db_subnet_group_covers_zone`] is what refuses a zone the group
/// covers no subnet in), so the subnet is chosen by the zone the instance was placed in. A
/// group this service holds no subnet of — one whose subnets EC2 could not be asked about —
/// names no subnet to place anything in.
#[must_use]
pub fn placement_subnet(group: &super::DbSubnetGroupRecord, zone: &str) -> Option<String> {
    group
        .subnet_zones
        .iter()
        .find(|(_, in_zone)| in_zone.eq_ignore_ascii_case(zone))
        .map(|(subnet_id, _)| subnet_id.clone())
        .or_else(|| group.subnet_ids.first().cloned())
}

/// Place the network interface the DB instance `record` answers on, and answer with what
/// Amazon EC2 reported: the interface id, the address it assigned out of the subnet's range and
/// the VPC it reported the subnet in.
///
/// Called by the create that is about to STORE `record`, with no guard held — the store is
/// taken, for the DB subnet group the instance is placed in, and released before the hop — so
/// the instance carries its address from the moment it is stored.
///
/// `None` — nothing placed — for an instance in a DB subnet group this service holds no subnet
/// of, for an emulator with no EC2 to ask, and for an answer EC2 could not give: the instance
/// then holds no address of the account's network rather than one this service chose, and
/// nothing is refused on it.
pub async fn place_instance_interface(
    state: &::engine::ServiceState<super::ComAmazonawsRdsAmazonrdsv19State>,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    record: &super::DbInstanceRecord,
) -> Option<VpcNetworkInterface> {
    // Read under ONE guard, taken and dropped before the hop: a lock held across an await
    // would make this future non-`Send`.
    let subnet_id = {
        let store = state.lock();
        let group = record
            .db_subnet_group_name
            .as_deref()
            .and_then(|named| store.resolve_db_subnet_group(&record.region, named))?;
        placement_subnet(&group, &record.availability_zone)?
    };
    let groups: Vec<String> = record
        .vpc_security_group_ids
        .iter()
        .take(MAX_INTERFACE_SECURITY_GROUPS)
        .cloned()
        .collect();
    let client = super::ec2_subnets::ec2(ctx, &record.region)?;
    let mut request = client
        .create_network_interface()
        .subnet_id(&subnet_id)
        .description(instance_interface_description(&record.identifier));
    for group_id in &groups {
        request = request.groups(group_id);
    }
    match request.send().await {
        // The identifier EC2 minted, the address it assigned and the VPC it reports the
        // interface in, read off its own answer: this service records the interface the owner
        // of network interfaces holds and never a value of its own.
        Ok(output) => output.network_interface.and_then(|interface| {
            Some(VpcNetworkInterface {
                interface_id: interface.network_interface_id?,
                private_address: interface.private_ip_address?,
                vpc_id: interface.vpc_id?,
            })
        }),
        Err(error) => {
            // At `warn`: an instance holding no interface on the caller's network is worth
            // seeing, and this IS why — its endpoint name then resolves to nothing in the VPC.
            ::tracing::warn!(
                region = %record.region,
                identifier = %record.identifier,
                %subnet_id,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the network interface for a DB instance could not be created in EC2"
            );
            None
        }
    }
}

/// Release the network interface this service placed for a DB instance: delete it in the
/// service that OWNS network interfaces.
///
/// The interface exists FOR one instance — nothing else of the account was ever given it — so
/// the delete that takes the instance away takes its interface with it: one left behind would
/// go on occupying an address of the caller's subnet and go on blocking the caller's own
/// `DeleteSubnet` with `DependencyViolation`. The identifier is the one the create recorded off
/// EC2's own answer, so this deletes the interface EC2 minted and never a value of this
/// service's own.
///
/// An interface the owner still holds — it could not be asked, or it refused the delete — is
/// logged rather than reported back: the instance it belonged to is gone by then, so there is
/// no record left to name it and nothing for a caller to reconcile against.
pub async fn release_instance_interface(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    interface_id: &str,
) {
    if interface_id.is_empty() {
        return;
    }
    let Some(client) = super::ec2_subnets::ec2(ctx, region) else {
        return;
    };
    if let Err(error) = client
        .delete_network_interface()
        .network_interface_id(interface_id)
        .send()
        .await
    {
        ::tracing::warn!(
            %region,
            %interface_id,
            error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
            "the network interface of a DB instance could not be deleted in EC2"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::std::collections::BTreeMap;

    /// A DB subnet group holding `subnets` as `(subnet id, zone)` pairs.
    fn group(subnets: &[(&str, &str)]) -> super::super::DbSubnetGroupRecord {
        let mut record = super::super::DbSubnetGroupRecord::account_default("us-west-2");
        record.subnet_ids = subnets.iter().map(|(id, _)| (*id).to_string()).collect();
        record.subnet_zones = subnets
            .iter()
            .map(|(id, zone)| ((*id).to_string(), (*zone).to_string()))
            .collect::<BTreeMap<String, String>>();
        record
    }

    /// RULE: the subnet an instance's interface is placed in is the group's subnet in the zone
    /// the instance was placed in, and the first subnet the group names where the group covers
    /// no subnet in that zone at all.
    #[test]
    fn the_placement_subnet_is_the_groups_subnet_in_the_instances_zone() {
        let covered = group(&[
            ("subnet-1a", "us-west-2a"),
            ("subnet-1b", "us-west-2b"),
            ("subnet-1c", "us-west-2c"),
        ]);
        // The rows span what the choice generalises over: each zone the group covers, the
        // spelling of the zone, a zone it covers no subnet in, and a group with no subnet at
        // all.
        let rows: &[(&str, &super::super::DbSubnetGroupRecord, &str, Option<&str>)] = &[
            ("the first zone", &covered, "us-west-2a", Some("subnet-1a")),
            ("another zone", &covered, "us-west-2b", Some("subnet-1b")),
            ("the last zone", &covered, "us-west-2c", Some("subnet-1c")),
            (
                "the zone upper-cased",
                &covered,
                "US-WEST-2B",
                Some("subnet-1b"),
            ),
            (
                "a zone the group covers no subnet in",
                &covered,
                "us-west-2d",
                Some("subnet-1a"),
            ),
        ];
        for (case, group, zone, expected) in rows {
            let chosen = placement_subnet(group, zone);
            assert_eq!(
                chosen.as_deref(),
                *expected,
                "case {case:?}: expected the subnet {expected:?}, got {chosen:?}"
            );
        }
        let empty = group(&[]);
        let chosen = placement_subnet(&empty, "us-west-2a");
        assert_eq!(
            chosen, None,
            "case \"a group this service holds no subnet of\": expected no subnet, got {chosen:?}"
        );
    }

    /// RULE: the description an instance's interface carries names this service and the
    /// instance, so the owner of network interfaces can be asked which interface belongs to
    /// which DB instance.
    #[test]
    fn an_instance_interface_names_its_db_instance() {
        // The rows span the identifiers a DB instance carries.
        for (case, identifier) in [
            ("a short identifier", "db"),
            ("a hyphenated identifier", "orders-prod-1"),
        ] {
            let described = instance_interface_description(identifier);
            assert!(
                described.contains(identifier) && described.starts_with("RDS created network"),
                "case {case:?}: expected a description naming the DB instance {identifier:?}, \
                 got {described:?}"
            );
        }
    }
}
