// SPDX-License-Identifier: CC0-1.0

//! What a firewall's endpoint decides about one PACKET routed through it: the inspection a
//! firewall performs, over the policy attached to it and the rule groups that policy
//! references.
//!
//! # The rule this module implements
//!
//! A firewall is interposed by routing: "in each configured subnet, Network Firewall
//! instantiates a firewall endpoint to handle network traffic" and "you use this to identify
//! the firewall endpoint in the VPC route tables, when you redirect traffic to it"
//! (`Attachment$EndpointId`). A packet that follows such a route crosses the endpoint, and
//! what happens to it there is what the firewall's own configuration says, in the two stages
//! the model states:
//!
//! * the STATELESS stage decides first. A packet is compared against the stateless rule
//!   groups the policy references, "starting with the lowest priority setting"
//!   (`StatelessRuleGroupReference$Priority`) and, inside one group, with the rules in their
//!   own priority order ("Network Firewall evaluates the rules in a rule group starting with
//!   the lowest priority setting", `StatelessRule$Priority`). The first rule whose
//!   `MatchAttributes` the packet satisfies decides it with that rule's standard action, and a
//!   packet matching no rule takes "the actions to take on a packet if it doesn't match any of
//!   the stateless rules in the policy" (`FirewallPolicy$StatelessDefaultActions`). The three
//!   standard actions are the modelled ones: `aws:pass` "permits it to go to its intended
//!   destination", `aws:drop` "blocks it from going to its intended destination", and
//!   `aws:forward_to_sfe` "forwards it to the stateful rule engine for inspection"
//!   (`RuleDefinition$Actions`);
//! * the STATEFUL stage decides a packet the stateless stage forwarded. The stateful rules of
//!   the referenced rule groups are compared against the packet's five-tuple
//!   ([`Header`]-matching below), and a matched rule's action decides it: "PASS — permits the
//!   packets to go to the intended destination", "DROP — blocks the packets from going to the
//!   intended destination", "ALERT — sends an alert log message", "REJECT — drops traffic that
//!   matches the conditions of the stateful rule" (`StatefulRule$Action`). So `PASS` and
//!   `ALERT` leave the packet on its way and `DROP` and `REJECT` stop it. WHICH matched rule
//!   decides follows from the rule order the policy is evaluated under
//!   ([`super::effective_rule_order`]): under `STRICT_ORDER` the rule groups are taken in
//!   their priority order and the first matching rule decides, and under
//!   `DEFAULT_ACTION_ORDER` the action decides — pass before drop, drop before reject, reject
//!   before alert — which is Suricata's own action order. A packet no stateful rule matches
//!   takes the policy's `StatefulDefaultActions`, which is "only valid when using the strict
//!   rule order": one of its `aws:drop_*` values stops the packet, an `aws:alert_*` value
//!   leaves it on its way, and a policy stating none lets it through.
//!
//! A packet the two stages leave on its way reaches its destination; one they stop never
//! arrives, so the sender sees nothing come back from it.
//!
//! # What asks, and what this answers over
//!
//! The component that CARRIES the packet is not this service: the addresses are Amazon EC2's,
//! and the route table that names the endpoint is EC2's resource. It reads the decision out of
//! the shared register of firewall-endpoint decisions
//! ([`::service_common::firewall_endpoint_packets`]), which this service records itself in when
//! it is mounted ([`register_as_the_endpoint_packet_filter`]). So nothing of the rules is
//! copied anywhere: a verdict is computed, at the instant the packet is offered, off the very
//! stores `CreateFirewall`, `AssociateFirewallPolicy`, `UpdateFirewallPolicy` and
//! `UpdateRuleGroup` write.
//!
//! The endpoint has to be one this service holds and one that is FILTERING: the firewall it
//! belongs to is `READY` and that attachment's own endpoint is `READY`
//! ([`super::FIREWALL_READY`], [`super::ATTACHMENT_READY`]) — an endpoint still provisioning
//! has no inspection to perform yet, and an id no firewall of this account carries is not this
//! service's to decide, which is what `None` says.
//!
//! Nothing here holds this service's store while it decides: the policy and the rule groups
//! the verdict needs are read into a view under the guard and the guard is released before the
//! packet is compared against them, so no caller of the register waits on an inspection.

use ::std::net::IpAddr;
use ::std::sync::Arc;

