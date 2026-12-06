// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH Capacity Reservation an instance occupies a seat of, and for
//! when that seat is given back — driven over the wire the service speaks (`ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness).
//!
//! The rules under test are:
//!
//! 1. AN OPEN RESERVATION IS CONSUMED WITHOUT BEING NAMED: "`open` - The instance can run in
//!    any `open` Capacity Reservation that has matching attributes (instance type, platform,
//!    Availability Zone, and tenancy). If capacity isn't available, the instance runs as an
//!    On-Demand Instance" (`CapacityReservationPreference`), and the reservation's own side
//!    of that is "`open` - The Capacity Reservation accepts all instances that have matching
//!    attributes … without specifying any additional parameters" against "`targeted` - The
//!    Capacity Reservation only accepts instances that … explicitly target the Capacity
//!    Reservation" (`CapacityReservation$InstanceMatchCriteria`) — so a launch that names
//!    nothing takes a seat of a matching `open` reservation, leaves a `targeted` one
//!    untouched, and reports the reservation it RUNS IN with no target of its own, "the
//!    action returns the `capacityReservationTarget` response element if the instance
//!    explicitly targets a specific Capacity Reservation"
//!    (`CapacityReservationSpecificationResponse`);
//! 2. A RESERVATION THAT STOPPED HOLDING CAPACITY HOLDS NO SEATS: a cancel "releases the
//!    reserved capacity" (`CancelCapacityReservation`) and both `cancelled` and `expired`
//!    are states in which "the reserved capacity is no longer available for your use"
//!    (`CapacityReservation$State`) — so such a reservation reports all of what it reserved
//!    as remaining and no capacity allocation or instance usage at all, however many
//!    instances were running in it, while those instances keep running; and nothing can be
//!    launched into it any more.
//!
//! Each table row is a distinct input along what its rule generalises over — the match
//! criteria, the instance type, the zone, the platform, the tenancy, the launch's own
//! preference, how the seat was taken and which end date the reservation carries — so no row
//! is the specification.

use std::time::{Duration, SystemTime};

use ec2::state::{
    CAPACITY_RESERVATION_STATE_ACTIVE, CapacityReservationSpec,
    ComAmazonawsEc2Amazonec2State as Ec2State, RESERVATION_CAPACITY_EXCEEDED,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, indexed};
use super::wire::{child, child_text, document, set_items};

/// The Region every call here is signed for: a Capacity Reservation reserves capacity in one
/// Availability Zone of it.
const REGION: &str = "us-east-1";

/// The zone the launches below are placed in, and another zone of the same Region — the two
/// values rule 1's "Availability Zone" is generalised over.
const ZONE: &str = "us-east-1a";
const OTHER_ZONE: &str = "us-east-1b";

/// That zone's id, for the reservations rule 2 seeds through the store.
const ZONE_ID: &str = "use1-az1";

/// The instance type the launches below ask for, and another type of the same family.
const INSTANCE_TYPE: &str = "m5.large";
const OTHER_INSTANCE_TYPE: &str = "m5.xlarge";

/// Two members of the modelled `CapacityReservationInstancePlatform` catalog
/// (`smithy_query(query="shape",shape="CapacityReservationInstancePlatform")`): the one a
/// Linux AMI reports as its `PlatformDetails` and the one a Windows AMI does.
const LINUX: &str = "Linux/UNIX";
const WINDOWS: &str = "Windows";

/// Two members of the modelled `CapacityReservationTenancy` catalog
/// (`smithy_query(query="shape",shape="CapacityReservationTenancy")`).
const DEFAULT_TENANCY: &str = "default";
const DEDICATED_TENANCY: &str = "dedicated";

/// The two members of the modelled `InstanceMatchCriteria` catalog
/// (`smithy_query(query="shape",shape="InstanceMatchCriteria")`).
const OPEN: &str = "open";
const TARGETED: &str = "targeted";

/// One form field.
fn p(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_string(), value.into())
}

