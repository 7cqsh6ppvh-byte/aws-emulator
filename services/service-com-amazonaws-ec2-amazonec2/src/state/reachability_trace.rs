// SPDX-License-Identifier: CC0-1.0

//! Tracing a Reachability Analyzer PATH: whether the destination is reachable from the source,
//! read off the security groups, the network ACLs and the routes the account actually holds.
//!
//! "Reachability Analyzer is a configuration analysis tool that enables you to perform
//! connectivity testing between a source resource and a destination resource in your virtual
//! private clouds" (Amazon VPC Reachability Analyzer guide): the verdict
//! `NetworkInsightsAnalysis$NetworkPathFound` is a function of the stored network, so it is
//! COMPUTED here from that state rather than reported as a result nothing produced. One
//! packet, described by the path (its protocol, its destination port and the two ends), is
//! taken through the components that can stop it, in the order a packet meets them:
//!
//! 1. the route the source subnet's route table has for the destination — without one the
//!    packet is not forwarded at all;
//! 2. the OUTBOUND rules of the source's security groups, which are "stateful" and so decide
//!    the forward direction alone (Amazon VPC User Guide, "Security groups");
//! 3. the source subnet's network ACL in the outbound direction, which is "stateless" and
//!    evaluates its numbered rules "in order, starting with the lowest numbered rule" (same
//!    guide, "Network ACLs");
//! 4. the destination subnet's network ACL in the inbound direction, by the same rule;
//! 5. the INBOUND rules of the destination's security groups.
//!
//! EVERY component the packet crosses is a hop of the forward path, whether it let the packet
//! through or stopped it: a network ACL on the path is reported as a `PathComponent` whose
//! `Component` names the ACL and whose `AclRule` is the first of its numbered entries that
//! matched, which is how a client learns WHICH rule admitted the packet and not only that one
//! did. The first component that admits nothing is what the analysis explains: the verdict is
//! `false` and the explanation names that component, so a caller learns WHERE the packet
//! stopped.
//!
//! One end of a path is not always an interface. "The ID or ARN of the source"
//! (`CreateNetworkInsightsPathRequest$Source`) may name a gateway of the VPC — an internet
//! gateway, a virtual private gateway, a transit gateway or its attachment, a peering
//! connection, a VPC endpoint or an endpoint service — and such an end carries no address,
//! subnet or security group of its own: what decides the packet there is the ROUTE the
//! interface's subnet holds to that gateway (a route to a gateway that carries nothing is a
//! blackhole and is no route at all), and then the interface's own groups and its subnet's ACL
//! in the one direction the packet crosses them. A path whose two ends this store cannot both
//! resolve — an end that is not a resource of this account — and a path scoped by a filter at
//! either end, which describes a different packet from the path's own members, are not traced
//! at all ([`PathTrace`] is `None`), and the analysis of such a path ends in the modelled
//! `failed` status carrying no result rather than a verdict about components nothing walked.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there.

use super::*;
use crate::ops::types::{
    AnalysisAclRule, AnalysisComponent, AnalysisRouteTableRoute, AnalysisSecurityGroupRule,
    Explanation, GroupIdentifier, NetworkAclEntry, NetworkInsightsPath, PathComponent, PortRange,
    Route,
};

/// The protocol number IPv4 carries TCP under (IANA "Protocol Numbers"), which is how a
/// network ACL entry names the protocol — "the protocol number. A value of `-1` means all
/// protocols" (`NetworkAclEntry$Protocol`) — while a security group rule names it by the word
/// [`IP_PROTOCOL_TCP`].
pub const PROTOCOL_NUMBER_TCP: i32 = 6;

/// The protocol number IPv4 carries UDP under (see [`PROTOCOL_NUMBER_TCP`]).
pub const PROTOCOL_NUMBER_UDP: i32 = 17;

/// The protocol number an ACL entry names the protocol `protocol` by, or `None` for a word
/// that is no protocol of the modelled `Protocol` catalog (`tcp`, `udp` —
/// `smithy_query(query="shape",shape="Protocol")`).
pub fn protocol_number(protocol: &str) -> Option<i32> {
    if protocol.eq_ignore_ascii_case(IP_PROTOCOL_TCP) {
        return Some(PROTOCOL_NUMBER_TCP);
    }
    if protocol.eq_ignore_ascii_case(IP_PROTOCOL_UDP) {
        return Some(PROTOCOL_NUMBER_UDP);
    }
    None
}

/// ONE END of a path, resolved against this store.
///
/// A path is analyzed BETWEEN resources, and what carries a packet at either end is a NETWORK
/// INTERFACE: it holds the address the packet leaves from or arrives at, the subnet whose route
/// table and network ACL apply to it, and the security groups whose rules do. An instance is
/// resolved to its own primary interface, which is where its address and groups live
/// ([`ComAmazonawsEc2Amazonec2State::instance_security_groups`]).
#[derive(Debug, Clone)]
pub struct PathEndpoint {
    /// The resource the path named, as the id the analysis reports it by.
    pub component_id: String,
    /// The network interface the packet leaves from or arrives at.
    pub network_interface_id: String,
    /// Its private IPv4 address.
    pub address: String,
    /// The subnet that interface sits in.
    pub subnet_id: String,
    /// The VPC that subnet belongs to.
    pub vpc_id: String,
    /// The security groups applied to that interface.
    pub security_groups: Vec<GroupIdentifier>,
}

/// What a trace of one path found.
#[derive(Debug, Clone)]
pub struct PathTrace {
    /// "Indicates whether the destination is reachable from the source"
    /// (`NetworkInsightsAnalysis$NetworkPathFound`).
    pub network_path_found: bool,
    /// "The components in the path from source to destination"
    /// (`$ForwardPathComponents`): the hops this trace walked, in the order the packet meets
    /// them, with the explanation of a packet that stopped attached to the hop it stopped at.
    pub forward_path_components: Vec<PathComponent>,
    /// "The explanations" (`$Explanations`) — empty for a packet that got through.
    ///
    /// Each one names the COMPONENT that stopped the packet, the packet's own fields and the
    /// code the published catalog gives that cause ([`EXPLANATION_ENI_SG_RULES_MISMATCH`] and
    /// the two beside it), which is what a client reads to find the misconfiguration.
    pub explanations: Vec<Explanation>,
}

