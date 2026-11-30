// SPDX-License-Identifier: CC0-1.0

//! How every `ScanSbom` report form rates ONE stored advisory severity.
//!
//! The rule under test: a stored severity is classified once — which spellings
//! name one of the four rated severities is decided by a single table, so the
//! CycloneDX `ratings[].severity`, the Inspector-native
//! `vulnerabilities[].severity`, the `INSPECTOR_ALT`
//! `vendorAdvisories[].severity` and the per-bucket `vulnerability_count`
//! totals rate one advisory alike, each form differing only in what it calls a
//! rating that is none of those four (`other` for the Inspector bucket; the
//! `info`/`none`/`unknown` values the CycloneDX 1.5 schema enumerates).
//!
//! Every row injects its own advisory into the same store the handler reads,
//! because the seeded catalog (`src/state.rs::seed_vulnerability_db`) carries
//! only two of these spellings.

use super::scan_report_annotations::inject_advisory;
use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Value};

/// The package the injected advisory applies to, and the component every scan
/// below submits.
const PACKAGE: &str = "under-test-package";

/// A weakness that is NOT the malicious-package classification, so no row
/// changes the malicious total.
const WEAKNESS: u32 = 79;

/// One row: a stored severity spelling, the spelling the Inspector forms report
/// it as (which is also its summary bucket), and the spelling the CycloneDX form
/// rates it at.
///
/// The four rated severities are the ones both forms share; the remaining
/// CycloneDX values (`info`, `none`, `unknown`) are the ones the CycloneDX 1.5
/// schema enumerates for `vulnerabilities[].ratings[].severity`.
#[derive(Debug)]
struct SeverityCase {
    what: &'static str,
    stored: &'static str,
    inspector: &'static str,
    cyclonedx: &'static str,
}

/// Spellings spanning the classification: each named severity, in the case the
/// store keeps and in other cases, then every spelling that is none of them.
fn severity_cases() -> Vec<SeverityCase> {
    vec![
        SeverityCase {
            what: "the highest named severity, as the store spells it",
            stored: "CRITICAL",
            inspector: "critical",
            cyclonedx: "critical",
        },
        SeverityCase {
            what: "a named severity already in the reported case",
            stored: "high",
            inspector: "high",
            cyclonedx: "high",
        },
        SeverityCase {
            what: "a named severity in mixed case",
            stored: "MeDiUm",
            inspector: "medium",
            cyclonedx: "medium",
        },
        SeverityCase {
            what: "the lowest named severity",
            stored: "LOW",
            inspector: "low",
            cyclonedx: "low",
        },
        SeverityCase {
            what: "an informational rating",
            stored: "INFORMATIONAL",
            inspector: "other",
            cyclonedx: "info",
        },
        SeverityCase {
            what: "the schema's own informational spelling",
            stored: "Info",
            inspector: "other",
            cyclonedx: "info",
        },
        SeverityCase {
            what: "an advisory rated at no severity",
            stored: "NONE",
            inspector: "other",
            cyclonedx: "none",
        },
        SeverityCase {
            what: "a spelling the classification does not carry",
            stored: "UNTRIAGED",
            inspector: "other",
            cyclonedx: "unknown",
        },
        SeverityCase {
            what: "an unrated advisory",
            stored: "",
            inspector: "other",
            cyclonedx: "unknown",
        },
    ]
}

/// The document every row scans: one component the injected advisory applies to.
fn document() -> Value {
    bom(vec![component(
        "ref-under-test",
        PACKAGE,
        "1.0.0",
        &format!("pkg:npm/{PACKAGE}@1.0.0"),
    )])
}

