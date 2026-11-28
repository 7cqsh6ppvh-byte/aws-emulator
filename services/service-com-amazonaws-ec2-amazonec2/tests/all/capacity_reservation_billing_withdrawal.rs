// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the two calls that END a Capacity Reservation billing assignment —
//! `RejectCapacityReservationBillingOwnership` and
//! `DisassociateCapacityReservationBillingOwner` — and for the state the RESERVATION itself
//! has to be in for an assignment of its billing to be answered at all. Driven over the wire
//! the service actually speaks: `ec2Query` — an `application/x-www-form-urlencoded` POST
//! answered with XML (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! 1. REJECT: "rejects a request to assign billing of the available capacity of a shared
//!    Capacity Reservation to your account" — the stored request SENT TO the calling account
//!    moves from `pending` to `rejected` as of the call, and `Return=true` is reported. An id
//!    this account was sent no request for names no assignment of this account's to turn down,
//!    so it is refused `InvalidRequest`; a value outside the Capacity Reservation id form EC2
//!    issues is refused `InvalidCapacityReservationId.Malformed` before any lookup; and a
//!    request in any other status is refused `IncorrectState` naming that status.
//! 2. WITHDRAW: "cancels a pending request to assign billing of the unused capacity of a
//!    Capacity Reservation to a consumer account, or revokes a request that has already been
//!    accepted" — a `pending` assignment becomes `cancelled` and an `accepted` one `revoked`.
//!    The reservation has to be one the account holds, so an id of the right SHAPE naming none
//!    is reported `InvalidCapacityReservationId.NotFound`, and an account the reservation has
//!    no assignment to is refused for the parameter that named it.
//! 3. STATE: a reservation only has unused capacity whose billing can be taken on or turned
//!    down while it HOLDS that capacity, so an answer to an assignment of a reservation this
//!    account holds OUTSIDE `active` is refused HTTP 400 `InvalidState`, naming the state the
//!    reservation is in and the state to wait for — never reported as an id that does not
//!    exist.
//! 4. Every refusal, and every dry run, leaves both stores exactly as they were.
//!
//! Each table's rows differ along what its rule generalises over: which request of several is
//! answered, which side of the assignment the calling account is on, the FORM of an id, the
//! status the stored request is in — the modelled catalog's own members
//! (`ec2::ops::types::CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_VALUES`) — and the state the
//! reservation is in, the modelled `CapacityReservationState` catalog's own members
//! (`ec2::ops::types::CAPACITY_RESERVATION_STATE_VALUES`). So no single recorded request is the
//! specification. What each call wrote is read back through
//! `DescribeCapacityReservationBillingRequests` over the wire, so the answer is proven by the
//! store rather than by the response.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ec2::ops::types::{
    CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_VALUES, CAPACITY_RESERVATION_STATE_VALUES,
};
use ec2::state::ComAmazonawsEc2Amazonec2State as Ec2State;
use ec2::state::{
    CALLER_ROLE_UNUSED_RESERVATION_BILLING_OWNER,
    CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_ACCEPTED,
    CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_CANCELLED,
    CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
    CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REJECTED,
    CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REVOKED, CAPACITY_RESERVATION_STATE_ACTIVE,
    CapacityReservationBillingRequestSpec, CapacityReservationSpec,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, indexed};
use super::wire::param;

/// The Region every call here is signed for. A billing assignment is between two accounts, so
/// the Region only selects the ec2Query envelope and the zone a reservation is created in.
const REGION: &str = "us-west-2";

/// The Capacity Reservation owner another account's request comes FROM, and a consumer account
/// that is not the calling one. Both satisfy `AccountID`'s published form (`length 12..12`,
/// pattern `^[0-9]{12}$`).
const OTHER_OWNER: &str = "210987654321";
const OTHER_CONSUMER: &str = "345678901234";

/// The platform every reservation in this suite reserves capacity for — a member of the
/// modelled `CapacityReservationInstancePlatform` catalog.
const INSTANCE_PLATFORM: &str = "Linux/UNIX";

/// A well-formed Capacity Reservation id of the form the mint issues that nothing is stored
/// under.
const ABSENT_RESERVATION: &str = "cr-0fedcba987654321f";

