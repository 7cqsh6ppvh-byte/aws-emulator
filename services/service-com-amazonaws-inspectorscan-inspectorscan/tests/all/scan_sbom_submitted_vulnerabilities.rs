// SPDX-License-Identifier: CC0-1.0

//! The document-level `vulnerabilities` member of a submitted BOM, at the
//! `outputFormat` whose report IS the submitted document with the scan's own
//! data added to it.
//!
//! The rule, the one every array member the scan writes into is read by: the
//! submitted entries are carried into the report FIRST, unchanged and in
//! submitted order, and the scan's own entries are APPENDED after them — so the
//! report never answers 200 while dropping what the caller sent at the very
//! member it writes its own result at. `scan_sbom_array_members.rs` drives the
//! type half of that rule (absent / `null` / array accepted, anything else
//! refused `Invalid value for "vulnerabilities"`) through the same site; what is
//! this suite's own is the preserve-and-append half, over a set of submitted
//! node sets, and the complement: the Inspector-native forms render the scan's
//! OWN envelope, so nothing submitted at this member reaches theirs.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` through the `super` path the test
//! crate root gives them. The advisory catalog the vulnerable coordinates below
//! are written against is `src/state.rs::seed_vulnerability_db`.

use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The `outputFormat` whose report is the submitted document augmented, so a
/// submitted member can be read back at the site it was sent at.
const CYCLONEDX_FORMAT: &str = "CYCLONE_DX_1_5";

/// A package the advisory catalog holds no rule for: a document of these alone
/// is scanned clean, so the scan appends nothing of its own.
fn clean_component(nth: usize) -> Value {
    component(
        &format!("ref-clean-{nth}"),
        &format!("left-pad-{nth}"),
        "1.0.0",
        &format!("pkg:npm/left-pad-{nth}@1.0.0"),
    )
}

/// A coordinate the catalog does hold a rule for, so the scan has a finding of
/// its own to append.
fn vulnerable_component() -> Value {
    component(
        "ref-vulnerable",
        "lodash",
        "4.17.20",
        "pkg:npm/lodash@4.17.20",
    )
}

/// A second vulnerable coordinate, in another ecosystem, so a case can expect
/// more than one appended finding.
fn second_vulnerable_component() -> Value {
    component(
        "ref-vulnerable-2",
        "minimist",
        "1.2.5",
        "pkg:npm/minimist@1.2.5",
    )
}

/// A vulnerability node as a generator writes the minimal form: the advisory it
/// names and nothing else.
fn minimal_node(id: &str) -> Value {
    json!({ "id": id })
}

/// A vulnerability node carrying the nested members CycloneDX 1.5 allows on it,
/// so a case covers an entry that is more than a flat object.
fn detailed_node(id: &str, affects: &str) -> Value {
    json!({
        "bom-ref": format!("vuln-{id}"),
        "id": id,
        "source": { "name": "ACME", "url": "https://example.invalid/advisories" },
        "ratings": [ { "source": { "name": "ACME" }, "score": 4.2, "severity": "medium" } ],
        "cwes": [79, 352],
        "description": "an advisory the caller already knew about",
        "affects": [ { "ref": affects } ],
        "properties": [ { "name": "internal:triaged", "value": "true" } ],
    })
}

/// One submitted document: what it carries at `vulnerabilities`, and the
/// components it submits beside them (which decide what the scan appends).
struct Case {
    what: &'static str,
    components: Vec<Value>,
    /// The value placed at the document's `vulnerabilities`, or `None` to leave
    /// the member out.
    submitted: Option<Value>,
}

/// The cases: rows differ along how many nodes the document submits (none, the
/// member absent, one, two), along the FORM of a node (minimal, nested), along
/// whether a submitted node names the same advisory the scan itself matches,
/// and along how many findings the scan has of its own to append (none, one,
/// two).
fn cases() -> Vec<Case> {
    vec![
        Case {
            what: "the member left out of a clean document",
            components: vec![clean_component(0)],
            submitted: None,
        },
        Case {
            what: "the member left out of a document the scan has findings for",
            components: vec![vulnerable_component()],
            submitted: None,
        },
        Case {
            what: "an empty array, with a finding to append",
            components: vec![vulnerable_component()],
            submitted: Some(json!([])),
        },
        Case {
            what: "one minimal node on a clean document",
            components: vec![clean_component(0)],
            submitted: Some(json!([minimal_node("CVE-1999-0001")])),
        },
        Case {
            what: "one minimal node, with a finding to append",
            components: vec![vulnerable_component()],
            submitted: Some(json!([minimal_node("CVE-1999-0001")])),
        },
        Case {
            what: "one fully detailed node, with a finding to append",
            components: vec![vulnerable_component()],
            submitted: Some(json!([detailed_node("CVE-1999-0001", "ref-vulnerable")])),
        },
        Case {
            what: "two nodes of different forms, with two findings to append",
            components: vec![vulnerable_component(), second_vulnerable_component()],
            submitted: Some(json!([
                minimal_node("CVE-1999-0001"),
                detailed_node("CVE-1999-0002", "ref-vulnerable-2"),
            ])),
        },
        Case {
            what: "a node naming the advisory the scan matches itself",
            components: vec![vulnerable_component()],
            // The scan ADDS its own finding beside this entry rather than
            // editing or dropping it: what the caller submitted is the caller's,
            // and what the scan matched is the scan's.
            submitted: Some(json!([detailed_node("CVE-2021-23337", "ref-vulnerable")])),
        },
        Case {
            what: "three nodes on a clean document",
            components: vec![clean_component(0), clean_component(1)],
            submitted: Some(json!([
                minimal_node("CVE-1999-0001"),
                minimal_node("CVE-1999-0002"),
                detailed_node("CVE-1999-0003", "ref-clean-1"),
            ])),
        },
    ]
}

