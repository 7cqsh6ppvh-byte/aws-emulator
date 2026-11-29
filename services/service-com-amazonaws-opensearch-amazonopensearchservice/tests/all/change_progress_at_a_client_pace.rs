// SPDX-License-Identifier: CC0-1.0

//! What a client that watches a domain configuration change AT ITS OWN PACE observes,
//! driven over the real wire path — a `restJson1` request through the multi-service router
//! into the mounted service — so what is asserted is what such a client sees.
//!
//! ONE rule, over the work this control plane gives a domain:
//!
//! > the window the clock owes work on a domain outlasts the gap between two calls of a
//! > client polling that work, so a client reads the work in flight on MORE THAN ONE poll and
//! > watches the stages of the deployment applying it complete one after another before it
//! > reads the change complete. A window shorter than one of that client's poll intervals
//! > leaves the whole staged-progress surface unreachable: the first poll reads the change in
//! > flight and the next already reads it complete, whatever the stages did in between.
//!
//! Which stages a change goes through, that they are named once, performed in order and all
//! completed when the change lands, is [`super::change_progress`]'s own reading; this suite
//! adds only what a client's PACE decides, and asserts it two ways that do not depend on how
//! fast the host runs:
//!
//! * over the window the served record itself reports (`LastUpdatedTime` − `StartTime` of the
//!   landed change), against the paces real clients poll a service that takes minutes at;
//! * over a poll loop whose cadence is several times shorter than that window, which is what
//!   a client does: the samples it collects must see the change in flight more than once,
//!   with the number of completed stages growing between its first such sample and its last.
//!
//! The index API is driven through the same window as a continuity probe: a change the
//! service applies to a running cluster leaves that cluster serving, so what was readable
//! before the change is readable while it is in flight.
//!
//! The harness, the baseline bodies and the poll helpers come from
//! [`super::domain_lifecycle`], the progress call from [`super::change_progress`] and the
//! index calls from [`super::index_registry`]; this suite adds no second copy of any of them.

use std::time::Duration;

use serde_json::json;
use service_com_amazonaws_opensearch_amazonopensearchservice::state::CLUSTER_DEPLOYMENT;

use super::change_progress::progress_status;
use super::domain_lifecycle::{
    create_index_serving_baseline, poll_until, settled_domain, string_member, Emulator,
    SETTLE_DEADLINE,
};
use super::index_registry::{created_index, get as get_index, reported_schema};

/// `ChangeProgressStatusDetails$Status` for a change that has landed — the value a polling
/// client stops at (`OverallChangeStatus`).
const COMPLETED: &str = "COMPLETED";

/// `ChangeProgressStage$Status` for a stage that has been performed.
const STAGE_COMPLETED: &str = "COMPLETED";

/// The paces a client polls a change of a service that takes MINUTES at, which the window
/// has to outlast.
///
/// The first is the recorded one: the client whose divergence this suite's rule comes from
/// samples `DescribeDomainChangeProgress` every 4 s. The others are tighter paces a client
/// with a deadline of its own uses. A window shorter than any of them is one that client
/// steps straight over.
const CLIENT_POLL_PACES: [(&str, Duration); 3] = [
    ("the recorded client, polling every 4 s", Duration::from_secs(4)),
    ("a client polling every 2 s", Duration::from_secs(2)),
    ("a client polling every second", Duration::from_secs(1)),
];

/// How often this suite's own poll loop looks: a cadence several times shorter than the
/// window, so the samples it collects do not depend on how fast the host runs. A client's
/// own pace is asserted against the window itself rather than by sampling at it.
const SAMPLE_CADENCE: Duration =
    Duration::from_millis(CLUSTER_DEPLOYMENT.as_millis() as u64 / 8);

/// One sample of a poll loop: the change's overall status and how many of its stages have
/// completed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sample {
    status: String,
    completed_stages: usize,
    total_stages: i64,
}

