// SPDX-License-Identifier: CC0-1.0

//! WHAT A PLACEMENT GROUP LETS A LAUNCH PLACE, driven over the wire the service actually
//! speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST whose body carries
//! `Action=<Operation>`, answered with XML (README.md / OPERATIONS.md "Wire protocol") —
//! through the crate's shared [`super::ec2_query`] harness.
//!
//! Two rules, each about a bound that belongs to the GROUP rather than to the request:
//!
//! 1. a partition placement group has exactly the partitions it was created with, so a
//!    `Placement.PartitionNumber` outside `1..=PartitionCount` names a partition that does not
//!    exist and the launch is refused `InvalidParameterValue` — in AWS's own sentence, which
//!    names the number the request asked for and the count the group has — while every number
//!    the group DOES have is served;
//! 2. a spread placement group places at most seven instances per Availability Zone, so a
//!    launch that would take the group past that ceiling in the zone it lands in is refused
//!    `InsufficientInstanceCapacity` and creates nothing, while a launch that fits is served.
//!
//! Both halves of each rule are asserted over the GROUP's own membership, read back through
//! `DescribeInstances` narrowed by the `placement-group-name` filter — the report of which
//! instances a group holds — so a refusal that created something, or an accept that placed an
//! instance nowhere, fails here.
//!
//! The rows differ along what the rules generalise over: the partition count the group was
//! created with and the partition number the launch asks for (every number the group has, the
//! first above it, far above it, and zero, which is below every partition), and, for the spread
//! ceiling, how the instances reach the zone — one launch asking for them all, and a launch
//! that fills the zone one instance at a time. The ceiling and the admitted partition range are
//! read off the service's own published constants, so no row writes a number this crate does
//! not publish.

use ec2::state::{
    availability_zones_in_region, MAX_PLACEMENT_GROUP_PARTITION_COUNT,
    MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE, MIN_PLACEMENT_GROUP_PARTITION_COUNT,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, elements, error_code, error_message, filters};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The image every launch names: an id of the form EC2 issues that the account holds no image
/// for, so the launch runs under the facts of the image this crate publishes. Which image an
/// instance came from has no bearing on where it is placed.
const AMI: &str = "ami-0123456789abcdef0";

/// The instance type every launch here names — a type whose published placement strategies
/// include both `partition` and `spread`.
const INSTANCE_TYPE: &str = "t3.micro";

/// The code EC2 refuses a parameter value the request got wrong with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// The code EC2 refuses a launch it will not place for want of capacity with — a fact of the
/// placement rather than of any parameter.
const INSUFFICIENT_INSTANCE_CAPACITY: &str = "InsufficientInstanceCapacity";

/// The whole sentence a spread group refuses a launch past its per-zone ceiling with: entirely
/// fixed text, quoting nothing of the request — written out here as AWS words it, so a drift
/// away from it must fail.
const SPREAD_CEILING_REFUSAL: &str = "You've reached the limit of instances in this spread \
                                      placement group. A spread placement group can have up to \
                                      seven instances per Availability Zone.";

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// The sentence EC2 refuses a `PartitionNumber` outside the group's partitions with: fixed text
/// around the number the REQUEST asked for and the number of partitions the GROUP has, with the
/// member named as the model spells it. Written out here rather than read off the code under
/// test, because the wording is part of what this suite pins.
fn partition_refusal(asked: i32, partitions: i32) -> String {
    format!(
        "Value '{asked}' is not a valid value for PartitionNumber. Use a value between \
         {MIN_PLACEMENT_GROUP_PARTITION_COUNT} and {partitions}."
    )
}

/// The first Availability Zone of the Region, read off the zones the service publishes for it,
/// so every launch of a spread case lands in the SAME zone — which is what the ceiling is per.
fn one_zone() -> String {
    availability_zones_in_region(REGION)[0].zone_name.clone()
}

