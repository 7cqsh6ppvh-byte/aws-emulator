// SPDX-License-Identifier: CC0-1.0

//! The INSTANTS and the member tree the deprecated `DataSources` view of a detector
//! reports, end to end over the wire.
//!
//! RULE: every node of that view is a projection of the feature switch that governs
//! it, so each node reports that switch's status AND the instant it last changed, and
//! both readings come from the one stored switch — the `Features` view of the same
//! detector reports the same pair for the same feature. The RDS Protection switch has
//! a node of its own in the view (`database.rds.databaseEvents`), which is the
//! data-source name of that feature.
//!
//! Neither the per-node `updatedAt` nor the `database` branch is in the shipped model
//! slice; this service's own `smithy-model/` copy declares both, because the recorded
//! GuardDuty response for this read carries both. A node's instant is rendered the way
//! this service renders `CreatedAt`/`UpdatedAt` — ISO-8601 text — while the `Features`
//! view models the same instant as a `Timestamp`, so the two readings are compared
//! through the one rendering ([`iso8601`]).
//!
//! The rows differ along what the rule generalises over: which switches the create
//! left on, whether they were written through `Features` or through the deprecated
//! `DataSources` input, and whether the detector itself was enabled — none of which
//! changes the member tree or the derivation.

use serde_json::{json, Value};
use service_com_amazonaws_guardduty_guarddutyapiservice::state::iso8601;

use super::detector_lifecycle::{call, create_detector, new_router, Router};

/// Every node of the deprecated view, as the path of `jsonName`s it is reached by,
/// paired with the `DetectorFeature` that governs it.
///
/// The node paths are the `jsonName`s of `DataSourceConfigurationsResult` and its
/// nested result shapes; the feature names are `DetectorFeatureResult` values
/// (`smithy_query(query="shape",shape="DataSourceConfigurationsResult,DetectorFeatureResult")`).
/// The last row is the RDS Protection branch this service's model copy declares.
const GOVERNED_NODES: [(&[&str], &str); 7] = [
    (&["cloudTrail"], "CLOUD_TRAIL"),
    (&["dnsLogs"], "DNS_LOGS"),
    (&["flowLogs"], "FLOW_LOGS"),
    (&["s3Logs"], "S3_DATA_EVENTS"),
    (&["kubernetes", "auditLogs"], "EKS_AUDIT_LOGS"),
    (
        &[
            "malwareProtection",
            "scanEc2InstanceWithFindings",
            "ebsVolumes",
        ],
        "EBS_MALWARE_PROTECTION",
    ),
    (
        &["database", "rds", "databaseEvents"],
        "RDS_LOGIN_EVENTS",
    ),
];

/// Walk a `dataSources` node path.
fn node<'a>(body: &'a Value, path: &[&str]) -> &'a Value {
    let mut cursor = &body["dataSources"];
    for segment in path {
        cursor = &cursor[*segment];
    }
    cursor
}

/// The `features` entry for `name`.
fn feature<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["features"]
        .as_array()
        .and_then(|features| {
            features
                .iter()
                .find(|entry| entry["name"].as_str() == Some(name))
        })
        .unwrap_or_else(|| panic!("feature {name} is not reported at all: got {body:?}"))
}

