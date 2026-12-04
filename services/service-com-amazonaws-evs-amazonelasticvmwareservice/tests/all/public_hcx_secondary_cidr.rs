// SPDX-License-Identifier: CC0-1.0

//! Which CIDR block of the VPC a VLAN subnet Amazon EVS provisions PUBLIC is carved out
//! of.
//!
//! The rule under test, one level above the example: a VLAN subnet an environment
//! provisions public is provisioned out of a CIDR block ASSOCIATED with the VPC after it
//! was created — a secondary block — and never out of the VPC's own primary block, while a
//! VLAN subnet that is not public may come out of either. "If you plan to use a public HCX
//! VLAN subnet, the following requirements must be met: … The HCX public VLAN CIDR block
//! must be added to the VPC as a secondary CIDR block"
//! (`smithy_query(query="doc", shape="InitialVlans", member="hcx")`), which narrows the
//! VPC-membership rule every VLAN subnet block otherwise follows — a block of the VPC's
//! own address space, primary block or association alike
//! (`tests/all/create_environment_network_membership.rs` owns that general rule).
//!
//! A request that breaks it is refused with the operation's aggregated
//! `ValidationException`, whose `fieldList` names the `initialVlans` member carrying the
//! block, and creates nothing — exactly as the sibling /28 netmask refusal
//! (`tests/all/public_vlan_netmask.rs`) and the `hcxNetworkAclId` refusal of that same
//! bullet list do.
//!
//! The rows below differ along what the rule generalises over: whether the VLAN subnet is
//! provisioned public, where its block sits (the VPC's primary block, its one secondary
//! block, the second of two, a secondary block that is itself the smallest block a VPC may
//! hold, or no block of the VPC at all), where inside a secondary block it sits, how many
//! secondary blocks the VPC holds, and the size of the VPC's primary block. An accepted row
//! is read back through `ListEnvironmentVlans`, so what is asserted is the block the
//! environment really provisioned and not just the status code.
//!
//! Each row writes the network it names into Amazon EC2's own store through EC2's own
//! writers, so the VPC under test is the record that service would hold.

use serde_json::json;

use crate::create_environment_network_membership::{register_subnet, register_vpc};
use crate::create_environment_validation::{assert_aggregated_refusal, environment_count};
use crate::environment_lifecycle::{
    call, emulator, error_type, register_network_acl, settle, vlans_with_prefix,
};
use crate::hcx_eip_associations::hcx_vlan;

/// The `InitialVlans` member whose VLAN subnet can be provisioned public, and so the
/// member every row varies: it is the one `isHcxPublic` speaks for.
const PUBLIC_CAPABLE_MEMBER: &str = "hcx";

/// The `fieldList` entry a refused block is reported under.
const PUBLIC_CAPABLE_PATH: &str = "initialVlans.hcx";

/// The block of the service access subnet every row registers in its VPC: inside the
/// smallest primary block the table uses and clear of the blocks [`vlans_with_prefix`]
/// hands the ten VLAN subnets, so no row draws an overlap failure.
const SERVICE_ACCESS_CIDR: &str = "10.0.20.0/24";

/// The network ACL id a public HCX VLAN needs ("Required when isHcxPublic is set to true",
/// `hcxNetworkAclId` doc), registered in every row's own VPC so the only failure a row can
/// draw is the one under test. In the form Amazon EC2's own id minter gives one.
const HCX_NETWORK_ACL_ID: &str = "acl-0123456789abcdef0";

/// One row: the VPC the environment is deployed into, the block its HCX VLAN subnet asks
/// for, whether that VLAN subnet is provisioned public, and whether the rule admits it.
struct Row {
    case: &'static str,
    /// The primary IPv4 CIDR block of the VPC.
    vpc_cidr: &'static str,
    /// The blocks ASSOCIATED with that VPC after it was created — its secondary blocks.
    secondary_cidrs: &'static [&'static str],
    /// The block the request gives the HCX VLAN subnet.
    hcx_cidr: &'static str,
    /// Whether Amazon EVS provisions that VLAN subnet public.
    public: bool,
    /// Whether the request is served.
    accepted: bool,
}