/// EC2's answer to an authorized dry run, the status it carries it on, and its whole sentence.
const DRY_RUN_CODE: &str = "DryRunOperation";
const DRY_RUN_STATUS: u16 = 412;
const DRY_RUN_MESSAGE: &str = "Request would have succeeded, but DryRun flag is set.";

/// The codes the two calls refuse with.
const MALFORMED_CODE: &str = "InvalidCapacityReservationId.Malformed";
const NOT_FOUND_CODE: &str = "InvalidCapacityReservationId.NotFound";
const INVALID_REQUEST_CODE: &str = "InvalidRequest";
const INVALID_STATE_CODE: &str = "InvalidState";
const INCORRECT_STATE_CODE: &str = "IncorrectState";
const INVALID_PARAMETER_VALUE_CODE: &str = "InvalidParameterValue";

/// The status every refusal in this suite is carried on.
const REFUSAL_STATUS: u16 = 400;

/// The account every call in this suite is made by — the emulator's own.
fn this_account() -> String {
    engine::emulator_account_id().to_string()
}

/// An account id one side of a seeded request names: the calling account for `None`.
fn party(account: Option<&str>) -> String {
    account.map_or_else(this_account, str::to_string)
}

fn emulator() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>) {
    super::ec2_query::emulator()
}

/// One seeded billing assignment request: who initiated it, which consumer account it was sent
/// to (`None` is the calling account) and the status it is in.
#[derive(Debug, Clone, Copy)]
struct Seed {
    requested_by: Option<&'static str>,
    sent_to: Option<&'static str>,
    status: &'static str,
}

impl Seed {
    /// A `pending` request another owner sent to the calling account — the one a reject
    /// answers.
    const fn pending_to_this_account() -> Self {
        Self {
            requested_by: Some(OTHER_OWNER),
            sent_to: None,
            status: CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
        }
    }

    /// The same request in `status` instead of `pending`.
    const fn in_status(status: &'static str) -> Self {
        Self {
            status,
            ..Self::pending_to_this_account()
        }
    }
}

/// Write one billing assignment request for `capacity_reservation_id` into the store, the way
/// `AssociateCapacityReservationBillingOwner` would, and answer the instant it was last updated
/// at.
fn seed_request(
    engine: &engine::InMemoryEngine,
    capacity_reservation_id: &str,
    seed: Seed,
) -> SystemTime {
    // A fixed instant well in the past, so an answer written by the service is told apart from
    // the seeded one by its timestamp alone.
    let last_update_time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let stored = engine
        .state::<Ec2State>()
        .lock()
        .insert_capacity_reservation_billing_request(CapacityReservationBillingRequestSpec {
            capacity_reservation_id: capacity_reservation_id.to_string(),
            requested_by: party(seed.requested_by),
            unused_reservation_billing_owner_id: party(seed.sent_to),
            last_update_time,
            status: seed.status,
            status_message: None,
            capacity_reservation_info: None,
        });
    assert!(
        stored,
        "the store must hold the seeded billing request for {capacity_reservation_id}"
    );
    last_update_time
}

/// One Capacity Reservation written straight into the engine's store in `state`.
///
/// For the states no implemented operation leaves a reservation in; an `active` one is created
/// over the wire ([`create_reservation`]) and a `cancelled` one through
/// `CancelCapacityReservation`, so those rows exercise the state an operation really produces.
fn seed_reservation(engine: &engine::InMemoryEngine, state: &'static str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_capacity_reservation(CapacityReservationSpec {
            instance_type: "m5.large".to_string(),
            instance_platform: INSTANCE_PLATFORM.to_string(),
            availability_zone: format!("{REGION}a"),
            availability_zone_id: "usw2-az1".to_string(),
            region: REGION.to_string(),
            tenancy: "default".to_string(),
            instance_count: 2,
            ebs_optimized: false,
            ephemeral_storage: false,
            end_date: None,
            instance_match_criteria: "open".to_string(),
            created_at: SystemTime::now(),
            start_date: None,
            commitment: None,
            delivery_preference: None,
            state,
            tags: Vec::new(),
            interruption_info: None,
            zero_size_preference: None,
            pending: None,
            capacity_reservation_fleet_id: None,
        })
        .expect("the store accepts a seeded Capacity Reservation")
}

