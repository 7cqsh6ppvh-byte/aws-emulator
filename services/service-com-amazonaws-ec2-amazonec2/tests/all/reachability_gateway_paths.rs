// SPDX-License-Identifier: CC0-1.0

//! A Reachability Analyzer path one end of which is a GATEWAY of the VPC, driven over
//! `ec2Query` (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: **an analysis of a path between a network interface and a gateway of
//! its VPC reaches the terminal `succeeded` status and reports a verdict computed from stored
//! state — the route that subnet holds to the gateway, the interface's own security groups and
//! its subnet's network ACL, read in the one direction the packet crosses them.** "Indicates
//! whether the destination is reachable from the source"
//! (`NetworkInsightsAnalysis$NetworkPathFound`) is a function of that state, and `failed` is
//! reserved for an analysis that produced no result at all: `CreateNetworkInsightsPath` accepts
//! a gateway as either end, so such a path is analysed rather than failed.
//!
//! The rows differ along what the rule generalises over: which direction the packet runs (from
//! the interface to the gateway and from the gateway to the interface), which KIND of gateway
//! the end is (an internet gateway, a virtual private gateway), whether the subnet holds a
//! route to that gateway at all, and whether the interface's groups admit the packet — and the
//! explanation of each packet that stopped names the component that stopped it.

use std::time::Duration;

use ec2::state::{
    ANALYSIS_STATUS_RUNNING, ANALYSIS_STATUS_SUCCEEDED, EXPLANATION_ENI_SG_RULES_MISMATCH,
    EXPLANATION_NO_ROUTE_TO_DESTINATION, TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, indexed};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The block the VPC is created with.
const VPC_CIDR: &str = "10.90.0.0/16";

/// The subnet the interface sits in.
const SUBNET_CIDR: &str = "10.90.1.0/24";

/// The port every path here analyses.
const PORT: i32 = 80;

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

/// The network a row analyses: one VPC, one subnet, one interface in a security group of its
/// own, and that VPC's main route table.
struct Network {
    vpc_id: String,
    network_interface: String,
    security_group: String,
    route_table: String,
}

/// Build that network over the wire.
///
/// The interface is given a group of its OWN rather than its VPC's default group, so a row
/// decides what the groups admit: "a security group has an outbound rule that allows all
/// outbound traffic" while a new group has no inbound rule at all.
async fn network(case: &str, router: &MultiServiceRouter) -> Network {
    let body = ok(case, router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = member(case, &body, "vpcId");
    let body = ok(
        case,
        router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", SUBNET_CIDR)],
    )
    .await;
    let subnet_id = member(case, &body, "subnetId");
    let body = ok(
        case,
        router,
        "CreateSecurityGroup",
        &[
            param("VpcId", &vpc_id),
            param("GroupName", "gateway-path"),
            param("GroupDescription", "the interface at one end of the path"),
        ],
    )
    .await;
    let security_group = member(case, &body, "groupId");
    let body = ok(
        case,
        router,
        "CreateNetworkInterface",
        &[
            param("SubnetId", &subnet_id),
            param("SecurityGroupId.1", &security_group),
        ],
    )
    .await;
    let network_interface = member(case, &body, "networkInterfaceId");
    // The table the subnet routes through: the VPC's main table, which every subnet without an
    // association of its own is implicitly associated with.
    let body = ok(
        case,
        router,
        "DescribeRouteTables",
        &[
            param("Filter.1.Name", "vpc-id"),
            param("Filter.1.Value.1", &vpc_id),
        ],
    )
    .await;
    let route_table = elements(&body, "routeTableId")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: no route table of {vpc_id} in {body}"));
    Network {
        vpc_id,
        network_interface,
        security_group,
        route_table,
    }
}

/// An internet gateway attached to `vpc_id`, as its id.
async fn internet_gateway(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    let body = ok(case, router, "CreateInternetGateway", &[]).await;
    let internet_gateway_id = member(case, &body, "internetGatewayId");
    ok(
        case,
        router,
        "AttachInternetGateway",
        &[
            param("InternetGatewayId", &internet_gateway_id),
            param("VpcId", vpc_id),
        ],
    )
    .await;
    internet_gateway_id
}

/// A virtual private gateway attached to `vpc_id`, as its id.
async fn vpn_gateway(case: &str, router: &MultiServiceRouter, vpc_id: &str) -> String {
    let body = ok(case, router, "CreateVpnGateway", &[param("Type", "ipsec.1")]).await;
    let vpn_gateway_id = member(case, &body, "vpnGatewayId");
    ok(
        case,
        router,
        "AttachVpnGateway",
        &[
            param("VpnGatewayId", &vpn_gateway_id),
            param("VpcId", vpc_id),
        ],
    )
    .await;
    vpn_gateway_id
}

/// One analysis as the assertions below read it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Analysis {
    status: String,
    network_path_found: Option<String>,
    /// The `component/id` of every forward-path hop, in the order the packet met them.
    components: Vec<String>,
    /// The `explanationCode` of every explanation.
    explanation_codes: Vec<String>,
}

