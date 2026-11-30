// SPDX-License-Identifier: CC0-1.0

//! The account guardrail a cluster launch is held to: block public access.
//!
//! One concern of this service's state, and the GATE side of the configuration
//! [`super::BlockPublicAccessRecord`] holds — as against the put and the read of it, which are
//! that record's own.
//!
//! # The rule this module implements
//!
//! "When `BlockPublicSecurityGroupRules` is set to `true`, Amazon EMR prevents cluster creation
//! if one of the cluster's security groups has a rule that allows inbound traffic from 0.0.0.0/0
//! or ::/0 on a port, unless the port is specified as an exception using
//! `PermittedPublicSecurityGroupRuleRanges`" (`BlockPublicAccessConfiguration` doc, Smithy
//! model). So the configuration the account holds is consulted for EVERY cluster the account
//! launches, against the ingress really on the groups that launch names
//! ([`super::NodeSecurityGroups`] and the service-access group beside them,
//! [`super::ManagedSecurityGroups`]), and a cluster whose groups admit the public internet on a
//! port no exception covers is prevented.
//!
//! "Prevented" is a failure of the CLUSTER rather than a refusal of the call, exactly as an
//! unresolvable reference of the same launch is ([`super::launch_validation`]): `RunJobFlow`
//! answers its `JobFlowId`, and the cluster reaches `TERMINATED_WITH_ERRORS` through
//! `TERMINATING` carrying the modelled `VALIDATION_ERROR` reason and the sentence naming the
//! rule that blocked it, with none of the Amazon EC2 capacity that launch would have provisioned
//! provisioned. That is the ONE path this module feeds — the launch's own validation failure —
//! so a prevented cluster and a cluster whose subnet does not exist settle through the same
//! machinery.
//!
//! # What grounds a refusal
//!
//! A security group and its rules are Amazon EC2's resource, so what the cluster's groups admit
//! is read THERE, over the in-process callback ([`super::studio_network::ec2_client`]). A read
//! Amazon EC2 did not answer establishes nothing and prevents nothing: an emulator with no
//! Amazon EC2 mounted knows no group's rules, and a guardrail asserted from silence would
//! prevent a launch no rule blocks.
//!
//! # What counts as a public port
//!
//! A rule admits the public internet when it names the whole IPv4 or the whole IPv6 address
//! space as a source ([`PUBLIC_IPV4_CIDR`], [`PUBLIC_IPV6_CIDR`]) — a rule whose sources are
//! other security groups, prefix lists or narrower CIDRs admits no public source and is not the
//! rule the guardrail is about, which is also why the ingress Amazon EMR writes onto the groups
//! it manages ([`super::managed_security_groups`]) never blocks a launch.
//!
//! The PORTS such a rule opens are the ones its protocol gives it: a rule naming every protocol
//! (`-1`) carries no port range and reaches every port, a rule over a port-carrying protocol
//! reaches the span `FromPort`..`ToPort` (every port when it states neither), and a rule over
//! ICMP opens no port at all — its two numbers are "the start port is -1 (all ICMP types) …
//! the end port … -1 (all ICMP codes)" (`IpPermission$ToPort` doc, Amazon EC2 model), which is a
//! message type and code rather than a port.

use super::*;

/// The source CIDR a rule admitting every IPv4 address carries, which is one of the two
/// sources the guardrail is stated in terms of.
const PUBLIC_IPV4_CIDR: &str = "0.0.0.0/0";

/// The same for every IPv6 address.
const PUBLIC_IPV6_CIDR: &str = "::/0";

/// `IpPermission$IpProtocol` for a rule admitting EVERY protocol ("use `-1` to specify all
/// protocols", Amazon EC2 model): such a rule carries no port range and reaches every port.
const PROTOCOL_ALL: &str = "-1";

/// The protocols whose two port members are an ICMP message TYPE and CODE rather than ports
/// (`IpPermission$FromPort`/`$ToPort` docs), so a rule over one of them opens no port.
const PORTLESS_PROTOCOLS: [&str; 2] = ["icmp", "icmpv6"];

