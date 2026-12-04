// SPDX-License-Identifier: CC0-1.0

//! What the audit record of a completed `ScanSbom` says the scan reported,
//! end-to-end over HTTP.
//!
//! The rule under test: the recorded `finding_ids` are the advisory ids of the
//! vulnerability NODES the answered report carries, in the order that report
//! lists them — one entry per node, whatever node grouping the requested
//! `outputFormat` renders its report with. So a format that lists one node per
//! match records one id per match, and a format that collapses every match of
//! one advisory-and-package into a single node records that node once; the
//! record is read off the same grouping the response is.
//!
//! The rows span what the rule generalises over: how many advisories a document
//! matches, whether the advisory ids sort the same way round as the components
//! they were matched against, whether several components share one advisory,
//! whether one advisory id covers two package coordinates, and a document
//! nothing matched at all — each read back through all three modeled formats.
//!
//! The advisory catalog these rows are written against is
//! `src/state.rs::seed_vulnerability_db`; the row that needs an advisory the
//! catalog does not carry injects one into the same store the handler reads.

use super::scan_report_annotations::inject_advisory;
use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Value};
use service_com_amazonaws_inspectorscan_inspectorscan::state::ComAmazonawsInspectorscanInspectorscanState;
use std::sync::Arc;

/// The `outputFormat` values whose report lists one node per MATCH, with the
/// one that collapses the matches of an advisory-and-package into one node
/// beside them — `src/ops/types`' `OUTPUT_FORMAT_VALUES`, which is generated
/// from the model's `OutputFormat` enum.
const PER_MATCH_FORMATS: &[&str] = &["INSPECTOR", "CYCLONE_DX_1_5"];
const PER_ADVISORY_FORMAT: &str = "INSPECTOR_ALT";

/// An advisory id the seeded catalog does not carry, published here for TWO
/// npm packages, so one id covers two package coordinates.
const SHARED_ID: &str = "CVE-2024-98010";

/// One row: a document (plus any advisories to publish for it first), and the
/// id lists the two node groupings must report and record for it.
#[derive(Debug)]
struct Case {
    what: &'static str,
    /// Advisories to inject before the scan, as `(id, npm package name)`.
    inject: Vec<(&'static str, &'static str)>,
    sbom: Value,
    /// The ids a report listing one node per match carries, in order.
    per_match: Vec<&'static str>,
    /// The ids a report listing one node per matched advisory-and-package
    /// carries, in order.
    per_advisory: Vec<&'static str>,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            what: "one component matching one advisory",
            inject: Vec::new(),
            sbom: bom(vec![component(
                "ref-lodash",
                "lodash",
                "4.17.20",
                "pkg:npm/lodash@4.17.20",
            )]),
            per_match: vec!["CVE-2021-23337"],
            per_advisory: vec!["CVE-2021-23337"],
        },
        Case {
            what: "two components whose advisory ids sort the opposite way round \
                   from their positions",
            inject: Vec::new(),
            sbom: bom(vec![
                component("ref-urllib3", "urllib3", "1.26.4", "pkg:pypi/urllib3@1.26.4"),
                component("ref-pyyaml", "pyyaml", "5.3", "pkg:pypi/pyyaml@5.3"),
            ]),
            per_match: vec!["CVE-2021-33503", "CVE-2020-14343"],
            per_advisory: vec!["CVE-2020-14343", "CVE-2021-33503"],
        },
        Case {
            what: "two versions of one package, both inside one advisory's range",
            inject: Vec::new(),
            sbom: bom(vec![
                component("ref-lodash-a", "lodash", "4.17.20", "pkg:npm/lodash@4.17.20"),
                component("ref-lodash-b", "lodash", "4.17.19", "pkg:npm/lodash@4.17.19"),
            ]),
            per_match: vec!["CVE-2021-23337", "CVE-2021-23337"],
            per_advisory: vec!["CVE-2021-23337"],
        },
        Case {
            what: "one advisory id published for two different packages",
            inject: vec![(SHARED_ID, "left-pad"), (SHARED_ID, "right-pad")],
            sbom: bom(vec![
                component("ref-right", "right-pad", "1.0.0", "pkg:npm/right-pad@1.0.0"),
                component("ref-left", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0"),
            ]),
            // One node per package coordinate, so the id is listed twice in
            // both groupings — ordered by position for one, by the package the
            // node names for the other.
            per_match: vec![SHARED_ID, SHARED_ID],
            per_advisory: vec![SHARED_ID, SHARED_ID],
        },
        Case {
            what: "three advisories across three ecosystems, beside a clean component",
            inject: Vec::new(),
            sbom: bom(vec![
                component("ref-urllib3", "urllib3", "1.26.4", "pkg:pypi/urllib3@1.26.4"),
                component(
                    "ref-gin",
                    "gin",
                    "v1.7.0",
                    "pkg:golang/github.com/gin-gonic/gin@v1.7.0",
                ),
                component("ref-lodash", "lodash", "4.17.20", "pkg:npm/lodash@4.17.20"),
                component("ref-clean", "is-odd", "3.0.1", "pkg:npm/is-odd@3.0.1"),
            ]),
            per_match: vec!["CVE-2021-33503", "CVE-2020-28483", "CVE-2021-23337"],
            per_advisory: vec!["CVE-2020-28483", "CVE-2021-23337", "CVE-2021-33503"],
        },
        Case {
            what: "a component no advisory applies to",
            inject: Vec::new(),
            sbom: bom(vec![component(
                "ref-clean",
                "lodash",
                "4.17.21",
                "pkg:npm/lodash@4.17.21",
            )]),
            per_match: Vec::new(),
            per_advisory: Vec::new(),
        },
    ]
}

