// SPDX-License-Identifier: CC0-1.0

//! ONE rule for every submitted member CycloneDX types as an array, asserted
//! over every such member the handler reads — `components` at the document and
//! at an assembly entry, `properties` on the document's `metadata` and on a
//! component, `services` on `metadata.tools`, and the document's own
//! `vulnerabilities`.
//!
//! The rule: the member is absent, or `null`, or an array; absent and `null`
//! state no value and the document is scanned without one, an array IS the
//! value and is carried into the scan, and a value of any other JSON type is
//! refused `Invalid value for "<member>"` — naming the member it was found at.
//!
//! The handler states that rule in ONE accessor that every one of those members
//! is read through, so what the rule allows and the member name a refusal
//! states cannot differ between two members or between two levels of one
//! member. The suites beside this one cover single members from their own
//! subjects (`scan_sbom_components_member.rs` the `components` member at both
//! levels, `scan_sbom_tool_entry_members.rs` a tool entry's own members); what
//! is this suite's own is the shared rule itself, driven through one operation
//! at every site that reads it.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` and the refusal sentence of
//! `scan_sbom_refusals.rs` through the `super` path the test crate root gives
//! them.

use super::scan_sbom::{bom, component, emulator, post_scan};
use super::scan_sbom_refusals::invalid_value;
use serde_json::{json, Value};

/// A minimal library component, the valid entry of a `components` array and a
/// scannable coordinate in its own right. `nth` distinguishes entries of one
/// array: CycloneDX requires a document's `bom-ref` values to be unique.
fn library(nth: usize) -> Value {
    component(
        &format!("ref-{nth}"),
        &format!("left-pad-{nth}"),
        "1.0.0",
        &format!("pkg:npm/left-pad-{nth}@1.0.0"),
    )
}

/// A CycloneDX name/value property, the valid entry of a `properties` array.
fn property(nth: usize) -> Value {
    json!({ "name": format!("internal:owner-{nth}"), "value": "platform" })
}

/// A CycloneDX service, the valid entry of a `services` array.
fn service(nth: usize) -> Value {
    json!({ "name": format!("generator-{nth}"), "version": "2.0.0" })
}

/// A CycloneDX vulnerability, the valid entry of a `vulnerabilities` array.
fn vulnerability(nth: usize) -> Value {
    json!({
        "bom-ref": format!("vuln-submitted-{nth}"),
        "id": format!("CVE-1999-000{nth}"),
        "description": "an advisory the caller already knew about",
    })
}

/// One site a submitted array member is read at: the member's name as
/// CycloneDX spells it, how a value is placed there, a valid entry for it, and
/// where the report carries that array back.
struct Site {
    what: &'static str,
    /// The member name the refusal must state.
    member: &'static str,
    /// Builds a document carrying `value` at this site, or carrying no such
    /// member at all when `value` is `None`.
    place: fn(Option<Value>) -> Value,
    /// Builds the `nth` entry the member may hold at this site; two entries of
    /// one array differ.
    entry: fn(usize) -> Value,
    /// A JSON pointer into the response at the array this site reads.
    report_path: &'static str,
}