use ::service_common::firewall_endpoint_packets::{
    EndpointPacketFilter, EndpointPacketFilters, InspectedPacket, PacketVerdict,
};
use ::suricatax_rule_parser::scanner::{RuleScanEvent, RuleScanner};

use crate::ops::types::{Header, MatchAttributes, RuleGroup, StatefulRule};

use super::{
    effective_rule_order, service_state, ComAmazonawsNetworkfirewallNetworkfirewall20201112State,
    ATTACHMENT_READY, FIREWALL_READY, RULE_GROUP_STATEFUL, RULE_GROUP_STATELESS, STRICT_RULE_ORDER,
};

/// The stateless standard action that permits a packet
/// (`RuleDefinition$Actions`/`FirewallPolicy$StatelessDefaultActions`).
const STATELESS_PASS: &str = "aws:pass";

/// The stateless standard action that blocks it.
const STATELESS_DROP: &str = "aws:drop";

/// The stateless standard action that hands it to the stateful rule engine.
const STATELESS_FORWARD: &str = "aws:forward_to_sfe";

/// The `StatefulAction` values, as `StatefulRule$Action` spells them
/// (`smithy_query(query="shape",shape="StatefulAction")`).
const STATEFUL_PASS: &str = "PASS";
const STATEFUL_DROP: &str = "DROP";
const STATEFUL_ALERT: &str = "ALERT";
const STATEFUL_REJECT: &str = "REJECT";

/// The spelling a header criterion uses for "match with any": "to match with any address,
/// specify `ANY`" (`Header$Source`), and the same for a port (`Header$SourcePort`).
const HEADER_ANY: &str = "ANY";

/// The `StatefulRuleProtocol` value that matches every protocol: "to specify all, you can use
/// `IP`, because all traffic on Amazon Web Services and on the internet is IP"
/// (`Header$Protocol`).
const HEADER_EVERY_PROTOCOL: &str = "IP";

/// The `StatefulRuleDirection` value that matches a flow in either orientation: "if set to
/// `ANY`, the inspection matches bidirectional traffic" (`Header$Direction`); `FORWARD`
/// "only matches traffic going from the source to the destination".
const DIRECTION_ANY: &str = "ANY";

/// The prefix of the `StatefulDefaultActions` values that STOP a packet no stateful rule
/// matched, against the `aws:alert_*` values that only log one
/// ([`super::STATEFUL_DEFAULT_ACTIONS`]).
const STATEFUL_DEFAULT_DROP_PREFIX: &str = "aws:drop";

/// The IANA protocol numbers a stateless rule's `Protocols` names a protocol by ("the
/// protocols to inspect for, specified using the assigned internet protocol number (IANA) for
/// each protocol", `MatchAttributes$Protocols`), for the keywords a carried packet states.
const PROTOCOL_NUMBERS: [(&str, i32); 3] = [("icmp", 1), ("tcp", 6), ("udp", 17)];

/// This service, as the component carrying a packet between two addresses reaches it.
///
/// Holds the store handle and nothing else, so what it answers is always the firewalls,
/// policies and rule groups this service holds NOW.
#[derive(Clone)]
pub struct StoredFirewalls(
    ::engine::ServiceState<ComAmazonawsNetworkfirewallNetworkfirewall20201112State>,
);

/// Written by hand rather than derived: the store handle carries no `Debug`, and what is
/// diagnosable about this filter is how many firewalls it decides for — never a caller's
/// addresses or rules in a log line.
impl ::std::fmt::Debug for StoredFirewalls {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("StoredFirewalls")
            .field("firewalls", &self.0.lock().firewalls.len())
            .finish()
    }
}