/// The advisory ids a report's `vulnerabilities` list carries, in report order.
fn reported_ids(report: &Value) -> Vec<String> {
    report["vulnerabilities"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|node| node["id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The ids the single recorded scan in this store says it reported.
fn recorded_ids(engine: &Arc<engine::InMemoryEngine>, case: &str) -> Vec<String> {
    let state = engine.state::<ComAmazonawsInspectorscanInspectorscanState>();
    let state = state.lock();
    let scans = state.scans();
    assert_eq!(
        scans.len(),
        1,
        "case {case:?}: one scan is recorded, got {scans:?}"
    );
    scans[0].finding_ids.clone()
}

/// One scan of `case` in `format`, as `(the ids the response listed, the ids the
/// record says were reported)`.
async fn scan_once(case: &Case, format: &str) -> (Vec<String>, Vec<String>) {
    let (engine, router) = emulator();
    for (id, package) in &case.inject {
        inject_advisory(&engine, id, "npm", package, "MEDIUM", vec![20]);
    }
    let request = json!({ "sbom": case.sbom, "outputFormat": format });
    let (status, response) = post_scan(&router, &request).await;
    assert_eq!(
        status, 200,
        "case {:?} in {format}: expected HTTP 200, got {status}: {response}",
        case.what
    );
    let label = format!("{} in {format}", case.what);
    (
        reported_ids(&response["sbom"]),
        recorded_ids(&engine, &label),
    )
}

#[tokio::test]
async fn the_record_lists_the_ids_a_per_match_report_listed_in_its_order() {
    for case in cases() {
        for format in PER_MATCH_FORMATS {
            let (reported, recorded) = scan_once(&case, format).await;
            let expected: Vec<String> =
                case.per_match.iter().map(|id| id.to_string()).collect();
            assert_eq!(
                reported, expected,
                "case {:?} in {format}: expected the report to list {expected:?}, got \
                 {reported:?}",
                case.what
            );
            assert_eq!(
                recorded, reported,
                "case {:?} in {format}: the record lists the ids the response listed, in its \
                 order; expected {reported:?}, got {recorded:?}",
                case.what
            );
        }
    }
}

#[tokio::test]
async fn the_record_lists_the_ids_the_per_advisory_report_listed_in_its_order() {
    for case in cases() {
        let (reported, recorded) = scan_once(&case, PER_ADVISORY_FORMAT).await;
        let expected: Vec<String> = case.per_advisory.iter().map(|id| id.to_string()).collect();
        assert_eq!(
            reported, expected,
            "case {:?} in {PER_ADVISORY_FORMAT}: expected the report to list {expected:?}, got \
             {reported:?}",
            case.what
        );
        assert_eq!(
            recorded, reported,
            "case {:?} in {PER_ADVISORY_FORMAT}: the record lists the ids the response listed, \
             in its order; expected {reported:?}, got {recorded:?}",
            case.what
        );
    }
}

#[tokio::test]
async fn a_repeat_of_a_scan_records_the_list_the_repeat_answered() {
    for case in cases() {
        for format in ["INSPECTOR", "CYCLONE_DX_1_5", PER_ADVISORY_FORMAT] {
            let (engine, router) = emulator();
            for (id, package) in &case.inject {
                inject_advisory(&engine, id, "npm", package, "MEDIUM", vec![20]);
            }
            let request = json!({ "sbom": case.sbom, "outputFormat": format });
            let (status, first) = post_scan(&router, &request).await;
            assert_eq!(
                status, 200,
                "case {:?} in {format}: expected HTTP 200, got {status}: {first}",
                case.what
            );
            let (status, second) = post_scan(&router, &request).await;
            assert_eq!(
                status, 200,
                "case {:?} in {format}: expected HTTP 200, got {status}: {second}",
                case.what
            );
            let label = format!("{} repeated in {format}", case.what);
            let recorded = recorded_ids(&engine, &label);
            let reported = reported_ids(&second["sbom"]);
            assert_eq!(
                recorded, reported,
                "case {label:?}: the record of an @idempotent repeat lists what the repeat \
                 answered; expected {reported:?}, got {recorded:?}"
            );
        }
    }
}