/// An `active` Capacity Reservation created over the wire, as its id.
async fn create_reservation(router: &MultiServiceRouter, case: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "CreateCapacityReservation",
        &[
            param("InstanceType", "t3.micro"),
            param("InstancePlatform", INSTANCE_PLATFORM),
            param("InstanceCount", "1"),
            param("AvailabilityZone", &format!("{REGION}a")),
            param("EndDateType", "unlimited"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: reserving capacity must answer HTTP 200, got {status} with body {body}"
    );
    element(&body, "capacityReservationId")
        .unwrap_or_else(|| panic!("case {case:?}: no reservation id in {body}"))
}

/// One `RejectCapacityReservationBillingOwnership` call, as `(status, body)`.
async fn reject(
    router: &MultiServiceRouter,
    capacity_reservation_id: &str,
    dry_run: bool,
) -> (u16, String) {
    let mut params = vec![param("CapacityReservationId", capacity_reservation_id)];
    if dry_run {
        params.push(param("DryRun", "true"));
    }
    call(
        router,
        REGION,
        "RejectCapacityReservationBillingOwnership",
        &params,
    )
    .await
}

/// One `AcceptCapacityReservationBillingOwnership` call, as `(status, body)` — the other
/// answer to the same stored request, which RULE 3 holds to the same reservation state.
async fn accept(router: &MultiServiceRouter, capacity_reservation_id: &str) -> (u16, String) {
    call(
        router,
        REGION,
        "AcceptCapacityReservationBillingOwnership",
        &[param("CapacityReservationId", capacity_reservation_id)],
    )
    .await
}

/// One `DisassociateCapacityReservationBillingOwner` call, as `(status, body)`.
async fn withdraw(
    router: &MultiServiceRouter,
    capacity_reservation_id: &str,
    billing_owner: &str,
    dry_run: bool,
) -> (u16, String) {
    let mut params = vec![
        param("CapacityReservationId", capacity_reservation_id),
        param("UnusedReservationBillingOwnerId", billing_owner),
    ];
    if dry_run {
        params.push(param("DryRun", "true"));
    }
    call(
        router,
        REGION,
        "DisassociateCapacityReservationBillingOwner",
        &params,
    )
    .await
}

/// The status and the `LastUpdateTime` `DescribeCapacityReservationBillingRequests` reports to
/// the CONSUMER side for one reservation.
async fn described(
    router: &MultiServiceRouter,
    case: &str,
    capacity_reservation_id: &str,
) -> (String, String) {
    let mut params = vec![param("Role", CALLER_ROLE_UNUSED_RESERVATION_BILLING_OWNER)];
    params.extend(indexed("CapacityReservationId", &[capacity_reservation_id]));
    let (status, body) = call(
        router,
        REGION,
        "DescribeCapacityReservationBillingRequests",
        &params,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: describing must answer HTTP 200, got {status} with body {body}"
    );
    (
        element(&body, "status").unwrap_or_default(),
        element(&body, "lastUpdateTime").unwrap_or_default(),
    )
}

/// The status the store holds for one reservation's billing request, read straight out of the
/// engine — for the assertions that need to know only that NOTHING was written.
fn stored_status(engine: &engine::InMemoryEngine, capacity_reservation_id: &str) -> Option<String> {
    engine
        .state::<Ec2State>()
        .lock()
        .capacity_reservation_billing_requests
        .get(capacity_reservation_id)
        .and_then(|request| request.status.clone())
}

// ---------------------------------------------------------------------------
// RULE 1: the reject answers the request sent to this account
// ---------------------------------------------------------------------------

/// Rejecting moves the request this account was sent to `rejected`, as of the call, and the
/// describe reports it — whichever of the stored requests is answered, and leaving every other
/// one exactly as it was.
#[tokio::test]
async fn a_pending_request_sent_to_this_account_is_rejected_and_reported_rejected() {
    // The rows differ along which request of the store is answered and what else the store
    // holds beside it.
    let rows: [(&str, Vec<Seed>, usize); 3] = [
        ("the only request", vec![Seed::pending_to_this_account()], 0),
        (
            "the first of three, beside an already answered one",
            vec![
                Seed::pending_to_this_account(),
                Seed::pending_to_this_account(),
                Seed::in_status(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_ACCEPTED),
            ],
            0,
        ),
        (
            "the last of three, beside a request of two other accounts",
            vec![
                Seed {
                    requested_by: Some(OTHER_OWNER),
                    sent_to: Some(OTHER_CONSUMER),
                    status: CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
                },
                Seed::in_status(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REVOKED),
                Seed::pending_to_this_account(),
            ],
            2,
        ),
    ];

    for (case, seeds, target) in rows {
        let (router, engine) = emulator();
        let mut ids: Vec<String> = Vec::new();
        let mut seeded_at: Vec<SystemTime> = Vec::new();
        for (index, seed) in seeds.iter().enumerate() {
            let id = seed_reservation(&engine, CAPACITY_RESERVATION_STATE_ACTIVE);
            seeded_at.push(seed_request(&engine, &id, *seed));
            ids.push(id);
            assert!(
                ids.len() == index + 1,
                "case {case:?}: every seeded request must be stored under its own reservation"
            );
        }
        let id = ids[target].clone();

        let (status, body) = reject(&router, &id, false).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "return").as_deref(),
            Some("true"),
            "case {case:?}: expected <return>true</return>, got {body}"
        );

        let (reported_status, reported_time) = described(&router, case, &id).await;
        assert_eq!(
            reported_status, CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REJECTED,
            "case {case:?}: expected the request to be reported rejected, got {reported_status:?}"
        );
        // "When the request was last updated": the answer was given now, so the instant the
        // describe reports is the one the answer was written at, not the seeded one.
        let reported_seconds = super::ec2_query::as_timestamp(&reported_time)
            .unwrap_or_else(|| panic!("case {case:?}: expected a timestamp, got {reported_time:?}"));
        let seeded_seconds = seeded_at[target]
            .duration_since(UNIX_EPOCH)
            .expect("the seeded instant is after the epoch")
            .as_secs_f64();
        assert!(
            reported_seconds > seeded_seconds,
            "case {case:?}: expected lastUpdateTime past {seeded_seconds}, got {reported_seconds}"
        );

        for (index, seeded) in seeds.iter().enumerate() {
            if index == target {
                continue;
            }
            let held = stored_status(&engine, &ids[index]);
            assert_eq!(
                held.as_deref(),
                Some(seeded.status),
                "case {case:?}: row {index} must still be {:?}, got {held:?}",
                seeded.status
            );
        }
    }
}