/// The analysis of `path_id` once it is no longer running.
///
/// The condition is looked at AGAIN in a loop rather than waited out, so nothing here depends
/// on how fast the host runs; the deadline is a generous multiple of the service's own
/// transition span.
async fn analyse(case: &str, router: &MultiServiceRouter, path_id: &str) -> Analysis {
    let started = ok(
        case,
        router,
        "StartNetworkInsightsAnalysis",
        &[
            param("NetworkInsightsPathId", path_id),
            param("ClientToken", &format!("{path_id}-analysis")),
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
            let components = set_items(analysis, "forwardPathComponentSet")
                .into_iter()
                .filter_map(|item| {
                    child(item, "component").and_then(|component| child_text(component, "id"))
                })
                .collect();
            let explanation_codes = set_items(analysis, "explanationSet")
                .into_iter()
                .filter_map(|item| child_text(item, "explanationCode"))
                .collect();
            return Analysis {
                status,
                network_path_found: element(&body, "networkPathFound"),
                components,
                explanation_codes,
            };
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the analysis {analysis_id} must end, last read {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Which kind of gateway the path's other end is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gateway {
    /// An internet gateway, reported as a route's `GatewayId`.
    Internet,
    /// A virtual private gateway, reported as a route's `GatewayId` too.
    Vpn,
}

/// One row: the path, the state around it, and what the analysis has to report.
struct Row {
    case: &'static str,
    gateway: Gateway,
    /// `true` for a path FROM the interface TO the gateway, `false` for the other direction.
    outbound: bool,
    /// The destination of the route the subnet holds to the gateway, or `None` for a subnet
    /// that holds none.
    route: Option<&'static str>,
    /// Whether the interface's group admits the packet inbound — a new group admits none.
    admits_inbound: bool,
    /// Whether the destination is reachable.
    reachable: bool,
    /// The explanation code the analysis has to report, or `None` for a packet that got
    /// through.
    explained_by: Option<&'static str>,
}

/// The rows: both directions, both gateway kinds, a subnet with and without a route to the
/// gateway, and an arriving packet the interface's groups do not admit.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "out through an internet gateway the subnet has a default route to",
            gateway: Gateway::Internet,
            outbound: true,
            route: Some("0.0.0.0/0"),
            admits_inbound: false,
            reachable: true,
            explained_by: None,
        },
        Row {
            case: "out through an internet gateway the subnet has no route to",
            gateway: Gateway::Internet,
            outbound: true,
            route: None,
            admits_inbound: false,
            reachable: false,
            explained_by: Some(EXPLANATION_NO_ROUTE_TO_DESTINATION),
        },
        Row {
            case: "in from an internet gateway, admitted by the interface's group",
            gateway: Gateway::Internet,
            outbound: false,
            route: Some("0.0.0.0/0"),
            admits_inbound: true,
            reachable: true,
            explained_by: None,
        },
        Row {
            case: "in from an internet gateway the interface's group does not admit",
            gateway: Gateway::Internet,
            outbound: false,
            route: Some("0.0.0.0/0"),
            admits_inbound: false,
            reachable: false,
            explained_by: Some(EXPLANATION_ENI_SG_RULES_MISMATCH),
        },
        Row {
            case: "out through a virtual private gateway routed to one remote range",
            gateway: Gateway::Vpn,
            outbound: true,
            route: Some("172.31.0.0/16"),
            admits_inbound: false,
            reachable: true,
            explained_by: None,
        },
        Row {
            case: "in from a virtual private gateway, admitted by the interface's group",
            gateway: Gateway::Vpn,
            outbound: false,
            route: Some("172.31.0.0/16"),
            admits_inbound: true,
            reachable: true,
            explained_by: None,
        },
    ]
}