/// Which direction of a component's rules a packet is being read against, as
/// `Explanation$Direction` and `AnalysisSecurityGroupRule$Direction` name it.
const DIRECTION_EGRESS: &str = "egress";

/// The ingress direction (see [`DIRECTION_EGRESS`]).
const DIRECTION_INGRESS: &str = "ingress";

/// `Explanation$ExplanationCode` for a packet no SECURITY GROUP rule of the network interface
/// admits — "the explanations. For more information, see Reachability Analyzer explanation
/// codes" (`NetworkInsightsAnalysis$Explanations`), whose published catalog names this one
/// `ENI_SG_RULES_MISMATCH`: the rules of the interface's groups and the packet do not meet.
pub const EXPLANATION_ENI_SG_RULES_MISMATCH: &str = "ENI_SG_RULES_MISMATCH";

/// `Explanation$ExplanationCode` for a packet a NETWORK ACL of the subnet denies — "describes
/// an explanation code for an unreachable path. For more information, see Reachability
/// Analyzer explanation codes" (`Explanation`), whose published catalog names this one
/// `SUBNET_ACL_RESTRICTION`: the subnet's ACL is what restricted the packet, and the entry
/// that matched first is reported beside it as `Explanation$AclRule`, with
/// `Explanation$Direction` saying which direction it was read in.
pub const EXPLANATION_SUBNET_ACL_RESTRICTION: &str = "SUBNET_ACL_RESTRICTION";

/// `Explanation$ExplanationCode` for a packet the subnet's route table forwards nowhere,
/// which that catalog names `NO_ROUTE_TO_DESTINATION`.
pub const EXPLANATION_NO_ROUTE_TO_DESTINATION: &str = "NO_ROUTE_TO_DESTINATION";

/// The whole address space of either family, which is what a packet's other end spans when
/// nothing narrows it: the end of a path that is a gateway carries no address of its own, so
/// the range the route to it forwards is what the rules on the path are read against, and a
/// route naming no range at all leaves the packet's other end unconstrained.
const EVERY_IPV4_ADDRESS: &str = "0.0.0.0/0";

/// Where the OTHER end of the packet is, as the rules on the path are read against it and as
/// an explanation reports it.
///
/// A path between two interfaces has ONE address at either end; an end that is a gateway has
/// a RANGE instead — the range the route to that gateway forwards — so both forms are carried
/// here and every rule is asked about whichever this end is.
#[derive(Debug, Clone)]
pub struct PacketPeer {
    /// The range the other end spans. A single address is the block that holds only it, so
    /// this is always a range the rules can be read against.
    pub block: String,
    /// The address itself, when the other end IS one address — `Explanation$Address` is "the
    /// IPv4 address, in CIDR notation" under a dotted-quad `@pattern`, so a range is reported
    /// through `$Cidrs` ("the CIDR ranges") rather than squeezed into it.
    pub address: Option<String>,
}

impl PacketPeer {
    /// The other end of a packet that is ONE address.
    fn at_address(address: &str) -> Self {
        let width = if ip_address_is_ipv6(address).unwrap_or(false) {
            128
        } else {
            32
        };
        Self {
            block: format!("{address}/{width}"),
            address: Some(address.to_string()),
        }
    }

    /// The other end of a packet that spans the range `block`.
    fn in_range(block: &str) -> Self {
        Self {
            block: block.to_string(),
            address: None,
        }
    }

    /// Does a rule whose own source or destination is the range `cidr` cover this end?
    ///
    /// One address is covered when the rule's range HOLDS it; a range is covered when the two
    /// share an address, since a path that spans a range is reachable when a packet of that
    /// range gets through.
    fn covered_by(&self, cidr: &str) -> bool {
        match self.address.as_deref() {
            Some(address) => cidr_block_contains_address(cidr, address),
            None => cidr_blocks_share_an_address(cidr, &self.block),
        }
    }

    /// What an explanation reports about this end: the address, for an end that is one, and
    /// the range otherwise.
    fn explain(&self, explanation: &mut Explanation) {
        match self.address.clone() {
            Some(address) => explanation.address = Some(address),
            None => explanation.cidrs = Some(vec![self.block.clone()]),
        }
    }
}

/// Do the ranges `left` and `right` share an address?
///
/// Read through [`cidr_block_bounds`], which clears the host bits of either base, so a range
/// a caller wrote with host bits set ("10.0.1.5/24") is the range it names — the same reading
/// [`cidr_block_contains_address`] gives the single-address question, so the two halves of
/// [`PacketPeer::covered_by`] cannot disagree about what a rule covers. Ranges of different
/// families share nothing, and a range this emulator cannot read shares nothing.
fn cidr_blocks_share_an_address(left: &str, right: &str) -> bool {
    match (cidr_block_bounds(left), cidr_block_bounds(right)) {
        (Some((left_ipv6, left_first, left_last)), Some((right_ipv6, right_first, right_last))) => {
            left_ipv6 == right_ipv6 && left_first <= right_last && right_first <= left_last
        }
        _ => false,
    }
}

/// ONE END of a path that is not an interface: a gateway of a VPC the packet enters or leaves
/// through.
///
/// Such an end holds no address, no subnet and no security group — "the ID or ARN of the
/// source" may name an internet gateway, a virtual private gateway, a transit gateway or one
/// of its attachments, a peering connection, a VPC endpoint or an endpoint service
/// ([`NETWORK_INSIGHTS_ENDPOINT_TYPES`]) — so all the trace needs of it is the id the analysis
/// reports it by, the route to it being what decides the packet
/// ([`ComAmazonawsEc2Amazonec2State::route_to_gateway`]).
#[derive(Debug, Clone)]
pub struct GatewayEndpoint {
    /// The resource the path named, as the id the analysis reports it by.
    pub component_id: String,
}

