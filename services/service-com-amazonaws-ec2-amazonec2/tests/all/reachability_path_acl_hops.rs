// SPDX-License-Identifier: CC0-1.0

//! The network ACL hop a Reachability Analyzer analysis reports, driven over `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`, answered
//! with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: **a succeeded analysis reports every network ACL the packet crosses as
//! a forward-path component whose `Component` names the ACL and whose `AclRule` is the FIRST
//! of that ACL's numbered entries matching the packet, evaluated in ascending rule-number
//! order; an ACL that admits nothing stops the packet, and the explanation of that is the
//! published `SUBNET_ACL_RESTRICTION` code beside the same entry.** "Network ACLs are stateless
//! […] we evaluate the rules in order, starting with the lowest numbered rule" and "as soon as
//! a rule matches traffic, it's applied regardless of any higher-numbered rule that might
//! contradict it" (Amazon VPC User Guide, "Network ACLs"), so WHICH entry decided is a fact of
//! the stored ACL — and `PathComponent` carries `Component` (an `AnalysisComponent`, with
//! `Id`) beside `AclRule` (an `AnalysisAclRule`: `Cidr`, `Egress`, `PortRange`, `Protocol`,
//! `RuleAction`, `RuleNumber`), which is what a client reads to attribute a hop to a rule
//! (`smithy_query(query="shape",shape="PathComponent")`).
//!
//! The rows differ along what that rule generalises over: where the matching entry sits among
//! the ACL's rule numbers (first, after a higher-numbered contradiction, after a
//! lower-numbered entry that does not match the packet), why an earlier entry does not match
//! (its port range, its protocol), which action the deciding entry carries, the packet's own
//! protocol and port, and an entry that matches nothing of the packet, leaving the ACL's own
//! `*` rule to decide.

use std::time::Duration;

use ec2::state::{
    ANALYSIS_STATUS_RUNNING, ANALYSIS_STATUS_SUCCEEDED, EXPLANATION_SUBNET_ACL_RESTRICTION,
    TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, indexed};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The block the VPC the paths run in is created with.
const VPC_CIDR: &str = "10.80.0.0/16";

/// The subnet the packet leaves from.
const SOURCE_SUBNET_CIDR: &str = "10.80.1.0/24";

/// The subnet the packet arrives in — the one the ACL under test is associated with.
const DESTINATION_SUBNET_CIDR: &str = "10.80.2.0/24";

/// The protocol number a network ACL entry names TCP by, and the one it names "every
/// protocol" by: "the protocol number. A value of `-1` means all protocols"
/// (`smithy_query(query="doc",shape="NetworkAclEntry",member="Protocol")`), and IANA's
/// "Protocol Numbers" give 6 for TCP and 17 for UDP.
const PROTOCOL_TCP: &str = "6";

/// See [`PROTOCOL_TCP`].
const PROTOCOL_UDP: &str = "17";

/// See [`PROTOCOL_TCP`].
const PROTOCOL_EVERY: &str = "-1";

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = super::ec2_query::call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// The network the packet crosses: one VPC, two subnets, and an interface in each.
///
/// Neither interface names a security group, so both are in their VPC's default group — the
/// group "your VPC automatically comes with", whose rules admit traffic from the interfaces
/// that share it. The ACL is therefore the only component on the path that can stop the
/// packet, which is what these rows are about.
struct Network {
    vpc_id: String,
    source_interface: String,
    destination_interface: String,
    destination_subnet: String,
}

/// Build that network over the wire.
async fn network(case: &str, router: &MultiServiceRouter) -> Network {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = member(case, &body, "vpcId");
    let mut subnets = Vec::new();
    for cidr_block in [SOURCE_SUBNET_CIDR, DESTINATION_SUBNET_CIDR] {
        let body = ok(
            case,
            router,
            "CreateSubnet",
            &[param("VpcId", &vpc_id), param("CidrBlock", cidr_block)],
        )
        .await;
        subnets.push(member(case, &body, "subnetId"));
    }
    let mut interfaces = Vec::new();
    for subnet_id in &subnets {
        let body = ok(
            case,
            router,
            "CreateNetworkInterface",
            &[param("SubnetId", subnet_id)],
        )
        .await;
        interfaces.push(member(case, &body, "networkInterfaceId"));
    }
    Network {
        vpc_id,
        source_interface: interfaces[0].clone(),
        destination_interface: interfaces[1].clone(),
        destination_subnet: subnets[1].clone(),
    }
}

