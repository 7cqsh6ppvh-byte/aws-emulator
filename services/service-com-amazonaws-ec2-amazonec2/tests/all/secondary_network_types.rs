// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH MEMBERS A SECONDARY NETWORK TAKES, driven over the wire the
//! service actually speaks (`ec2Query`, through the crate's shared [`super::ec2_query`]
//! harness).
//!
//! The rule under test: every member of `CreateSecondaryNetwork` whose own documentation
//! scopes it to one `SecondaryNetworkType` is read against the type the request names — a
//! member documented as required for a type is refused as missing when a request of that type
//! leaves it out, a member documented as not supported for a type is refused as a parameter
//! combination when a request of that type carries it, and the network a create answers with
//! reports exactly the members its type carries and none of the others.
//!
//! Each row is a distinct input along what that generalises over: which type, which member,
//! whether it was given, which side a zone was named from, and each published bound of the
//! native VLAN range plus one past it. The `rdma` type's own CIDR-block round trip, its
//! filters, its paging and its delete are [`super::secondary_networks`]; this suite is about
//! the type's effect on the surface.

use ec2::ops::types::{SECONDARY_NETWORK_TYPE_VALUES, SECONDARY_NETWORK_VLAN_MODE_VALUES};
use ec2::state::{
    NATIVE_VLAN_RANGE, SECONDARY_NETWORK_TYPE_RDMA, SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
    availability_zones_in_region,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, elements, error_code};

/// The Region every call here is signed for, and the Region a created network's ARN names.
const REGION: &str = "us-east-1";

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

async fn create(router: &MultiServiceRouter, params: &[(String, String)]) -> (u16, String) {
    super::ec2_query::call(router, REGION, "CreateSecondaryNetwork", params).await
}

async fn describe(router: &MultiServiceRouter, params: &[(String, String)]) -> (u16, String) {
    super::ec2_query::call(router, REGION, "DescribeSecondaryNetworks", params).await
}

/// One `SecondaryNetworkVlanMode` the model publishes, so the suite drives a value the
/// boundary admits rather than one spelled in here.
fn a_vlan_mode() -> &'static str {
    SECONDARY_NETWORK_VLAN_MODE_VALUES
        .first()
        .expect("the modelled SecondaryNetworkVlanMode enum has at least one value")
}

/// The first zone of [`REGION`], by name and by id, as the service's own zone table reports
/// it — so a request names a zone `DescribeAvailabilityZones` lists.
fn a_zone() -> (String, String) {
    let zones = availability_zones_in_region(REGION);
    let zone = zones.first().expect("the Region has an Availability Zone");
    (zone.zone_name.clone(), zone.zone_id.clone())
}

/// The parameters a WHOLE request of each type carries: everything that type's members
/// require and nothing it does not support.
fn complete_request(network_type: &str) -> Vec<(String, String)> {
    let (zone_name, _) = a_zone();
    let mut params = vec![p("NetworkType", network_type)];
    if network_type == SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE {
        params.push(p("VlanMode", a_vlan_mode()));
        params.push(p("AvailabilityZone", zone_name));
    } else {
        params.push(p("Ipv4CidrBlock", "10.0.0.0/16"));
    }
    params
}

/// The request `complete_request` builds, with `extra` added and the parameters `dropped`
/// taken out — which is how a row says "this member, given or left out".
fn request_with(
    network_type: &str,
    extra: &[(&str, &str)],
    dropped: &[&str],
) -> Vec<(String, String)> {
    let mut params: Vec<(String, String)> = complete_request(network_type)
        .into_iter()
        .filter(|(key, _)| !dropped.contains(&key.as_str()))
        .collect();
    params.extend(extra.iter().map(|(key, value)| p(key, *value)));
    params
}

/// Both modelled types, so the suite covers the catalog rather than one entry of it.
#[test]
fn the_suite_covers_the_whole_modelled_type_catalog() {
    let mut driven = vec![
        SECONDARY_NETWORK_TYPE_RDMA,
        SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
    ];
    driven.sort_unstable();
    let mut modelled = SECONDARY_NETWORK_TYPE_VALUES.to_vec();
    modelled.sort_unstable();
    assert_eq!(
        driven, modelled,
        "expected this suite to drive every modelled SecondaryNetworkType, got {driven:?} \
         against {modelled:?}"
    );
}