/// Every `ratings[]` entry of the report's single CycloneDX vulnerability node,
/// paired with the scoring vendor that produced it.
fn ratings(report: &Value) -> Vec<(String, Value)> {
    report["vulnerabilities"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .flat_map(|node| {
            node["ratings"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(|rating| {
                    (
                        rating["source"]["name"].as_str().unwrap_or_default().to_string(),
                        rating.clone(),
                    )
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[tokio::test]
async fn one_stored_severity_is_rated_the_same_by_every_report_form() {
    for case in severity_cases() {
        let (engine, router) = emulator();
        inject_advisory(
            &engine,
            "CVE-2024-99999",
            "npm",
            PACKAGE,
            case.stored,
            vec![WEAKNESS],
        );
        let sbom = document();

        // The Inspector-native form: the node's own severity and the summary
        // bucket the finding is counted under.
        let (status, response) =
            post_scan(&router, &json!({ "sbom": &sbom, "outputFormat": "INSPECTOR" })).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200, got {status}: {response}",
            case.what
        );
        let report = &response["sbom"];
        let node = &report["vulnerabilities"][0];
        assert_eq!(
            node["severity"].as_str(),
            Some(case.inspector),
            "case {:?}: expected the INSPECTOR node rated {}, got {node}",
            case.what,
            case.inspector
        );
        let counts = &report["vulnerability_count"];
        assert_eq!(
            counts[case.inspector].as_u64(),
            Some(1),
            "case {:?}: expected the finding in the {} bucket, got {counts}",
            case.what,
            case.inspector
        );
        let total: u64 = counts
            .as_object()
            .map(|buckets| buckets.values().filter_map(Value::as_u64).sum())
            .unwrap_or_default();
        assert_eq!(
            total, 1,
            "case {:?}: the finding is counted once over all buckets, got {counts}",
            case.what
        );

        // The alternative Inspector form: the node spelling again, plus the
        // vendor-advisory severity, which renders the advisory's BASE rating.
        let (status, response) =
            post_scan(&router, &json!({ "sbom": &sbom, "outputFormat": "INSPECTOR_ALT" })).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200, got {status}: {response}",
            case.what
        );
        let node = &response["sbom"]["vulnerabilities"][0];
        assert_eq!(
            node["severity"].as_str(),
            Some(case.inspector),
            "case {:?}: expected the INSPECTOR_ALT node rated {}, got {node}",
            case.what,
            case.inspector
        );
        let vendor = &node["vendorAdvisories"][0];
        assert_eq!(
            vendor["severity"].as_str(),
            Some(case.inspector),
            "case {:?}: expected the vendor advisory rated {}, got {vendor}",
            case.what,
            case.inspector
        );

        // The CycloneDX form: EVERY rating of the node — the advisory's own and
        // the Inspector-adjusted one — carries this form's spelling of the same
        // stored severity.
        let (status, response) = post_scan(
            &router,
            &json!({ "sbom": &sbom, "outputFormat": "CYCLONE_DX_1_5" }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected HTTP 200, got {status}: {response}",
            case.what
        );
        let rated = ratings(&response["sbom"]);
        let scored: Vec<&String> = rated.iter().map(|(vendor, _)| vendor).collect();
        assert_eq!(
            rated.len(),
            2,
            "case {:?}: expected a rating from the advisory's publisher and one from Inspector, \
             got {scored:?}",
            case.what
        );
        for (vendor, rating) in &rated {
            assert_eq!(
                rating["severity"].as_str(),
                Some(case.cyclonedx),
                "case {:?}: expected the {vendor} rating spelled {}, got {rating}",
                case.what,
                case.cyclonedx
            );
        }

        // What the two forms share, read back off the reports themselves: a
        // rating naming one of the four severities reaches both forms with the
        // same spelling, because one table spells it. A rating outside them is
        // where the forms differ — and then each states a value its own schema
        // allows, never the other's fallback.
        let reported_inspector = node["severity"].as_str().unwrap_or_default().to_string();
        let reported_cyclonedx = rated
            .first()
            .and_then(|(_, rating)| rating["severity"].as_str())
            .unwrap_or_default()
            .to_string();
        if reported_inspector == "other" {
            assert_ne!(
                reported_cyclonedx, "other",
                "case {:?}: the CycloneDX schema has no `other` severity, got \
                 {reported_cyclonedx:?}",
                case.what
            );
        } else {
            assert_eq!(
                reported_cyclonedx, reported_inspector,
                "case {:?}: a named severity reaches both report forms alike, got \
                 {reported_cyclonedx:?} and {reported_inspector:?}",
                case.what
            );
        }
    }
}