/// ONE END of a path as this store resolves it: the interface that carries the packet, or the
/// gateway it enters or leaves through.
#[derive(Debug, Clone)]
pub enum PathTerminus {
    /// A network interface of this account, or the instance whose interface it is.
    Interface(PathEndpoint),
    /// A gateway of a VPC ([`GatewayEndpoint`]).
    Gateway(GatewayEndpoint),
}

/// What one network ACL decided about a packet.
struct AclVerdict {
    /// The ACL that decided.
    acl_id: String,
    /// The numbered entry that matched first — `None` when the ACL holds no entry matching the
    /// packet at all, which admits nothing either.
    entry: Option<NetworkAclEntry>,
    /// Whether that entry admits the packet.
    admits: bool,
}

/// The one packet a path describes, as every hop of the trace reads it.
///
/// A struct rather than four arguments threaded through every reader, so no caller can swap
/// the protocol and the Region, which are both strings.
struct TracedPacket<'a> {
    /// "The protocol" (`NetworkInsightsPath$Protocol`), a member of the modelled `Protocol`
    /// catalog.
    protocol: &'a str,
    /// "The destination port" (`$DestinationPort`): a path that names none analyzes every
    /// port, so any rule on the protocol admits it.
    port: Option<i32>,
    /// The Region the analysis was started in, which is where a prefix list a rule names is
    /// read from.
    region: &'a str,
    /// "The IP address of the source" (`$SourceIp`), when the path names one.
    source_ip: Option<String>,
    /// "The IP address of the destination" (`$DestinationIp`), when the path names one.
    destination_ip: Option<String>,
}

/// The forward path being built: the hops walked so far, in the order the packet meets them,
/// and the explanations of what stopped it.
#[derive(Debug, Default)]
struct PathWalk {
    /// "The components in the path from source to destination"
    /// (`NetworkInsightsAnalysis$ForwardPathComponents`).
    components: Vec<PathComponent>,
    /// "The explanations" (`$Explanations`).
    explanations: Vec<Explanation>,
}

impl PathWalk {
    /// Add one hop, numbered by its POSITION in the walk: "the sequence number"
    /// (`PathComponent$SequenceNumber`) counts the hops from one, so a caller reading the
    /// forward path meets them in the order the packet did and no hop can be numbered twice.
    fn hop(&mut self, component: PathComponent) {
        let sequence_number = i32::try_from(self.components.len().saturating_add(1))
            .unwrap_or(i32::MAX);
        self.components.push(PathComponent {
            sequence_number: Some(sequence_number),
            ..component
        });
    }

    /// Add the hop the packet STOPPED at, carrying the explanation of why, and answer the
    /// trace: the destination is not reachable, and the explanation is reported both on the
    /// hop and in the analysis's own list.
    fn stopped(&mut self, component: PathComponent, explanation: Explanation) -> PathTrace {
        self.explanations.push(explanation.clone());
        self.hop(PathComponent {
            explanations: Some(vec![explanation]),
            ..component
        });
        PathTrace {
            network_path_found: false,
            forward_path_components: ::std::mem::take(&mut self.components),
            explanations: ::std::mem::take(&mut self.explanations),
        }
    }

    /// The trace of a packet that crossed every component on the path: the destination is
    /// reachable, and there is nothing to explain.
    fn through(&mut self) -> PathTrace {
        PathTrace {
            network_path_found: true,
            forward_path_components: ::std::mem::take(&mut self.components),
            explanations: ::std::mem::take(&mut self.explanations),
        }
    }
}

impl ComAmazonawsEc2Amazonec2State {
    /// The end of a path the value `named` names, resolved against this store — `None` for a
    /// value naming no instance or network interface of this account.
    ///
    /// "If the resource is in another account, you must specify an ARN"
    /// (`CreateNetworkInsightsPathRequest$Source`), so the value is read through the crate's one
    /// reader of a member that admits either form ([`arn_or_bare_resource_id`]) — the same
    /// reading `crate::ops::create_network_insights_path` validates a path's ends with.
    pub fn resolve_path_endpoint(&self, named: &str) -> Option<PathEndpoint> {
        let id = arn_or_bare_resource_id(named);
        if let Some(interface) = self.network_interfaces.get(id) {
            return Some(PathEndpoint {
                component_id: id.to_string(),
                network_interface_id: id.to_string(),
                address: interface.private_ip_address.clone()?,
                subnet_id: interface.subnet_id.clone()?,
                vpc_id: interface.vpc_id.clone()?,
                security_groups: interface.groups.clone().unwrap_or_default(),
            });
        }
        let instance = self.instances.get(id)?;
        let interfaces = self.instance_network_interfaces(id);
        let network_interface_id = interfaces
            .first()
            .and_then(|interface| interface.network_interface_id.clone())?;
        Some(PathEndpoint {
            component_id: id.to_string(),
            network_interface_id,
            address: instance.private_ip.clone(),
            subnet_id: self.instance_subnet_id_of(instance, &interfaces)?,
            vpc_id: self.instance_vpc_id_of(instance, &interfaces)?,
            security_groups: self.instance_security_groups_of(instance, &interfaces),
        })
    }

    /// ONE end of a path as this store resolves it: the interface that carries the packet
    /// there ([`Self::resolve_path_endpoint`]), or the gateway the packet enters or leaves
    /// through — `None` for a value naming no resource of this account at all.
    pub fn resolve_path_terminus(&self, named: &str) -> Option<PathTerminus> {
        if let Some(endpoint) = self.resolve_path_endpoint(named) {
            return Some(PathTerminus::Interface(endpoint));
        }
        let id = arn_or_bare_resource_id(named);
        self.holds_path_gateway(id).then(|| {
            PathTerminus::Gateway(GatewayEndpoint {
                component_id: id.to_string(),
            })
        })
    }

    /// Whether this account holds the gateway `id` names — one of the kinds an end of a path
    /// may be beside an instance and a network interface
    /// ([`NETWORK_INSIGHTS_ENDPOINT_TYPES`]).
    ///
    /// Each kind is asked of the store that OWNS it, which is how
    /// [`require_network_insights_endpoint`] resolves the same ends when a path is created, so
    /// an end that create accepted is an end this trace can walk.
    pub fn holds_path_gateway(&self, id: &str) -> bool {
        self.internet_gateways.contains_key(id)
            || self.vpn_gateways.contains_key(id)
            || self.vpc_endpoints.contains_key(id)
            || self.vpc_endpoint_services.contains_key(id)
            || self.vpc_peering_connections.contains_key(id)
            || self.holds_transit_gateway_in_service(id)
            || self.transit_gateway_attachments.contains_key(id)
    }

