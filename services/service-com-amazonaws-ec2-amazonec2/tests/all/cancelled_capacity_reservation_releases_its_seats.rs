// SPDX-License-Identifier: CC0-1.0

//! What a CANCELLED Capacity Reservation holds, over the wire the service speaks (`ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness).
//!
//! The rule under test: a cancel "releases the reserved capacity, and changes the Capacity
//! Reservation's state to `cancelled`" (`CancelCapacityReservation`), a state in which "the
//! reserved capacity is no longer available for your use"
//! (`CapacityReservation$State`) — so a cancelled reservation reports ALL of what it reserved
//! as remaining capacity ("the remaining capacity. Indicates the number of instances that can
//! be launched in the Capacity Reservation" — `$AvailableInstanceCount`), no capacity
//! allocation and no instance usage at all, however many instances were running in it, while
//! "instances running in the reserved capacity continue running until you stop them"
//! (`CancelCapacityReservation`).
//!
//! The rows differ along what the rule generalises over: the instance type the capacity was
//! reserved for (a burstable type and a general-purpose one), how wide the reservation is, and
//! how the seat was taken — by a launch that TARGETED the reservation or by one matched into an
//! `open` one.
//!
//! The sibling suite [`super::capacity_reservation_seats`] asserts the same rule for a seat of
//! one reservation of one type; these rows add the reserved TYPE and the reserved COUNT, so no
//! row of either is the specification.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, indexed};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for, and the zone the capacity is reserved in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The platform the reservations below reserve capacity under: the `PlatformDetails` a Linux
/// AMI of the published catalog reports, from the modelled
/// `CapacityReservationInstancePlatform` catalog
/// (`smithy_query(query="shape",shape="CapacityReservationInstancePlatform")`).
const LINUX: &str = "Linux/UNIX";

/// The two members of the modelled `InstanceMatchCriteria` catalog
/// (`smithy_query(query="shape",shape="InstanceMatchCriteria")`).
const OPEN: &str = "open";
const TARGETED: &str = "targeted";

/// One row: the type the capacity is reserved for, how many instances it reserves, the
/// matching criteria it accepts instances by, and whether the launch names the reservation
/// itself.
struct Row {
    case: &'static str,
    instance_type: &'static str,
    count: i64,
    criteria: &'static str,
    targeted: bool,
}

/// The rows the rule is asserted over.
const ROWS: &[Row] = &[
    Row {
        case: "one seat of a burstable reservation, targeted by the launch",
        instance_type: "t3.micro",
        count: 1,
        criteria: TARGETED,
        targeted: true,
    },
    Row {
        case: "one seat of a burstable open reservation, matched into",
        instance_type: "t3.micro",
        count: 1,
        criteria: OPEN,
        targeted: false,
    },
    Row {
        case: "one seat of a two-seat general-purpose reservation, targeted by the launch",
        instance_type: "m5.large",
        count: 2,
        criteria: TARGETED,
        targeted: true,
    },
];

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

/// What one reservation reports: its reserved capacity, its remaining capacity, its state and
/// the `used` counts of its capacity allocations.
#[derive(Debug, PartialEq, Eq)]
struct Reported {
    total: i64,
    available: i64,
    state: String,
    used: Vec<i64>,
}

/// What `DescribeCapacityReservations` reports for the one reservation `id` names.
async fn reported(router: &MultiServiceRouter, case: &str, id: &str) -> Reported {
    let (status, body) = call(
        router,
        REGION,
        "DescribeCapacityReservations",
        &indexed("CapacityReservationId", &[id]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeCapacityReservations must succeed, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "capacityReservationId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no reservation reported, got {body}"));
    let number = |name: &str| -> i64 {
        child_text(item, name)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the reservation must report <{name}>, got {body}")
            })
            .parse()
            .unwrap_or_else(|_| panic!("case {case:?}: <{name}> must be a number, got {body}"))
    };
    Reported {
        total: number("totalInstanceCount"),
        available: number("availableInstanceCount"),
        state: child_text(item, "state").unwrap_or_default(),
        used: set_items(item, "capacityAllocationSet")
            .into_iter()
            .filter(|allocation| {
                child_text(*allocation, "allocationType").as_deref() == Some("used")
            })
            .map(|allocation| {
                child_text(allocation, "count")
                    .and_then(|count| count.parse().ok())
                    .unwrap_or_default()
            })
            .collect(),
    }
}