/// Create a placement group named `group_name` with `extra` beside its strategy.
async fn create_group(
    case: &str,
    router: &MultiServiceRouter,
    group_name: &str,
    strategy: &str,
    extra: &[(String, String)],
) {
    let mut params = vec![p("GroupName", group_name), p("Strategy", strategy)];
    params.extend_from_slice(extra);
    let (status, body) = call(router, REGION, "CreatePlacementGroup", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreatePlacementGroup, got {status} with body \
         {body}"
    );
}

/// One launch into the group `group_name`, with `extra` placement members beside it and
/// `count` as both the minimum and the maximum the launch asks for.
async fn launch_into(
    router: &MultiServiceRouter,
    group_name: &str,
    count: i32,
    extra: &[(String, String)],
) -> (u16, String) {
    let mut params = vec![
        p("ImageId", AMI),
        p("InstanceType", INSTANCE_TYPE),
        p("MinCount", count.to_string()),
        p("MaxCount", count.to_string()),
        p("Placement.GroupName", group_name),
        p("Placement.AvailabilityZone", one_zone()),
    ];
    params.extend_from_slice(extra);
    call(router, REGION, "RunInstances", &params).await
}

/// The instances the placement group `group_name` holds, read back through
/// `DescribeInstances` narrowed by the filter that reports an instance's group — the account's
/// own report of the group's membership, rather than anything a test wrote down.
async fn group_members(case: &str, router: &MultiServiceRouter, group_name: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &filters(&[("placement-group-name", &[group_name])]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeInstances, got {status} with body {body}"
    );
    elements(&body, "instanceId")
}