/// Every row: the analysis succeeds, the verdict follows the stored route and rules, the
/// forward path names the gateway as a hop, and a packet that stopped is explained by the
/// component that stopped it.
#[tokio::test]
async fn a_path_to_a_gateway_of_the_vpc_is_traced_to_a_verdict() {
    for row in rows() {
        let case = row.case;
        // One emulator per row, so each row's VPC, gateway and routes are its own.
        let router = super::ec2_query::emulator().0;
        let built = network(case, &router).await;
        let gateway_id = match row.gateway {
            Gateway::Internet => internet_gateway(case, &router, &built.vpc_id).await,
            Gateway::Vpn => vpn_gateway(case, &router, &built.vpc_id).await,
        };
        if let Some(destination) = row.route {
            ok(
                case,
                &router,
                "CreateRoute",
                &[
                    param("RouteTableId", &built.route_table),
                    param("DestinationCidrBlock", destination),
                    param("GatewayId", &gateway_id),
                ],
            )
            .await;
        }
        if row.admits_inbound {
            ok(
                case,
                &router,
                "AuthorizeSecurityGroupIngress",
                &[
                    param("GroupId", &built.security_group),
                    param("IpPermissions.1.IpProtocol", "tcp"),
                    param("IpPermissions.1.FromPort", &PORT.to_string()),
                    param("IpPermissions.1.ToPort", &PORT.to_string()),
                    param("IpPermissions.1.IpRanges.1.CidrIp", "0.0.0.0/0"),
                ],
            )
            .await;
        }
        let (source, destination) = if row.outbound {
            (built.network_interface.as_str(), gateway_id.as_str())
        } else {
            (gateway_id.as_str(), built.network_interface.as_str())
        };
        let created = ok(
            case,
            &router,
            "CreateNetworkInsightsPath",
            &[
                param("Source", source),
                param("Destination", destination),
                param("Protocol", "tcp"),
                param("DestinationPort", &PORT.to_string()),
                param("ClientToken", "gateway-path"),
            ],
        )
        .await;
        let path_id = member(case, &created, "networkInsightsPathId");

        let analysis = analyse(case, &router, &path_id).await;
        assert_eq!(
            (
                analysis.status.as_str(),
                analysis.network_path_found.as_deref()
            ),
            (
                ANALYSIS_STATUS_SUCCEEDED,
                Some(if row.reachable { "true" } else { "false" })
            ),
            "case {case:?}: expected a succeeded analysis carrying the verdict the stored \
             network gives, got {analysis:?}"
        );
        assert_eq!(
            analysis.components.contains(&gateway_id),
            row.route.is_some(),
            "case {case:?}: the forward path names the gateway {gateway_id} exactly when the \
             packet reached it — a packet nothing forwarded stopped at the route table, got \
             {analysis:?}"
        );
        assert_eq!(
            analysis.explanation_codes,
            row.explained_by
                .map(|code| vec![code.to_string()])
                .unwrap_or_default(),
            "case {case:?}: expected the explanation of where the packet stopped, got \
             {analysis:?}"
        );
    }
}
