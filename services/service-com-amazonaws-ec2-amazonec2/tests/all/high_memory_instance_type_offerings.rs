// SPDX-License-Identifier: CC0-1.0

//! Which HIGH MEMORY instance types a Region is offered, driven over the wire this service
//! speaks (`ec2Query`, an `application/x-www-form-urlencoded` POST answered with XML;
//! README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: `DescribeInstanceTypeOfferings` reports an offering only for a type the
//! requested location actually has, so a type no Region's published offering set names is
//! absent from the report in every kind of location, while the types the published set does
//! name are reported wherever their locations are. A client reads this report to decide what it
//! may launch, so a type reported as offered that the Region does not have is a launch that
//! fails after the choice was made.
//!
//! The rows span what the rule generalises over: every BARE METAL size of the High Memory
//! family whose names state a memory size rather than a generation (`u-NtbM.metal`, the
//! family's original whole-host form), each of their VIRTUALIZED siblings of the same family
//! (`56xlarge`, `112xlarge`), the virtualized size of a newer High Memory family, and the bare
//! metal sizes of two families that are NOT High Memory at all — so the withholding follows the
//! type rather than the `.metal` form of its name. Every type named here is a value of the
//! modelled `InstanceType` enum
//! (`smithy_query(query="shape",shape="InstanceType")`), and the `u-9tb1`, `u-12tb1`, `u-18tb1`
//! and `u-24tb1` rows are types the issue this suite closes does not cite.
//!
//! Each row is asked of two Regions and of all three location kinds a Region has, the offering
//! set being a fact of the Region rather than of how a request names its locations. One further
//! call asks for the whole family at once with a wildcard, so the report of a family is checked
//! as a SET and not only one type at a time.

use std::collections::BTreeSet;

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, filters};
use super::wire;

/// One form field.
fn param(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// The instance types of every offering a describe narrowed to `instance_type` — which may
/// carry EC2's `*` wildcard — reports in the locations of `location_type`.
async fn offered_types(
    case: &str,
    router: &MultiServiceRouter,
    region: &str,
    location_type: &str,
    instance_type: &str,
) -> Vec<String> {
    let mut params = filters(&[("instance-type", &[instance_type])]);
    params.push(param("LocationType", location_type));
    let (status, body) = call(router, region, "DescribeInstanceTypeOfferings", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with body {body}"
    );
    let document = wire::document(case, &body);
    wire::set_items(document.root_element(), "instanceTypeOfferingSet")
        .into_iter()
        .map(|item| wire::child_text(item, "instanceType").unwrap_or_default())
        .collect()
}

/// (the type, whether any location of a Region offers it)
///
/// The bare metal sizes of the `u-NtbM` High Memory family are named by no Region's published
/// offering set; the virtualized sizes of those same families are, as is the newer
/// `u7i-12tb.224xlarge`, and so are the bare metal sizes of families that are not High Memory.
const ROWS: [(&str, bool); 15] = [
    ("u-6tb1.metal", false),
    ("u-9tb1.metal", false),
    ("u-12tb1.metal", false),
    ("u-18tb1.metal", false),
    ("u-24tb1.metal", false),
    ("u-6tb1.56xlarge", true),
    ("u-3tb1.56xlarge", true),
    ("u-6tb1.112xlarge", true),
    ("u-9tb1.112xlarge", true),
    ("u-12tb1.112xlarge", true),
    ("u-18tb1.112xlarge", true),
    ("u-24tb1.112xlarge", true),
    ("u7i-12tb.224xlarge", true),
    ("x2gd.metal", true),
    ("m5.metal", true),
];

/// The rule, type by type, in every Region and every kind of location.
#[tokio::test]
async fn a_high_memory_bare_metal_size_no_region_is_published_with_is_offered_nowhere() {
    let (router, _engine) = super::ec2_query::emulator();

    for region in ["us-west-2", "eu-west-1"] {
        for location_type in ["region", "availability-zone", "availability-zone-id"] {
            for (instance_type, offered) in ROWS {
                let case = format!("{region}/{location_type}/{instance_type}");
                let reported =
                    offered_types(&case, &router, region, location_type, instance_type).await;
                assert_eq!(
                    reported.is_empty(),
                    !offered,
                    "case {case:?}: expected the type to be offered: {offered}, got {reported:?}"
                );
                for reported_type in &reported {
                    assert_eq!(
                        reported_type, instance_type,
                        "case {case:?}: the narrowed report carries only the type asked for, got \
                         {reported_type:?}"
                    );
                }
            }
        }
    }
}

/// The same rule read as a SET: the whole High Memory family asked for at once reports its
/// virtualized sizes and none of its bare metal ones.
#[tokio::test]
async fn the_high_memory_family_reports_its_virtualized_sizes_only() {
    let (router, _engine) = super::ec2_query::emulator();

    for region in ["us-west-2", "eu-west-1"] {
        let case = format!("{region}/u-*");
        let reported: BTreeSet<String> = offered_types(&case, &router, region, "region", "u-*")
            .await
            .into_iter()
            .collect();

        for (instance_type, offered) in ROWS {
            // Only the rows the wildcard itself selects say anything about this report.
            if !instance_type.starts_with("u-") {
                continue;
            }
            assert_eq!(
                reported.contains(instance_type),
                offered,
                "case {case:?}: expected {instance_type} to be offered: {offered}, got \
                 {reported:?}"
            );
        }
        for reported_type in &reported {
            assert!(
                !reported_type.ends_with(".metal"),
                "case {case:?}: no bare metal High Memory size is offered, got {reported_type:?}"
            );
        }
    }
}
