// SPDX-License-Identifier: CC0-1.0

//! How the route server surface refuses an Autonomous System Number outside the range its
//! members publish, driven over the wire the service actually speaks — `ec2Query`, through
//! the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: an ASN member of the route server surface is refused, whichever side
//! of the BGP session it configures, with HTTP 400 `InvalidParameterValue` and the sentence
//! `Value (<Member>) for <value> is invalid.` — fixed text around the member as the MODEL
//! declares it (`AmazonSideAsn` for the Amazon side of the session,
//! `CreateRouteServerRequest$AmazonSideAsn`; `PeerAsn` for the appliance's,
//! `RouteServerBgpOptionsRequest$PeerAsn`) and the value exactly as the request sent it.
//! Both members publish the same bounds — "Valid values are from 1 to 4294967295" — so the
//! range is one range, read here from the crate's own
//! [`ec2::state::AMAZON_SIDE_ASN_RANGE`] rather than from a literal, and the refusal is one
//! sentence.
//!
//! Rows differ along what the rule generalises over: WHICH member the request carries (and so
//! which operation reads it), and HOW the value leaves the range — one below the published
//! minimum, a negative value, one above the published maximum, a value far past it and the
//! extremes of the wire's own integer. Each published bound itself is driven as a row of the
//! accepting leg, so the refusal is a refusal of values outside the range rather than of
//! every value. The sentences this suite asserts are written out as the recorded responses
//! give them, never read back out of the implementation.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message};

/// The Region every call here is signed for. A route server endpoint is placed into a subnet
/// of the default VPC, which is seeded for the emulator's default Region, so the calls are
/// signed for that Region.
const REGION: &str = "us-east-1";

/// The status every refusal here carries: a fault of the REQUEST.
const REFUSAL_STATUS: u16 = 400;

/// The code EC2 answers for a member whose value it cannot accept.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The address a peer of the endpoint below is created for when the row is a REFUSAL: a valid
/// IPv4 address, so the refusal a row earns is the ASN's rather than the address's.
const PEER_ADDRESS: &str = "10.0.0.5";

/// One `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// The emulator every call here is dispatched through.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One ASN member of the route server surface: which operation carries it, and the name the
/// refusal has to report it under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AsnMember {
    /// `CreateRouteServerRequest$AmazonSideAsn` — "the private Autonomous System Number (ASN)
    /// for the Amazon side of the BGP session".
    AmazonSide,
    /// `RouteServerBgpOptionsRequest$PeerAsn` — "the Border Gateway Protocol (BGP) Autonomous
    /// System Number (ASN) for the appliance".
    Peer,
}

impl AsnMember {
    /// Both sides of the session the rule is read through.
    const ALL: [Self; 2] = [Self::AmazonSide, Self::Peer];

    /// The ec2Query `Action` that reads this member.
    fn action(self) -> &'static str {
        match self {
            Self::AmazonSide => "CreateRouteServer",
            Self::Peer => "CreateRouteServerPeer",
        }
    }

    /// The name the refusal names this member by: the model's own spelling of it.
    fn reported_name(self) -> &'static str {
        match self {
            Self::AmazonSide => "AmazonSideAsn",
            Self::Peer => "PeerAsn",
        }
    }

    /// The request that submits `asn` for this member. The peer's side needs an endpoint to
    /// configure and an appliance address to reach, so its row carries the endpoint created
    /// below and `peer_address`.
    fn params(self, asn: i64, endpoint_id: &str, peer_address: &str) -> Vec<(String, String)> {
        match self {
            Self::AmazonSide => vec![p("AmazonSideAsn", asn.to_string())],
            Self::Peer => vec![
                p("RouteServerEndpointId", endpoint_id),
                p("PeerAddress", peer_address),
                p("BgpOptions.PeerAsn", asn.to_string()),
            ],
        }
    }
}