/// A request that carries what its type requires succeeds, and the network it answers with
/// reports exactly the members that type carries.
#[tokio::test]
async fn each_type_reports_the_members_it_carries_and_no_others() {
    // (the type, the members its network reports, the members it reports none of)
    let cases: Vec<(&str, Vec<&str>, Vec<&str>)> = vec![
        (
            SECONDARY_NETWORK_TYPE_RDMA,
            vec!["cidrBlock", "associationId"],
            vec![
                "vlanMode",
                "availabilityZone",
                "availabilityZoneId",
                "defaultNativeVlan",
            ],
        ),
        (
            SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            vec![
                "vlanMode",
                "availabilityZone",
                "availabilityZoneId",
                "defaultNativeVlan",
            ],
            vec!["cidrBlock", "associationId"],
        ),
    ];

    for (network_type, carried, absent) in cases {
        let router = emulator();
        let params = complete_request(network_type);
        let (status, body) = create(&router, &params).await;
        assert_eq!(
            status, 200,
            "case {network_type:?}: expected HTTP 200, got {status} with body {body}"
        );
        for member in &carried {
            assert!(
                element(&body, member).is_some(),
                "case {network_type:?}: expected a <{member}> on the network, got {body}"
            );
        }
        for member in &absent {
            assert_eq!(
                element(&body, member),
                None,
                "case {network_type:?}: expected no <{member}> on the network, got {body}"
            );
        }

        // Read back through the describe, so what the create answered is what the store
        // holds rather than what this call composed.
        let id = element(&body, "secondaryNetworkId")
            .unwrap_or_else(|| panic!("case {network_type:?}: no secondaryNetworkId in {body}"));
        let (status, reported) =
            describe(&router, &[p("SecondaryNetworkId.1", id.clone())]).await;
        assert_eq!(
            status, 200,
            "case {network_type:?}: expected HTTP 200 from the describe, got {status} with \
             body {reported}"
        );
        for member in &carried {
            assert_eq!(
                element(&reported, member),
                element(&body, member),
                "case {network_type:?}: expected the describe to report the same <{member}> \
                 as the create, got {reported}"
            );
        }
        for member in &absent {
            assert_eq!(
                element(&reported, member),
                None,
                "case {network_type:?}: expected no <{member}> from the describe, got \
                 {reported}"
            );
        }
        assert_eq!(
            element(&reported, "type").as_deref(),
            Some(network_type),
            "case {network_type:?}: expected the type the request named, got {reported}"
        );
    }
}

/// One row of the refusal table: a request of one type with a member added or left out, and
/// the code EC2 answers it with.
struct Row {
    /// What the row is, for every assertion's message.
    case: &'static str,
    /// The `SecondaryNetworkType` the request names.
    network_type: &'static str,
    /// The parameters the row adds to a whole request of that type.
    extra: Vec<(&'static str, String)>,
    /// The parameters it takes out of one.
    dropped: Vec<&'static str>,
    /// The error code EC2 answers it with.
    code: &'static str,
}

/// A member its type requires and the request left out is refused as a MISSING parameter; a
/// member its type does not support and the request carried is refused as a parameter
/// COMBINATION. Either way nothing is stored.
#[tokio::test]
async fn a_member_outside_its_type_is_refused_and_nothing_is_stored() {
    let (zone_name, zone_id) = a_zone();
    let cases = vec![
        Row {
            case: "an rdma network with no CIDR block",
            network_type: SECONDARY_NETWORK_TYPE_RDMA,
            extra: vec![],
            dropped: vec!["Ipv4CidrBlock"],
            code: "MissingParameter",
        },
        Row {
            case: "an rdma network carrying a VLAN mode",
            network_type: SECONDARY_NETWORK_TYPE_RDMA,
            extra: vec![("VlanMode", a_vlan_mode().to_string())],
            dropped: vec![],
            code: "InvalidParameterCombination",
        },
        Row {
            case: "an rdma network carrying a zone",
            network_type: SECONDARY_NETWORK_TYPE_RDMA,
            extra: vec![("AvailabilityZone", zone_name.clone())],
            dropped: vec![],
            code: "InvalidParameterCombination",
        },
        Row {
            case: "an rdma network carrying a zone id",
            network_type: SECONDARY_NETWORK_TYPE_RDMA,
            extra: vec![("AvailabilityZoneId", zone_id.clone())],
            dropped: vec![],
            code: "InvalidParameterCombination",
        },
        Row {
            case: "an rdma network carrying a native VLAN",
            network_type: SECONDARY_NETWORK_TYPE_RDMA,
            extra: vec![("DefaultNativeVlan", "7".to_string())],
            dropped: vec![],
            code: "InvalidParameterCombination",
        },
        Row {
            case: "a virtual-edge network with no VLAN mode",
            network_type: SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            extra: vec![],
            dropped: vec!["VlanMode"],
            code: "MissingParameter",
        },
        Row {
            case: "a virtual-edge network carrying a CIDR block",
            network_type: SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            extra: vec![("Ipv4CidrBlock", "10.0.0.0/16".to_string())],
            dropped: vec![],
            code: "InvalidParameterCombination",
        },
        Row {
            case: "a virtual-edge network naming no zone",
            network_type: SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            extra: vec![],
            dropped: vec!["AvailabilityZone"],
            code: "MissingParameter",
        },
        Row {
            case: "a virtual-edge network naming a zone from both sides",
            network_type: SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            extra: vec![("AvailabilityZoneId", zone_id.clone())],
            dropped: vec![],
            code: "InvalidParameterCombination",
        },
        Row {
            case: "a virtual-edge network naming a zone the Region does not have",
            network_type: SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            extra: vec![("AvailabilityZone", "us-east-1zz".to_string())],
            dropped: vec!["AvailabilityZone"],
            code: "InvalidParameterValue",
        },
        Row {
            case: "a virtual-edge network naming a zone id the Region does not have",
            network_type: SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            extra: vec![("AvailabilityZoneId", "use1-az99".to_string())],
            dropped: vec!["AvailabilityZone"],
            code: "InvalidParameterValue",
        },
    ];

    for row in cases {
        let Row {
            case,
            network_type,
            extra,
            dropped,
            code: expected,
        } = row;
        let router = emulator();
        let extra: Vec<(&str, &str)> = extra
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        let params = request_with(network_type, &extra, &dropped);
        let (status, body) = create(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            expected,
            "case {case:?}: expected {expected}, got {body}"
        );
        let (status, reported) = describe(&router, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the describe, got {status} with body \
             {reported}"
        );
        assert!(
            elements(&reported, "secondaryNetworkId").is_empty(),
            "case {case:?}: a refused create stores nothing, got {reported}"
        );
    }
}

/// A zone named by NAME and the same zone named by ID make the same network: both sides of
/// the zone are reported whichever side the request named it from.
#[tokio::test]
async fn a_zone_is_reported_from_both_sides_whichever_side_named_it() {
    let zones = availability_zones_in_region(REGION);
    for zone in zones.iter().take(2) {
        for (case, member, value) in [
            ("by name", "AvailabilityZone", zone.zone_name.clone()),
            ("by id", "AvailabilityZoneId", zone.zone_id.clone()),
        ] {
            let case = format!("{} {case}", zone.zone_name);
            let router = emulator();
            let params = request_with(
                SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
                &[(member, value.as_str())],
                &["AvailabilityZone"],
            );
            let (status, body) = create(&router, &params).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200, got {status} with body {body}"
            );
            assert_eq!(
                element(&body, "availabilityZone").as_deref(),
                Some(zone.zone_name.as_str()),
                "case {case:?}: expected the zone's name, got {body}"
            );
            assert_eq!(
                element(&body, "availabilityZoneId").as_deref(),
                Some(zone.zone_id.as_str()),
                "case {case:?}: expected the zone's id, got {body}"
            );
        }
    }
}

