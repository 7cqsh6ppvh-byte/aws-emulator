// SPDX-License-Identifier: CC0-1.0

//! The LAYOUT of the identifier a write mints for an anomaly detection model, on both wire
//! surfaces that report one.
//!
//! One rule, asserted over a table whose rows differ along which write mints the identifier and
//! along what the model it names watches: a server-minted identifier of this service is a
//! version-4 UUID, reported in the canonical hyphenated `8-4-4-4-12` lowercase-hexadecimal text
//! ("The unique identifier of the anomaly detector that you created or updated.",
//! `PutAnomalyDetectorOutput$AnomalyDetectorId`; "The unique identifier of the anomaly
//! detector.", `AnomalyDetector$AnomalyDetectorId`, length 1..128, pattern
//! `^[A-Za-z0-9_./:%()+-]+$` — `smithy_query(query="shape",
//! shape="com.amazonaws.cloudwatch#AnomalyDetectorId")`, which the hyphenated text sits inside).
//!
//! What this suite asserts and no sibling does is the uuid's INTERNAL layout — the version nibble
//! and the variant bits a uuid built from random bytes carries — and that the two wire surfaces
//! (`$.AnomalyDetectorId` on the write, `$.AnomalyDetectors[*].AnomalyDetectorId` on the read)
//! report the SAME layout, since both serialize the one stored value. The class, the identity
//! properties and the "nothing of the request in it" half are the sibling suites'
//! (`anomaly_detector_id_form`, `anomaly_detector_id_is_minted`,
//! `anomaly_detector_id_shape_class`), read here through their one reader of the form.

use serde_json::{json, Value};

use crate::anomaly_detector_id_form::{
    assert_minted_detector_id, described_ids, metric_math, put_detector, single_metric,
};
use crate::harness::{build_router, call, now_secs, ok};

/// The hyphen-separated group of a uuid's canonical text whose first character is the version:
/// the third.
const VERSION_GROUP: usize = 2;

/// The group whose first character carries the variant bits.
const VARIANT_GROUP: usize = 3;

/// The version nibble of a uuid minted from random bytes: the first character of the third group.
const RANDOM_VERSION: char = '4';

/// The variant nibbles such a uuid carries in the first character of its fourth group — the two
/// most significant bits of that nibble set to `10`.
const RANDOM_VARIANT: [char; 4] = ['8', '9', 'a', 'b'];

/// Fail `case` unless `id` is a version-4 uuid in canonical text: the hyphenated groups, the
/// version nibble and the variant bits.
///
/// The canonical layout and the identity half are read through the sibling suite's one reader
/// ([`assert_minted_detector_id`]), so what this adds is the version and the variant and nothing
/// the sibling already says.
fn assert_version_4_uuid(id: &str, case: &str, from_secs: f64, to_secs: f64) {
    assert_minted_detector_id(id, case, from_secs, to_secs);
    let groups: Vec<&str> = id.split('-').collect();
    let version = groups.get(VERSION_GROUP).and_then(|group| group.chars().next());
    assert_eq!(
        version,
        Some(RANDOM_VERSION),
        "case {case:?}: expected version {RANDOM_VERSION} for a uuid minted from random bytes, \
         got {version:?} in {id:?}"
    );
    let variant = groups.get(VARIANT_GROUP).and_then(|group| group.chars().next());
    assert!(
        variant.is_some_and(|nibble| RANDOM_VARIANT.contains(&nibble)),
        "case {case:?}: expected one of the variant nibbles {RANDOM_VARIANT:?}, got {variant:?} \
         in {id:?}"
    );
}