impl StoredFirewalls {
    /// This service's store in the shared engine, or `None` for an engine that vends none.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        service_state(engine).map(Self)
    }

    /// The inspection the endpoint `endpoint_id` performs, read off the store under its own
    /// guard — `None` for an id no FILTERING firewall endpoint of this account carries.
    #[must_use]
    pub fn inspection_at(&self, endpoint_id: &str) -> Option<Inspection> {
        let store = self.0.lock();
        let firewall = store.firewalls.values().find(|firewall| {
            firewall.status == FIREWALL_READY
                && firewall.sync_states.values().any(|sync_state| {
                    sync_state.endpoint_id == endpoint_id
                        && sync_state.attachment_status == ATTACHMENT_READY
                })
        })?;
        let policy_name = store
            .firewall_policy_arn_index
            .get(&firewall.firewall_policy_arn)?;
        let policy = store.firewall_policies.get(policy_name)?.policy.clone();
        // The rule groups the policy references, each read out of the store by its own ARN and
        // carried into the view with the priority the reference gives it. A reference this
        // store holds no rule group for carries nothing: a rule group that is not there states
        // no criteria.
        let mut stateless_groups: Vec<(i32, RuleGroup)> = policy
            .stateless_rule_group_references
            .iter()
            .flatten()
            .filter_map(|reference| {
                let group = referenced_group(&store, &reference.resource_arn, RULE_GROUP_STATELESS)?;
                Some((reference.priority, group))
            })
            .collect();
        stateless_groups.sort_by_key(|(priority, _)| *priority);
        let mut stateful_groups: Vec<(i32, RuleGroup)> = policy
            .stateful_rule_group_references
            .iter()
            .flatten()
            .filter_map(|reference| {
                let group = referenced_group(&store, &reference.resource_arn, RULE_GROUP_STATEFUL)?;
                Some((reference.priority.unwrap_or_default(), group))
            })
            .collect();
        stateful_groups.sort_by_key(|(priority, _)| *priority);
        Some(Inspection {
            strict_rule_order: effective_rule_order(&policy) == STRICT_RULE_ORDER,
            stateless_default_actions: policy.stateless_default_actions.clone(),
            stateful_default_actions: policy.stateful_default_actions.clone().unwrap_or_default(),
            stateless_groups,
            stateful_groups,
        })
    }
}

/// The rule group `resource_arn` names, where this store holds one of `rule_group_type`.
fn referenced_group(
    store: &ComAmazonawsNetworkfirewallNetworkfirewall20201112State,
    resource_arn: &str,
    rule_group_type: &str,
) -> Option<RuleGroup> {
    let key = store.rule_group_arn_index.get(resource_arn)?;
    let record = store.rule_groups.get(key)?;
    (record.rule_group_type == rule_group_type).then(|| record.rule_group.clone())
}

impl EndpointPacketFilter for StoredFirewalls {
    fn verdict(&self, endpoint_id: &str, packet: &InspectedPacket) -> Option<PacketVerdict> {
        // The view is taken under the guard and the guard is released with it, so the packet is
        // compared against the rules with no store of this service held (see the module docs).
        let inspection = self.inspection_at(endpoint_id)?;
        Some(inspection.verdict(packet))
    }
}

/// Record this service as what decides the packets crossing this engine's firewall endpoints,
/// which the service does when it is mounted on it
/// ([`crate::service::EmulatedService::new`]).
///
/// A component of ANOTHER crate that carries a packet between two addresses of the account then
/// reads the verdict out of that register
/// ([`::service_common::firewall_endpoint_packets`]) instead of holding a copy of the rules —
/// the firewalls, policies and rule groups are this service's records.
pub fn register_as_the_endpoint_packet_filter<Eng: Send + Sync + 'static>(engine: &Eng) {
    if let (Some(filters), Some(firewalls)) = (
        EndpointPacketFilters::of(engine),
        StoredFirewalls::of(engine),
    ) {
        filters.registering(Arc::new(firewalls));
    }
}

/// The inspection ONE firewall endpoint performs: everything the two stages are stated over,
/// read out of the store once.
#[derive(Debug, Clone)]
pub struct Inspection {
    /// Whether the policy is evaluated under `STRICT_ORDER` ([`super::effective_rule_order`]).
    pub strict_rule_order: bool,
    /// `FirewallPolicy$StatelessDefaultActions`.
    pub stateless_default_actions: Vec<String>,
    /// `FirewallPolicy$StatefulDefaultActions`.
    pub stateful_default_actions: Vec<String>,
    /// The stateless rule groups the policy references, in their reference priority order.
    pub stateless_groups: Vec<(i32, RuleGroup)>,
    /// The stateful rule groups the policy references, in their reference priority order.
    pub stateful_groups: Vec<(i32, RuleGroup)>,
}

impl Inspection {
    /// What this endpoint does with `packet`: the two stages, in the order a firewall reaches
    /// them (see the module docs).
    #[must_use]
    pub fn verdict(&self, packet: &InspectedPacket) -> PacketVerdict {
        match self.stateless_verdict(packet) {
            Some(decided) => decided,
            None => self.stateful_verdict(packet),
        }
    }

