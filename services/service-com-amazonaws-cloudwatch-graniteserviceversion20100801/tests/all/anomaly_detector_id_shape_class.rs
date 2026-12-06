// SPDX-License-Identifier: CC0-1.0

//! The class the MODEL fixes for the identifier a write mints for an anomaly detection model,
//! and the identity properties a client depends on, over MANY mints of one run rather than one
//! table of definitions.
//!
//! What the model fixes is all it fixes: `AnomalyDetectorId` is a string of length 1..128 with
//! pattern `^[A-Za-z0-9_./:%()+-]+$` (`smithy_query(query="shape",
//! shape="com.amazonaws.cloudwatch#AnomalyDetectorId")`), documented "The unique identifier of
//! the anomaly detector that you created or updated."
//! (`PutAnomalyDetectorOutput$AnomalyDetectorId`) and "The unique identifier of the anomaly
//! detector." (`AnomalyDetector$AnomalyDetectorId`) — it states nothing about the value's
//! internal structure, so the only requirements a suite may assert of it are that class and the
//! identity properties: one rule, asserted over a SWEEP of definitions differing along the
//! metric's namespace and name, the statistic and the number of dimensions.
//!
//! * every identifier of the sweep is inside the modelled class and is the one form this
//!   emulator mints (read through [`assert_minted_detector_id`], the one reader of that form, so
//!   this suite adds no second claim about it);
//! * no two models of a store share an identifier;
//! * what the WRITE reported is what the READ reports, byte for byte, and reads are stable —
//!   the two wire surfaces (`$.AnomalyDetectorId` and
//!   `$.AnomalyDetectors[*].AnomalyDetectorId`) are two serializer paths over the one stored
//!   value;
//! * each identifier names its own model wherever an operation takes one: the
//!   `AnomalyDetectorIds` filter resolves it to that model, and a delete by it removes that
//!   model only.
//!
//! The per-write table over the spellings a model can be named with, and the "nothing of the
//! request in it" half, are the sibling suites' (`anomaly_detector_id_form`,
//! `anomaly_detector_id_is_minted`); what is asserted here, and nowhere else, is that those
//! properties hold across many mints of one process rather than the handful a table makes.

use crate::anomaly_detector_id_form::{
    assert_minted_detector_id, described_by_ids, described_ids, put_detector, single_metric_in,
};
use crate::harness::{build_router, call, now_secs};
use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

/// How many models one store of this suite holds — enough mints that a form or uniqueness
/// property holding only for some opaque bytes shows up, and small enough to stay well inside
/// the store's own bound on models (`crate::state::MAX_ANOMALY_DETECTORS`).
const DRAWS: usize = 48;

/// The statistics the sweep cycles through: a plain statistic, a percentile and an extended
/// statistic, every one inside `AnomalyDetectorMetricStat`'s modelled pattern
/// (`smithy_query(query="shape", shape="com.amazonaws.cloudwatch#AnomalyDetectorMetricStat")`).
const STATS: [&str; 3] = ["Average", "p99", "TM(10%:90%)"];

/// One definition of the sweep: the `draw`-th write, differing from its neighbours along the
/// namespace, the metric name, the statistic and the number of dimensions.
fn definition(draw: usize) -> (String, serde_json::Value) {
    let namespace = format!("MyApp/DetectorIdSweep{}", draw % 4);
    let metric = format!("SweptMetric{draw}");
    let stat = STATS[draw % STATS.len()];
    // Zero, one and two dimensions, so the identity a write is keyed by differs in shape and not
    // only in text; the names and values are inside `Dimension$Name` and `$Value`.
    let dimensions: Vec<serde_json::Value> = (0..draw % 3)
        .map(|index| json!({"Name": format!("Shard{index}"), "Value": format!("shard-{draw}")}))
        .collect();
    let dimensions = (!dimensions.is_empty()).then(|| json!(dimensions));
    (
        format!("draw {draw}: {namespace}/{metric} {stat} over {} dimensions", draw % 3),
        single_metric_in(&namespace, &metric, dimensions, stat),
    )
}

/// Write every definition of the sweep into one store, returning each case's name beside the
/// identifier its write minted, and the span the writes happened in — failing the case where a
/// write leaves the modelled class or repeats an identifier another model of the store already
/// carries.
async fn swept_store(router: &MultiServiceRouter) -> (Vec<(String, String)>, f64, f64) {
    let before = now_secs();
    let mut minted: Vec<(String, String)> = Vec::new();
    for draw in 0..DRAWS {
        let (case, request) = definition(draw);
        let (id, from_secs, to_secs) = put_detector(router, &request, &case).await;
        assert_minted_detector_id(&id, &case, from_secs, to_secs);
        assert!(
            !minted.iter().any(|(_, already)| already == &id),
            "case {case:?}: every model carries an identifier of its own, got the repeated \
             {id:?} among the {} already minted",
            minted.len()
        );
        minted.push((case, id));
    }
    // A second of room either side of the sweep, as the sibling suites take, so an identifier
    // that rounded the instant of its write to the nearest second is still caught.
    (minted, before - 1.0, now_secs() + 1.0)
}

#[tokio::test]
async fn every_mint_of_a_run_is_reported_back_unchanged() {
    let router = build_router();
    let (minted, from_secs, to_secs) = swept_store(&router).await;

    let mut expected: Vec<String> = minted.iter().map(|(_, id)| id.clone()).collect();
    expected.sort();
    let described = described_ids(&router).await;
    for id in &described {
        // The read's own surface carries the same class the write's did: a model is not reported
        // under a value some other rendering produced.
        assert_minted_detector_id(id, "a listed model", from_secs, to_secs);
    }
    assert_eq!(
        described, expected,
        "a read reports the identifier each write minted, unchanged, got {described:?}"
    );
    assert_eq!(
        described_ids(&router).await,
        expected,
        "an identifier is stable across reads: a second read reports the same bytes"
    );
}

#[tokio::test]
async fn every_mint_of_a_run_names_its_own_model() {
    let router = build_router();
    let (mut minted, _, _) = swept_store(&router).await;

    // The identifier filter resolves each minted value to the model it names and to no other,
    // whatever else the store holds.
    for (case, id) in &minted {
        let found = described_by_ids(&router, std::slice::from_ref(id)).await;
        assert_eq!(
            found,
            vec![id.clone()],
            "case {case:?}: the identifier the write minted names that model, got {found:?}"
        );
    }

    // And a delete by one identifier removes that model only: every identifier still in the
    // store names its own model afterwards, and the deleted one names nothing.
    while let Some((case, removed)) = minted.pop() {
        let (status, body) = call(
            &router,
            "DeleteAnomalyDetector",
            &json!({"AnomalyDetectorId": removed.clone()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a model is deleted by the identifier its write minted, got {body}"
        );
        let found = described_by_ids(&router, std::slice::from_ref(&removed)).await;
        assert!(
            found.is_empty(),
            "case {case:?}: the identifier of a deleted model names nothing, got {found:?}"
        );
        let mut expected: Vec<String> = minted.iter().map(|(_, id)| id.clone()).collect();
        expected.sort();
        let described = described_ids(&router).await;
        assert_eq!(
            described, expected,
            "case {case:?}: a delete by identifier removes that model only, got {described:?} \
             after removing {removed:?}"
        );
    }
}