/// RULE 1: the bound on `Placement.PartitionNumber` is the GROUP's own `PartitionCount` — every
/// number inside it is served and places the instance in that partition, and every number
/// outside it refuses the launch with AWS's sentence and creates nothing.
///
/// The rows are the partition counts a group may be created with, from the fewest to the most
/// the resource publishes ([`MAX_PLACEMENT_GROUP_PARTITION_COUNT`]), each crossed with every
/// number inside its range and with the numbers outside it: zero, one past the count, and far
/// past it.
#[tokio::test]
async fn the_partition_a_launch_may_name_is_one_the_group_has() {
    let (router, _engine) = super::ec2_query::emulator();

    for partitions in MIN_PLACEMENT_GROUP_PARTITION_COUNT..=MAX_PLACEMENT_GROUP_PARTITION_COUNT {
        let group_name = format!("partitions.{partitions}");
        let case = format!("a group of {partitions} partitions");
        create_group(
            &case,
            &router,
            &group_name,
            "partition",
            &[p("PartitionCount", partitions.to_string())],
        )
        .await;

        // Every partition the group HAS: served, and the instance reports that partition.
        let mut expected_members = 0;
        for asked in MIN_PLACEMENT_GROUP_PARTITION_COUNT..=partitions {
            let case = format!("{case}, launching into partition {asked}");
            let (status, body) = launch_into(
                &router,
                &group_name,
                1,
                &[p("Placement.PartitionNumber", asked.to_string())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from RunInstances, got {status} with body \
                 {body}"
            );
            let instance_id = super::ec2_query::element(&body, "instanceId")
                .unwrap_or_else(|| panic!("case {case:?}: no <instanceId> in {body}"));
            // Read back through the one reader of a stored instance, so what is asserted is
            // the partition the instance really holds rather than the launch's own echo.
            let (status, described) = call(
                &router,
                REGION,
                "DescribeInstances",
                &[p("InstanceId.1", instance_id.clone())],
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from DescribeInstances, got {status} with \
                 body {described}"
            );
            assert_eq!(
                super::ec2_query::element(&described, "partitionNumber"),
                Some(asked.to_string()),
                "case {case:?}: expected the instance to report partition {asked}, got \
                 {described}"
            );
            expected_members += 1;
            let members = group_members(&case, &router, &group_name).await;
            assert_eq!(
                members.len(),
                expected_members,
                "case {case:?}: expected the group to hold {expected_members} instances, got \
                 {members:?}"
            );
        }

        // And every number it does NOT have: refused, with the group's count in the sentence,
        // and the group's membership exactly where the served launches left it.
        for asked in [0, partitions + 1, partitions + 11] {
            let case = format!("{case}, launching into partition {asked}");
            let (status, body) = launch_into(
                &router,
                &group_name,
                1,
                &[p("Placement.PartitionNumber", asked.to_string())],
            )
            .await;
            assert_eq!(
                (status, error_code(&body)),
                (400, INVALID_PARAMETER_VALUE.to_string()),
                "case {case:?}: expected the launch refused {INVALID_PARAMETER_VALUE}, got \
                 {status} with body {body}"
            );
            let expected = partition_refusal(asked, partitions);
            assert_eq!(
                error_message(&body),
                expected,
                "case {case:?}: expected the sentence {expected:?}, got {body}"
            );
            let members = group_members(&case, &router, &group_name).await;
            assert_eq!(
                members.len(),
                expected_members,
                "case {case:?}: a refused launch must create nothing, so the group must still \
                 hold {expected_members} instances, got {members:?}"
            );
        }
    }
}

/// RULE 1, the other way round: a `PartitionNumber` is "valid only if the placement group
/// strategy is set to `partition`", so a number asked of a group of another strategy — and a
/// number asked with no group at all — names no partition either and is refused before anything
/// is created.
#[tokio::test]
async fn a_partition_number_needs_a_partition_group() {
    let (router, _engine) = super::ec2_query::emulator();
    create_group("a spread group", &router, "spread.partitionless", "spread", &[]).await;
    create_group(
        "a cluster group",
        &router,
        "cluster.partitionless",
        "cluster",
        &[],
    )
    .await;

    for (case, group_name) in [
        ("a spread group has no partitions", Some("spread.partitionless")),
        ("a cluster group has no partitions", Some("cluster.partitionless")),
        ("no group at all has no partitions", None),
    ] {
        let mut params = vec![
            p("ImageId", AMI),
            p("InstanceType", INSTANCE_TYPE),
            p("MinCount", "1"),
            p("MaxCount", "1"),
            p("Placement.PartitionNumber", "1"),
        ];
        if let Some(group_name) = group_name {
            params.push(p("Placement.GroupName", group_name));
        }
        let (status, body) = call(&router, REGION, "RunInstances", &params).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, INVALID_PARAMETER_VALUE.to_string()),
            "case {case:?}: expected the launch refused {INVALID_PARAMETER_VALUE}, got {status} \
             with body {body}"
        );
        if let Some(group_name) = group_name {
            let members = group_members(case, &router, group_name).await;
            assert!(
                members.is_empty(),
                "case {case:?}: a refused launch must create nothing, got {members:?}"
            );
        }
    }
}