    /// Trace the path `path_id` names, or `None` when the store holds no such path or this
    /// emulator cannot trace it.
    ///
    /// The entry point the clock uses when a running analysis reaches its end: the Region the
    /// prefix lists of the trace are read from is the path's own, which its ARN names.
    pub fn trace_stored_network_insights_path(&self, path_id: &str) -> Option<PathTrace> {
        let path = self.network_insights_paths.get(path_id)?;
        let region = path_region(path.network_insights_path_arn.as_deref());
        self.trace_network_insights_path(path, &region)
    }

    /// Trace the path `path` and answer what the stored network does to its packet, or `None`
    /// when this emulator cannot trace it (the module docs say which paths those are).
    ///
    /// A READ: every component is read and nothing is written, so two traces of one path over
    /// an unchanged network answer the same verdict. `region` is the Region the analysis was
    /// started in, which is where a prefix list a rule names is read from.
    pub fn trace_network_insights_path(
        &self,
        path: &NetworkInsightsPath,
        region: &str,
    ) -> Option<PathTrace> {
        // A path scoped by a filter analyzes a packet those filters describe rather than the
        // one the path's own members do, and this trace reads the path's members: such a path
        // is left untraced rather than answered with a verdict about a different packet.
        if path.filter_at_source.is_some() || path.filter_at_destination.is_some() {
            return None;
        }
        let source = self.resolve_path_terminus(path.source.as_deref()?)?;
        let destination = self.resolve_path_terminus(path.destination.as_deref()?)?;
        let protocol = path.protocol.as_deref()?;
        protocol_number(protocol)?;
        let packet = TracedPacket {
            protocol,
            port: path.destination_port,
            region,
            source_ip: path.source_ip.clone().filter(|address| !address.is_empty()),
            destination_ip: path
                .destination_ip
                .clone()
                .filter(|address| !address.is_empty()),
        };
        match (&source, &destination) {
            (PathTerminus::Interface(source), PathTerminus::Interface(destination)) => {
                Some(self.trace_between_interfaces(source, destination, &packet))
            }
            (PathTerminus::Interface(interface), PathTerminus::Gateway(gateway)) => {
                Some(self.trace_across_gateway(interface, gateway, true, &packet))
            }
            (PathTerminus::Gateway(gateway), PathTerminus::Interface(interface)) => {
                Some(self.trace_across_gateway(interface, gateway, false, &packet))
            }
            // Two gateways: no interface at either end, so there is no address the packet
            // carries, no security group and no subnet ACL to read it against — the components
            // between two gateways of a VPC are the gateways' own, which this trace does not
            // walk.
            (PathTerminus::Gateway(_), PathTerminus::Gateway(_)) => None,
        }
    }

    /// Trace a path between two network interfaces: the five components of the walk the module
    /// docs lay out, in the order the packet meets them.
    fn trace_between_interfaces(
        &self,
        source: &PathEndpoint,
        destination: &PathEndpoint,
        packet: &TracedPacket<'_>,
    ) -> PathTrace {
        // "The IP address of the source" / "of the destination"
        // (`NetworkInsightsPath$SourceIp` / `$DestinationIp`): the address the packet carries
        // where the path names one, and the end's own address otherwise.
        let destination_address = packet
            .destination_ip
            .clone()
            .unwrap_or_else(|| destination.address.clone());
        let source_address = packet
            .source_ip
            .clone()
            .unwrap_or_else(|| source.address.clone());
        let to_destination = PacketPeer::at_address(&destination_address);
        let from_source = PacketPeer::at_address(&source_address);
        let mut walk = PathWalk::default();

        // 1. The source interface itself, and the route its subnet has for the destination.
        walk.hop(self.endpoint_component(source));
        match self.route_to_address(&source.subnet_id, &source.vpc_id, &destination_address) {
            Some((route_table_id, route)) => walk.hop(route_component(&route_table_id, &route)),
            None => {
                // Nothing forwards the packet out of the source subnet.
                let explanation = self.no_route_explanation(source, &to_destination, None);
                return walk.stopped(PathComponent::default(), explanation);
            }
        }

        // 2. The source's own groups, outbound: "a security group has an outbound rule that
        //    allows all outbound traffic" unless the caller narrowed it.
        if self
            .security_groups_admit(
                &source.security_groups,
                true,
                &to_destination,
                &destination.security_groups,
                packet,
            )
            .is_none()
        {
            let explanation =
                security_group_explanation(source, DIRECTION_EGRESS, &to_destination, packet);
            return walk.stopped(PathComponent::default(), explanation);
        }

        // 3. and 4. The two subnets' network ACLs, each in the direction the packet crosses
        //    it, each a hop of the forward path naming the ACL and the entry that matched.
        for (endpoint, egress, peer) in [
            (source, true, &to_destination),
            (destination, false, &from_source),
        ] {
            if let Some(stopped) = self.cross_network_acl(&mut walk, endpoint, egress, peer, packet)
            {
                return stopped;
            }
        }

        // 5. The destination's own groups, inbound — the rule a caller authorizes to let the
        //    packet in.
        let mut destination_component = self.endpoint_component(destination);
        match self.security_groups_admit(
            &destination.security_groups,
            false,
            &from_source,
            &source.security_groups,
            packet,
        ) {
            Some((group_id, atom)) => {
                destination_component.security_group_rule = Some(analysis_security_group_rule(
                    &group_id,
                    DIRECTION_INGRESS,
                    &atom,
                ));
                walk.hop(destination_component);
                walk.through()
            }
            None => {
                let explanation = security_group_explanation(
                    destination,
                    DIRECTION_INGRESS,
                    &from_source,
                    packet,
                );
                walk.stopped(destination_component, explanation)
            }
        }
    }