/// The writes that mint a model's identifier through `PutAnomalyDetector`, differing along the
/// spelling that names the model and along what it watches.
fn rows() -> Vec<(&'static str, Value)> {
    vec![
        (
            "the single-metric structure with dimensions",
            {
                let mut request = single_metric(
                    "UuidLayoutLatency",
                    Some(json!([{"Name": "Service", "Value": "checkout"}])),
                    "Average",
                );
                request["Configuration"] = json!({"MetricTimezone": "UTC"});
                request
            },
        ),
        (
            "the single-metric structure with an extended statistic",
            single_metric("UuidLayoutQueued", None, "TM(10%:90%)"),
        ),
        (
            "the deprecated flat metric members",
            json!({
                "Namespace": "MyApp/DetectorIdUuidLayout",
                "MetricName": "UuidLayoutErrors",
                "Stat": "Sum",
            }),
        ),
        (
            "the metric-math structure",
            metric_math("UuidLayoutThroughput"),
        ),
    ]
}

#[tokio::test]
async fn both_wire_surfaces_report_a_version_4_uuid_for_every_write_that_mints_one() {
    for (case, request) in rows() {
        let router = build_router();
        let (id, from_secs, to_secs) = put_detector(&router, &request, case).await;
        assert_version_4_uuid(&id, case, from_secs, to_secs);

        // The read's surface is the same stored value, so it carries the same layout.
        let described = described_ids(&router).await;
        assert_eq!(
            described,
            vec![id.clone()],
            "case {case:?}: a read reports the identifier the write minted, got {described:?}"
        );
        for listed in &described {
            assert_version_4_uuid(listed, case, from_secs, to_secs);
        }

        // A model created again after a delete carries a DIFFERENT uuid of the same layout: the
        // identifier is minted per creation rather than rendered from what the model watches.
        let (status, body) = call(
            &router,
            "DeleteAnomalyDetector",
            &json!({"AnomalyDetectorId": id.clone()}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the model is deleted by the identifier the write minted, got {body}"
        );
        let (again, from_secs, to_secs) = put_detector(&router, &request, case).await;
        assert_version_4_uuid(&again, case, from_secs, to_secs);
        assert_ne!(
            again, id,
            "case {case:?}: a model created again after a delete carries a new identifier"
        );
    }
}

#[tokio::test]
async fn the_model_an_alarm_band_creates_carries_a_version_4_uuid() {
    // The other write that mints a model's identifier: an alarm whose threshold is drawn from a
    // band ("In an alarm based on an anomaly detection model, this is the ID of the
    // ANOMALY_DETECTION_BAND function used as the threshold for the alarm",
    // `PutMetricAlarmInput$ThresholdMetricId`). Rows differ along the band's width and along the
    // statistic of the series it is drawn from.
    let bands: Vec<(&str, &str, &str, &str)> = vec![
        ("a band of an explicit width", "BandLatency", "Average", "ANOMALY_DETECTION_BAND(m1, 2)"),
        ("a band of the default width", "BandErrors", "Sum", "ANOMALY_DETECTION_BAND(m1)"),
    ];

    for (case, metric, stat, expression) in bands {
        let router = build_router();
        let before = now_secs();
        ok(
            &router,
            "PutMetricAlarm",
            &json!({
                "AlarmName": "uuid-layout-band-owner",
                "Metrics": [
                    {
                        "Id": "m1",
                        "ReturnData": true,
                        "MetricStat": {
                            "Metric": {
                                "Namespace": "MyApp/DetectorIdUuidLayout",
                                "MetricName": metric,
                            },
                            "Period": 60,
                            "Stat": stat,
                        },
                    },
                    {"Id": "ad1", "Expression": expression, "ReturnData": true},
                ],
                "ThresholdMetricId": "ad1",
                "ComparisonOperator": "LessThanLowerOrGreaterThanUpperThreshold",
                "EvaluationPeriods": 1,
                "TreatMissingData": "missing",
                "ActionsEnabled": false,
            }),
        )
        .await;
        let after = now_secs();

        let described = described_ids(&router).await;
        assert_eq!(
            described.len(),
            1,
            "case {case:?}: the alarm write creates the model its band is drawn from, got \
             {described:?}"
        );
        assert_version_4_uuid(&described[0], case, before - 1.0, after + 1.0);
    }
}