#[tokio::test]
async fn a_public_vlan_subnet_comes_out_of_a_secondary_cidr_block_of_its_vpc() {
    let rows: &[Row] = &[
        Row {
            // The reported case: a /28 carved out of the VPC's primary range, overlapping
            // nothing, asked for as a PUBLIC HCX VLAN subnet.
            case: "a public VLAN subnet out of the VPC's primary block",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &[],
            hcx_cidr: "10.0.14.0/28",
            public: true,
            accepted: false,
        },
        Row {
            // The VPC HAS a secondary block; the block asked for is still the primary
            // range's, which is what the rule turns on.
            case: "a public VLAN subnet out of the primary block of a VPC that holds a \
                   secondary block too",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "10.0.14.0/28",
            public: true,
            accepted: false,
        },
        Row {
            // A smaller primary block: the rule is about which block the address comes
            // from, not about how large the primary one is.
            case: "a public VLAN subnet out of the primary block of a smaller VPC",
            vpc_cidr: "10.0.0.0/19",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "10.0.14.0/28",
            public: true,
            accepted: false,
        },
        Row {
            case: "a public VLAN subnet out of the VPC's one secondary block",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "198.51.100.0/28",
            public: true,
            accepted: true,
        },
        Row {
            // Where inside the secondary block the /28 sits is immaterial.
            case: "a public VLAN subnet out of a later /28 of that secondary block",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "198.51.100.208/28",
            public: true,
            accepted: true,
        },
        Row {
            // Two secondary blocks, and the block comes out of the second one.
            case: "a public VLAN subnet out of the second of two secondary blocks",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24", "203.0.113.0/24"],
            hcx_cidr: "203.0.113.16/28",
            public: true,
            accepted: true,
        },
        Row {
            // A secondary block that is itself a /28 — the smallest block a VPC may hold
            // ("The block range must be between a /16 netmask and /28 netmask", the range
            // Amazon EC2 states for a VPC CIDR block) — is the whole of the VLAN subnet.
            case: "a public VLAN subnet that is exactly a /28 secondary block",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["203.0.113.32/28"],
            hcx_cidr: "203.0.113.32/28",
            public: true,
            accepted: true,
        },
        Row {
            // Neither primary nor secondary: the block is no block of the VPC at all.
            case: "a public VLAN subnet out of no block of the VPC",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "192.0.2.0/28",
            public: true,
            accepted: false,
        },
        Row {
            // The narrowing belongs to the PUBLIC provisioning, so a VLAN subnet that is
            // not public keeps the whole of the VPC's address space.
            case: "a private VLAN subnet out of the VPC's primary block",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &[],
            hcx_cidr: "10.0.14.0/28",
            public: false,
            accepted: true,
        },
        Row {
            case: "a private VLAN subnet out of a secondary block",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "198.51.100.0/28",
            public: false,
            accepted: true,
        },
        Row {
            // And a private VLAN subnet out of no block of the VPC is still refused: the
            // general membership rule is what the public case narrows.
            case: "a private VLAN subnet out of no block of the VPC",
            vpc_cidr: "10.0.0.0/16",
            secondary_cidrs: &["198.51.100.0/24"],
            hcx_cidr: "192.0.2.0/28",
            public: false,
            accepted: false,
        },
    ];

    for row in rows {
        // A fresh emulator per row, so "nothing was created" is exact.
        let router = emulator();
        let case = row.case;
        let vpc_id = register_vpc(&router.engine, row.vpc_cidr, row.secondary_cidrs);
        let service_access_subnet_id =
            register_subnet(&router.engine, &vpc_id, SERVICE_ACCESS_CIDR);
        register_network_acl(&router.engine, &vpc_id, HCX_NETWORK_ACL_ID);

        let mut vlans = vlans_with_prefix(28);
        vlans[PUBLIC_CAPABLE_MEMBER] = json!({ "cidr": row.hcx_cidr });
        vlans["hcxNetworkAclId"] = json!(HCX_NETWORK_ACL_ID);
        if row.public {
            vlans["isHcxPublic"] = json!(true);
        }
        let request = json!({
            "vpcId": vpc_id,
            "serviceAccessSubnetId": service_access_subnet_id,
            "vcfVersion": "VCF-5.2.2",
            "termsAccepted": true,
            "initialVlans": vlans,
        });

        let (status, body) = call(&router, "CreateEnvironment", &request).await;

        if !row.accepted {
            assert_aggregated_refusal(case, status, &body, &[PUBLIC_CAPABLE_PATH]);
            let message = body["message"].as_str().unwrap_or_default();
            if row.public {
                // The public case's own requirement, stated as the clause the caller has
                // to act on.
                assert!(
                    message.contains("secondary CIDR block"),
                    "case {case:?}: expected the clause to state the secondary CIDR block \
                     a public VLAN subnet comes out of, got {message:?}"
                );
            } else {
                assert!(
                    message.contains("must be a block of the CIDR of VPC"),
                    "case {case:?}: expected the clause to state the VPC's whole address \
                     space, got {message:?}"
                );
            }
            assert!(
                message.contains(&vpc_id),
                "case {case:?}: expected the clause to name VPC {vpc_id}, got {message:?}"
            );
            assert_eq!(
                environment_count(&router).await,
                0,
                "case {case:?}: a refused create must not persist an environment"
            );
            continue;
        }

        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} ({}) {body}",
            error_type(&body)
        );
        let environment_id = body["environment"]["environmentId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
            .to_string();

        // The VLAN subnet the environment really provisioned carries the block the row
        // asked for, and is public exactly when the row asked for that.
        settle(&router);
        let vlan = hcx_vlan(&router, &environment_id).await;
        assert_eq!(
            vlan["cidr"],
            json!(row.hcx_cidr),
            "case {case:?}: expected the HCX VLAN to report {expected}, got {got}",
            expected = row.hcx_cidr,
            got = vlan["cidr"]
        );
        assert_eq!(
            vlan["isPublic"],
            json!(row.public),
            "case {case:?}: expected the HCX VLAN's isPublic to be {expected}, got {got}",
            expected = row.public,
            got = vlan["isPublic"]
        );
    }
}