/// A value outside the Capacity Reservation id form EC2 issues is refused as malformed before
/// anything is looked up — under `DryRun` too, there being nothing to look up — and nothing is
/// written.
#[tokio::test]
async fn a_value_outside_the_reservation_id_form_cannot_be_rejected() {
    // Every row is a value EC2 could not have ISSUED: the all-zero placeholder the mint
    // counting from one can never produce, the short id form, a long id whose leading digit is
    // above zero, a non-hexadecimal digit, another resource's prefix, and no suffix at all.
    let malformed = [
        "cr-00000000000000000",
        "cr-0abcdef12",
        "cr-1234567890abcdef1",
        "cr-0abcdefg123456789",
        "crf-0123456789abcdef1",
        "cr-",
    ];

    for dry_run in [false, true] {
        for id in malformed {
            let case = format!("{id:?} with DryRun={dry_run}");
            let (router, engine) = emulator();
            let held_id = seed_reservation(&engine, CAPACITY_RESERVATION_STATE_ACTIVE);
            seed_request(&engine, &held_id, Seed::pending_to_this_account());

            let (status, body) = reject(&router, id, dry_run).await;
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                MALFORMED_CODE,
                "case {case:?}: expected {MALFORMED_CODE}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!("Capacity Reservation ID '{id}' is malformed"),
                "case {case:?}: unexpected message in {body}"
            );
            let held = stored_status(&engine, &held_id);
            assert_eq!(
                held.as_deref(),
                Some(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING),
                "case {case:?}: a refused request must write nothing, got {held:?}"
            );
        }
    }
}