/// The lowest and highest port a rule can reach, which is the span of a rule that names no
/// port range at all. The bounds are Amazon EMR's own `Port` range, less the `-1` that stands
/// for "all ICMP types" rather than for a port
/// (`com.amazonaws.emr#Port`, `range { min: -1, max: 65535 }`).
const LOWEST_PORT: i32 = 0;
/// See [`LOWEST_PORT`].
const HIGHEST_PORT: i32 = PORT_MAX;

/// `ClusterStateChangeReason$Message` for a cluster block public access prevented, naming the
/// rule that blocked it: which of the cluster's security groups carries it, which public source
/// it admits and which port it opens that no exception covers.
///
/// The fixed text states the rule the model documents — Amazon EMR "prevents cluster creation if
/// one of the cluster's security groups has a rule that allows inbound traffic from 0.0.0.0/0 or
/// ::/0 on a port, unless the port is specified as an exception using
/// `PermittedPublicSecurityGroupRuleRanges`" (`BlockPublicAccessConfiguration` doc) — and its
/// variable parts come from the request and this account's own state: the group Amazon EC2 holds
/// the rule on, that rule's own public source, the first port of it the account permits no public
/// access on, and the exceptions the account's configuration really states
/// ([`rendered_exceptions`]). RECORDED behavior names the group and the permitted ports in the
/// sentence, which is what lets a caller act on it: either revoke that rule or except that port.
#[must_use]
pub fn blocked_public_rule_message(
    group_id: &str,
    source_cidr: &str,
    port: i32,
    permitted: &[(i32, i32)],
) -> String {
    format!(
        "Amazon EMR block public access prevented cluster creation: security group {group_id} \
         has a rule that allows inbound traffic from {source_cidr} on port {port}, which is not \
         among the ports PermittedPublicSecurityGroupRuleRanges excepts: {exceptions}.",
        exceptions = rendered_exceptions(permitted),
    )
}

/// The ports the account's configuration excepts, as the sentence above states them: each range
/// as the single port it covers or as its two bounds, in ascending order, and `none` for a
/// configuration that excepts no port at all — which is what a put naming no range states
/// (`BlockPublicAccessRecord::put`).
#[must_use]
fn rendered_exceptions(permitted: &[(i32, i32)]) -> String {
    if permitted.is_empty() {
        return "none".to_string();
    }
    permitted
        .iter()
        .map(|(min, max)| {
            if min == max {
                min.to_string()
            } else {
                format!("{min}-{max}")
            }
        })
        .collect::<Vec<String>>()
        .join(", ")
}

/// The security groups of one cluster the guardrail is applied to, deduplicated and in the
/// order its launch names them.
///
/// "one of the cluster's security groups" (`BlockPublicAccessConfiguration` doc) is every group
/// the launch wired the cluster to: the groups its primary and its core/task nodes are launched
/// behind, each read through the one reading of that membership
/// ([`NodeSecurityGroups::of`]), and the service-access group beside them, which the launch
/// hands Amazon EMR for the same cluster ([`ManagedSecurityGroups::of`]). Nothing is stored
/// here that the cluster's own record does not already hold.
#[must_use]
pub fn cluster_security_groups(cluster: &ClusterRecord) -> Vec<String> {
    let nodes = NodeSecurityGroups::of(cluster);
    let service_access = ManagedSecurityGroups::of(cluster).service_access;
    let mut groups: Vec<String> = Vec::new();
    for group_id in nodes
        .master
        .iter()
        .chain(nodes.slave.iter())
        .chain(service_access.iter())
    {
        if !groups.iter().any(|held| held == group_id) {
            groups.push(group_id.clone());
        }
    }
    groups
}