/// One ingress entry a row puts on the ACL under test.
struct Entry {
    rule_number: i32,
    protocol: &'static str,
    rule_action: &'static str,
    /// The port range the entry applies to, when it names one — an entry naming none applies
    /// to every port of its protocol.
    ports: Option<(i32, i32)>,
}

/// Put `entry` on the ACL `network_acl_id` as an INGRESS entry covering every address.
async fn add_entry(case: &str, router: &MultiServiceRouter, network_acl_id: &str, entry: &Entry) {
    let mut params = vec![
        param("NetworkAclId", network_acl_id),
        param("RuleNumber", &entry.rule_number.to_string()),
        param("Protocol", entry.protocol),
        param("RuleAction", entry.rule_action),
        param("Egress", "false"),
        param("CidrBlock", "0.0.0.0/0"),
    ];
    if let Some((from, to)) = entry.ports {
        params.push(param("PortRange.From", &from.to_string()));
        params.push(param("PortRange.To", &to.to_string()));
    }
    ok(case, router, "CreateNetworkAclEntry", &params).await;
}

/// The `NetworkAclAssociationId` the subnet `subnet_id` holds right now, read off the item
/// that names that subnet rather than the first the selected ACL reports.
async fn acl_association(case: &str, router: &MultiServiceRouter, subnet_id: &str) -> String {
    let body = ok(
        case,
        router,
        "DescribeNetworkAcls",
        &[
            param("Filter.1.Name", "association.subnet-id"),
            param("Filter.1.Value.1", subnet_id),
        ],
    )
    .await;
    let parsed = document(case, &body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "item")
        .find(|node| child_text(*node, "subnetId").as_deref() == Some(subnet_id))
        .and_then(|node| child_text(node, "networkAclAssociationId"))
        .unwrap_or_else(|| panic!("case {case:?}: no association for {subnet_id} in {body}"))
}

/// A network ACL of `vpc_id` carrying `entries` as its ingress rules, associated with
/// `subnet_id` — as its `NetworkAclId`.
///
/// "A network ACL you create denies all inbound and outbound traffic until you add rules"
/// (Amazon VPC User Guide, "Network ACLs"), so the entries a row names are the whole of what
/// this ACL admits.
async fn network_acl(
    case: &str,
    router: &MultiServiceRouter,
    vpc_id: &str,
    subnet_id: &str,
    entries: &[Entry],
) -> String {
    let body = ok(case, router, "CreateNetworkAcl", &[param("VpcId", vpc_id)]).await;
    let network_acl_id = member(case, &body, "networkAclId");
    for entry in entries {
        add_entry(case, router, &network_acl_id, entry).await;
    }
    let association_id = acl_association(case, router, subnet_id).await;
    ok(
        case,
        router,
        "ReplaceNetworkAclAssociation",
        &[
            param("AssociationId", &association_id),
            param("NetworkAclId", &network_acl_id),
        ],
    )
    .await;
    network_acl_id
}

/// One analysis as the assertions below read it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Analysis {
    status: String,
    network_path_found: Option<String>,
    /// Every forward-path component carrying an `aclRule`, as
    /// (`component/id`, `aclRule/ruleNumber`, `aclRule/ruleAction`).
    acl_hops: Vec<(String, String, String)>,
    /// Every explanation, as
    /// (`explanationCode`, `acl/id`, `aclRule/ruleNumber`, `aclRule/ruleAction`, `direction`,
    /// `subnet/id`).
    explanations: Vec<(String, String, String, String, String, String)>,
}

/// The `id` of the `name` child of `node`, as a path component and an explanation name a
/// component by (`AnalysisComponent$Id`).
fn component_id(node: roxmltree::Node<'_, '_>, name: &str) -> String {
    child(node, name)
        .and_then(|component| child_text(component, "id"))
        .unwrap_or_default()
}

