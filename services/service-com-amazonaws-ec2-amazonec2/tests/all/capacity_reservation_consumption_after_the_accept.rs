// SPDX-License-Identifier: CC0-1.0

//! What the ACCEPT of a launch says about a Capacity Reservation, and what the describes that
//! read the instance back say, driven over the wire the service actually speaks: `ec2Query` —
//! an `application/x-www-form-urlencoded` POST whose body carries `Action=RunInstances`,
//! answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rule under test: the accept of a launch reports what the call ESTABLISHED — the
//! reservation it minted and the instances it took, each `pending`, and the Capacity
//! Reservation the request TARGETED — and not the effects that follow it. Running in a Capacity
//! Reservation is one of those effects: capacity is in use "by instances that are RUNNING in the
//! Capacity Reservation" (`CapacityAllocation$AllocationType`), so the launch envelope carries
//! no `Instance$CapacityReservationId`, and the placement is published by every READ of the
//! instance — `DescribeInstances` reports the reservation it runs in, the documented
//! `capacity-reservation-id` filter selects it by that, and the reservation's own remaining
//! capacity ("the remaining capacity. Indicates the number of instances that can be launched in
//! the Capacity Reservation" — `CapacityReservation$AvailableInstanceCount`) has moved by the
//! instances placed in it.
//!
//! The rows differ along what the rule generalises over: how the instance came to be in the
//! reservation (a launch that TARGETED it, and one matched into an `open` one), the instance
//! type and platform the capacity is reserved for, how many instances one launch takes, and how
//! wide the reservation is — and one control row launches into no reservation at all, where
//! neither the accept nor the describe reports one.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, filters, indexed};
use super::wire::{Param, child, child_text, document, param};

/// The Region every call here is signed for, and the zone the capacity is reserved in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The platform the reservations below reserve capacity under, from the modelled
/// `CapacityReservationInstancePlatform` catalog
/// (`smithy_query(query="shape",shape="CapacityReservationInstancePlatform")`).
const LINUX: &str = "Linux/UNIX";

/// The two members of the modelled `InstanceMatchCriteria` catalog
/// (`smithy_query(query="shape",shape="InstanceMatchCriteria")`).
const OPEN: &str = "open";
const TARGETED: &str = "targeted";

/// One successful call of `action`, as its body.
async fn ok_body(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[Param],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// An AMI of the published catalog a fresh account can already see, read out of the service's
/// own state: a launch must name an image the account can resolve, so no id is invented here.
fn catalog_image() -> String {
    let state = ec2::state::ComAmazonawsEc2Amazonec2State::default();
    state
        .images
        .iter()
        .find(|(_, image)| image.platform.is_none())
        .map(|(image_id, _)| image_id.clone())
        .expect("a fresh account must publish a Linux AMI")
}

/// One row: what the capacity is reserved for, how it is matched, and how many instances the
/// launch takes.
struct Row {
    case: &'static str,
    /// The instance type the capacity is reserved for and the launch asks for.
    instance_type: &'static str,
    /// How many instances the reservation reserves.
    reserved: i64,
    /// Which `InstanceMatchCriteria` it accepts instances by.
    criteria: &'static str,
    /// Whether the launch NAMES the reservation.
    targeted: bool,
    /// How many instances the launch takes.
    launched: i64,
}

/// The rows the rule is asserted over.
const ROWS: &[Row] = &[
    Row {
        case: "one instance targeting a one-seat burstable reservation",
        instance_type: "t3.micro",
        reserved: 1,
        criteria: TARGETED,
        targeted: true,
        launched: 1,
    },
    Row {
        case: "one instance matched into an open burstable reservation",
        instance_type: "t3.micro",
        reserved: 1,
        criteria: OPEN,
        targeted: false,
        launched: 1,
    },
    Row {
        case: "two instances targeting a wider general-purpose reservation",
        instance_type: "m5.large",
        reserved: 3,
        criteria: TARGETED,
        targeted: true,
        launched: 2,
    },
];

/// The instance ids one launch envelope reported, and what each of their items said about the
/// reservation: the instance's OWN member, and the target its specification names.
struct Launched {
    /// The instances the launch minted, in the order the envelope reported them.
    instance_ids: Vec<String>,
    /// `Instance$CapacityReservationId` of each item, absent where the item carried none.
    runs_in: Vec<Option<String>>,
    /// `CapacityReservationSpecificationResponse$CapacityReservationTarget` of each item.
    targets: Vec<Option<String>>,
}

/// Read every instance item of a `RunInstances` or `DescribeInstances` body.
fn instances_of(case: &str, body: &str) -> Launched {
    let parsed = document(case, body);
    let items: Vec<_> = parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "instanceId").is_some())
        .filter(|node| node.tag_name().name() == "item")
        .collect();
    Launched {
        instance_ids: items
            .iter()
            .map(|item| child_text(*item, "instanceId").unwrap_or_default())
            .collect(),
        runs_in: items
            .iter()
            .map(|item| child_text(*item, "capacityReservationId"))
            .collect(),
        targets: items
            .iter()
            .map(|item| {
                child(*item, "capacityReservationSpecification")
                    .and_then(|specification| child(specification, "capacityReservationTarget"))
                    .and_then(|target| child_text(target, "capacityReservationId"))
            })
            .collect(),
    }
}