    /// What the STATELESS stage decides about `packet` — `None` when it forwards the packet to
    /// the stateful rule engine, which is what the stage's `aws:forward_to_sfe` action and the
    /// same default action mean.
    fn stateless_verdict(&self, packet: &InspectedPacket) -> Option<PacketVerdict> {
        let matched = self.stateless_groups.iter().find_map(|(_, group)| {
            let rules = group
                .rules_source
                .stateless_rules_and_custom_actions
                .as_ref()?;
            let mut ordered: Vec<_> = rules.stateless_rules.iter().collect();
            ordered.sort_by_key(|rule| rule.priority);
            ordered
                .into_iter()
                .find(|rule| match_attributes_match(&rule.rule_definition.match_attributes, packet))
                .map(|rule| rule.rule_definition.actions.clone())
        });
        let actions = match &matched {
            Some(actions) => actions.as_slice(),
            None => self.stateless_default_actions.as_slice(),
        };
        stateless_action_verdict(actions)
    }

    /// What the STATEFUL stage decides about a packet the stateless stage forwarded.
    fn stateful_verdict(&self, packet: &InspectedPacket) -> PacketVerdict {
        let mut matched: Vec<String> = Vec::new();
        for (_, group) in &self.stateful_groups {
            for action in matching_stateful_actions(group, packet) {
                if self.strict_rule_order {
                    // The groups are in priority order and a group's rules in the order they
                    // were given, so the FIRST matching rule is the one that decides.
                    return stateful_action_verdict(&action);
                }
                matched.push(action);
            }
        }
        // Under the default rule order it is the ACTION that decides between the rules that
        // matched, in Suricata's own order: pass, then drop, then reject, then alert.
        for action in [STATEFUL_PASS, STATEFUL_DROP, STATEFUL_REJECT, STATEFUL_ALERT] {
            if matched.iter().any(|carried| carried == action) {
                return stateful_action_verdict(action);
            }
        }
        // No stateful rule matched, so the policy's own stateful default actions decide.
        if self
            .stateful_default_actions
            .iter()
            .any(|action| action.starts_with(STATEFUL_DEFAULT_DROP_PREFIX))
        {
            return PacketVerdict::Drop;
        }
        PacketVerdict::Pass
    }
}

/// What a set of stateless actions decides: the standard action among them
/// ([`STATELESS_PASS`], [`STATELESS_DROP`], [`STATELESS_FORWARD`]), `None` being the forward to
/// the stateful engine.
///
/// "For every rule, you must specify exactly one of the following standard actions"
/// (`RuleDefinition$Actions`), and the custom actions beside it publish metrics rather than
/// decide the packet, so a name that is not one of the three decides nothing. A set naming no
/// standard action at all leaves the packet to the stateful engine, which is what a policy
/// whose default actions this service holds none of does.
fn stateless_action_verdict(actions: &[String]) -> Option<PacketVerdict> {
    for action in actions {
        match action.as_str() {
            STATELESS_PASS => return Some(PacketVerdict::Pass),
            STATELESS_DROP => return Some(PacketVerdict::Drop),
            STATELESS_FORWARD => return None,
            _ => {}
        }
    }
    None
}

/// What one stateful action decides: `PASS` and `ALERT` leave the packet on its way, `DROP` and
/// `REJECT` stop it (`StatefulRule$Action`).
fn stateful_action_verdict(action: &str) -> PacketVerdict {
    match action {
        STATEFUL_DROP | STATEFUL_REJECT => PacketVerdict::Drop,
        _ => PacketVerdict::Pass,
    }
}

/// The actions of every rule of `group` that `packet` matches, in the order the rules were
/// given.
///
/// A stateful rule group states its rules in either of the two forms the model carries, and
/// both are read: the structured `StatefulRules`, and the `RulesString` "provided in Suricata
/// compatible rules", "with one rule per line" — whose header is read with the same scanner
/// this service reads a submitted rules string with ([`super::stateful_rules`]), so nothing
/// here parses that format itself.
fn matching_stateful_actions(group: &RuleGroup, packet: &InspectedPacket) -> Vec<String> {
    let mut actions: Vec<String> = group
        .rules_source
        .stateful_rules
        .iter()
        .flatten()
        .filter(|rule| header_matches(&rule.header, packet))
        .map(|rule: &StatefulRule| rule.action.trim().to_ascii_uppercase())
        .collect();
    let from_string = group
        .rules_source
        .rules_string
        .as_deref()
        .map(|rules| {
            super::suricata_rule_lines(rules)
                .filter_map(scanned_rule)
                .filter(|(_, header)| header_matches(header, packet))
                .map(|(action, _)| action)
                .collect::<Vec<String>>()
        })
        .unwrap_or_default();
    actions.extend(from_string);
    actions
}