/// An id this account was sent no billing request for names no assignment of this account's to
/// turn down: the reject is refused `InvalidRequest`, naming the reservation the request named,
/// and nothing is written.
#[tokio::test]
async fn an_id_this_account_was_sent_no_request_for_cannot_be_rejected() {
    // The rows differ along why there is no request of this account's to reject: nothing is
    // stored under the id at all, the store holds one sent to another consumer, and it holds
    // one between two other accounts entirely.
    let rows: [(&str, Option<Seed>); 3] = [
        ("an id the store holds no request under", None),
        (
            "a request this account initiated towards another consumer",
            Some(Seed {
                requested_by: None,
                sent_to: Some(OTHER_CONSUMER),
                status: CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
            }),
        ),
        (
            "a request between two other accounts",
            Some(Seed {
                requested_by: Some(OTHER_OWNER),
                sent_to: Some(OTHER_CONSUMER),
                status: CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
            }),
        ),
    ];

    for (case, held_request) in rows {
        let (router, engine) = emulator();
        let id = match held_request {
            None => ABSENT_RESERVATION.to_string(),
            Some(seeded) => {
                let id = seed_reservation(&engine, CAPACITY_RESERVATION_STATE_ACTIVE);
                seed_request(&engine, &id, seeded);
                id
            }
        };

        let (status, body) = reject(&router, &id, false).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_REQUEST_CODE,
            "case {case:?}: expected {INVALID_REQUEST_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "You do not have any pending billing assignment requests for Capacity \
                 Reservation {id}."
            ),
            "case {case:?}: unexpected message in {body}"
        );
        if held_request.is_some() {
            let held = stored_status(&engine, &id);
            assert_eq!(
                held.as_deref(),
                Some(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING),
                "case {case:?}: a refused reject must write nothing, got {held:?}"
            );
        }
    }
}

/// A request that is not `pending` carries no assignment to turn down, so it is refused for the
/// status it IS in — every other member of the modelled catalog — and a second reject of a
/// request this account already rejected is refused for the same reason.
#[tokio::test]
async fn a_request_that_is_not_pending_cannot_be_rejected() {
    let statuses: Vec<&'static str> = CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_VALUES
        .iter()
        .copied()
        .filter(|status| *status != CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING)
        .collect();
    assert!(
        statuses.len() >= 4,
        "the catalog must carry more than its pending member, got \
         {CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_VALUES:?}"
    );

    for status in statuses {
        let case = format!("a request in {status:?}");
        let (router, engine) = emulator();
        let id = seed_reservation(&engine, CAPACITY_RESERVATION_STATE_ACTIVE);
        seed_request(&engine, &id, Seed::in_status(status));

        let (http_status, body) = reject(&router, &id, false).await;
        assert_eq!(
            http_status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {http_status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INCORRECT_STATE_CODE,
            "case {case:?}: expected {INCORRECT_STATE_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Capacity Reservation billing request '{id}' is in the '{status}' state."),
            "case {case:?}: unexpected message in {body}"
        );
        let held = stored_status(&engine, &id);
        assert_eq!(
            held.as_deref(),
            Some(status),
            "case {case:?}: a refused reject must write nothing, got {held:?}"
        );
    }
}