/// Read one sample of `domain`'s latest change.
async fn sample(emulator: &Emulator, domain: &str, case: &str) -> Sample {
    let status = progress_status(emulator, domain, None).await;
    let completed_stages = status["ChangeProgressStages"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: expected a ChangeProgressStages list, got {status:?}"))
        .iter()
        .filter(|stage| stage["Status"].as_str() == Some(STAGE_COMPLETED))
        .count();
    Sample {
        status: string_member(&status, "Status", case),
        completed_stages,
        total_stages: status["TotalNumberOfStages"].as_i64().unwrap_or_else(|| {
            panic!("case {case}: expected a TotalNumberOfStages count, got {status:?}")
        }),
    }
}

/// RULE: the window the clock owes work on a domain outlasts the gap between two calls of a
/// client polling it, so every such client reads that work in flight more than once.
#[test]
fn the_window_outlasts_a_polling_clients_own_call_gap() {
    for (case, pace) in CLIENT_POLL_PACES {
        assert!(
            CLUSTER_DEPLOYMENT > pace,
            "case {case}: a window no longer than the gap between two of a client's calls \
             leaves the work it polls for unobservable in flight, got {CLUSTER_DEPLOYMENT:?} \
             against {pace:?}"
        );
    }
}

/// RULE: a client polling a configuration change reads it in flight more than once and
/// watches the completed stages grow before it reads it complete — and the window the landed
/// change reports outlasts every pace such a client polls at.
#[tokio::test]
async fn a_polling_client_watches_the_stages_of_a_change_complete_one_by_one() {
    let emulator = Emulator::new();
    let domain = "client-paced-change";
    create_index_serving_baseline(&emulator, domain).await;
    settled_domain(&emulator, domain).await;

    // An index created BEFORE the change, so the continuity probe below reads something the
    // change did not write.
    let schema = json!({ "mappings": { "properties": { "title": { "type": "text" } } } });
    let index = "client-paced-index";
    created_index(&emulator, domain, index, &schema, "before the change").await;

    // The change the recorded client makes: a scale-out of the cluster, which the service
    // applies to the running domain by deploying it anew.
    let updated = emulator
        .update_config(
            domain,
            json!({ "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 3 } }),
        )
        .await;
    assert_eq!(
        updated.status, 200,
        "case UpdateDomainConfig({domain:?}): expected 200, got {} with {:?}",
        updated.status, updated.body
    );

    // What a client collects: one sample per look, until the change reads complete.
    let case = "DescribeDomainChangeProgress(a client's own poll loop)";
    let mut samples: Vec<Sample> = Vec::new();
    let deadline = std::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let taken = sample(&emulator, domain, case).await;
        let landed = taken.status == COMPLETED;
        samples.push(taken);
        if landed {
            break;
        }
        // While the change is in flight the cluster is still serving: what was readable
        // before the deployment began is readable through it, byte for byte.
        let read = get_index(&emulator, domain, index).await;
        assert_eq!(
            read.status, 200,
            "case {case}: a cluster applying a change keeps serving its indexes, got {} with \
             {:?}",
            read.status, read.body
        );
        assert_eq!(
            reported_schema(&read, index),
            schema,
            "case {case}: the index reads back as it did before the change, got {:?}",
            read.body
        );
        assert!(
            std::time::Instant::now() < deadline,
            "case {case}: the change never landed within {SETTLE_DEADLINE:?}, collected \
             {samples:?}"
        );
        tokio::time::sleep(SAMPLE_CADENCE).await;
    }

    let in_flight: Vec<&Sample> = samples
        .iter()
        .filter(|taken| taken.status != COMPLETED)
        .collect();
    assert!(
        in_flight.len() >= 2,
        "case {case}: expected a client to read the change in flight more than once, got \
         {samples:?}"
    );
    for (earlier, later) in in_flight.iter().zip(in_flight.iter().skip(1)) {
        assert!(
            later.completed_stages >= earlier.completed_stages,
            "case {case}: a stage already performed stays performed, got {later:?} after \
             {earlier:?}"
        );
    }
    let (first, last) = (in_flight[0], in_flight[in_flight.len() - 1]);
    assert!(
        last.completed_stages > first.completed_stages,
        "case {case}: expected the completed stages to grow while the change was in flight, \
         got {last:?} after {first:?}"
    );

    // The last sample is the landed change: every stage it published has completed, and the
    // count it reports is the number the deployment required.
    let landed = &samples[samples.len() - 1];
    assert_eq!(
        (
            landed.status.as_str(),
            i64::try_from(landed.completed_stages).unwrap_or(i64::MAX),
        ),
        (COMPLETED, landed.total_stages),
        "case {case}: a landed change has completed every stage it required, got {landed:?}"
    );
    assert!(
        landed.total_stages > 1,
        "case {case}: a deployment a client watches advance goes through more than one stage, \
         got {landed:?}"
    );

    // And the window the SERVED record reports — the instant the change landed, against the
    // instant it started — outlasts every pace a client polls at, which is the same rule the
    // span itself is held to above, read off the answer rather than off the constant.
    poll_until("DescribeDomainChangeProgress(the landed change)", || async {
        progress_status(&emulator, domain, None).await["Status"].as_str() == Some(COMPLETED)
    })
    .await;
    let settled = progress_status(&emulator, domain, None).await;
    let started = settled["StartTime"].as_f64().unwrap_or_else(|| {
        panic!("case {case}: expected a StartTime, got {settled:?}");
    });
    let landed_at = settled["LastUpdatedTime"].as_f64().unwrap_or_else(|| {
        panic!("case {case}: expected a LastUpdatedTime, got {settled:?}");
    });
    for (pace_case, pace) in CLIENT_POLL_PACES {
        assert!(
            landed_at - started > pace.as_secs_f64(),
            "case {case} / {pace_case}: expected the change's own window to outlast the \
             client's call gap, got {} s against {pace:?} in {settled:?}",
            landed_at - started
        );
    }
}