/// An AMI of the published catalog a fresh account can already see, read out of the service's
/// own state: a launch must name an image the account can resolve, so no id is invented here.
fn catalog_image(windows: bool) -> String {
    let state = Ec2State::default();
    state
        .images
        .iter()
        .find(|(_, image)| image.platform.is_some() == windows)
        .map(|(image_id, _)| image_id.clone())
        .expect("a fresh account must publish a Linux and a Windows AMI")
}

/// What one Capacity Reservation of a row reserves.
#[derive(Clone, Copy)]
struct Reserved {
    criteria: &'static str,
    instance_type: &'static str,
    zone: &'static str,
    platform: &'static str,
    tenancy: &'static str,
    count: i64,
}

impl Reserved {
    /// A reservation matching the launches below in every attribute, `count` seats wide.
    const fn matching(criteria: &'static str, count: i64) -> Self {
        Self {
            criteria,
            instance_type: INSTANCE_TYPE,
            zone: ZONE,
            platform: LINUX,
            tenancy: DEFAULT_TENANCY,
            count,
        }
    }
}

/// Reserve the capacity one fixture names, answering the `CapacityReservationId` the create
/// minted.
async fn reserve(router: &MultiServiceRouter, case: &str, fixture: &Reserved) -> String {
    let params = vec![
        p("AvailabilityZone", fixture.zone),
        p("InstanceType", fixture.instance_type),
        p("InstancePlatform", fixture.platform),
        p("InstanceCount", fixture.count.to_string()),
        p("Tenancy", fixture.tenancy),
        p("InstanceMatchCriteria", fixture.criteria),
    ];
    let (status, body) = call(router, REGION, "CreateCapacityReservation", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateCapacityReservation must succeed, got {status} with body {body}"
    );
    element(&body, "capacityReservationId").unwrap_or_else(|| {
        panic!("case {case:?}: the create must report the reservation it minted, got {body}")
    })
}

/// What one launch of a row asks for.
#[derive(Clone, Copy)]
struct Launch {
    windows: bool,
    /// The `CapacityReservationPreference` the launch names, or `None` to name none at all —
    /// which is the `open` default.
    preference: Option<&'static str>,
    /// The index, in the row's reservations, of the one the launch explicitly TARGETS.
    target: Option<usize>,
}

impl Launch {
    /// A launch that names nothing about Capacity Reservations at all.
    const PLAIN: Self = Self {
        windows: false,
        preference: None,
        target: None,
    };
}

/// Launch one instance as `launch` asks for it, answering its instance id.
async fn launch_instance(
    router: &MultiServiceRouter,
    case: &str,
    launch: &Launch,
    reservations: &[String],
) -> String {
    let mut params = vec![
        p("ImageId", catalog_image(launch.windows)),
        p("MinCount", "1"),
        p("MaxCount", "1"),
        p("InstanceType", INSTANCE_TYPE),
        p("Placement.AvailabilityZone", ZONE),
    ];
    if let Some(preference) = launch.preference {
        params.push(p(
            "CapacityReservationSpecification.CapacityReservationPreference",
            preference,
        ));
    }
    if let Some(target) = launch.target {
        params.push(p(
            "CapacityReservationSpecification.CapacityReservationTarget.CapacityReservationId",
            reservations[target].clone(),
        ));
    }
    let (status, body) = call(router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must succeed, got {status} with body {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must report the instance: {body}"))
}

/// What a reservation reports: its reserved capacity, its remaining capacity, its state and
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
        let text = child_text(item, name).unwrap_or_else(|| {
            panic!("case {case:?}: the reservation must report <{name}>, got {body}")
        });
        text.parse().unwrap_or_else(|_| {
            panic!("case {case:?}: <{name}> must be a number, got {text:?}")
        })
    };
    Reported {
        total: number("totalInstanceCount"),
        available: number("availableInstanceCount"),
        state: child_text(item, "state").unwrap_or_default(),
        used: set_items(item, "capacityAllocationSet")
            .into_iter()
            .filter(|allocation| child_text(*allocation, "allocationType").as_deref() == Some("used"))
            .map(|allocation| {
                child_text(allocation, "count")
                    .and_then(|count| count.parse().ok())
                    .unwrap_or_default()
            })
            .collect(),
    }
}