/// A dry run of a reject that would have succeeded is answered `DryRunOperation` and the
/// request is NOT answered — the same call without the flag then rejects it.
#[tokio::test]
async fn a_dry_run_reject_answers_nothing() {
    let (router, engine) = emulator();
    let id = seed_reservation(&engine, CAPACITY_RESERVATION_STATE_ACTIVE);
    seed_request(&engine, &id, Seed::pending_to_this_account());

    let (status, body) = reject(&router, &id, true).await;
    assert_eq!(
        status, DRY_RUN_STATUS,
        "expected HTTP {DRY_RUN_STATUS} from a dry run, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        DRY_RUN_CODE,
        "expected {DRY_RUN_CODE}, got {body}"
    );
    assert_eq!(
        error_message(&body),
        DRY_RUN_MESSAGE,
        "unexpected message in {body}"
    );
    let (reported, _) = described(&router, "a dry run", &id).await;
    assert_eq!(
        reported, CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
        "a dry run must leave the request pending, got {reported:?}"
    );

    let (status, body) = reject(&router, &id, false).await;
    assert_eq!(
        status, 200,
        "expected the same call without the flag to be served, got {status} with body {body}"
    );
    let (reported, _) = described(&router, "the reject itself", &id).await;
    assert_eq!(
        reported, CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REJECTED,
        "expected the request to be reported rejected, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 2: the withdrawal cancels a pending assignment and revokes an accepted one
// ---------------------------------------------------------------------------

/// The withdrawal ends the assignment the request names: a `pending` one becomes `cancelled`
/// and an `accepted` one `revoked`, whichever consumer account it was sent to.
#[tokio::test]
async fn the_withdrawal_cancels_a_pending_assignment_and_revokes_an_accepted_one() {
    // (case, the status the assignment is in, the consumer account it was sent to, the status
    // the withdrawal must leave).
    let rows: [(&str, &str, Option<&str>, &str); 4] = [
        (
            "a pending assignment to another account",
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
            Some(OTHER_CONSUMER),
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_CANCELLED,
        ),
        (
            "a pending assignment to the calling account",
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
            None,
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_CANCELLED,
        ),
        (
            "an accepted assignment to another account",
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_ACCEPTED,
            Some(OTHER_CONSUMER),
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REVOKED,
        ),
        (
            "an accepted assignment to the calling account",
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_ACCEPTED,
            None,
            CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_REVOKED,
        ),
    ];

    for (case, status_before, sent_to, expected) in rows {
        let (router, engine) = emulator();
        // A reservation created over the wire, so the id the withdrawal resolves is one the
        // service minted for a reservation it really holds.
        let id = create_reservation(&router, case).await;
        let owner = party(sent_to);
        seed_request(
            &engine,
            &id,
            Seed {
                requested_by: None,
                sent_to,
                status: status_before,
            },
        );

        let (status, body) = withdraw(&router, &id, &owner, false).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "return").as_deref(),
            Some("true"),
            "case {case:?}: expected <return>true</return>, got {body}"
        );
        let held = stored_status(&engine, &id);
        assert_eq!(
            held.as_deref(),
            Some(expected),
            "case {case:?}: expected the assignment {expected:?}, got {held:?}"
        );

        // A second withdrawal has nothing left to end, so it is refused for the status the
        // first one left.
        let (status, body) = withdraw(&router, &id, &owner, false).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected a second withdrawal to be refused, got {status} with \
             body {body}"
        );
        assert_eq!(
            error_code(&body),
            INCORRECT_STATE_CODE,
            "case {case:?}: expected {INCORRECT_STATE_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Capacity Reservation billing request '{id}' is in the '{expected}' state."),
            "case {case:?}: unexpected message in {body}"
        );
    }
}

/// A withdrawal naming an id of the right SHAPE that the account holds no reservation under is
/// reported not found, in the wording this surface answers; a value outside that shape is
/// refused malformed before any lookup.
#[tokio::test]
async fn a_withdrawal_naming_no_reservation_of_the_account_is_reported_per_id() {
    // (case, the id, the code and the message it is refused with)
    let rows: [(&str, &str, &str); 5] = [
        (
            "a well-formed id nothing is stored under",
            ABSENT_RESERVATION,
            NOT_FOUND_CODE,
        ),
        (
            "the all-zero placeholder, which is of the id's shape",
            "cr-00000000000000000",
            NOT_FOUND_CODE,
        ),
        ("another resource's prefix", "crf-0abcdef123456789a", MALFORMED_CODE),
        ("no suffix at all", "cr-", MALFORMED_CODE),
        ("a value that is no id", "a-capacity-reservation", MALFORMED_CODE),
    ];

    for (case, id, code) in rows {
        let (router, engine) = emulator();
        let (status, body) = withdraw(&router, id, OTHER_CONSUMER, false).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            code,
            "case {case:?}: expected {code}, got {body}"
        );
        let expected_message = if code == NOT_FOUND_CODE {
            format!("Capacity Reservation ID '{id}' could not be found")
        } else {
            format!("Capacity Reservation ID '{id}' is malformed")
        };
        assert_eq!(
            error_message(&body),
            expected_message,
            "case {case:?}: unexpected message in {body}"
        );
        assert_eq!(
            engine
                .state::<Ec2State>()
                .lock()
                .capacity_reservation_billing_requests
                .len(),
            0,
            "case {case:?}: a refused withdrawal must store nothing"
        );
    }
}