    /// Trace a path with one end a network interface and the other a GATEWAY of a VPC.
    ///
    /// `outbound` says which way the packet runs: `true` for a path from the interface TO the
    /// gateway, `false` for one from the gateway to the interface. Either way the components
    /// are the route the interface's subnet holds to that gateway — "we automatically add a
    /// route" is how a subnet reaches one, and a route whose target carries nothing is a
    /// blackhole rather than a route — then that subnet's network ACL and the interface's own
    /// security groups, each read in the one direction the packet crosses them. A gateway
    /// holds no address, no subnet and no security group of its own, so it contributes the hop
    /// that names it and nothing that can stop the packet.
    fn trace_across_gateway(
        &self,
        interface: &PathEndpoint,
        gateway: &GatewayEndpoint,
        outbound: bool,
        packet: &TracedPacket<'_>,
    ) -> PathTrace {
        let mut walk = PathWalk::default();
        // The end the packet starts at.
        if outbound {
            walk.hop(self.endpoint_component(interface));
        } else {
            walk.hop(gateway_component(gateway));
        }
        let Some((route_table_id, route)) =
            self.route_to_gateway(&interface.subnet_id, &interface.vpc_id, &gateway.component_id)
        else {
            // The subnet neither reaches that gateway nor is reached through it.
            let peer = PacketPeer::in_range(EVERY_IPV4_ADDRESS);
            let explanation = self.no_route_explanation(interface, &peer, Some(gateway));
            return walk.stopped(PathComponent::default(), explanation);
        };
        walk.hop(route_component(&route_table_id, &route));
        // Where the packet's other end is: the address the path named for that end, and
        // otherwise the whole range the route to the gateway forwards, a gateway carrying no
        // address of its own.
        let named = if outbound {
            packet.destination_ip.as_deref()
        } else {
            packet.source_ip.as_deref()
        };
        let peer = match named {
            Some(address) => PacketPeer::at_address(address),
            None => PacketPeer::in_range(
                route
                    .destination_cidr_block
                    .as_deref()
                    .unwrap_or(EVERY_IPV4_ADDRESS),
            ),
        };
        // A gateway is in no security group, so a rule of the interface's groups that names
        // another group as its source matches nothing on this path.
        let peer_groups: Vec<GroupIdentifier> = Vec::new();
        if outbound {
            if self
                .security_groups_admit(
                    &interface.security_groups,
                    true,
                    &peer,
                    &peer_groups,
                    packet,
                )
                .is_none()
            {
                let explanation =
                    security_group_explanation(interface, DIRECTION_EGRESS, &peer, packet);
                return walk.stopped(PathComponent::default(), explanation);
            }
            if let Some(stopped) =
                self.cross_network_acl(&mut walk, interface, true, &peer, packet)
            {
                return stopped;
            }
            // The gateway the packet leaves through.
            walk.hop(gateway_component(gateway));
            return walk.through();
        }
        if let Some(stopped) = self.cross_network_acl(&mut walk, interface, false, &peer, packet) {
            return stopped;
        }
        let mut arrival = self.endpoint_component(interface);
        match self.security_groups_admit(
            &interface.security_groups,
            false,
            &peer,
            &peer_groups,
            packet,
        ) {
            Some((group_id, atom)) => {
                arrival.security_group_rule = Some(analysis_security_group_rule(
                    &group_id,
                    DIRECTION_INGRESS,
                    &atom,
                ));
                walk.hop(arrival);
                walk.through()
            }
            None => {
                let explanation =
                    security_group_explanation(interface, DIRECTION_INGRESS, &peer, packet);
                walk.stopped(arrival, explanation)
            }
        }
    }

    /// Cross the network ACL of `endpoint`'s subnet in one direction: push the hop that names
    /// the ACL and the entry that matched onto `walk`, and answer the trace of a packet that
    /// ACL stopped — `None` when the packet got through, or when no ACL of this store filters
    /// that subnet at all and so nothing there can stop it.
    fn cross_network_acl(
        &self,
        walk: &mut PathWalk,
        endpoint: &PathEndpoint,
        egress: bool,
        peer: &PacketPeer,
        packet: &TracedPacket<'_>,
    ) -> Option<PathTrace> {
        let verdict =
            self.network_acl_verdict(&endpoint.subnet_id, &endpoint.vpc_id, egress, peer, packet)?;
        // "The network ACL rule" (`PathComponent$AclRule`) beside the ACL that holds it: a
        // client walking the forward path reads WHICH entry admitted the packet off this hop,
        // so the hop is reported whether the entry admitted it or stopped it.
        let hop = acl_component(&verdict);
        if verdict.admits {
            walk.hop(hop);
            return None;
        }
        let explanation = acl_explanation(&verdict, endpoint, egress, peer, packet);
        Some(walk.stopped(hop, explanation))
    }

    /// The explanation of a packet nothing forwards out of `interface`'s subnet: the subnet,
    /// its route table and its VPC, the other end of the packet, and the gateway the path
    /// named when that is what the subnet has no route to.
    fn no_route_explanation(
        &self,
        interface: &PathEndpoint,
        peer: &PacketPeer,
        gateway: Option<&GatewayEndpoint>,
    ) -> Explanation {
        let mut explanation = Explanation {
            explanation_code: Some(EXPLANATION_NO_ROUTE_TO_DESTINATION.to_string()),
            subnet: Some(component_of(&interface.subnet_id)),
            subnet_route_table: self
                .subnet_route_table(&interface.subnet_id, &interface.vpc_id)
                .map(|route_table_id| component_of(&route_table_id)),
            vpc: Some(component_of(&interface.vpc_id)),
            component: gateway.map(|gateway| component_of(&gateway.component_id)),
            ..Explanation::default()
        };
        peer.explain(&mut explanation);
        explanation
    }

    /// The route table the subnet `subnet_id` routes through: the one it is explicitly
    /// associated with, or the main table of its VPC — "each subnet in your VPC must be
    /// associated with a route table […] if a subnet is not explicitly associated with a route
    /// table, it is implicitly associated with the main route table" (Amazon VPC User Guide,
    /// "Route tables").
    pub fn subnet_route_table(&self, subnet_id: &str, vpc_id: &str) -> Option<String> {
        self.route_table_associated_with_subnet(subnet_id)
            .or_else(|| self.main_route_table_of_vpc(vpc_id))
    }