/// The native VLAN a `virtual-edge` network takes: the value the request names where the
/// published range admits it, the documented default where the request names none, and a
/// refusal one past each bound.
#[tokio::test]
async fn the_published_native_vlan_range_is_the_rule() {
    let (minimum, maximum) = NATIVE_VLAN_RANGE;
    // Rows: each published bound, one inside each, and the default a request names none for.
    let accepted: Vec<(String, Option<String>, String)> = vec![
        (
            "the published minimum".to_string(),
            Some(minimum.to_string()),
            minimum.to_string(),
        ),
        (
            "one above it".to_string(),
            Some((minimum + 1).to_string()),
            (minimum + 1).to_string(),
        ),
        (
            "one below the published maximum".to_string(),
            Some((maximum - 1).to_string()),
            (maximum - 1).to_string(),
        ),
        (
            "the published maximum".to_string(),
            Some(maximum.to_string()),
            maximum.to_string(),
        ),
        // "The default is 1" (`CreateSecondaryNetworkRequest$DefaultNativeVlan`), which is
        // the published minimum.
        (
            "no native VLAN at all".to_string(),
            None,
            minimum.to_string(),
        ),
    ];
    for (case, requested, expected) in accepted {
        let router = emulator();
        let extra: Vec<(&str, &str)> = requested
            .as_deref()
            .map(|value| vec![("DefaultNativeVlan", value)])
            .unwrap_or_default();
        let params = request_with(SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE, &extra, &[]);
        let (status, body) = create(&router, &params).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "defaultNativeVlan").as_deref(),
            Some(expected.as_str()),
            "case {case:?}: expected <defaultNativeVlan>{expected}, got {body}"
        );
    }

    // Rows: one past each published bound, which the member's own range does not admit.
    for outside in [minimum - 1, maximum + 1] {
        let router = emulator();
        let value = outside.to_string();
        let params = request_with(
            SECONDARY_NETWORK_TYPE_VIRTUAL_EDGE,
            &[("DefaultNativeVlan", value.as_str())],
            &[],
        );
        let (status, body) = create(&router, &params).await;
        assert_eq!(
            status, 400,
            "case {value:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            "InvalidParameterValue",
            "case {value:?}: expected InvalidParameterValue, got {body}"
        );
        let (_, reported) = describe(&router, &[]).await;
        assert!(
            elements(&reported, "secondaryNetworkId").is_empty(),
            "case {value:?}: a refused create stores nothing, got {reported}"
        );
    }
}