/// A withdrawal naming an account the reservation carries no assignment TO is refused for that
/// parameter — the reservation resolved, and it is the account that names nothing.
#[tokio::test]
async fn a_withdrawal_naming_an_account_with_no_assignment_is_refused_for_the_parameter() {
    // (case, the account the stored assignment was sent to, the account the withdrawal names)
    let rows: [(&str, Option<&str>, &str); 3] = [
        ("no assignment at all", None, OTHER_CONSUMER),
        (
            "an assignment to another consumer",
            Some(OTHER_CONSUMER),
            OTHER_OWNER,
        ),
        ("an assignment to the calling account", None, OTHER_OWNER),
    ];

    for (case, sent_to, named) in rows {
        let (router, engine) = emulator();
        let id = create_reservation(&router, case).await;
        if let Some(sent_to) = sent_to {
            seed_request(
                &engine,
                &id,
                Seed {
                    requested_by: None,
                    sent_to: Some(sent_to),
                    status: CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
                },
            );
        }

        let (status, body) = withdraw(&router, &id, named, false).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_PARAMETER_VALUE_CODE,
            "case {case:?}: expected {INVALID_PARAMETER_VALUE_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "Value ({named}) for parameter unusedReservationBillingOwnerId is invalid. \
                 The Capacity Reservation '{id}' has no billing assignment to that account."
            ),
            "case {case:?}: unexpected message in {body}"
        );
        if let Some(sent_to) = sent_to {
            let held = stored_status(&engine, &id);
            assert_eq!(
                held.as_deref(),
                Some(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING),
                "case {case:?}: the assignment to {sent_to} must be left as it was, got {held:?}"
            );
        }
    }
}

/// A dry run of a withdrawal that would have succeeded is answered `DryRunOperation` and ends
/// nothing — the same call without the flag then ends it.
#[tokio::test]
async fn a_dry_run_withdrawal_ends_nothing() {
    let (router, engine) = emulator();
    let id = create_reservation(&router, "a dry run withdrawal").await;
    seed_request(
        &engine,
        &id,
        Seed {
            requested_by: None,
            sent_to: Some(OTHER_CONSUMER),
            status: CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING,
        },
    );

    let (status, body) = withdraw(&router, &id, OTHER_CONSUMER, true).await;
    assert_eq!(
        status, DRY_RUN_STATUS,
        "expected HTTP {DRY_RUN_STATUS} from a dry run, got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        DRY_RUN_CODE,
        "expected {DRY_RUN_CODE}, got {body}"
    );
    assert_eq!(
        error_message(&body),
        DRY_RUN_MESSAGE,
        "unexpected message in {body}"
    );
    let held = stored_status(&engine, &id);
    assert_eq!(
        held.as_deref(),
        Some(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING),
        "a dry run must leave the assignment pending, got {held:?}"
    );

    let (status, body) = withdraw(&router, &id, OTHER_CONSUMER, false).await;
    assert_eq!(
        status, 200,
        "expected the same call without the flag to be served, got {status} with body {body}"
    );
    let held = stored_status(&engine, &id);
    assert_eq!(
        held.as_deref(),
        Some(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_CANCELLED),
        "expected the withdrawal to cancel the pending assignment, got {held:?}"
    );
}

// ---------------------------------------------------------------------------
// RULE 3: the reservation's own state decides whether its billing can be answered
// ---------------------------------------------------------------------------