/// Why block public access prevents the cluster whose groups are `group_ids`, or `None` when
/// the account's configuration leaves the guardrail off, when no rule on those groups admits a
/// public source, and when every port such a rule opens is permitted.
///
/// `None` is also what a read Amazon EC2 did not answer yields, for the reason this module's
/// header gives: a group whose rules could not be read blocks nothing.
///
/// The groups are resolved one at a time, so the first group carrying a blocked rule decides
/// the sentence — a read batching every group is refused as a whole the moment one id does not
/// resolve, which would say nothing about the rules on the others.
pub async fn public_access_block_failure(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configuration: &BlockPublicAccessConfiguration,
    group_ids: &[String],
) -> Option<String> {
    if !configuration.block_public_security_group_rules || group_ids.is_empty() {
        return None;
    }
    let permitted = permitted_ports(configuration);
    let client = studio_network::ec2_client(ctx, region);
    for group_id in group_ids {
        let answer = client
            .describe_security_groups()
            .group_ids(group_id)
            .send()
            .await;
        let groups = match answer {
            Ok(output) => output.security_groups().to_vec(),
            Err(error) => {
                // The caller's own value is rendered in its escaped `Debug` form, so an
                // identifier carrying a newline cannot forge a log line.
                ::tracing::debug!(
                    requested = ?group_id,
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "the rules on a security group of a cluster launch could not be read from \
                     Amazon EC2"
                );
                continue;
            }
        };
        for group in &groups {
            for rule in group.ip_permissions() {
                if let Some((source_cidr, port)) = blocked_rule(rule, &permitted) {
                    return Some(blocked_public_rule_message(
                        group.group_id().unwrap_or(group_id.as_str()),
                        source_cidr,
                        port,
                        &permitted,
                    ));
                }
            }
        }
    }
    None
}

/// The public source `rule` admits and the first port it opens that `permitted` does not cover,
/// or `None` when it admits no public source or opens no unpermitted port.
///
/// IPv4 is read before IPv6 because the rule is stated in that order
/// ("0.0.0.0/0 or ::/0"), so a rule admitting both names the IPv4 source.
fn blocked_rule<'a>(
    rule: &'a ::aws_sdk_ec2::types::IpPermission,
    permitted: &[(i32, i32)],
) -> Option<(&'a str, i32)> {
    let (from_port, to_port) = rule_port_span(rule)?;
    let port = first_unpermitted_port(from_port, to_port, permitted)?;
    let public_v4 = rule
        .ip_ranges()
        .iter()
        .any(|range| range.cidr_ip() == Some(PUBLIC_IPV4_CIDR));
    if public_v4 {
        return Some((PUBLIC_IPV4_CIDR, port));
    }
    let public_v6 = rule
        .ipv6_ranges()
        .iter()
        .any(|range| range.cidr_ipv6() == Some(PUBLIC_IPV6_CIDR));
    public_v6.then_some((PUBLIC_IPV6_CIDR, port))
}

/// The ports `rule` opens, or `None` for a rule that opens none — the ICMP family, whose two
/// numbers are a message type and code (this module's header).
fn rule_port_span(rule: &::aws_sdk_ec2::types::IpPermission) -> Option<(i32, i32)> {
    let protocol = rule.ip_protocol().unwrap_or(PROTOCOL_ALL);
    if PORTLESS_PROTOCOLS
        .iter()
        .any(|portless| protocol.eq_ignore_ascii_case(portless))
    {
        return None;
    }
    if protocol == PROTOCOL_ALL {
        return Some((LOWEST_PORT, HIGHEST_PORT));
    }
    // A rule that states only one end of its span opens that port alone on the end it states:
    // the other end is read as the same port, which is how Amazon EC2 reports a single-port
    // rule. A rule stating neither reaches every port of its protocol.
    match (rule.from_port(), rule.to_port()) {
        (Some(from), Some(to)) => Some((from.min(to), from.max(to))),
        (Some(port), None) | (None, Some(port)) => Some((port, port)),
        (None, None) => Some((LOWEST_PORT, HIGHEST_PORT)),
    }
}