/// A route server and one endpoint of it, so the peer rows have an endpoint to configure.
///
/// The ASN of the route server itself is the bottom of the published range, a value every row
/// below agrees is inside it.
async fn seed_endpoint(router: &MultiServiceRouter) -> String {
    let (asn_min, _) = ec2::state::AMAZON_SIDE_ASN_RANGE;
    let (status, body) = call(
        router,
        REGION,
        "CreateRouteServer",
        &[p("AmazonSideAsn", asn_min.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "seeding a route server: expected HTTP 200, got {status} with body {body}"
    );
    let route_server_id = element(&body, "routeServerId")
        .unwrap_or_else(|| panic!("seeding a route server: no routeServerId in {body}"));

    let (status, body) = call(router, REGION, "DescribeSubnets", &[]).await;
    assert_eq!(
        status, 200,
        "reading the account's subnets: expected HTTP 200, got {status} with body {body}"
    );
    let subnet_id = elements(&body, "subnetId")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("the account must hold a subnet, got {body}"));

    let (status, body) = call(
        router,
        REGION,
        "CreateRouteServerEndpoint",
        &[
            p("RouteServerId", &route_server_id),
            p("SubnetId", &subnet_id),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "seeding a route server endpoint: expected HTTP 200, got {status} with body {body}"
    );
    element(&body, "routeServerEndpointId")
        .unwrap_or_else(|| panic!("seeding an endpoint: no routeServerEndpointId in {body}"))
}

/// Every way a submitted ASN leaves the published range, as `(case, value)` rows built from
/// the bounds the members publish rather than from literals of one run.
fn out_of_range_rows() -> Vec<(String, i64)> {
    let (asn_min, asn_max) = ec2::state::AMAZON_SIDE_ASN_RANGE;
    vec![
        ("one below the published minimum".to_string(), asn_min - 1),
        ("a negative ASN".to_string(), -1),
        ("one above the published maximum".to_string(), asn_max + 1),
        ("two above the published maximum".to_string(), asn_max + 2),
        (
            "a value far above the published maximum".to_string(),
            asn_max * 3,
        ),
        ("the largest value the wire carries".to_string(), i64::MAX),
        ("the smallest value the wire carries".to_string(), i64::MIN),
    ]
}

/// The route server ids the account holds, read over the wire.
async fn route_server_ids(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = call(router, REGION, "DescribeRouteServers", &[]).await;
    assert_eq!(
        status, 200,
        "reading the stored route servers: expected HTTP 200, got {status} with body {body}"
    );
    elements(&body, "routeServerId")
}

/// The route server peer ids the account holds, read over the wire.
async fn route_server_peer_ids(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = call(router, REGION, "DescribeRouteServerPeers", &[]).await;
    assert_eq!(
        status, 200,
        "reading the stored route server peers: expected HTTP 200, got {status} with body \
         {body}"
    );
    elements(&body, "routeServerPeerId")
}

/// The rule: every ASN member of the surface, crossed with every way a value leaves the
/// published range, is refused with EC2's code and the one sentence that names the member and
/// the submitted value — and nothing is written.
#[tokio::test]
async fn an_asn_outside_the_published_range_is_refused_in_aws_wording() {
    let router = emulator();
    let endpoint_id = seed_endpoint(&router).await;
    // The seed above is the only route server and the only endpoint, and no peer exists yet.
    let route_servers_before = route_server_ids(&router).await;

    for member in AsnMember::ALL {
        for (departure, asn) in out_of_range_rows() {
            let case = format!("{} with {departure} ({asn})", member.action());
            let (status, body) = call(
                &router,
                REGION,
                member.action(),
                &member.params(asn, &endpoint_id, PEER_ADDRESS),
            )
            .await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, INVALID_PARAMETER_VALUE,
                "case {case:?}: expected {INVALID_PARAMETER_VALUE}, got {code:?} with body \
                 {body}"
            );
            let message = error_message(&body);
            let expected = format!("Value ({}) for {asn} is invalid.", member.reported_name());
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal {expected:?}, got {message:?}"
            );
        }
    }

    assert_eq!(
        route_server_ids(&router).await,
        route_servers_before,
        "a refused create stores nothing, so the account still holds only the seeded route \
         server"
    );
    let peers = route_server_peer_ids(&router).await;
    assert!(
        peers.is_empty(),
        "a refused create stores nothing, so the account still holds no peer, got {peers:?}"
    );
}

/// The accepting leg of the same rule, so the refusal is about values OUTSIDE the range: each
/// published bound is accepted on both sides of the session, and the value the request sent
/// reads back off the stored resource.
#[tokio::test]
async fn each_published_bound_is_accepted_on_both_sides_of_the_session() {
    let (asn_min, asn_max) = ec2::state::AMAZON_SIDE_ASN_RANGE;
    let router = emulator();
    let endpoint_id = seed_endpoint(&router).await;

    for member in AsnMember::ALL {
        for (index, (bound, asn)) in [
            ("the bottom of the published range", asn_min),
            ("the top of the published range", asn_max),
        ]
        .into_iter()
        .enumerate()
        {
            let case = format!("{} with {bound} ({asn})", member.action());
            // One appliance address per accepted peer, so two rows of this leg describe two
            // distinct peers of the same endpoint rather than one peer twice.
            let peer_address = format!("10.0.0.{}", index + 5);
            let (status, body) = call(
                &router,
                REGION,
                member.action(),
                &member.params(asn, &endpoint_id, &peer_address),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with body {body}"
            );
            let reported = match member {
                AsnMember::AmazonSide => element(&body, "amazonSideAsn"),
                AsnMember::Peer => element(&body, "peerAsn"),
            };
            assert_eq!(
                reported.as_deref(),
                Some(asn.to_string().as_str()),
                "case {case:?}: expected the stored ASN {asn} back, got {reported:?} in body \
                 {body}"
            );
        }
    }
}