#[tokio::test]
async fn the_secondary_block_narrowing_reaches_only_the_vlan_subnet_that_is_public() {
    // The narrowing belongs to the PUBLIC provisioning of one VLAN subnet, so the other
    // nine VLAN subnets of the very same request keep the whole of the VPC's address
    // space: a create whose HCX VLAN takes its block from a secondary block and whose nine
    // other blocks come out of the VPC's primary block is accepted, and every one of those
    // blocks is provisioned as asked.
    let secondary = "198.51.100.0/24";
    let public_block = "198.51.100.64/28";
    let router = emulator();
    let vpc_id = register_vpc(&router.engine, "10.0.0.0/16", &[secondary]);
    let service_access_subnet_id = register_subnet(&router.engine, &vpc_id, SERVICE_ACCESS_CIDR);
    register_network_acl(&router.engine, &vpc_id, HCX_NETWORK_ACL_ID);

    let mut vlans = vlans_with_prefix(28);
    vlans["isHcxPublic"] = json!(true);
    vlans["hcxNetworkAclId"] = json!(HCX_NETWORK_ACL_ID);
    vlans[PUBLIC_CAPABLE_MEMBER] = json!({ "cidr": public_block });
    let private_blocks: Vec<(String, String)> = vlans
        .as_object()
        .expect("the VLAN plan is an object")
        .iter()
        .filter(|(member, _)| *member != PUBLIC_CAPABLE_MEMBER)
        .filter_map(|(member, value)| {
            let cidr = value.get("cidr")?.as_str()?.to_string();
            Some((member.clone(), cidr))
        })
        .collect();

    let case = "a public block out of the secondary block beside nine private blocks of \
                the primary one";
    let request = json!({
        "vpcId": vpc_id,
        "serviceAccessSubnetId": service_access_subnet_id,
        "vcfVersion": "VCF-5.2.2",
        "termsAccepted": true,
        "initialVlans": vlans.clone(),
    });
    let (status, body) = call(&router, "CreateEnvironment", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} ({}) {body}",
        error_type(&body)
    );
    let environment_id = body["environment"]["environmentId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no environmentId in {body}"))
        .to_string();

    settle(&router);
    let (status, listed) = call(
        &router,
        "ListEnvironmentVlans",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListEnvironmentVlans expected 200, got {status} {listed}"
    );
    let reported = listed["environmentVlans"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no environmentVlans in {listed}"))
        .clone();
    // Each `InitialVlans` member's name is also the `functionName` its VLAN carries, so
    // one plan serves both the request and the read-back.
    for (member, cidr) in &private_blocks {
        let vlan = reported
            .iter()
            .find(|vlan| vlan["functionName"] == json!(member))
            .unwrap_or_else(|| panic!("case {case:?}: no {member} VLAN in {listed}"));
        assert_eq!(
            vlan["cidr"],
            json!(cidr),
            "case {case:?}: expected the {member} VLAN to report {cidr}, got {got}",
            got = vlan["cidr"]
        );
    }
    let hcx = hcx_vlan(&router, &environment_id).await;
    assert_eq!(
        hcx["cidr"],
        json!(public_block),
        "case {case:?}: expected the HCX VLAN to report {public_block}, got {got}",
        got = hcx["cidr"]
    );

    // And the same request with the PUBLIC block moved into the VPC's primary range is
    // refused, naming that one member: what the nine private blocks of that same range are
    // accepted for is exactly what the public one is refused for.
    let router = emulator();
    let vpc_id = register_vpc(&router.engine, "10.0.0.0/16", &[secondary]);
    let service_access_subnet_id = register_subnet(&router.engine, &vpc_id, SERVICE_ACCESS_CIDR);
    register_network_acl(&router.engine, &vpc_id, HCX_NETWORK_ACL_ID);
    let mut moved = vlans;
    moved[PUBLIC_CAPABLE_MEMBER] = json!({ "cidr": "10.0.14.0/28" });
    let (status, body) = call(
        &router,
        "CreateEnvironment",
        &json!({
            "vpcId": vpc_id,
            "serviceAccessSubnetId": service_access_subnet_id,
            "vcfVersion": "VCF-5.2.2",
            "termsAccepted": true,
            "initialVlans": moved,
        }),
    )
    .await;
    assert_aggregated_refusal(
        "the same request with the public block in the VPC's primary range",
        status,
        &body,
        &[PUBLIC_CAPABLE_PATH],
    );
    assert_eq!(
        environment_count(&router).await,
        0,
        "a refused create must not persist an environment"
    );
}