/// The port ranges the account permits public access on, normalized and sorted by their lower
/// bound, so the walk below costs one pass over them.
///
/// "To specify a single port, use the same value for `MinRange` and `MaxRange`" (`PortRange`
/// doc), and `MaxRange` is not required — a range that states none is the single port
/// `MinRange`. A range stated the other way round covers the ports between its two values
/// whichever order they were given in.
fn permitted_ports(configuration: &BlockPublicAccessConfiguration) -> Vec<(i32, i32)> {
    let mut ranges: Vec<(i32, i32)> = configuration
        .permitted_public_security_group_rule_ranges
        .as_deref()
        .unwrap_or_default()
        .iter()
        .map(|range| {
            let other = range.max_range.unwrap_or(range.min_range);
            (range.min_range.min(other), range.min_range.max(other))
        })
        .collect();
    ranges.sort_unstable();
    ranges
}

/// The lowest port of `from..=to` that no range in `permitted` covers, or `None` when every
/// port of the span is permitted.
///
/// `permitted` is sorted by lower bound ([`permitted_ports`]), so one pass over it is enough:
/// each range either leaves the candidate uncovered — and the candidate is then the answer,
/// because every later range starts higher — or carries it past its own upper bound.
fn first_unpermitted_port(from: i32, to: i32, permitted: &[(i32, i32)]) -> Option<i32> {
    let mut candidate = from;
    for (min, max) in permitted {
        if *min > candidate {
            break;
        }
        if *max >= candidate {
            candidate = max.saturating_add(1);
            if candidate > to {
                return None;
            }
        }
    }
    (candidate <= to).then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A configuration permitting `ranges`, each stated as the pair a caller puts.
    fn configuration(
        blocking: bool,
        ranges: &[(i32, Option<i32>)],
    ) -> BlockPublicAccessConfiguration {
        BlockPublicAccessConfiguration {
            block_public_security_group_rules: blocking,
            permitted_public_security_group_rule_ranges: Some(
                ranges
                    .iter()
                    .map(|(min_range, max_range)| PortRange {
                        min_range: *min_range,
                        max_range: *max_range,
                    })
                    .collect(),
            ),
            classification: None,
            configurations: None,
            properties: None,
        }
    }

    #[test]
    fn the_sentence_states_every_exception_the_configuration_holds() {
        for (case, ranges, expected) in [
            ("no exception at all", vec![], "none"),
            ("one single-port range", vec![(22, Some(22))], "22"),
            ("a range of ports", vec![(8000, Some(9000))], "8000-9000"),
            (
                "several ranges, out of order",
                vec![(8000, Some(9000)), (22, None)],
                "22, 8000-9000",
            ),
        ] {
            let permitted = permitted_ports(&configuration(true, &ranges));
            assert_eq!(
                rendered_exceptions(&permitted),
                expected,
                "case {case:?}: expected {expected:?} for {permitted:?}"
            );
        }
    }

    #[test]
    fn a_single_port_exception_may_state_one_bound_or_two() {
        for (case, ranges) in [
            ("both bounds", vec![(22, Some(22))]),
            ("the lower bound alone", vec![(22, None)]),
        ] {
            let permitted = permitted_ports(&configuration(true, &ranges));
            assert_eq!(
                first_unpermitted_port(22, 22, &permitted),
                None,
                "case {case:?}: port 22 is permitted, got {permitted:?}"
            );
            assert_eq!(
                first_unpermitted_port(23, 23, &permitted),
                Some(23),
                "case {case:?}: port 23 is not permitted, got {permitted:?}"
            );
        }
    }

    #[test]
    fn a_span_is_permitted_only_when_every_port_of_it_is() {
        let permitted = permitted_ports(&configuration(true, &[(80, Some(81)), (83, Some(83))]));
        for (case, from, to, expected) in [
            ("the whole span permitted", 80, 81, None),
            ("a gap inside the span", 80, 83, Some(82)),
            ("a span above every range", 100, 110, Some(100)),
            ("a span below every range", 1, 10, Some(1)),
            ("every port", LOWEST_PORT, HIGHEST_PORT, Some(LOWEST_PORT)),
        ] {
            assert_eq!(
                first_unpermitted_port(from, to, &permitted),
                expected,
                "case {case:?}: expected {expected:?} for {from}..={to} of {permitted:?}"
            );
        }
    }
}