    /// The route the subnet `subnet_id` forwards `address` through, with the table it is in.
    ///
    /// "When determining how to route traffic, we use the route with the most specific match"
    /// (`CreateRoute`), so the matching route with the LONGEST prefix wins; a route whose
    /// target is not available carries nothing ([`ROUTE_STATE_BLACKHOLE`]) and is not one —
    /// asked of the target the one way a report of the route asks it
    /// ([`Self::route_carries_traffic`]), so the route a packet follows and the state a
    /// describe reports cannot disagree.
    pub fn route_to_address(
        &self,
        subnet_id: &str,
        vpc_id: &str,
        address: &str,
    ) -> Option<(String, Route)> {
        let route_table_id = self.subnet_route_table(subnet_id, vpc_id)?;
        let route_table = self.route_tables.get(&route_table_id)?;
        route_table
            .routes
            .iter()
            .flatten()
            .filter(|route| self.route_carries_traffic(route_table.vpc_id.as_deref(), route))
            .filter_map(|route| {
                let block = route.destination_cidr_block.as_deref()?;
                if !cidr_block_contains_address(block, address) {
                    return None;
                }
                let prefix_length = block.split_once('/')?.1.parse::<u32>().ok()?;
                Some((prefix_length, route))
            })
            .max_by_key(|(prefix_length, _)| *prefix_length)
            .map(|(_, route)| (route_table_id.clone(), route.clone()))
    }

    /// The route the subnet `subnet_id` forwards traffic to the GATEWAY `gateway_id` through,
    /// with the table it is in.
    ///
    /// A gateway is reached from a subnet by a route whose TARGET it is — "we automatically add
    /// a route to the route table […] with a target of the gateway endpoint" is one such route,
    /// and a caller adds the rest — so the question is which route of that subnet's table
    /// points at this gateway rather than which prefix matches an address. Every member a
    /// route names its target in is read ([`route_target_names`]), so an end of any gateway
    /// kind a path admits resolves, and a route whose target carries nothing is a blackhole
    /// rather than a route, exactly as [`Self::route_to_address`] reads it. The route with the
    /// LONGEST prefix wins, for the reason that reader gives.
    pub fn route_to_gateway(
        &self,
        subnet_id: &str,
        vpc_id: &str,
        gateway_id: &str,
    ) -> Option<(String, Route)> {
        let route_table_id = self.subnet_route_table(subnet_id, vpc_id)?;
        let route_table = self.route_tables.get(&route_table_id)?;
        route_table
            .routes
            .iter()
            .flatten()
            .filter(|route| self.route_carries_traffic(route_table.vpc_id.as_deref(), route))
            .filter(|route| route_target_names(route, gateway_id))
            .max_by_key(|route| {
                route
                    .destination_cidr_block
                    .as_deref()
                    .and_then(cidr_block_prefix_length)
                    .unwrap_or_default()
            })
            .map(|route| (route_table_id.clone(), route.clone()))
    }

    /// The first rule of `groups` that admits the packet, as the group it is in and the rule
    /// itself — `None` when no rule of any of them does.
    ///
    /// `is_egress` picks the direction of the rules read, `peer` is the other END of the packet
    /// (where it is going for an outbound rule, where it comes from for an inbound one) and
    /// `peer_groups` the groups of that end, which is what a rule naming another security group
    /// as its source matches on.
    fn security_groups_admit(
        &self,
        groups: &[GroupIdentifier],
        is_egress: bool,
        peer: &PacketPeer,
        peer_groups: &[GroupIdentifier],
        packet: &TracedPacket<'_>,
    ) -> Option<(String, SecurityGroupRuleAtom)> {
        for group in groups {
            let Some(group_id) = group.group_id.as_deref() else {
                continue;
            };
            for (_, atom) in self.held_security_group_rules(group_id, is_egress) {
                if self.rule_admits(&atom, peer, peer_groups, packet) {
                    return Some((group_id.to_string(), atom));
                }
            }
        }
        None
    }

    /// Does the one security group rule `atom` admit the packet?
    ///
    /// Each of the three things a rule states is read in turn: the protocol — "specifying `-1`
    /// […] allows traffic on all ports" (`IpPermission$IpProtocol`) — the port range, for the
    /// protocols that have one, and the rule's single source
    /// ([`SecurityGroupRuleSource`]), which is an address range, a prefix list the Region
    /// publishes or holds, or another security group.
    fn rule_admits(
        &self,
        atom: &SecurityGroupRuleAtom,
        peer: &PacketPeer,
        peer_groups: &[GroupIdentifier],
        packet: &TracedPacket<'_>,
    ) -> bool {
        if atom.ip_protocol != ALL_IP_PROTOCOLS
            && !atom.ip_protocol.eq_ignore_ascii_case(packet.protocol)
        {
            return false;
        }
        if let Some(port) = packet.port {
            if protocol_admits_port_range(&atom.ip_protocol) {
                let from = atom.from_port.unwrap_or(ALL_PORTS);
                let to = atom.to_port.unwrap_or(ALL_PORTS);
                if from != ALL_PORTS && !(from..=to).contains(&port) {
                    return false;
                }
            }
        }
        match &atom.source {
            SecurityGroupRuleSource::Ipv4(cidr) => peer.covered_by(cidr),
            // The packet this trace follows carries an IPv4 address, which is in no IPv6 range.
            SecurityGroupRuleSource::Ipv6(_) => false,
            SecurityGroupRuleSource::PrefixList(prefix_list_id) => self
                .visible_prefix_list_entries(packet.region, prefix_list_id)
                .is_some_and(|view| {
                    view.entries.iter().any(|entry| {
                        entry
                            .cidr
                            .as_deref()
                            .is_some_and(|cidr| peer.covered_by(cidr))
                    })
                }),
            // "The ID of the security group" a rule names as its source
            // (`UserIdGroupPair$GroupId`), or the name in a default VPC: the packet matches
            // when the OTHER end is in that group, however the rule spells it.
            SecurityGroupRuleSource::ReferencedGroup(named) => peer_groups.iter().any(|group| {
                group.group_id.as_deref() == Some(named.as_str())
                    || group.group_name.as_deref() == Some(named.as_str())
            }),
        }
    }