/// The document's own `components`.
fn at_the_document(value: Option<Value>) -> Value {
    let mut document = json!({ "bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1 });
    if let Some(value) = value {
        document["components"] = value;
    }
    document
}

/// An assembly entry's `components` — the same member, one level down.
fn in_an_assembly(value: Option<Value>) -> Value {
    let mut assembly = json!({
        "type": "application",
        "bom-ref": "ref-assembly",
        "name": "assembly",
        "version": "1.0.0",
    });
    if let Some(value) = value {
        assembly["components"] = value;
    }
    bom(vec![assembly])
}

/// A component's own `properties`.
fn on_a_component(value: Option<Value>) -> Value {
    let mut entry = library(0);
    if let Some(value) = value {
        entry["properties"] = value;
    }
    bom(vec![entry])
}

/// The document's `metadata.properties`.
fn on_the_metadata(value: Option<Value>) -> Value {
    let mut document = bom(vec![library(0)]);
    if let Some(value) = value {
        document["metadata"]["properties"] = value;
    }
    document
}

/// The document's own `vulnerabilities` — the member the CycloneDX report
/// writes the scan's own findings at.
fn on_the_document_vulnerabilities(value: Option<Value>) -> Value {
    let mut document = bom(vec![library(0)]);
    if let Some(value) = value {
        document["vulnerabilities"] = value;
    }
    document
}

/// The `services` of the 1.5 `metadata.tools` object.
fn on_the_tools(value: Option<Value>) -> Value {
    let mut document = bom(vec![library(0)]);
    document["metadata"]["tools"] = json!({});
    if let Some(value) = value {
        document["metadata"]["tools"]["services"] = value;
    }
    document
}

/// Every site the handler reads a submitted array member at.
fn sites() -> Vec<Site> {
    vec![
        Site {
            what: "the document's components",
            member: "components",
            place: at_the_document,
            entry: library,
            report_path: "/sbom/components",
        },
        Site {
            what: "an assembly entry's components",
            member: "components",
            place: in_an_assembly,
            entry: library,
            report_path: "/sbom/components/0/components",
        },
        Site {
            what: "a component's properties",
            member: "properties",
            place: on_a_component,
            entry: property,
            report_path: "/sbom/components/0/properties",
        },
        Site {
            what: "the metadata's properties",
            member: "properties",
            place: on_the_metadata,
            entry: property,
            report_path: "/sbom/metadata/properties",
        },
        Site {
            what: "the tools' services",
            member: "services",
            place: on_the_tools,
            entry: service,
            report_path: "/sbom/metadata/tools/services",
        },
        Site {
            what: "the document's vulnerabilities",
            member: "vulnerabilities",
            place: on_the_document_vulnerabilities,
            entry: vulnerability,
            report_path: "/sbom/vulnerabilities",
        },
    ]
}

/// One value class for an array member, and whether the member may hold it.
struct Case {
    what: &'static str,
    /// The value to place at the member; `None` leaves the member out.
    value: Option<Value>,
    /// `true` when the document is scanned, `false` when it is refused.
    accepted: bool,
}

/// The value classes of the rule: the two forms that state no value, the array
/// form, and one row per other JSON type.
fn cases(entry: fn(usize) -> Value) -> Vec<Case> {
    vec![
        Case {
            what: "the member left out entirely",
            value: None,
            accepted: true,
        },
        Case {
            what: "the member present as null",
            value: Some(Value::Null),
            accepted: true,
        },
        Case {
            what: "an empty array",
            value: Some(json!([])),
            accepted: true,
        },
        Case {
            what: "an array of one entry",
            value: Some(json!([entry(0)])),
            accepted: true,
        },
        Case {
            what: "an array of two entries",
            value: Some(json!([entry(0), entry(1)])),
            accepted: true,
        },
        Case {
            what: "an object",
            value: Some(json!({ "name": "not-an-array" })),
            accepted: false,
        },
        Case {
            what: "an empty object",
            value: Some(json!({})),
            accepted: false,
        },
        Case {
            what: "a string",
            value: Some(json!("none")),
            accepted: false,
        },
        Case {
            what: "an empty string",
            value: Some(json!("")),
            accepted: false,
        },
        Case {
            what: "an integer",
            value: Some(json!(0)),
            accepted: false,
        },
        Case {
            what: "a fractional number",
            value: Some(json!(1.5)),
            accepted: false,
        },
        Case {
            what: "true",
            value: Some(json!(true)),
            accepted: false,
        },
        Case {
            what: "false",
            value: Some(json!(false)),
            accepted: false,
        },
    ]
}

/// How many entries the report carries at a site's array; `None` when the
/// report carries no array there at all.
fn reported_len(response: &Value, path: &str) -> Option<usize> {
    response
        .pointer(path)
        .and_then(Value::as_array)
        .map(Vec::len)
}

#[tokio::test]
async fn every_submitted_array_member_is_read_by_the_same_rule() {
    let (_engine, router) = emulator();
    for site in sites() {
        for case in cases(site.entry) {
            let sbom = (site.place)(case.value.clone());
            let (status, response) = post_scan(&router, &json!({ "sbom": sbom })).await;
            if case.accepted {
                assert_eq!(
                    status, 200,
                    "site {:?} with {:?}: expected HTTP 200, got {status}: {response}",
                    site.what, case.what
                );
                assert!(
                    response["sbom"].is_object(),
                    "site {:?} with {:?}: expected a report, got {response}",
                    site.what,
                    case.what
                );
            } else {
                assert_eq!(
                    status, 400,
                    "site {:?} with {:?}: expected HTTP 400, got {status}: {response}",
                    site.what, case.what
                );
                assert_eq!(
                    response["__type"].as_str(),
                    Some("ValidationException"),
                    "site {:?} with {:?}: expected the ValidationException error code, got \
                     {response}",
                    site.what,
                    case.what
                );
                let expected = invalid_value(site.member);
                assert_eq!(
                    response["message"].as_str(),
                    Some(expected.as_str()),
                    "site {:?} with {:?}: expected message {expected:?}, got {response}",
                    site.what,
                    case.what
                );
                assert!(
                    response.get("sbom").is_none(),
                    "site {:?} with {:?}: a refused call carries no report, got {response}",
                    site.what,
                    case.what
                );
            }
        }
    }
}

/// The `outputFormat` whose report IS the submitted document with the scan's
/// own data added to it, so the submitted array can be read back at the site it
/// was sent at. The Inspector-native forms (and an absent member, which answers
/// one of them) render their own envelope instead.
const CYCLONEDX_FORMAT: &str = "CYCLONE_DX_1_5";

/// And the accepted arm is not merely accepted: an array the member DOES hold
/// is carried into the scan at every site, so one more submitted entry is one
/// more entry at that site of the report — whatever the scan appends there
/// itself, which both documents of a pair get alike.
#[tokio::test]
async fn an_array_a_member_holds_is_carried_through_the_scan_at_every_site() {
    let (_engine, router) = emulator();
    for site in sites() {
        let empty = (site.place)(Some(json!([])));
        let (status, without) = post_scan(
            &router,
            &json!({ "sbom": empty, "outputFormat": CYCLONEDX_FORMAT }),
        )
        .await;
        assert_eq!(
            status, 200,
            "site {:?}: an empty array is a value the member holds, got {status}: {without}",
            site.what
        );
        let one = (site.place)(Some(json!([(site.entry)(0)])));
        let (status, with) = post_scan(
            &router,
            &json!({ "sbom": one, "outputFormat": CYCLONEDX_FORMAT }),
        )
        .await;
        assert_eq!(
            status, 200,
            "site {:?}: a one-entry array is a value the member holds, got {status}: {with}",
            site.what
        );
        let before = reported_len(&without, site.report_path);
        let after = reported_len(&with, site.report_path);
        // The report must carry an array at the site at all, so a report that
        // dropped the member cannot make the comparison below vacuous.
        assert!(
            before.is_some(),
            "site {:?}: the report must carry an array at {}, got {without}",
            site.what,
            site.report_path
        );
        assert_eq!(
            after,
            before.map(|len| len + 1),
            "site {:?}: the submitted entry must be carried into the report at \
             {}, which held {before:?} entries for the empty array and {after:?} for the \
             one-entry array",
            site.what,
            site.report_path
        );
    }
}