/// RULE 2: a spread placement group places at most
/// [`MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE`] instances per Availability Zone — so one
/// launch asking for one instance more than the zone can place is refused
/// `InsufficientInstanceCapacity`, atomically, and the group holds nothing afterwards; a launch
/// asking for exactly the ceiling is served and the group holds them all.
#[tokio::test]
async fn a_spread_group_refuses_a_launch_past_what_one_zone_can_place() {
    let ceiling = i32::try_from(MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE)
        .expect("the per-zone ceiling must fit an instance count");

    // One launch per row, each into a group of its own, so what the row proves is this launch's
    // own outcome rather than a leftover of the row before it.
    for asked in [ceiling + 1, ceiling + 4] {
        let case = format!("one launch of {asked} instances into one zone of a spread group");
        let (router, _engine) = super::ec2_query::emulator();
        let group_name = format!("spread.atomic.{asked}");
        create_group(&case, &router, &group_name, "spread", &[]).await;

        let (status, body) = launch_into(&router, &group_name, asked, &[]).await;
        assert_eq!(
            (status, error_code(&body)),
            (400, INSUFFICIENT_INSTANCE_CAPACITY.to_string()),
            "case {case:?}: expected the launch refused {INSUFFICIENT_INSTANCE_CAPACITY}, got \
             {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            SPREAD_CEILING_REFUSAL,
            "case {case:?}: expected the sentence {SPREAD_CEILING_REFUSAL:?}, got {body}"
        );
        let members = group_members(&case, &router, &group_name).await;
        assert!(
            members.is_empty(),
            "case {case:?}: the refusal is atomic, so the group must hold no instance at all, \
             got {members:?}"
        );
    }

    // And the launch that exactly fills the zone is served.
    let case = format!("one launch of {ceiling} instances, exactly what one zone can place");
    let (router, _engine) = super::ec2_query::emulator();
    create_group(&case, &router, "spread.full", "spread", &[]).await;
    let (status, body) = launch_into(&router, "spread.full", ceiling, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from RunInstances, got {status} with body {body}"
    );
    let members = group_members(&case, &router, "spread.full").await;
    assert_eq!(
        members.len(),
        MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE,
        "case {case:?}: expected the group to hold the whole launch, got {members:?}"
    );
}

/// RULE 2, reached one instance at a time: the ceiling is the GROUP's membership in the zone,
/// not one request's count — so a zone filled by separate launches refuses the next one, and
/// the refusal is the same sentence. A launch into ANOTHER zone of the same group is served,
/// the ceiling being per Availability Zone.
#[tokio::test]
async fn the_spread_ceiling_counts_the_instances_the_group_already_holds_in_the_zone() {
    let case = "a zone filled one instance at a time";
    let (router, _engine) = super::ec2_query::emulator();
    create_group(case, &router, "spread.one.by.one", "spread", &[]).await;

    for placed in 1..=MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE {
        let (status, body) = launch_into(&router, "spread.one.by.one", 1, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: launch {placed} of \
             {MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE} must be served, got {status} with \
             body {body}"
        );
        let members = group_members(case, &router, "spread.one.by.one").await;
        assert_eq!(
            members.len(),
            placed,
            "case {case:?}: expected the group to hold {placed} instances, got {members:?}"
        );
    }

    let (status, body) = launch_into(&router, "spread.one.by.one", 1, &[]).await;
    assert_eq!(
        (status, error_code(&body)),
        (400, INSUFFICIENT_INSTANCE_CAPACITY.to_string()),
        "case {case:?}: expected the launch past the ceiling refused, got {status} with body \
         {body}"
    );
    assert_eq!(
        error_message(&body),
        SPREAD_CEILING_REFUSAL,
        "case {case:?}: expected the sentence {SPREAD_CEILING_REFUSAL:?}, got {body}"
    );
    let members = group_members(case, &router, "spread.one.by.one").await;
    assert_eq!(
        members.len(),
        MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE,
        "case {case:?}: the refused launch must create nothing, got {members:?}"
    );

    // The ceiling is per Availability Zone, so another zone of the SAME group still places.
    let zones = availability_zones_in_region(REGION);
    let elsewhere = zones
        .get(1)
        .map(|zone| zone.zone_name.clone())
        .expect("the Region must publish more than one Availability Zone");
    let (status, body) = call(
        &router,
        REGION,
        "RunInstances",
        &[
            p("ImageId", AMI),
            p("InstanceType", INSTANCE_TYPE),
            p("MinCount", "1"),
            p("MaxCount", "1"),
            p("Placement.GroupName", "spread.one.by.one"),
            p("Placement.AvailabilityZone", elsewhere.clone()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: a launch into {elsewhere} must be served, got {status} with body {body}"
    );
    let members = group_members(case, &router, "spread.one.by.one").await;
    assert_eq!(
        members.len(),
        MAX_SPREAD_PLACEMENT_GROUP_INSTANCES_PER_ZONE + 1,
        "case {case:?}: expected the group to hold the instance of the other zone as well, got \
         {members:?}"
    );
}