/// A reservation this account holds OUTSIDE `active` holds no unused capacity whose billing can
/// be taken on or turned down, so both answers to an assignment of it are refused
/// `InvalidState` naming the state it is in — and nothing is written.
///
/// The rows are every member of the modelled `CapacityReservationState` catalog other than
/// `active`, so a member the model adds later is covered too, and the `cancelled` row is
/// reached through `CancelCapacityReservation` as well as by seeding — the sequence the
/// recorded contract carries.
#[tokio::test]
async fn an_assignment_of_a_reservation_outside_active_is_refused_for_its_state() {
    let states: Vec<&'static str> = CAPACITY_RESERVATION_STATE_VALUES
        .iter()
        .copied()
        .filter(|state| *state != CAPACITY_RESERVATION_STATE_ACTIVE)
        .collect();
    assert!(
        states.len() >= 5,
        "the catalog must carry more than its active member, got \
         {CAPACITY_RESERVATION_STATE_VALUES:?}"
    );

    for state in states {
        for answer in ["accept", "reject"] {
            let case = format!("{answer} of a reservation in {state:?}");
            let (router, engine) = emulator();
            let id = seed_reservation(&engine, state);
            // The reservation carries a PENDING assignment to this account, so nothing but its
            // own state can be what the answer is refused for.
            seed_request(&engine, &id, Seed::pending_to_this_account());

            let (status, body) = if answer == "accept" {
                accept(&router, &id).await
            } else {
                reject(&router, &id, false).await
            };
            assert_eq!(
                status, REFUSAL_STATUS,
                "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body),
                INVALID_STATE_CODE,
                "case {case:?}: expected {INVALID_STATE_CODE}, got {body}"
            );
            assert_eq!(
                error_message(&body),
                format!(
                    "You can't assign billing of a Capacity Reservation that is in the {state} \
                     state. Wait for the Capacity Reservation to reach the active state and \
                     then try again."
                ),
                "case {case:?}: unexpected message in {body}"
            );
            let held = stored_status(&engine, &id);
            assert_eq!(
                held.as_deref(),
                Some(CAPACITY_RESERVATION_BILLING_REQUEST_STATUS_PENDING),
                "case {case:?}: a refused answer must write nothing, got {held:?}"
            );
        }
    }
}

/// The recorded sequence, over the wire from end to end: a reservation created for immediate
/// use is `active`, `CancelCapacityReservation` leaves it `cancelled` — the state is RETAINED,
/// not forgotten — and an answer to an assignment of it is then refused `InvalidState` naming
/// that state rather than reported as an id that does not exist.
#[tokio::test]
async fn a_cancelled_reservation_is_told_apart_from_one_that_never_existed() {
    let case = "a reservation cancelled over the wire";
    let (router, engine) = emulator();
    let id = create_reservation(&router, case).await;

    // While it is active, the account holds the capacity and the answer is about the ASSIGNMENT
    // rather than about the reservation: this account was sent no request for it.
    let (status, body) = accept(&router, &id).await;
    assert_eq!(
        status, REFUSAL_STATUS,
        "case {case:?}: expected HTTP {REFUSAL_STATUS} accepting an assignment nobody sent, \
         got {status} with body {body}"
    );
    assert_eq!(
        error_code(&body),
        NOT_FOUND_CODE,
        "case {case:?}: expected {NOT_FOUND_CODE} while the reservation is active, got {body}"
    );

    let (status, body) = call(
        &router,
        REGION,
        "CancelCapacityReservation",
        &[param("CapacityReservationId", &id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: cancelling must answer HTTP 200, got {status} with body {body}"
    );

    // The cancelled reservation is still the account's: the describe reports it in the state
    // the cancel left it in.
    let (status, body) = call(
        &router,
        REGION,
        "DescribeCapacityReservations",
        &indexed("CapacityReservationId", &[id.as_str()]),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: describing must answer HTTP 200, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "state").as_deref(),
        Some("cancelled"),
        "case {case:?}: expected the cancelled reservation to be reported cancelled, got {body}"
    );

    for answer in ["accept", "reject"] {
        let case = format!("{case}, answered with {answer}");
        let (status, body) = if answer == "accept" {
            accept(&router, &id).await
        } else {
            reject(&router, &id, false).await
        };
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_STATE_CODE,
            "case {case:?}: expected {INVALID_STATE_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            "You can't assign billing of a Capacity Reservation that is in the cancelled state. \
             Wait for the Capacity Reservation to reach the active state and then try again.",
            "case {case:?}: unexpected message in {body}"
        );
    }
    assert_eq!(
        engine
            .state::<Ec2State>()
            .lock()
            .capacity_reservation_billing_requests
            .len(),
        0,
        "case {case:?}: a refused answer must store no assignment"
    );
}