/// The analysis `analysis_id` as the describe reports it once it is no longer running.
///
/// The condition is looked at AGAIN in a loop rather than waited out, so nothing here depends
/// on how fast the host runs; the deadline is a generous multiple of the service's own
/// transition span.
async fn analyse(case: &str, router: &MultiServiceRouter, path_id: &str, token: &str) -> Analysis {
    let started = ok(
        case,
        router,
        "StartNetworkInsightsAnalysis",
        &[
            param("NetworkInsightsPathId", path_id),
            param("ClientToken", token),
        ],
    )
    .await;
    assert_eq!(
        element(&started, "status").as_deref(),
        Some(ANALYSIS_STATUS_RUNNING),
        "case {case:?}: an analysis is running when the start answers, got {started}"
    );
    let analysis_id = member(case, &started, "networkInsightsAnalysisId");
    let deadline = std::time::Instant::now() + TRANSITION_DELAY * 60;
    loop {
        let body = ok(
            case,
            router,
            "DescribeNetworkInsightsAnalyses",
            &indexed("NetworkInsightsAnalysisId", &[analysis_id.as_str()]),
        )
        .await;
        let status = member(case, &body, "status");
        if status != ANALYSIS_STATUS_RUNNING {
            let parsed = document(case, &body);
            let analysis = parsed
                .descendants()
                .find(|node| {
                    node.is_element() && child(*node, "networkInsightsAnalysisId").is_some()
                })
                .unwrap_or_else(|| panic!("case {case:?}: no analysis reported in {body}"));
            let acl_hops = set_items(analysis, "forwardPathComponentSet")
                .into_iter()
                .filter_map(|item| {
                    let rule = child(item, "aclRule")?;
                    Some((
                        component_id(item, "component"),
                        child_text(rule, "ruleNumber").unwrap_or_default(),
                        child_text(rule, "ruleAction").unwrap_or_default(),
                    ))
                })
                .collect();
            let explanations = set_items(analysis, "explanationSet")
                .into_iter()
                .map(|item| {
                    let rule = child(item, "aclRule");
                    (
                        child_text(item, "explanationCode").unwrap_or_default(),
                        component_id(item, "acl"),
                        rule.and_then(|rule| child_text(rule, "ruleNumber"))
                            .unwrap_or_default(),
                        rule.and_then(|rule| child_text(rule, "ruleAction"))
                            .unwrap_or_default(),
                        child_text(item, "direction").unwrap_or_default(),
                        component_id(item, "subnet"),
                    )
                })
                .collect();
            return Analysis {
                status,
                network_path_found: element(&body, "networkPathFound"),
                acl_hops,
                explanations,
            };
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the analysis {analysis_id} must end, last read {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The path from `source` to `destination` for `protocol` and `port`, as its id.
async fn path(
    case: &str,
    router: &MultiServiceRouter,
    source: &str,
    destination: &str,
    protocol: &str,
    port: i32,
) -> String {
    let body = ok(
        case,
        router,
        "CreateNetworkInsightsPath",
        &[
            param("Source", source),
            param("Destination", destination),
            param("Protocol", protocol),
            param("DestinationPort", &port.to_string()),
            param("ClientToken", "path-token"),
        ],
    )
    .await;
    member(case, &body, "networkInsightsPathId")
}

/// One row: an ACL, the packet analysed against it, and the entry that has to decide.
struct Row {
    case: &'static str,
    /// The ingress entries the ACL carries, in the order they are added — which is NOT the
    /// order they are evaluated in, so a row may add a higher-numbered entry first.
    entries: &'static [Entry],
    /// The packet's protocol, as `CreateNetworkInsightsPath` names it.
    protocol: &'static str,
    /// Its destination port.
    port: i32,
    /// The entry the ACL has to report as the matching one. Every network ACL carries the
    /// un-numbered `*` rule at 32767 denying everything, which a caller cannot remove, so
    /// some entry always decides.
    decided_by: (i32, &'static str),
    /// Whether the packet gets through.
    reachable: bool,
}

/// The rows: where the deciding entry sits among the rule numbers, why the entries ahead of it
/// do not decide (a port range that does not cover the packet, a protocol that is not its
/// own), both actions, both protocols the modelled `Protocol` catalog carries
/// (`smithy_query(query="shape",shape="Protocol")` -> `["tcp", "udp"]`), and an ACL whose
/// caller-added entry does not match the packet at all, which falls to the ACL's own `*` rule.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an allow for everything ahead of a deny on the port",
            entries: &[
                Entry {
                    rule_number: 100,
                    protocol: PROTOCOL_EVERY,
                    rule_action: "allow",
                    ports: None,
                },
                Entry {
                    rule_number: 150,
                    protocol: PROTOCOL_TCP,
                    rule_action: "deny",
                    ports: Some((22, 22)),
                },
            ],
            protocol: "tcp",
            port: 22,
            decided_by: (100, "allow"),
            reachable: true,
        },
        Row {
            case: "a lower-numbered deny whose port range does not cover the packet",
            entries: &[
                Entry {
                    rule_number: 50,
                    protocol: PROTOCOL_TCP,
                    rule_action: "deny",
                    ports: Some((23, 1024)),
                },
                Entry {
                    rule_number: 100,
                    protocol: PROTOCOL_EVERY,
                    rule_action: "allow",
                    ports: None,
                },
            ],
            protocol: "tcp",
            port: 22,
            decided_by: (100, "allow"),
            reachable: true,
        },
        Row {
            case: "a lower-numbered deny that does cover the packet",
            entries: &[
                Entry {
                    rule_number: 50,
                    protocol: PROTOCOL_TCP,
                    rule_action: "deny",
                    ports: Some((22, 22)),
                },
                Entry {
                    rule_number: 100,
                    protocol: PROTOCOL_EVERY,
                    rule_action: "allow",
                    ports: None,
                },
            ],
            protocol: "tcp",
            port: 22,
            decided_by: (50, "deny"),
            reachable: false,
        },
        Row {
            case: "a deny on another protocol ahead of an allow for this one",
            entries: &[
                Entry {
                    rule_number: 80,
                    protocol: PROTOCOL_TCP,
                    rule_action: "deny",
                    ports: Some((0, 65535)),
                },
                Entry {
                    rule_number: 120,
                    protocol: PROTOCOL_UDP,
                    rule_action: "allow",
                    ports: Some((53, 53)),
                },
            ],
            protocol: "udp",
            port: 53,
            decided_by: (120, "allow"),
            reachable: true,
        },
        Row {
            case: "an ACL whose only entry does not match the packet, which falls to its * rule",
            entries: &[Entry {
                rule_number: 100,
                protocol: PROTOCOL_TCP,
                rule_action: "allow",
                ports: Some((80, 80)),
            }],
            protocol: "tcp",
            port: 22,
            // "A network ACL you create denies all inbound and outbound traffic until you add
            // rules" (Amazon VPC User Guide, "Network ACLs"): that denial is the ACL's own
            // asterisk rule, the highest rule number there is, which no caller can remove.
            decided_by: (32767, "deny"),
            reachable: false,
        },
    ]
}

/// Every row: the analysis succeeds, the verdict follows the entry that decided, and the
/// forward path reports that entry on a component naming the ACL — one component, not the
/// whole ACL and not nothing.
#[tokio::test]
async fn the_forward_path_reports_the_acl_entry_that_decided() {
    for row in rows() {
        let case = row.case;
        // One emulator per row, so each row's VPC, interfaces and ACL are its own.
        let router = super::ec2_query::emulator().0;
        let built = network(case, &router).await;
        let network_acl_id = network_acl(
            case,
            &router,
            &built.vpc_id,
            &built.destination_subnet,
            row.entries,
        )
        .await;
        let path_id = path(
            case,
            &router,
            &built.source_interface,
            &built.destination_interface,
            row.protocol,
            row.port,
        )
        .await;

        let analysis = analyse(case, &router, &path_id, "analysis-token").await;
        assert_eq!(
            (
                analysis.status.as_str(),
                analysis.network_path_found.as_deref()
            ),
            (
                ANALYSIS_STATUS_SUCCEEDED,
                Some(if row.reachable { "true" } else { "false" })
            ),
            "case {case:?}: expected a succeeded analysis whose verdict follows the ACL, got \
             {analysis:?}"
        );
        let crossed: Vec<(String, String)> = analysis
            .acl_hops
            .iter()
            .filter(|(acl_id, _, _)| acl_id == &network_acl_id)
            .map(|(_, rule_number, rule_action)| (rule_number.clone(), rule_action.clone()))
            .collect();
        let expected: Vec<(String, String)> = vec![(
            row.decided_by.0.to_string(),
            row.decided_by.1.to_string(),
        )];
        assert_eq!(
            crossed, expected,
            "case {case:?}: expected the path to cross {network_acl_id} at {expected:?}, got \
             {analysis:?}"
        );
    }
}

/// The same rule where the ACL STOPS the packet: the explanation names the published
/// `SUBNET_ACL_RESTRICTION` code beside the entry that denied it, the direction it was read in
/// and the subnet it filters — and replacing that entry with an allow puts the path back,
/// reported at the same rule number.
#[tokio::test]
async fn an_acl_that_stops_the_packet_explains_itself_until_the_entry_is_replaced() {
    let case = "a deny on the packet's own port";
    let router = super::ec2_query::emulator().0;
    let built = network(case, &router).await;
    let entries = [
        Entry {
            rule_number: 50,
            protocol: PROTOCOL_TCP,
            rule_action: "deny",
            ports: Some((22, 22)),
        },
        Entry {
            rule_number: 100,
            protocol: PROTOCOL_EVERY,
            rule_action: "allow",
            ports: None,
        },
    ];
    let network_acl_id = network_acl(
        case,
        &router,
        &built.vpc_id,
        &built.destination_subnet,
        &entries,
    )
    .await;
    let path_id = path(
        case,
        &router,
        &built.source_interface,
        &built.destination_interface,
        "tcp",
        22,
    )
    .await;

    let blocked = analyse(case, &router, &path_id, "blocked-token").await;
    assert_eq!(
        (
            blocked.status.as_str(),
            blocked.network_path_found.as_deref()
        ),
        (ANALYSIS_STATUS_SUCCEEDED, Some("false")),
        "case {case:?}: expected a succeeded analysis reporting an unreachable path, got \
         {blocked:?}"
    );
    assert_eq!(
        blocked.explanations,
        vec![(
            EXPLANATION_SUBNET_ACL_RESTRICTION.to_string(),
            network_acl_id.clone(),
            "50".to_string(),
            "deny".to_string(),
            "ingress".to_string(),
            built.destination_subnet.clone(),
        )],
        "case {case:?}: expected the subnet ACL restriction explained once, naming the entry \
         that denied the packet, got {blocked:?}"
    );

    // "Replaces an entry (rule) in a network ACL" (`ReplaceNetworkAclEntry`): the same rule
    // number now allows the packet, so the path is open at that rule.
    ok(
        case,
        &router,
        "ReplaceNetworkAclEntry",
        &[
            param("NetworkAclId", &network_acl_id),
            param("RuleNumber", "50"),
            param("Protocol", PROTOCOL_TCP),
            param("RuleAction", "allow"),
            param("Egress", "false"),
            param("CidrBlock", "0.0.0.0/0"),
            param("PortRange.From", "22"),
            param("PortRange.To", "22"),
        ],
    )
    .await;

    let replaced = analyse(case, &router, &path_id, "replaced-token").await;
    assert_eq!(
        (
            replaced.status.as_str(),
            replaced.network_path_found.as_deref()
        ),
        (ANALYSIS_STATUS_SUCCEEDED, Some("true")),
        "case {case:?}: expected the replaced entry to put the path back, got {replaced:?}"
    );
    assert_eq!(
        replaced.explanations,
        Vec::new(),
        "case {case:?}: a packet that got through has nothing to explain, got {replaced:?}"
    );
    let crossed: Vec<(String, String)> = replaced
        .acl_hops
        .iter()
        .filter(|(acl_id, _, _)| acl_id == &network_acl_id)
        .map(|(_, rule_number, rule_action)| (rule_number.clone(), rule_action.clone()))
        .collect();
    assert_eq!(
        crossed,
        vec![("50".to_string(), "allow".to_string())],
        "case {case:?}: expected the path to cross {network_acl_id} at its replaced entry, got \
         {replaced:?}"
    );
}