/// What `GetCapacityReservationUsage` reports for the one reservation `id` names: its
/// remaining capacity and the per-account `usedInstanceCount`s.
async fn usage(router: &MultiServiceRouter, case: &str, id: &str) -> (i64, Vec<i64>) {
    let (status, body) = call(
        router,
        REGION,
        "GetCapacityReservationUsage",
        &[p("CapacityReservationId", id)],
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

/// What one instance reports about the capacity it runs in: the reservation it RUNS IN, its
/// `CapacityReservationPreference`, the reservation it TARGETS, and the state it is in.
#[derive(Debug, PartialEq, Eq)]
struct InstanceCapacity {
    runs_in: Option<String>,
    preference: Option<String>,
    target: Option<String>,
    state: Option<String>,
}

/// What `DescribeInstances` reports for the one instance `instance_id` names.
async fn instance_capacity(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> InstanceCapacity {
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
    let specification = child(item, "capacityReservationSpecification");
    InstanceCapacity {
        runs_in: child_text(item, "capacityReservationId"),
        preference: specification
            .and_then(|specification| child_text(specification, "capacityReservationPreference")),
        target: specification
            .and_then(|specification| child(specification, "capacityReservationTarget"))
            .and_then(|target| child_text(target, "capacityReservationId")),
        state: child(item, "instanceState").and_then(|state| child_text(state, "name")),
    }
}

/// One row of rule 1: the reservations the account holds, what the launch asks for, and which
/// reservation — if any — must end up holding its seat.
struct SeatRow {
    case: &'static str,
    reservations: Vec<Reserved>,
    launch: Launch,
    /// The index, in `reservations`, of the reservation that must hold the seat; `None` for a
    /// launch that must run as an On-Demand Instance, in no reservation at all.
    seat: Option<usize>,
}

/// The rows rule 1 is asserted over: the match criteria, each matched attribute in turn, the
/// launch's own preference and an explicitly targeted launch.
fn seat_rows() -> Vec<SeatRow> {
    vec![
        SeatRow {
            case: "an open reservation with matching attributes",
            reservations: vec![Reserved::matching(OPEN, 1)],
            launch: Launch::PLAIN,
            seat: Some(0),
        },
        SeatRow {
            case: "a targeted reservation beside an equally matching open one",
            reservations: vec![Reserved::matching(TARGETED, 1), Reserved::matching(OPEN, 1)],
            launch: Launch::PLAIN,
            seat: Some(1),
        },
        SeatRow {
            case: "only a targeted reservation",
            reservations: vec![Reserved::matching(TARGETED, 1)],
            launch: Launch::PLAIN,
            seat: None,
        },
        SeatRow {
            case: "an open reservation of another instance type",
            reservations: vec![Reserved {
                instance_type: OTHER_INSTANCE_TYPE,
                ..Reserved::matching(OPEN, 1)
            }],
            launch: Launch::PLAIN,
            seat: None,
        },
        SeatRow {
            case: "an open reservation in another Availability Zone",
            reservations: vec![Reserved {
                zone: OTHER_ZONE,
                ..Reserved::matching(OPEN, 1)
            }],
            launch: Launch::PLAIN,
            seat: None,
        },
        SeatRow {
            case: "an open reservation for another platform",
            reservations: vec![Reserved {
                platform: WINDOWS,
                ..Reserved::matching(OPEN, 1)
            }],
            launch: Launch::PLAIN,
            seat: None,
        },
        SeatRow {
            case: "an open Windows reservation and a launch from a Windows image",
            reservations: vec![Reserved {
                platform: WINDOWS,
                ..Reserved::matching(OPEN, 1)
            }],
            launch: Launch {
                windows: true,
                ..Launch::PLAIN
            },
            seat: Some(0),
        },
        SeatRow {
            case: "an open reservation on dedicated tenancy",
            reservations: vec![Reserved {
                tenancy: DEDICATED_TENANCY,
                ..Reserved::matching(OPEN, 1)
            }],
            launch: Launch::PLAIN,
            seat: None,
        },
        SeatRow {
            case: "a launch that asks for no Capacity Reservation",
            reservations: vec![Reserved::matching(OPEN, 1)],
            launch: Launch {
                preference: Some("none"),
                ..Launch::PLAIN
            },
            seat: None,
        },
        SeatRow {
            case: "a launch that explicitly targets the open reservation",
            reservations: vec![Reserved::matching(OPEN, 2)],
            launch: Launch {
                target: Some(0),
                ..Launch::PLAIN
            },
            seat: Some(0),
        },
        SeatRow {
            case: "a launch that explicitly targets the targeted reservation",
            reservations: vec![Reserved::matching(TARGETED, 1), Reserved::matching(OPEN, 1)],
            launch: Launch {
                target: Some(0),
                ..Launch::PLAIN
            },
            seat: Some(0),
        },
    ]
}

#[tokio::test]
async fn one_launch_takes_a_seat_of_the_reservation_that_accepts_it_and_of_no_other() {
    for row in seat_rows() {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();
        let mut ids = Vec::new();
        for fixture in &row.reservations {
            ids.push(reserve(&router, case, fixture).await);
        }
        let instance_id = launch_instance(&router, case, &row.launch, &ids).await;

        for (index, (id, fixture)) in ids.iter().zip(&row.reservations).enumerate() {
            let taken = i64::from(row.seat == Some(index));
            let expected = Reported {
                total: fixture.count,
                available: fixture.count - taken,
                state: CAPACITY_RESERVATION_STATE_ACTIVE.to_string(),
                used: if taken > 0 { vec![taken] } else { Vec::new() },
            };
            let actual = reported(&router, case, id).await;
            assert_eq!(
                actual, expected,
                "case {case:?}: reservation {index} ({id}) must report {expected:?}, got \
                 {actual:?}"
            );
            let expected_usage = (fixture.count - taken, if taken > 0 { vec![taken] } else { Vec::new() });
            let actual_usage = usage(&router, case, id).await;
            assert_eq!(
                actual_usage, expected_usage,
                "case {case:?}: the usage of reservation {index} ({id}) must be \
                 {expected_usage:?}, got {actual_usage:?}"
            );
        }

        let reported_instance = instance_capacity(&router, case, &instance_id).await;
        let expected_runs_in = row.seat.map(|seat| ids[seat].clone());
        assert_eq!(
            reported_instance.runs_in, expected_runs_in,
            "case {case:?}: the instance must report the reservation it runs in as \
             {expected_runs_in:?}, got {:?}",
            reported_instance.runs_in
        );
        let expected_target = row.launch.target.map(|target| ids[target].clone());
        assert_eq!(
            reported_instance.target, expected_target,
            "case {case:?}: the instance must report the reservation it targets as \
             {expected_target:?}, got {:?}",
            reported_instance.target
        );
        let expected_preference = row.launch.preference.unwrap_or(OPEN);
        assert_eq!(
            reported_instance.preference.as_deref(),
            Some(expected_preference),
            "case {case:?}: the instance must report the preference {expected_preference:?}, \
             got {:?}",
            reported_instance.preference
        );
    }
}

#[tokio::test]
async fn an_open_reservation_with_no_seat_left_takes_no_further_launch() {
    let case = "a second launch against a one-seat open reservation";
    let (router, _engine) = super::ec2_query::emulator();
    let id = reserve(&router, case, &Reserved::matching(OPEN, 1)).await;
    let first = launch_instance(&router, case, &Launch::PLAIN, &[]).await;
    let second = launch_instance(&router, case, &Launch::PLAIN, &[]).await;

    let actual = reported(&router, case, &id).await;
    let expected = Reported {
        total: 1,
        available: 0,
        state: CAPACITY_RESERVATION_STATE_ACTIVE.to_string(),
        used: vec![1],
    };
    assert_eq!(
        actual, expected,
        "case {case:?}: the reservation must still report {expected:?}, got {actual:?}"
    );
    let first_capacity = instance_capacity(&router, case, &first).await;
    assert_eq!(
        first_capacity.runs_in.as_deref(),
        Some(id.as_str()),
        "case {case:?}: the first launch must hold the one seat, got {:?}",
        first_capacity.runs_in
    );
    let second_capacity = instance_capacity(&router, case, &second).await;
    assert_eq!(
        second_capacity.runs_in, None,
        "case {case:?}: the second launch must run as an On-Demand Instance, got {:?}",
        second_capacity.runs_in
    );
}

/// One row of rule 2: how the seat of the cancelled reservation was taken.
struct CancelRow {
    case: &'static str,
    criteria: &'static str,
    /// Whether the launch names the reservation itself, rather than being matched into it.
    targeted: bool,
}

/// The rows rule 2 is asserted over: a seat taken implicitly out of an `open` reservation and
/// one taken by a launch that targeted the reservation.
const CANCEL_ROWS: &[CancelRow] = &[
    CancelRow {
        case: "a seat an open reservation was matched for",
        criteria: OPEN,
        targeted: false,
    },
    CancelRow {
        case: "a seat a launch targeted",
        criteria: TARGETED,
        targeted: true,
    },
];

#[tokio::test]
async fn cancelling_a_reservation_releases_every_seat_it_held_and_keeps_the_instance_running() {
    for row in CANCEL_ROWS {
        let case = row.case;
        let (router, _engine) = super::ec2_query::emulator();
        let id = reserve(&router, case, &Reserved::matching(row.criteria, 1)).await;
        let launch = Launch {
            target: row.targeted.then_some(0),
            ..Launch::PLAIN
        };
        let instance_id =
            launch_instance(&router, case, &launch, std::slice::from_ref(&id)).await;
        let held = reported(&router, case, &id).await;
        assert_eq!(
            (held.available, held.used.clone()),
            (0, vec![1]),
            "case {case:?}: the running instance must hold the one seat, got {held:?}"
        );

        let (status, body) = call(
            &router,
            REGION,
            "CancelCapacityReservation",
            &[p("CapacityReservationId", &id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CancelCapacityReservation must succeed, got {status} with body {body}"
        );

        let released = reported(&router, case, &id).await;
        let expected = Reported {
            total: 1,
            available: 1,
            state: "cancelled".to_string(),
            used: Vec::new(),
        };
        assert_eq!(
            released, expected,
            "case {case:?}: a cancelled reservation must report {expected:?}, got {released:?}"
        );
        let released_usage = usage(&router, case, &id).await;
        assert_eq!(
            released_usage,
            (1, Vec::new()),
            "case {case:?}: a cancelled reservation must report its whole capacity remaining \
             and no usage, got {released_usage:?}"
        );

        // "Instances running in the reserved capacity continue running until you stop them"
        // (`CancelCapacityReservation`).
        let still = instance_capacity(&router, case, &instance_id).await;
        assert!(
            matches!(still.state.as_deref(), Some("pending" | "running")),
            "case {case:?}: the instance must keep running after the cancel, got {:?}",
            still.state
        );

        // And nothing can be launched into it any more: a reservation that has RELEASED what
        // it reserved holds no capacity to place an instance in, so a launch that targets it
        // has named a reservation that cannot hold one at all — a bad parameter value, as
        // against an ACTIVE reservation with no room left, which is the capacity-exceeded
        // refusal.
        let params = vec![
            p("ImageId", catalog_image(false)),
            p("MinCount", "1"),
            p("MaxCount", "1"),
            p("InstanceType", INSTANCE_TYPE),
            p("Placement.AvailabilityZone", ZONE),
            p(
                "CapacityReservationSpecification.CapacityReservationTarget.CapacityReservationId",
                &id,
            ),
        ];
        let (status, refused) = call(&router, REGION, "RunInstances", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a launch into the cancelled reservation must be refused, got \
             {status} with body {refused}"
        );
        assert_eq!(
            error_code(&refused),
            ec2::state::INVALID_PARAMETER_VALUE,
            "case {case:?}: the refusal must carry EC2's code for a reservation that holds no \
             capacity at all, got {refused}"
        );
        assert!(
            error_message(&refused).contains(&id),
            "case {case:?}: the refusal must name the reservation, got {refused}"
        );
    }
}

/// One row of rule 2's expiry half: how far the reservation's end date is from now, and
/// whether it has therefore released its capacity.
struct ExpiryRow {
    case: &'static str,
    /// The end date, in seconds from now — negative for one already past.
    end_in: i64,
    released: bool,
}

/// The rows the expiry half is asserted over: an end date an hour past, one a day past, and —
/// the other side of the same bound — one an hour ahead, which is a reservation still holding
/// its capacity.
const EXPIRY_ROWS: &[ExpiryRow] = &[
    ExpiryRow {
        case: "an end date an hour past",
        end_in: -3600,
        released: true,
    },
    ExpiryRow {
        case: "an end date a day past",
        end_in: -86_400,
        released: true,
    },
    ExpiryRow {
        case: "an end date an hour ahead",
        end_in: 3600,
        released: false,
    },
];

#[tokio::test]
async fn an_expired_reservation_reports_the_capacity_it_reserved_as_released() {
    for row in EXPIRY_ROWS {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let now = SystemTime::now();
        let shift = Duration::from_secs(row.end_in.unsigned_abs());
        let end_date = if row.end_in < 0 { now - shift } else { now + shift };
        let store = engine.state::<Ec2State>();
        let id = {
            let mut guard = store.lock();
            let id = guard
                .insert_capacity_reservation(CapacityReservationSpec {
                    instance_type: INSTANCE_TYPE.to_string(),
                    instance_platform: LINUX.to_string(),
                    availability_zone: ZONE.to_string(),
                    availability_zone_id: ZONE_ID.to_string(),
                    region: REGION.to_string(),
                    tenancy: DEFAULT_TENANCY.to_string(),
                    instance_count: 2,
                    ebs_optimized: false,
                    ephemeral_storage: false,
                    end_date: Some(end_date),
                    instance_match_criteria: OPEN.to_string(),
                    created_at: now - Duration::from_secs(2 * 86_400),
                    start_date: None,
                    commitment: None,
                    delivery_preference: None,
                    state: CAPACITY_RESERVATION_STATE_ACTIVE,
                    tags: Vec::new(),
                    interruption_info: None,
                    zero_size_preference: None,
                    pending: None,
                    capacity_reservation_fleet_id: None,
                })
                .expect("the store accepts a seeded Capacity Reservation");
            // Both seats taken by instances that were launched into it, which is the state a
            // reservation reaches its end date in.
            if let Some(record) = guard.capacity_reservations.get_mut(&id) {
                record.view.available_instance_count = Some(0);
            }
            id
        };

        let actual = reported(&router, case, &id).await;
        let expected = Reported {
            total: 2,
            available: if row.released { 2 } else { 0 },
            state: if row.released { "expired" } else { CAPACITY_RESERVATION_STATE_ACTIVE }
                .to_string(),
            used: Vec::new(),
        };
        assert_eq!(
            actual, expected,
            "case {case:?}: the reservation must report {expected:?}, got {actual:?}"
        );

        // A launch is served by the capacity the reservation HOLDS: an expired one holds none
        // at all, so targeting it is a bad parameter value, while the one still holding its
        // reserved capacity has none LEFT to give — both seats being taken — which is the
        // capacity-exceeded refusal.
        let params = vec![
            p("ImageId", catalog_image(false)),
            p("MinCount", "1"),
            p("MaxCount", "1"),
            p("InstanceType", INSTANCE_TYPE),
            p("Placement.AvailabilityZone", ZONE),
            p(
                "CapacityReservationSpecification.CapacityReservationTarget.CapacityReservationId",
                &id,
            ),
        ];
        let (status, refused) = call(&router, REGION, "RunInstances", &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a launch into it must be refused, got {status} with body {refused}"
        );
        let expected_code = if row.released {
            ec2::state::INVALID_PARAMETER_VALUE
        } else {
            RESERVATION_CAPACITY_EXCEEDED
        };
        assert_eq!(
            error_code(&refused),
            expected_code,
            "case {case:?}: the refusal must carry {expected_code}, got {refused}"
        );
    }
}