/// The per-account `usedInstanceCount`s `GetCapacityReservationUsage` reports for `id`, beside
/// the remaining capacity it reports.
async fn usage(router: &MultiServiceRouter, case: &str, id: &str) -> (i64, Vec<i64>) {
    let (status, body) = call(
        router,
        REGION,
        "GetCapacityReservationUsage",
        &[param("CapacityReservationId", id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetCapacityReservationUsage must succeed, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let root = parsed.root_element();
    let available = child_text(root, "availableInstanceCount")
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the usage must report availableInstanceCount, got {body}")
        });
    let used = set_items(root, "instanceUsageSet")
        .into_iter()
        .map(|entry| {
            child_text(entry, "usedInstanceCount")
                .and_then(|count| count.parse().ok())
                .unwrap_or_default()
        })
        .collect();
    (available, used)
}

/// The state `DescribeInstances` reports for one instance, and the reservation it RUNS IN.
async fn instance_state(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> (Option<String>, Option<String>) {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &indexed("InstanceId", &[instance_id]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must succeed, got {status} with body {body}"
    );
    let parsed = document(case, &body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "instanceId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no instance reported, got {body}"));
    (
        child(item, "instanceState").and_then(|state| child_text(state, "name")),
        child_text(item, "capacityReservationId"),
    )
}

#[tokio::test]
async fn a_cancelled_reservation_releases_every_seat_it_held() {
    for row in ROWS {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();

        let (status, body) = call(
            &router,
            REGION,
            "CreateCapacityReservation",
            &[
                param("AvailabilityZone", ZONE),
                param("InstanceType", row.instance_type),
                param("InstancePlatform", LINUX),
                param("InstanceCount", &row.count.to_string()),
                param("InstanceMatchCriteria", row.criteria),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateCapacityReservation must succeed, got {status} with body {body}"
        );
        let reservation = element(&body, "capacityReservationId").unwrap_or_else(|| {
            panic!("case {case:?}: the create must report the reservation it minted, got {body}")
        });

        let mut launch: Vec<Param> = vec![
            param("ImageId", &catalog_image()),
            param("MinCount", "1"),
            param("MaxCount", "1"),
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
        let (status, body) = call(&router, REGION, "RunInstances", &launch).await;
        assert_eq!(
            status, 200,
            "case {case:?}: RunInstances must succeed, got {status} with body {body}"
        );
        let instance = element(&body, "instanceId")
            .unwrap_or_else(|| panic!("case {case:?}: the launch must report the instance: {body}"));

        // The seat is taken while the reservation holds its capacity: that is what the cancel
        // below has to release.
        let held = reported(&router, case, &reservation).await;
        assert_eq!(
            (held.available, held.used.clone()),
            (row.count - 1, vec![1]),
            "case {case:?}: the running instance must hold one seat of the {count} reserved, \
             got {held:?}",
            count = row.count
        );

        let (status, body) = call(
            &router,
            REGION,
            "CancelCapacityReservation",
            &[param("CapacityReservationId", &reservation)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelCapacityReservation must succeed, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "return").as_deref(),
            Some("true"),
            "case {case:?}: the cancel must answer true, got {body}"
        );

        let released = reported(&router, case, &reservation).await;
        let expected = Reported {
            total: row.count,
            available: row.count,
            state: "cancelled".to_string(),
            used: Vec::new(),
        };
        assert_eq!(
            released, expected,
            "case {case:?}: a cancelled reservation must report {expected:?}, got {released:?}"
        );
        let released_usage = usage(&router, case, &reservation).await;
        assert_eq!(
            released_usage,
            (row.count, Vec::new()),
            "case {case:?}: a cancelled reservation must report its whole capacity remaining \
             and no instance usage, got {released_usage:?}"
        );

        // "Instances running in the reserved capacity continue running until you stop them"
        // (`CancelCapacityReservation`), attributed to no reservation any more.
        let (state, runs_in) = instance_state(&router, case, &instance).await;
        assert!(
            matches!(state.as_deref(), Some("pending" | "running")),
            "case {case:?}: the instance must keep running after the cancel, got {state:?}"
        );
        assert!(
            runs_in.is_none() || runs_in.as_deref() == Some(reservation.as_str()),
            "case {case:?}: the instance must report the reservation it was placed in or none \
             at all, got {runs_in:?}"
        );
    }
}