/// The document of `case`, with `vulnerabilities` placed on it when the case
/// submits the member.
fn document(case: &Case) -> Value {
    let mut sbom = bom(case.components.clone());
    if let Some(submitted) = &case.submitted {
        sbom["vulnerabilities"] = submitted.clone();
    }
    sbom
}

/// The same document with the member left out entirely — what the scan reports
/// of its OWN, which is what must come after the submitted entries.
fn document_without_the_member(case: &Case) -> Value {
    bom(case.components.clone())
}

/// Scan `sbom` in `format` and return the report's `vulnerabilities` array.
async fn scanned_vulnerabilities(
    router: &MultiServiceRouter,
    sbom: &Value,
    format: &str,
    what: &str,
) -> Vec<Value> {
    let request = json!({ "sbom": sbom.clone(), "outputFormat": format });
    let (status, response) = post_scan(router, &request).await;
    assert_eq!(
        status, 200,
        "case {what:?}: expected HTTP 200, got {status}: {response}"
    );
    response["sbom"]["vulnerabilities"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {what:?}: expected a vulnerabilities array, got {response}")
        })
}

#[tokio::test]
async fn a_submitted_vulnerabilities_array_is_preserved_and_the_scan_appends_to_it() {
    let (_engine, router) = emulator();
    for case in cases() {
        let submitted = case
            .submitted
            .as_ref()
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let own = scanned_vulnerabilities(
            &router,
            &document_without_the_member(&case),
            CYCLONEDX_FORMAT,
            case.what,
        )
        .await;
        let reported =
            scanned_vulnerabilities(&router, &document(&case), CYCLONEDX_FORMAT, case.what).await;

        assert_eq!(
            reported.get(..submitted.len()).map(<[Value]>::to_vec),
            Some(submitted.clone()),
            "case {:?}: expected the submitted nodes {submitted:?} first and unchanged, got \
             {reported:?}",
            case.what
        );
        let expected: Vec<Value> = submitted.iter().chain(own.iter()).cloned().collect();
        assert_eq!(
            reported, expected,
            "case {:?}: expected the submitted nodes followed by the scan's own {own:?}, got \
             {reported:?}",
            case.what
        );
    }
}

#[tokio::test]
async fn two_documents_differing_only_in_their_vulnerabilities_are_answered_differently() {
    let (_engine, router) = emulator();
    let mut first = bom(vec![vulnerable_component()]);
    first["vulnerabilities"] = json!([minimal_node("CVE-1999-0001")]);
    let mut second = bom(vec![vulnerable_component()]);
    second["vulnerabilities"] = json!([minimal_node("CVE-1999-0002")]);

    let first_report =
        scanned_vulnerabilities(&router, &first, CYCLONEDX_FORMAT, "the first document").await;
    let second_report =
        scanned_vulnerabilities(&router, &second, CYCLONEDX_FORMAT, "the second document").await;
    assert_ne!(
        first_report, second_report,
        "two documents differing only at this member must not be answered the identical report, \
         got {first_report:?} for both"
    );
    assert_eq!(
        first_report.first().and_then(|node| node["id"].as_str()),
        Some("CVE-1999-0001"),
        "the first document's own node must lead its report, got {first_report:?}"
    );
    assert_eq!(
        second_report.first().and_then(|node| node["id"].as_str()),
        Some("CVE-1999-0002"),
        "the second document's own node must lead its report, got {second_report:?}"
    );
}

/// Every `outputFormat` the service renders, beside the CycloneDX one: their
/// report is the scan's OWN envelope, not the submitted document, so a node the
/// caller submitted at the document's member has no place in it.
const INSPECTOR_FORMATS: &[&str] = &["INSPECTOR", "INSPECTOR_ALT"];

#[tokio::test]
async fn the_inspector_native_forms_report_the_scans_own_findings_only() {
    let (_engine, router) = emulator();
    for format in INSPECTOR_FORMATS {
        let plain = bom(vec![vulnerable_component()]);
        let mut carrying = plain.clone();
        carrying["vulnerabilities"] = json!([detailed_node("CVE-1999-0001", "ref-vulnerable")]);

        let own = scanned_vulnerabilities(&router, &plain, format, format).await;
        let with_submitted = scanned_vulnerabilities(&router, &carrying, format, format).await;
        assert_eq!(
            with_submitted, own,
            "format {format:?}: the Inspector-native envelope reports the scan's own findings \
             {own:?}, got {with_submitted:?}"
        );
        assert!(
            !own.is_empty(),
            "format {format:?}: the scan must report its own finding here, got {own:?}"
        );
    }
}