/// The action and the header one rule of a Suricata flat-format rules string states, read with
/// the scanner — `None` for a rule the scanner could not read a whole header out of, which
/// states no criteria this service can compare a packet against.
fn scanned_rule(rule: &str) -> Option<(String, Header)> {
    let mut action: Option<String> = None;
    let mut header = Header::default();
    for event in RuleScanner::new(rule) {
        match event {
            Ok(RuleScanEvent::Action(token)) => action = Some(token.trim().to_ascii_uppercase()),
            Ok(RuleScanEvent::Protocol(token)) => header.protocol = token.trim().to_string(),
            Ok(RuleScanEvent::SourceIp(token)) => header.source = token.trim().to_string(),
            Ok(RuleScanEvent::SourcePort(token)) => header.source_port = token.trim().to_string(),
            Ok(RuleScanEvent::Direction(token)) => header.direction = direction_of(token.trim()),
            Ok(RuleScanEvent::DestIp(token)) => header.destination = token.trim().to_string(),
            Ok(RuleScanEvent::DestPort(token)) => {
                header.destination_port = token.trim().to_string();
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let action = action?;
    if header.protocol.is_empty() || header.source.is_empty() || header.destination.is_empty() {
        return None;
    }
    Some((action, header))
}

/// The `StatefulRuleDirection` the arrow a Suricata rule is written with states: `<>` is the
/// bidirectional form, which is what `ANY` means, and `->` is the forward one.
fn direction_of(arrow: &str) -> String {
    if arrow.contains("<>") || arrow.contains("<-") {
        DIRECTION_ANY.to_string()
    } else {
        "FORWARD".to_string()
    }
}

/// Whether the stateful criteria `header` states match `packet`.
///
/// Every criterion has to match, and each is read as the model states it: `ANY` matches
/// anything, an address is "an IP address or a block of IP addresses in Classless Inter-Domain
/// Routing (CIDR) notation", a port is "an individual port … and you can specify a port range,
/// for example `1990:1994`", and the direction decides whether the packet's own orientation is
/// compared one way or both ([`DIRECTION_ANY`]).
fn header_matches(header: &Header, packet: &InspectedPacket) -> bool {
    if !protocol_matches(&header.protocol, &packet.protocol) {
        return false;
    }
    let forward = address_matches(&header.source, &packet.source)
        && port_matches(&header.source_port, packet.source_port)
        && address_matches(&header.destination, &packet.destination)
        && port_matches(&header.destination_port, packet.destination_port);
    if forward {
        return true;
    }
    // A bidirectional rule "matches … both from the source to the destination and from the
    // destination to the source", so the packet is compared against the mirrored criteria too.
    header.direction.trim().eq_ignore_ascii_case(DIRECTION_ANY)
        && address_matches(&header.source, &packet.destination)
        && port_matches(&header.source_port, packet.destination_port)
        && address_matches(&header.destination, &packet.source)
        && port_matches(&header.destination_port, packet.source_port)
}

/// Whether the protocol criterion `stated` matches a packet of `carried`: `IP` matches every
/// protocol, and every other value names one.
fn protocol_matches(stated: &str, carried: &str) -> bool {
    let stated = stated.trim();
    stated.eq_ignore_ascii_case(HEADER_EVERY_PROTOCOL) || stated.eq_ignore_ascii_case(carried)
}

/// Whether the address criterion `stated` covers `address`: `ANY` covers every address, and
/// anything else is an address or a CIDR block ([`block_contains`]).
fn address_matches(stated: &str, address: &str) -> bool {
    let stated = stated.trim();
    if stated.eq_ignore_ascii_case(HEADER_ANY) {
        return true;
    }
    // A rule variable (`$HOME_NET`) names a set this service holds no definition for here, so
    // it covers nothing rather than everything.
    if stated.starts_with('$') || stated.starts_with('!') {
        return false;
    }
    stated
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .any(|entry| block_contains(entry.trim(), address))
}

/// Whether the port criterion `stated` covers `port`: `ANY` covers every port, a number names
/// one, and `from:to` names the range between them, the two forms `Header$SourcePort`
/// documents.
fn port_matches(stated: &str, port: u16) -> bool {
    let stated = stated.trim();
    if stated.is_empty() || stated.eq_ignore_ascii_case(HEADER_ANY) {
        return true;
    }
    stated
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .any(|entry| {
            let entry = entry.trim();
            match entry.split_once(':') {
                Some((from, to)) => {
                    let from = from.trim().parse::<u16>().unwrap_or(0);
                    let to = to.trim().parse::<u16>().unwrap_or(u16::MAX);
                    (from..=to).contains(&port)
                }
                None => entry.parse::<u16>().is_ok_and(|named| named == port),
            }
        })
}

/// Whether the stateless criteria `attributes` match `packet`.
///
/// "Each match attributes set can include one or more items such as IP address, CIDR range,
/// port number, protocol, and TCP flags" (`MatchAttributes`), and a setting the rule leaves out
/// matches anything: "if not specified, this matches with any source address"
/// (`MatchAttributes$Sources`). A rule that inspects TCP FLAGS states a criterion over a part
/// of the packet this emulator holds nothing of, so it matches no packet carried here rather
/// than matching one on its other criteria alone.
fn match_attributes_match(attributes: &MatchAttributes, packet: &InspectedPacket) -> bool {
    if attributes
        .tcp_flags
        .as_ref()
        .is_some_and(|flags| !flags.is_empty())
    {
        return false;
    }
    let protocols = attributes.protocols.as_deref().unwrap_or_default();
    if !protocols.is_empty() {
        let carried = PROTOCOL_NUMBERS
            .iter()
            .find(|(keyword, _)| keyword.eq_ignore_ascii_case(&packet.protocol))
            .map(|(_, number)| *number);
        if !carried.is_some_and(|number| protocols.contains(&number)) {
            return false;
        }
    }
    let addresses_match = |stated: Option<&Vec<crate::ops::types::Address>>, address: &str| {
        stated.is_none_or(|addresses| {
            addresses.is_empty()
                || addresses
                    .iter()
                    .any(|entry| block_contains(entry.address_definition.trim(), address))
        })
    };
    let ports_match = |stated: Option<&Vec<crate::ops::types::PortRange>>, port: u16| {
        stated.is_none_or(|ranges| {
            ranges.is_empty()
                || ranges.iter().any(|range| {
                    let from = u16::try_from(range.from_port).unwrap_or(0);
                    let to = u16::try_from(range.to_port).unwrap_or(u16::MAX);
                    (from.min(to)..=from.max(to)).contains(&port)
                })
        })
    };
    addresses_match(attributes.sources.as_ref(), &packet.source)
        && addresses_match(attributes.destinations.as_ref(), &packet.destination)
        && ports_match(attributes.source_ports.as_ref(), packet.source_port)
        && ports_match(attributes.destination_ports.as_ref(), packet.destination_port)
}

/// Whether the address or CIDR block `block` contains `address`.
///
/// Both are read by the standard library's own address parser rather than by anything written
/// here, and the prefix is compared over the parsed bytes, so an IPv4 block never contains an
/// IPv6 address or the other way round. A block this parse cannot read contains nothing.
fn block_contains(block: &str, address: &str) -> bool {
    let Ok(address) = address.trim().parse::<IpAddr>() else {
        return false;
    };
    let (network, prefix) = match block.split_once('/') {
        Some((network, prefix)) => {
            let Ok(prefix) = prefix.trim().parse::<u32>() else {
                return false;
            };
            (network, prefix)
        }
        // An address with no prefix at all names exactly itself, which is the whole-length
        // prefix of its own family.
        None => (block, u32::MAX),
    };
    let Ok(network) = network.trim().parse::<IpAddr>() else {
        return false;
    };
    let (network, address) = match (network, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) => {
            (network.octets().to_vec(), address.octets().to_vec())
        }
        (IpAddr::V6(network), IpAddr::V6(address)) => {
            (network.octets().to_vec(), address.octets().to_vec())
        }
        // Two different families: no block of one contains an address of the other.
        _ => return false,
    };
    let bits = u32::try_from(network.len().saturating_mul(8)).unwrap_or(u32::MAX);
    let prefix = prefix.min(bits);
    let mut left = prefix;
    for (network_byte, address_byte) in network.iter().zip(&address) {
        if left == 0 {
            break;
        }
        let taken = left.min(8);
        let mask = u8::try_from(0xFF_u16 << (8 - taken) & 0xFF).unwrap_or(0xFF);
        if network_byte & mask != address_byte & mask {
            return false;
        }
        left -= taken;
    }
    true
}
