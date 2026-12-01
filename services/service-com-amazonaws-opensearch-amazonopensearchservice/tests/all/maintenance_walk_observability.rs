// SPDX-License-Identifier: CC0-1.0

//! The PACE of the walk a node maintenance action goes through, as the client that
//! started it sees it.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness and the per-operation helpers come from [`super::domain_lifecycle`]
//! and [`super::domain_maintenance`]; this suite adds no second copy of either.
//!
//! The rule under test: an accepted action is owed its run BY THE CLOCK, and the whole
//! run falls due inside the gap between two POLLS of the client that started it — so
//! that client reads the action under way on the read that follows the start and reads
//! it finished on the NEXT poll it issues, whatever interval it polls on, instead of
//! spending one of its own poll intervals per status. Each step still outlasts the gap
//! between two sequential calls of one client (the round trip of a single request), so
//! the statuses an action is under way in are observable at all — the span is not zero.
//!
//! Asserted over a SET of inputs: the poll intervals clients of work a service takes
//! minutes over wait on, and every `MaintenanceType` the model publishes, each on a data
//! node of its own. The statuses the walk itself reports, and the instant each move is
//! dated at, are read off the record's OWN reported instants rather than off the wall
//! clock, so no case depends on how fast the host runs; which status a record resting
//! mid-walk reports is covered by the planted rows of [`super::domain_maintenance`]'s
//! `the_clock_owes_each_step_and_a_read_reports_the_status_it_is_due`.

use std::time::Duration;

use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    MAINTAINABLE_DATA_NODES, MAINTENANCE_STATUS_IN_PROGRESS, MAINTENANCE_STATUS_PENDING,
    MAINTENANCE_STATUS_SUCCESS, MAINTENANCE_STEP, NODE_TYPE_DATA,
};

use super::domain_lifecycle::{poll_until, string_member, Emulator};
use super::domain_maintenance::{census, create, every_role, list, start, status, MAINTENANCE_TYPES};

/// The statuses of the modelled `MaintenanceStatus` enum an action is still UNDER WAY in —
/// what the client that started it keeps waiting on.
const UNDER_WAY: [&str; 2] = [MAINTENANCE_STATUS_PENDING, MAINTENANCE_STATUS_IN_PROGRESS];

/// How many steps the clock owes an accepted action: it begins, and then it finishes.
const STEPS: u32 = 2;

/// The gaps between two polls of a client waiting on work this service takes minutes
/// over: the span the whole run is measured against, since a run that outlasts such a
/// gap costs the client one of its own intervals per status.
///
/// The rows span the intervals such clients actually wait on — the recorded clients poll
/// a maintenance action every 5 s and a domain every 30 s — down to the tightest one a
/// client written against a minutes-long service bothers with, a single second.
const CLIENT_POLL_GAPS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
];

/// RULE: the whole run an accepted action is owed falls due inside the gap between two
/// polls of the client that started it, and no step of it is instant.
#[test]
fn the_whole_run_is_owed_inside_the_gap_between_two_of_a_clients_polls() {
    assert!(
        MAINTENANCE_STEP > Duration::ZERO,
        "case the step span: a step owed no span at all leaves the statuses an action is \
         under way in unobservable, got {MAINTENANCE_STEP:?}"
    );
    let owed = STEPS * MAINTENANCE_STEP;
    for gap in CLIENT_POLL_GAPS {
        assert!(
            owed <= gap,
            "case a client polling every {gap:?}: expected the whole run ({STEPS} steps) to \
             fall due inside the gap between two of its polls, so it reads the terminal \
             status on the next poll it issues, got {owed:?}"
        );
    }
}

/// What the start left the record OWING: the status it was written in, how long after its
/// creation instant each of the two steps falls due, read exactly as a handler reaches the
/// store ([`Emulator::store`]).
///
/// Read off the RECORD rather than off the wall clock, so the case asserts what the call
/// wrote and not how fast the host ran between two calls.
fn owed_run(
    emulator: &Emulator,
    domain: &str,
    maintenance_id: &str,
) -> (String, Duration, Duration) {
    let store = emulator.store();
    let guard = store.lock();
    let record = guard
        .domains
        .get(domain)
        .unwrap_or_else(|| panic!("expected the store to hold domain {domain}"))
        .maintenances
        .iter()
        .find(|record| record.maintenance_id == maintenance_id)
        .unwrap_or_else(|| panic!("expected the store to hold the action {maintenance_id}"));
    let since_created = |due: Option<std::time::SystemTime>| {
        due.unwrap_or_else(|| panic!("expected the action {maintenance_id} to owe both steps"))
            .duration_since(record.created_at)
            .unwrap_or_default()
    };
    (
        record.status.clone(),
        since_created(record.starts_at),
        since_created(record.completes_at),
    )
}

