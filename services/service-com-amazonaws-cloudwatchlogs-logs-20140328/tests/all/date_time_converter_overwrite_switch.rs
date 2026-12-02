// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for what a `dateTimeConverter` processor's `overwriteIfExists` switch
//! does to the TRANSFORMED version of an ingested log event.
//!
//! RULE: the switch decides whether the conversion writes over a target key the event
//! already holds — the documented default `false` leaves the value that is there, `true`
//! replaces it — and a target key the event does not hold is written either way, because
//! there is nothing to overwrite. It is the same switch, under the same name and the same
//! default, that the entries of `addKeys`, `moveKeys`, `copyValue` and `renameKeys` carry.
//!
//! What a transformer produces is observed the way a client observes it: a metric filter put
//! with `applyOnTransformedLogs` is applied to "the transformed version of the log events
//! instead of the original ingested log events", so a filter whose pattern selects the value
//! that WAS at the target key publishes exactly where the conversion left it alone, and a
//! filter whose pattern selects the converted value publishes exactly where it wrote. Every
//! write goes over the wire and the datapoints are read from the CloudWatch emulator's own
//! metric store on the shared engine.
//!
//! The table spans what the rule generalises over: the switch omitted / `false` / `true`,
//! against a target key the event holds and one it does not.

use serde_json::{json, Value};

use crate::harness::{base_ms, group_with_stream, Logs};
use crate::metric_filter_extraction::published;

/// The metric name every row publishes under; the namespace tells the two filters of one row
/// apart.
const METRIC: &str = "Converted";

/// The datetime format every row's converter writes its target in, so the converted value is
/// one a filter pattern can name: the year of the source date.
const TARGET_FORMAT: &str = "yyyy";

/// The source field every row's converter reads, and the pattern it is read under.
const SOURCE: &str = "when";
const MATCH_PATTERN: &str = "yyyy-MM-dd";

/// The value `TARGET_FORMAT` renders every row's source date (`2024-03-05`, in the messages
/// below) as.
const CONVERTED: &str = "2024";

/// The value a row's target key already holds, where it holds one — a number, so it is told
/// apart from the converted string by the value alone.
const OCCUPIED: i64 = 7;

/// One row of the table.
struct Row {
    /// What this row varies, named in every assertion.
    case: &'static str,
    /// The log group the row ingests into.
    group: &'static str,
    /// What the row's converter states for `overwriteIfExists`, or `None` where it states
    /// nothing and the service's default stands.
    overwrite: Option<bool>,
    /// The target key the conversion writes to.
    target: &'static str,
    /// The message ingested, as one log event.
    message: &'static str,
    /// Whether the transformed event still carries the value the target key held.
    keeps_occupant: bool,
    /// Whether the transformed event carries the converted value at the target key.
    writes_converted: bool,
}

/// The rows: the switch at each of its three forms against an occupied target key, and the
/// two forms that differ against a target key the event does not hold.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the switch omitted, the target key occupied",
            group: "/overwrite/omitted-occupied",
            overwrite: None,
            target: "slot",
            message: r#"{"when":"2024-03-05","slot":7}"#,
            keeps_occupant: true,
            writes_converted: false,
        },
        Row {
            case: "the switch false, the target key occupied",
            group: "/overwrite/false-occupied",
            overwrite: Some(false),
            target: "slot",
            message: r#"{"when":"2024-03-05","slot":7}"#,
            keeps_occupant: true,
            writes_converted: false,
        },
        Row {
            case: "the switch true, the target key occupied",
            group: "/overwrite/true-occupied",
            overwrite: Some(true),
            target: "slot",
            message: r#"{"when":"2024-03-05","slot":7}"#,
            keeps_occupant: false,
            writes_converted: true,
        },
        Row {
            case: "the switch omitted, the target key absent",
            group: "/overwrite/omitted-absent",
            overwrite: None,
            target: "stamped",
            message: r#"{"when":"2024-03-05"}"#,
            keeps_occupant: false,
            writes_converted: true,
        },
        Row {
            case: "the switch true, the target key absent",
            group: "/overwrite/true-absent",
            overwrite: Some(true),
            target: "stamped",
            message: r#"{"when":"2024-03-05"}"#,
            keeps_occupant: false,
            writes_converted: true,
        },
    ]
}