/// The remaining capacity `DescribeCapacityReservations` reports for `id`.
async fn available(case: &str, router: &MultiServiceRouter, id: &str) -> Option<String> {
    let body = ok_body(
        case,
        router,
        "DescribeCapacityReservations",
        &indexed("CapacityReservationId", &[id]),
    )
    .await;
    element(&body, "availableInstanceCount")
}

/// The rule, over every row: the accept carries the target and no reservation of its own, and
/// the describe carries the reservation the instance runs in.
#[tokio::test]
async fn the_launch_envelope_carries_no_capacity_reservation_the_describe_does() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();

        let body = ok_body(
            case,
            &router,
            "CreateCapacityReservation",
            &[
                param("AvailabilityZone", ZONE),
                param("InstanceType", row.instance_type),
                param("InstancePlatform", LINUX),
                param("InstanceCount", &row.reserved.to_string()),
                param("InstanceMatchCriteria", row.criteria),
            ],
        )
        .await;
        let reservation = element(&body, "capacityReservationId").unwrap_or_else(|| {
            panic!("case {case:?}: the create must report the reservation it minted: {body}")
        });

        let mut launch: Vec<Param> = vec![
            param("ImageId", &catalog_image()),
            param("MinCount", &row.launched.to_string()),
            param("MaxCount", &row.launched.to_string()),
            param("InstanceType", row.instance_type),
            param("Placement.AvailabilityZone", ZONE),
        ];
        if row.targeted {
            launch.push(param(
                "CapacityReservationSpecification.CapacityReservationTarget.\
                 CapacityReservationId",
                &reservation,
            ));
        }
        let accepted = ok_body(case, &router, "RunInstances", &launch).await;
        let answered = instances_of(case, &accepted);

        assert_eq!(
            answered.instance_ids.len(),
            usize::try_from(row.launched).unwrap_or_default(),
            "case {case:?}: the launch must report every instance it took, got {accepted}"
        );
        assert_eq!(
            answered.runs_in,
            vec![None; answered.instance_ids.len()],
            "case {case:?}: the accept must not claim the reservation is consumed — consumption \
             is an effect observed afterwards — got {accepted}"
        );
        let expected_targets = vec![
            row.targeted.then(|| reservation.clone());
            answered.instance_ids.len()
        ];
        assert_eq!(
            answered.targets, expected_targets,
            "case {case:?}: the accept must report the reservation the request TARGETED, got \
             {accepted}"
        );

        // The describe that reads the instances back reports the reservation they run in.
        let described = ok_body(
            case,
            &router,
            "DescribeInstances",
            &indexed(
                "InstanceId",
                &answered
                    .instance_ids
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<&str>>(),
            ),
        )
        .await;
        let read_back = instances_of(case, &described);
        assert_eq!(
            read_back.runs_in,
            vec![Some(reservation.clone()); answered.instance_ids.len()],
            "case {case:?}: every instance must report the reservation it runs in, got \
             {described}"
        );

        // And the documented filter selects exactly those instances by it.
        let selected = ok_body(
            case,
            &router,
            "DescribeInstances",
            &filters(&[("capacity-reservation-id", &[reservation.as_str()])]),
        )
        .await;
        let mut found = instances_of(case, &selected).instance_ids;
        found.sort();
        let mut expected = answered.instance_ids.clone();
        expected.sort();
        assert_eq!(
            found, expected,
            "case {case:?}: the capacity-reservation-id filter must select the instances placed \
             in {reservation}, got {selected}"
        );

        // The reservation's own remaining capacity has moved by the instances placed in it.
        let left = available(case, &router, &reservation).await;
        assert_eq!(
            left.as_deref(),
            Some((row.reserved - row.launched).to_string().as_str()),
            "case {case:?}: {launched} of {reserved} seats must be taken, got {left:?}",
            launched = row.launched,
            reserved = row.reserved
        );
    }
}

/// The control: a launch into no reservation at all reports none in the accept and none in the
/// describe either — the accept's silence is about the EFFECT, not about every launch.
#[tokio::test]
async fn a_launch_into_no_reservation_reports_none_anywhere() {
    let case = "a launch with no reservation of the account to match";
    let (router, _engine) = super::ec2_query::emulator();

    let accepted = ok_body(
        case,
        &router,
        "RunInstances",
        &[
            param("ImageId", &catalog_image()),
            param("MinCount", "1"),
            param("MaxCount", "1"),
            param("InstanceType", "t3.micro"),
            param("Placement.AvailabilityZone", ZONE),
        ],
    )
    .await;
    let answered = instances_of(case, &accepted);
    assert_eq!(
        answered.runs_in,
        vec![None],
        "case {case:?}: the accept must report no reservation, got {accepted}"
    );
    assert_eq!(
        answered.targets,
        vec![None],
        "case {case:?}: a launch that targeted none must report no target, got {accepted}"
    );

    let described = ok_body(
        case,
        &router,
        "DescribeInstances",
        &indexed(
            "InstanceId",
            &[answered.instance_ids[0].as_str()],
        ),
    )
    .await;
    assert_eq!(
        instances_of(case, &described).runs_in,
        vec![None],
        "case {case:?}: an instance in no reservation must report none, got {described}"
    );
}