    /// What the network ACL of the subnet `subnet_id` decides about the packet, or `None` when
    /// this store holds no ACL for that subnet — nothing then filters it.
    ///
    /// "Network ACLs are stateless […] we evaluate the rules in order, starting with the lowest
    /// numbered rule" and "as soon as a rule matches traffic, it's applied regardless of any
    /// higher-numbered rule that might contradict it" (Amazon VPC User Guide, "Network ACLs"),
    /// so the FIRST matching entry in rule-number order decides, in the one direction the
    /// packet crosses the ACL.
    fn network_acl_verdict(
        &self,
        subnet_id: &str,
        vpc_id: &str,
        egress: bool,
        peer: &PacketPeer,
        packet: &TracedPacket<'_>,
    ) -> Option<AclVerdict> {
        let (acl_id, acl) = self
            .network_acls
            .iter()
            .find(|(_, acl)| {
                acl.associations
                    .iter()
                    .flatten()
                    .any(|association| association.subnet_id.as_deref() == Some(subnet_id))
            })
            .or_else(|| {
                self.network_acls.iter().find(|(_, acl)| {
                    acl.vpc_id.as_deref() == Some(vpc_id) && acl.is_default == Some(true)
                })
            })?;
        let mut entries: Vec<&NetworkAclEntry> = acl
            .entries
            .iter()
            .flatten()
            .filter(|entry| entry.egress.unwrap_or(false) == egress)
            .collect();
        entries.sort_by_key(|entry| entry.rule_number.unwrap_or(i32::MAX));
        let matched = entries
            .into_iter()
            .find(|entry| acl_entry_matches(entry, peer, packet));
        Some(AclVerdict {
            acl_id: acl_id.clone(),
            entry: matched.cloned(),
            admits: matched
                .is_some_and(|entry| entry.rule_action.as_deref() == Some(RULE_ACTION_ALLOW)),
        })
    }

    /// One end of the path as a hop of the forward path: the interface the packet is at, the
    /// subnet it sits in and that subnet's VPC. The hop is numbered by the walk that pushes it
    /// ([`PathWalk::hop`]).
    fn endpoint_component(&self, endpoint: &PathEndpoint) -> PathComponent {
        PathComponent {
            component: Some(component_of(&endpoint.component_id)),
            attached_to: Some(component_of(&endpoint.network_interface_id)),
            subnet: Some(component_of(&endpoint.subnet_id)),
            vpc: Some(component_of(&endpoint.vpc_id)),
            ..PathComponent::default()
        }
    }
}

/// Does the network ACL entry `entry` match the packet?
///
/// "The protocol number. A value of `-1` means all protocols"
/// (`NetworkAclEntry$Protocol`), and an entry on a protocol with ports matches only inside the
/// range it names ("the range of ports the rule applies to", `$PortRange`); the entry's CIDR
/// block has to cover the other end of the packet ([`PacketPeer::covered_by`]).
fn acl_entry_matches(
    entry: &NetworkAclEntry,
    peer: &PacketPeer,
    packet: &TracedPacket<'_>,
) -> bool {
    let entry_protocol = entry.protocol.as_deref().unwrap_or(ALL_IP_PROTOCOLS);
    if entry_protocol != ALL_IP_PROTOCOLS
        && Some(entry_protocol)
            != protocol_number(packet.protocol)
                .map(|number| number.to_string())
                .as_deref()
    {
        return false;
    }
    if let Some(port) = packet.port {
        if let Some(range) = entry.port_range.as_ref() {
            let from = range.from.unwrap_or(0);
            let to = range.to.unwrap_or(MAX_PORT);
            if !(from..=to).contains(&port) {
                return false;
            }
        }
    }
    entry
        .cidr_block
        .as_deref()
        .is_some_and(|block| peer.covered_by(block))
}

/// Does the route `route` name `target_id` as its target?
///
/// A route forwards traffic to exactly one target, named in whichever member says what kind of
/// target it is (`Route$GatewayId`, `$NatGatewayId`, `$TransitGatewayId`, …), so EVERY member a
/// route can name one in is read here: a path whose end is a gateway of any kind is reached by
/// the route that points at it, and nothing has to know which member that kind lives in.
fn route_target_names(route: &Route, target_id: &str) -> bool {
    [
        route.gateway_id.as_deref(),
        route.nat_gateway_id.as_deref(),
        route.transit_gateway_id.as_deref(),
        route.vpc_peering_connection_id.as_deref(),
        route.egress_only_internet_gateway_id.as_deref(),
        route.carrier_gateway_id.as_deref(),
        route.local_gateway_id.as_deref(),
        route.network_interface_id.as_deref(),
        route.instance_id.as_deref(),
        route.core_network_arn.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|named| named == target_id)
}

/// The route `route`, in the table `route_table_id`, as a hop of the forward path: the table
/// that forwarded the packet and the route it followed.
fn route_component(route_table_id: &str, route: &Route) -> PathComponent {
    PathComponent {
        component: Some(component_of(route_table_id)),
        route_table_route: Some(analysis_route(route)),
        ..PathComponent::default()
    }
}

/// One network ACL the packet crosses as a hop of the forward path: "the component"
/// (`PathComponent$Component`) is the ACL itself and "the network ACL rule"
/// (`$AclRule`) the first of its numbered entries that matched — which is how a client reading
/// the forward path learns WHICH entry decided, rather than only that an ACL was crossed. An
/// ACL that matched no entry at all carries no rule to report.
fn acl_component(verdict: &AclVerdict) -> PathComponent {
    PathComponent {
        component: Some(component_of(&verdict.acl_id)),
        acl_rule: verdict.entry.as_ref().map(analysis_acl_rule),
        ..PathComponent::default()
    }
}