/// RULE: a client that starts an action and then only polls reads it reach the terminal
/// status, dated the run the clock owed it after the start — inside the gap between two
/// of that client's polls — and the listing agrees on that terminal status.
#[tokio::test]
async fn an_accepted_action_is_read_finished_within_one_of_a_clients_poll_gaps() {
    let emulator = Emulator::new();
    let domain = "walked-maintenance-domain";
    create(&emulator, domain, every_role(MAINTAINABLE_DATA_NODES)).await;
    let data_nodes: Vec<String> = census(&emulator, domain)
        .await
        .into_iter()
        .filter(|(_, node_type)| node_type == NODE_TYPE_DATA)
        .map(|(id, _)| id)
        .collect();
    assert!(
        !data_nodes.is_empty(),
        "case DescribeDomainNodes({domain}): expected the census to publish a data node"
    );

    // The tightest gap of the rows above: what the run the clock owes has to fall inside
    // for a polling client to read the terminal status on its next poll.
    let tightest_gap = CLIENT_POLL_GAPS
        .into_iter()
        .min()
        .expect("the poll gaps are not empty");

    for (index, action) in MAINTENANCE_TYPES.iter().enumerate() {
        let case = format!("StartDomainMaintenance({action})");
        let node_id = data_nodes[index % data_nodes.len()].clone();
        let answer = start(&emulator, domain, action, Some(node_id.as_str())).await;
        assert_eq!(
            answer.status, 200,
            "case {case}: expected 200, got {} with {:?}",
            answer.status, answer.body
        );
        let maintenance_id = string_member(&answer.body, "MaintenanceId", &case);

        // The start left the action in the status an accepted action is written in, with
        // BOTH steps still owed, one span apart: the clock walks it, and no step is
        // instant, so the statuses it is under way in rest on the record long enough for
        // the call that follows the start to read one of them.
        assert_eq!(
            owed_run(&emulator, domain, &maintenance_id),
            (
                MAINTENANCE_STATUS_PENDING.to_string(),
                MAINTENANCE_STEP,
                STEPS * MAINTENANCE_STEP,
            ),
            "case {case}: expected the accepted action to be written pending with both steps \
             owed, one {MAINTENANCE_STEP:?} apart"
        );

        // Nothing but the status read carries the action to its terminal status: the
        // client issues no further step, and waits for the CONDITION rather than for a
        // span of the clock.
        let case_poll = format!("GetDomainMaintenanceStatus({action})");
        poll_until(&case_poll, || async {
            let answer = status(&emulator, domain, &maintenance_id).await;
            assert_eq!(
                answer.status, 200,
                "case {case_poll}: expected 200 from every poll, got {} with {:?}",
                answer.status, answer.body
            );
            let reported = string_member(&answer.body, "Status", &case_poll);
            !UNDER_WAY.contains(&reported.as_str())
        })
        .await;

        let finished = status(&emulator, domain, &maintenance_id).await;
        assert_eq!(
            (
                finished.body["Status"].as_str(),
                finished.body["Action"].as_str(),
                finished.body["NodeId"].as_str(),
            ),
            (
                Some(MAINTENANCE_STATUS_SUCCESS),
                Some(*action),
                Some(node_id.as_str()),
            ),
            "case {case_poll}: expected the finished action to echo the request, got {:?}",
            finished.body
        );

        // The walk was owed one span per step, and each move is dated at the instant it
        // fell due — read off the record's OWN reported instants, so the case does not
        // depend on how fast the host runs — and the whole run is dated inside the gap
        // between two polls of the client that started it.
        let created = finished.body["CreatedAt"].as_f64().unwrap_or_else(|| {
            panic!("case {case_poll}: expected a CreatedAt, got {:?}", finished.body)
        });
        let updated = finished.body["UpdatedAt"].as_f64().unwrap_or_else(|| {
            panic!("case {case_poll}: expected an UpdatedAt, got {:?}", finished.body)
        });
        let run = updated - created;
        let owed = f64::from(STEPS) * MAINTENANCE_STEP.as_secs_f64();
        assert!(
            (run - owed).abs() < MAINTENANCE_STEP.as_secs_f64() / 2.0,
            "case {case_poll}: expected the terminal status to be dated {owed} s after the \
             action was created, got {run} s in {:?}",
            finished.body
        );
        assert!(
            run <= tightest_gap.as_secs_f64(),
            "case {case_poll}: expected the whole run to be dated inside the gap between two \
             polls of a client ({tightest_gap:?}), so the next poll reads it finished, got \
             {run} s in {:?}",
            finished.body
        );

        // The listing carries the same action under the same terminal status.
        let listed = list(&emulator, domain, "").await;
        assert_eq!(
            listed.status, 200,
            "case ListDomainMaintenances({action}): expected 200, got {} with {:?}",
            listed.status, listed.body
        );
        let row = listed.body["DomainMaintenances"]
            .as_array()
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row["MaintenanceId"].as_str() == Some(maintenance_id.as_str()))
                    .cloned()
            })
            .unwrap_or_else(|| {
                panic!(
                    "case ListDomainMaintenances({action}): expected the started action to be \
                     listed, got {:?}",
                    listed.body
                )
            });
        assert_eq!(
            row["Status"].as_str(),
            Some(MAINTENANCE_STATUS_SUCCESS),
            "case ListDomainMaintenances({action}): expected the listing to carry the terminal \
             status the read reports, got {row:?}"
        );
    }
}
