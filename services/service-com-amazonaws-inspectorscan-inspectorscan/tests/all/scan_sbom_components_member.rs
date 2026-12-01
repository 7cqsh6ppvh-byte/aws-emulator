// SPDX-License-Identifier: CC0-1.0

//! ONE rule for the CycloneDX `components` member, asserted at BOTH levels of a
//! submitted document: the document's own member and an assembly entry's.
//!
//! The rule: `components` is absent, or `null`, or an array; an absent or `null`
//! member states no component list and the document is scanned without one, an
//! array IS the list and is walked, and a value of any other JSON type is
//! refused `Invalid value for "components"`.
//!
//! The handler states that rule in one accessor, which the document level and
//! every assembly level read the member through, so the two cannot disagree
//! about what the member may hold or about the member name the refusal states.
//! Each row below is sent at both levels and must be answered the same way.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` and the refusal sentence of
//! `scan_sbom_refusals.rs` through the `super` path the test crate root gives
//! them.
//!
//! The suites beside this one pin single rows of the same rule from their own
//! subjects — `scan_sbom_refusals.rs` and `scan_sbom_refusal_reason.rs` what a
//! refusal SAYS, `scan_sbom.rs` that a document is scanned or refused. What is
//! this suite's own is the member itself: every value class, sent at BOTH levels
//! of the document, so the two levels are pinned to one answer per class.

use super::scan_sbom::{bom, component, emulator, post_scan};
use super::scan_sbom_refusals::invalid_value;
use serde_json::{json, Value};

/// One value for the `components` member, and whether CycloneDX lets the member
/// hold it.
#[derive(Debug)]
struct Case {
    what: &'static str,
    /// The value to put at `components`; `None` leaves the member out entirely.
    value: Option<Value>,
    /// `true` when the member states a component list (or states none at all),
    /// so the document is scanned; `false` when it is refused.
    scannable: bool,
}

/// The member's value classes: the two forms that state no list (absent and
/// `null`), the array form in several sizes, and one row per other JSON type
/// (object, string, number, boolean) — the types a CycloneDX `components`
/// member cannot hold.
fn cases() -> Vec<Case> {
    vec![
        Case {
            what: "no components member at all",
            value: None,
            scannable: true,
        },
        Case {
            what: "components present as null",
            value: Some(Value::Null),
            scannable: true,
        },
        Case {
            what: "an empty components array",
            value: Some(json!([])),
            scannable: true,
        },
        Case {
            what: "a components array of one entry",
            value: Some(json!([component(
                "ref-one",
                "left-pad",
                "1.0.0",
                "pkg:npm/left-pad@1.0.0",
            )])),
            scannable: true,
        },
        Case {
            what: "a components array of two entries",
            value: Some(json!([
                component("ref-first", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0"),
                component("ref-second", "lodash", "4.17.21", "pkg:npm/lodash@4.17.21"),
            ])),
            scannable: true,
        },
        Case {
            what: "components as an empty object",
            value: Some(json!({})),
            scannable: false,
        },
        Case {
            what: "components as an object describing one component",
            value: Some(json!({ "type": "library", "name": "lodash" })),
            scannable: false,
        },
        Case {
            what: "components as a string",
            value: Some(json!("none")),
            scannable: false,
        },
        Case {
            what: "components as an empty string",
            value: Some(json!("")),
            scannable: false,
        },
        Case {
            what: "components as a number",
            value: Some(json!(0)),
            scannable: false,
        },
        Case {
            what: "components as a fractional number",
            value: Some(json!(1.5)),
            scannable: false,
        },
        Case {
            what: "components as true",
            value: Some(json!(true)),
            scannable: false,
        },
        Case {
            what: "components as false",
            value: Some(json!(false)),
            scannable: false,
        },
    ]
}

/// A minimal CycloneDX 1.5 document carrying `value` at its OWN `components`
/// member, or carrying none when `value` is `None`.
fn at_the_document(value: &Option<Value>) -> Value {
    let mut document = json!({ "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1 });
    if let Some(value) = value {
        document["components"] = value.clone();
    }
    document
}

/// A valid document whose single top-level component is an assembly carrying
/// `value` at ITS `components` member, or carrying none when `value` is `None`.
fn in_an_assembly(value: &Option<Value>) -> Value {
    let mut assembly = json!({
        "type": "application",
        "bom-ref": "ref-assembly",
        "name": "assembly",
        "version": "1.0.0",
    });
    if let Some(value) = value {
        assembly["components"] = value.clone();
    }
    bom(vec![assembly])
}

/// The vulnerability ids a report lists.
fn reported_ids(response: &Value) -> Vec<String> {
    response["sbom"]["vulnerabilities"]
        .as_array()
        .map(|findings| {
            findings
                .iter()
                .filter_map(|finding| finding["id"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn the_components_member_is_read_the_same_way_at_every_level_of_the_document() {
    let (_engine, router) = emulator();
    for case in cases() {
        for (level, sbom) in [
            ("at the document", at_the_document(&case.value)),
            ("inside an assembly", in_an_assembly(&case.value)),
        ] {
            let (status, response) = post_scan(&router, &json!({ "sbom": sbom })).await;
            if case.scannable {
                assert_eq!(
                    status, 200,
                    "case {:?} {level}: expected HTTP 200, got {status}: {response}",
                    case.what
                );
                assert!(
                    response["sbom"].is_object(),
                    "case {:?} {level}: expected a report, got {response}",
                    case.what
                );
            } else {
                assert_eq!(
                    status, 400,
                    "case {:?} {level}: expected HTTP 400, got {status}: {response}",
                    case.what
                );
                assert_eq!(
                    response["__type"].as_str(),
                    Some("ValidationException"),
                    "case {:?} {level}: expected the ValidationException error code, got \
                     {response}",
                    case.what
                );
                let expected = invalid_value("components");
                assert_eq!(
                    response["message"].as_str(),
                    Some(expected.as_str()),
                    "case {:?} {level}: expected message {expected:?}, got {response}",
                    case.what
                );
                assert!(
                    response.get("sbom").is_none(),
                    "case {:?} {level}: a refused call carries no report, got {response}",
                    case.what
                );
            }
        }
    }
}

/// And an array the member DOES hold is walked at either level: the same
/// vulnerable coordinate is ruled on whether it sits in the document's
/// `components` or in an assembly's, which is the accepted arm of the rule above
/// reaching the same walk from both sites.
///
/// The coordinate and the advisory it matches come from
/// `src/state.rs::seed_vulnerability_db`.
#[tokio::test]
async fn an_array_the_member_holds_is_walked_at_either_level() {
    let (_engine, router) = emulator();
    let vulnerable = json!([component(
        "ref-vulnerable",
        "minimist",
        "1.2.5",
        "pkg:npm/minimist@1.2.5",
    )]);
    for (level, sbom) in [
        ("at the document", at_the_document(&Some(vulnerable.clone()))),
        ("inside an assembly", in_an_assembly(&Some(vulnerable.clone()))),
    ] {
        let (status, response) = post_scan(&router, &json!({ "sbom": sbom })).await;
        assert_eq!(
            status, 200,
            "case {level}: expected HTTP 200, got {status}: {response}"
        );
        assert_eq!(
            reported_ids(&response),
            vec!["CVE-2021-44906".to_string()],
            "case {level}: the component list must be walked and ruled on, got {}",
            response["sbom"]["vulnerabilities"]
        );
    }
}