/// The end of a path that is a GATEWAY as a hop of the forward path: the gateway the packet
/// enters or leaves the VPC through, which carries no subnet and no interface of its own.
fn gateway_component(gateway: &GatewayEndpoint) -> PathComponent {
    PathComponent {
        component: Some(component_of(&gateway.component_id)),
        ..PathComponent::default()
    }
}

/// The explanation of a packet the subnet's network ACL did not admit: the ACL, the entry that
/// matched first, the subnet and VPC it filters, the direction it was read in and the packet's
/// own fields.
fn acl_explanation(
    verdict: &AclVerdict,
    endpoint: &PathEndpoint,
    egress: bool,
    peer: &PacketPeer,
    packet: &TracedPacket<'_>,
) -> Explanation {
    let mut explanation = Explanation {
        explanation_code: Some(EXPLANATION_SUBNET_ACL_RESTRICTION.to_string()),
        acl: Some(component_of(&verdict.acl_id)),
        acl_rule: verdict.entry.as_ref().map(analysis_acl_rule),
        subnet: Some(component_of(&endpoint.subnet_id)),
        vpc: Some(component_of(&endpoint.vpc_id)),
        direction: Some(
            if egress {
                DIRECTION_EGRESS
            } else {
                DIRECTION_INGRESS
            }
            .to_string(),
        ),
        port: packet.port,
        protocols: Some(vec![packet.protocol.to_string()]),
        ..Explanation::default()
    };
    peer.explain(&mut explanation);
    explanation
}

/// The resource `id` as the [`AnalysisComponent`] a path component or an explanation names it
/// by: the id alone, every component this trace walks being a resource of this account whose
/// ARN the stored record does not carry.
fn component_of(id: &str) -> AnalysisComponent {
    AnalysisComponent {
        id: Some(id.to_string()),
        arn: None,
        name: None,
    }
}

/// The explanation of a packet no security group rule of `endpoint` admits: the groups that
/// were read, the direction they were read in, and the packet's own fields.
fn security_group_explanation(
    endpoint: &PathEndpoint,
    direction: &str,
    peer: &PacketPeer,
    packet: &TracedPacket<'_>,
) -> Explanation {
    let mut explanation = Explanation {
        explanation_code: Some(EXPLANATION_ENI_SG_RULES_MISMATCH.to_string()),
        network_interface: Some(component_of(&endpoint.network_interface_id)),
        security_groups: Some(
            endpoint
                .security_groups
                .iter()
                .filter_map(|group| group.group_id.as_deref())
                .map(component_of)
                .collect(),
        ),
        subnet: Some(component_of(&endpoint.subnet_id)),
        vpc: Some(component_of(&endpoint.vpc_id)),
        direction: Some(direction.to_string()),
        port: packet.port,
        protocols: Some(vec![packet.protocol.to_string()]),
        ..Explanation::default()
    };
    peer.explain(&mut explanation);
    explanation
}

/// The stored route `route` as the [`AnalysisRouteTableRoute`] a path component reports it by.
fn analysis_route(route: &Route) -> AnalysisRouteTableRoute {
    AnalysisRouteTableRoute {
        destination_cidr: route.destination_cidr_block.clone(),
        destination_prefix_list_id: route.destination_prefix_list_id.clone(),
        egress_only_internet_gateway_id: route.egress_only_internet_gateway_id.clone(),
        gateway_id: route.gateway_id.clone(),
        instance_id: route.instance_id.clone(),
        nat_gateway_id: route.nat_gateway_id.clone(),
        network_interface_id: route.network_interface_id.clone(),
        origin: route.origin.clone(),
        transit_gateway_id: route.transit_gateway_id.clone(),
        vpc_peering_connection_id: route.vpc_peering_connection_id.clone(),
        state: route.state.clone(),
        carrier_gateway_id: route.carrier_gateway_id.clone(),
        core_network_arn: route.core_network_arn.clone(),
        local_gateway_id: route.local_gateway_id.clone(),
    }
}

/// The ACL entry `entry` as the [`AnalysisAclRule`] an explanation reports it by.
fn analysis_acl_rule(entry: &NetworkAclEntry) -> AnalysisAclRule {
    AnalysisAclRule {
        cidr: entry.cidr_block.clone(),
        egress: entry.egress,
        port_range: entry.port_range.clone(),
        protocol: entry.protocol.clone(),
        rule_action: entry.rule_action.clone(),
        rule_number: entry.rule_number,
    }
}

/// The security group rule `atom` as the [`AnalysisSecurityGroupRule`] a path component reports
/// the rule that admitted the packet by.
fn analysis_security_group_rule(
    group_id: &str,
    direction: &str,
    atom: &SecurityGroupRuleAtom,
) -> AnalysisSecurityGroupRule {
    let (cidr, prefix_list_id) = match &atom.source {
        SecurityGroupRuleSource::Ipv4(cidr) | SecurityGroupRuleSource::Ipv6(cidr) => {
            (Some(cidr.clone()), None)
        }
        SecurityGroupRuleSource::PrefixList(prefix_list_id) => {
            (None, Some(prefix_list_id.clone()))
        }
        SecurityGroupRuleSource::ReferencedGroup(_) => (None, None),
    };
    AnalysisSecurityGroupRule {
        cidr,
        direction: Some(direction.to_string()),
        security_group_id: Some(group_id.to_string()),
        port_range: atom.from_port.zip(atom.to_port).map(|(from, to)| PortRange {
            from: Some(from),
            to: Some(to),
        }),
        prefix_list_id,
        protocol: Some(atom.ip_protocol.clone()),
    }
}

/// The Region the ARN `arn` names, or [`DEFAULT_REGION`] for a value that names none.
///
/// Read through the crate's one ARN reader ([`arn_region`]), so the field this takes is the
/// field the published format gives it; a stored path's ARN names the Region its create was
/// signed for, and so does a stored analysis's
/// ([`super::access_scope_analysis`] reads it for the same reason).
pub(super) fn path_region(arn: Option<&str>) -> String {
    arn.and_then(arn_region)
        .unwrap_or(DEFAULT_REGION)
        .to_string()
}