impl Row {
    /// The pipeline the row's log group carries: a parser, then the converter under test.
    fn transformer(&self) -> Value {
        let mut converter = json!({
            "source": SOURCE,
            "target": self.target,
            "matchPatterns": [MATCH_PATTERN],
            "targetFormat": TARGET_FORMAT,
        });
        if let Some(overwrite) = self.overwrite {
            converter["overwriteIfExists"] = json!(overwrite);
        }
        json!([{"parseJSON": {}}, {"dateTimeConverter": converter}])
    }
}

/// A metric filter on `group` that publishes `1` under `namespace` for every TRANSFORMED
/// event its pattern selects.
fn filter_body(group: &str, name: &str, pattern: &str, namespace: &str) -> Value {
    json!({
        "logGroupName": group,
        "filterName": name,
        "filterPattern": pattern,
        "applyOnTransformedLogs": true,
        "metricTransformations": [{
            "metricName": METRIC,
            "metricNamespace": namespace,
            "metricValue": "1",
        }],
    })
}

/// Whether anything was published under `namespace`.
fn published_anything(logs: &Logs, namespace: &str) -> bool {
    !published(logs, namespace, METRIC).is_empty()
}

/// The switch decides whether the conversion overwrites a target key that already holds a
/// value, and a key the event does not hold is written whatever the switch says.
#[tokio::test]
async fn the_overwrite_switch_decides_whether_the_conversion_replaces_the_target() {
    let logs = Logs::new();
    let at = base_ms();

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let occupant_namespace = format!("OverwriteSwitch{index}Occupant");
        let converted_namespace = format!("OverwriteSwitch{index}Converted");
        group_with_stream(&logs, row.group, "events", None).await;
        logs.ok(
            "PutTransformer",
            &json!({"logGroupIdentifier": row.group, "transformerConfig": row.transformer()}),
        )
        .await;
        logs.ok(
            "PutMetricFilter",
            &filter_body(
                row.group,
                "occupant",
                &format!("{{ $.{} = {OCCUPIED} }}", row.target),
                &occupant_namespace,
            ),
        )
        .await;
        logs.ok(
            "PutMetricFilter",
            &filter_body(
                row.group,
                "converted",
                &format!("{{ $.{} = \"{CONVERTED}\" }}", row.target),
                &converted_namespace,
            ),
        )
        .await;
        logs.ok(
            "PutLogEvents",
            &json!({
                "logGroupName": row.group,
                "logStreamName": "events",
                "logEvents": [{"timestamp": at, "message": row.message}],
            }),
        )
        .await;

        assert_eq!(
            published_anything(&logs, &occupant_namespace),
            row.keeps_occupant,
            "case {case}: expected the value at {} to be kept: {}, got the opposite",
            row.target,
            row.keeps_occupant
        );
        assert_eq!(
            published_anything(&logs, &converted_namespace),
            row.writes_converted,
            "case {case}: expected the converted value at {} to be written: {}, got the \
             opposite",
            row.target,
            row.writes_converted
        );

        // The transformation is a second READING of the event: whatever the switch did, the
        // group stored the message the batch carried.
        let read = logs
            .ok(
                "GetLogEvents",
                &json!({"logGroupName": row.group, "logStreamName": "events"}),
            )
            .await;
        let stored: Vec<&str> = read["events"]
            .as_array()
            .map(|events| {
                events
                    .iter()
                    .filter_map(|event| event["message"].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            stored,
            vec![row.message],
            "case {case}: the stored event is the ingested one, got {stored:?}"
        );
    }
}