/// The instant a `features` entry reports, rendered the way a data-source node reports
/// it: the `Features` view models it as a `Timestamp`, so the wire carries epoch
/// seconds.
fn feature_instant_as_text(entry: &Value, case: &str) -> String {
    let seconds = entry["updatedAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("{case}: expected a feature updatedAt, got {entry:?}"));
    assert!(
        seconds > 0.0,
        "{case}: expected a positive epoch instant, got {seconds}"
    );
    iso8601((seconds * 1000.0).round() as i64)
}

/// Create a detector from `body` and read it back.
async fn created_then_read(router: &Router, body: Value) -> Value {
    let (status, created) = create_detector(router, body.clone()).await;
    assert_eq!(
        status, 200,
        "create {body}: expected 200, got {status} {created:?}"
    );
    let id = created["detectorId"]
        .as_str()
        .unwrap_or_else(|| panic!("create {body}: expected a detectorId, got {created:?}"))
        .to_string();
    let (status, got) = call(router, "GET", &format!("/detector/{id}"), None).await;
    assert_eq!(
        status, 200,
        "get-detector {id}: expected 200, got {status} {got:?}"
    );
    got
}

#[tokio::test]
async fn every_data_source_node_reports_the_governing_switch_and_when_it_last_changed() {
    // (case, the create body): which switches the create leaves on, and how it says so.
    let rows: [(&str, Value); 5] = [
        ("a bare create", json!({"enable": true})),
        ("a disabled detector", json!({"enable": false})),
        (
            "a feature switched off through Features",
            json!({"enable": true, "features": [{"name": "RDS_LOGIN_EVENTS", "status": "DISABLED"}]}),
        ),
        (
            "two features switched off through Features",
            json!({"enable": true, "features": [
                {"name": "S3_DATA_EVENTS", "status": "DISABLED"},
                {"name": "EBS_MALWARE_PROTECTION", "status": "DISABLED"},
            ]}),
        ),
        (
            "a switch written through the deprecated DataSources input",
            json!({"enable": true, "dataSources": {"kubernetes": {"auditLogs": {"enable": false}}}}),
        ),
    ];

    for (case, body) in rows {
        let router = new_router();
        let got = created_then_read(&router, body).await;
        for (path, feature_name) in GOVERNED_NODES {
            let case = format!("{case}: dataSources.{} / {feature_name}", path.join("."));
            let node = node(&got, path);
            let entry = feature(&got, feature_name);
            assert_eq!(
                node["status"], entry["status"],
                "{case}: the two views of one switch must report the same status, got \
                 {node:?} and {entry:?}"
            );
            assert!(
                matches!(node["status"].as_str(), Some("ENABLED" | "DISABLED")),
                "{case}: a node reports a DataSourceStatus, got {node:?}"
            );
            assert_eq!(
                node["updatedAt"].as_str(),
                Some(feature_instant_as_text(entry, &case).as_str()),
                "{case}: the node must report the instant the governing switch last \
                 changed, got {node:?} and {entry:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_node_instant_moves_only_when_its_own_switch_changes() {
    // The rows walk one switch at a time, so a write to one switch must leave every
    // other node's instant where it was.
    let switchable: [(&[&str], &str); 4] = [
        (&["s3Logs"], "S3_DATA_EVENTS"),
        (&["kubernetes", "auditLogs"], "EKS_AUDIT_LOGS"),
        (
            &[
                "malwareProtection",
                "scanEc2InstanceWithFindings",
                "ebsVolumes",
            ],
            "EBS_MALWARE_PROTECTION",
        ),
        (
            &["database", "rds", "databaseEvents"],
            "RDS_LOGIN_EVENTS",
        ),
    ];

    for (path, feature_name) in switchable {
        let case = format!("dataSources.{} / {feature_name}", path.join("."));
        let router = new_router();
        let (status, created) = create_detector(&router, json!({"enable": true})).await;
        assert_eq!(status, 200, "{case}: create got {status} {created:?}");
        let id = created["detectorId"].as_str().unwrap_or_default().to_string();

        let before = {
            let (status, got) = call(&router, "GET", &format!("/detector/{id}"), None).await;
            assert_eq!(status, 200, "{case}: read got {status} {got:?}");
            got
        };
        let (status, updated) = call(
            &router,
            "POST",
            &format!("/detector/{id}"),
            Some(json!({"features": [{"name": feature_name, "status": "DISABLED"}]})),
        )
        .await;
        assert_eq!(status, 200, "{case}: update got {status} {updated:?}");
        let after = {
            let (status, got) = call(&router, "GET", &format!("/detector/{id}"), None).await;
            assert_eq!(status, 200, "{case}: re-read got {status} {got:?}");
            got
        };

        let moved = node(&after, path)["updatedAt"].as_str().unwrap_or_default();
        let was = node(&before, path)["updatedAt"].as_str().unwrap_or_default();
        assert!(
            moved > was,
            "{case}: switching this source off must move its own node's instant: was \
             {was:?}, got {moved:?}"
        );
        for (other, other_feature) in GOVERNED_NODES {
            if other == path {
                continue;
            }
            assert_eq!(
                node(&after, other)["updatedAt"],
                node(&before, other)["updatedAt"],
                "{case}: the {other_feature} node's instant must not move with another \
                 switch, got {:?}",
                node(&after, other)
            );
        }
    }
}
