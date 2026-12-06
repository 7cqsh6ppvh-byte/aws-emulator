// SPDX-License-Identifier: CC0-1.0

//! The CycloneDX component form's REQUIRED `name`, at every path a `ScanSbom`
//! report builds a component from a submitted object.
//!
//! One rule, asserted over both of those paths: a submitted object the scan
//! builds a component of the CycloneDX 1.5 report from must STATE a name, so an
//! object naming none is refused HTTP 400 `ValidationException` naming `name`,
//! and one that states a name is accepted and carried over. CycloneDX 1.5 makes
//! `name` required on a component (the member `src/ops/scan_sbom.rs` refuses a
//! `components[]` entry for when it is absent or empty), and the deprecated
//! 1.4-style `metadata.tools[]` array is carried over into the report's
//! `metadata.tools.components[]` — a component of the same form — so the same
//! requirement decides both.
//!
//! The rows below differ along the FORM the omission takes (the member absent,
//! present as `null`, present as the empty string), the other members the object
//! carries beside it (including a classification of its own, which does not make
//! up for a missing name), the object's position in the array, the path the
//! object arrives on and the `outputFormat` asked for — a document's validity
//! being a property of the document rather than of the form the answer is
//! rendered in. A row is therefore one instance of the rule and not the rule
//! itself.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` and the refusal wording of
//! `scan_sbom_refusals.rs` through the `super` path the test crate root gives
//! them.

use super::scan_sbom::{bom, component, emulator, post_scan};
use super::scan_sbom_refusals::{invalid_value, named_format, OUTPUT_FORMATS};
use super::scan_sbom_tool_entry_members::document_with_tool_entries;
use serde_json::{json, Value};

/// The three forms a submitted object states NO name in: the member absent, the
/// member present as `null` (which states no value everywhere in this document),
/// and the member present as the empty string (which names nothing).
///
/// Each row is `(what, the object the form is applied to)`, written as a
/// function of a base object so the same three forms can be applied to either
/// path's object.
fn nameless_forms(base: &Value) -> Vec<(&'static str, Value)> {
    let mut absent = base.clone();
    absent.as_object_mut().expect("a JSON object").remove("name");
    let mut null = base.clone();
    null["name"] = Value::Null;
    let mut empty = base.clone();
    empty["name"] = json!("");
    vec![
        ("no name member at all", absent),
        ("a name present as null", null),
        ("a name present as the empty string", empty),
    ]
}

/// One refused row: the tool entries submitted, and what makes them refused.
#[derive(Debug)]
struct NamelessToolCase {
    what: String,
    entries: Vec<Value>,
}

fn nameless_tool_cases() -> Vec<NamelessToolCase> {
    let mut cases = Vec::new();

    // The three omission forms, on an entry carrying the other members the
    // deprecated tool object declares.
    let declared = json!({
        "vendor": "Acme Corp",
        "name": "sbom-writer",
        "version": "3.4.1",
    });
    for (what, entry) in nameless_forms(&declared) {
        cases.push(NamelessToolCase {
            what: format!("a tool entry with {what}, beside a vendor and a version"),
            entries: vec![entry],
        });
    }

    // An entry naming NOTHING at all: the array says a tool produced the
    // document without saying anything about it.
    cases.push(NamelessToolCase {
        what: "a tool entry carrying no members at all".to_string(),
        entries: vec![json!({})],
    });
    // The classification does not make up for the name: the scan can state the
    // one a tool is reported under, and the entry may state it itself, but
    // neither states a name.
    cases.push(NamelessToolCase {
        what: "a nameless tool entry stating a classification of its own".to_string(),
        entries: vec![json!({ "type": "library", "publisher": "Acme Corp" })],
    });
    // The members CycloneDX types an ARRAY on a tool object, well typed and
    // carrying no name beside them.
    cases.push(NamelessToolCase {
        what: "a nameless tool entry carrying hashes and externalReferences".to_string(),
        entries: vec![json!({
            "hashes": [ { "alg": "SHA-512", "content": "d4e5f6" } ],
            "externalReferences": [ { "type": "vcs", "url": "https://example.test/repo" } ],
        })],
    });
    // The POSITION of the nameless entry does not decide the refusal.
    cases.push(NamelessToolCase {
        what: "a nameless second tool entry, beside a named first".to_string(),
        entries: vec![
            json!({ "vendor": "Acme Corp", "name": "sbom-writer" }),
            json!({ "version": "0.2.0" }),
        ],
    });
    cases.push(NamelessToolCase {
        what: "a nameless first tool entry, beside a named second".to_string(),
        entries: vec![
            json!({ "version": "0.2.0" }),
            json!({ "vendor": "Acme Corp", "name": "sbom-writer" }),
        ],
    });
    cases
}

#[tokio::test]
async fn a_nameless_tool_entry_is_refused_rather_than_reported_as_a_nameless_component() {
    let (_engine, router) = emulator();
    let expected = invalid_value("name");
    for case in nameless_tool_cases() {
        for format in OUTPUT_FORMATS {
            let mut request = json!({ "sbom": document_with_tool_entries(case.entries.clone()) });
            if let Some(format) = format {
                request["outputFormat"] = json!(format);
            }
            let (status, response) = post_scan(&router, &request).await;
            assert_eq!(
                status,
                400,
                "case {:?} ({}): expected HTTP 400, got {status}: {response}",
                case.what,
                named_format(*format)
            );
            assert_eq!(
                response["__type"].as_str(),
                Some("ValidationException"),
                "case {:?} ({}): expected the ValidationException error code, got {response}",
                case.what,
                named_format(*format)
            );
            assert_eq!(
                response["message"].as_str(),
                Some(expected.as_str()),
                "case {:?} ({}): expected message {expected:?}, got {response}",
                case.what,
                named_format(*format)
            );
            assert!(
                response.get("sbom").is_none(),
                "case {:?} ({}): a refused call carries no report, got {response}",
                case.what,
                named_format(*format)
            );
        }
    }
}

/// The SAME omission of the SAME member is refused with the same sentence
/// wherever a component of the report is built from a submitted object: on a
/// `components[]` entry and on a deprecated `metadata.tools[]` entry alike.
#[tokio::test]
async fn a_nameless_object_is_refused_the_same_way_at_either_component_path() {
    let (_engine, router) = emulator();
    let entry_base = component("ref-clean", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0");
    let tool_base = json!({ "vendor": "Acme Corp", "name": "sbom-writer", "version": "3.4.1" });
    let expected = invalid_value("name");

    for ((what, nameless_entry), (_, nameless_tool)) in nameless_forms(&entry_base)
        .into_iter()
        .zip(nameless_forms(&tool_base))
    {
        let (component_status, component_response) =
            post_scan(&router, &json!({ "sbom": bom(vec![nameless_entry]) })).await;
        let (tool_status, tool_response) = post_scan(
            &router,
            &json!({ "sbom": document_with_tool_entries(vec![nameless_tool]) }),
        )
        .await;

        assert_eq!(
            tool_status, component_status,
            "case {what:?}: a tool entry is refused the status a components[] entry is \
             ({component_status}), got {tool_status}: {tool_response}"
        );
        assert_eq!(
            tool_response["message"].as_str(),
            component_response["message"].as_str(),
            "case {what:?}: a tool entry is refused the sentence a components[] entry is ({}), \
             got {tool_response}",
            component_response["message"]
        );
        assert_eq!(
            component_response["message"].as_str(),
            Some(expected.as_str()),
            "case {what:?}: expected message {expected:?}, got {component_response}"
        );
    }
}

/// One accepted row: the tool entries submitted, and the tool components the
/// report must carry for them.
#[derive(Debug)]
struct NamedToolCase {
    what: &'static str,
    entries: Vec<Value>,
    components: Vec<Value>,
}

fn named_tool_cases() -> Vec<NamedToolCase> {
    vec![
        // The smallest entry the rule accepts: the required member and nothing
        // else, with the classification a tool is reported under stamped.
        NamedToolCase {
            what: "an entry stating a name and nothing else",
            entries: vec![json!({ "name": "sbom-writer" })],
            components: vec![json!({ "type": "application", "name": "sbom-writer" })],
        },
        NamedToolCase {
            what: "an entry stating a name beside the other tool members",
            entries: vec![json!({
                "vendor": "Acme Corp",
                "name": "sbom-writer",
                "version": "3.4.1",
            })],
            components: vec![json!({
                "type": "application",
                "publisher": "Acme Corp",
                "name": "sbom-writer",
                "version": "3.4.1",
            })],
        },
        NamedToolCase {
            // A name is a name whatever it spells: the rule is that the member
            // state one, not that the one it states be a particular shape, so a
            // name of nothing but a space is carried over.
            what: "an entry whose name is a single space",
            entries: vec![json!({ "name": " " })],
            components: vec![json!({ "type": "application", "name": " " })],
        },
        NamedToolCase {
            what: "two named entries, carried over in the order they were submitted",
            entries: vec![
                json!({ "name": "first-writer", "version": "0.2.0" }),
                json!({ "vendor": "Acme Corp", "name": "second-writer" }),
            ],
            components: vec![
                json!({ "type": "application", "name": "first-writer", "version": "0.2.0" }),
                json!({ "type": "application", "publisher": "Acme Corp", "name": "second-writer" }),
            ],
        },
    ]
}

#[tokio::test]
async fn an_entry_stating_a_name_is_carried_over_into_the_reports_tool_components() {
    let (_engine, router) = emulator();
    for case in named_tool_cases() {
        for format in OUTPUT_FORMATS {
            let mut request = json!({ "sbom": document_with_tool_entries(case.entries.clone()) });
            if let Some(format) = format {
                request["outputFormat"] = json!(format);
            }
            let (status, response) = post_scan(&router, &request).await;
            assert_eq!(
                status,
                200,
                "case {:?} ({}): expected HTTP 200, got {status}: {response}",
                case.what,
                named_format(*format)
            );
            if *format != Some("CYCLONE_DX_1_5") {
                // The carry-over is a member of the CycloneDX form alone; the
                // other forms are asserted here only to pin that a named entry
                // is accepted in every form.
                continue;
            }
            let tools = &response["sbom"]["metadata"]["tools"];
            assert_eq!(
                tools["components"],
                Value::Array(case.components.clone()),
                "case {:?}: expected tool components {:?}, got {tools}",
                case.what,
                Value::Array(case.components.clone())
            );
        }
    }
}

/// The accepted side of the same rule at the OTHER path: a `components[]` entry
/// stating a name is scanned and reported, including a name of nothing but a
/// space, so the two paths agree about what a stated name is.
#[tokio::test]
async fn a_components_entry_stating_a_name_is_scanned_at_either_spelling() {
    let (_engine, router) = emulator();
    for name in ["left-pad", " "] {
        let mut entry = component("ref-clean", name, "1.0.0", "pkg:npm/left-pad@1.0.0");
        entry["name"] = json!(name);
        let request = json!({
            "outputFormat": "CYCLONE_DX_1_5",
            "sbom": bom(vec![entry]),
        });
        let (status, response) = post_scan(&router, &request).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected HTTP 200, got {status}: {response}"
        );
        assert_eq!(
            response["sbom"]["components"][0]["name"].as_str(),
            Some(name),
            "case {name:?}: expected the submitted name in the report, got {}",
            response["sbom"]["components"][0]
        );
    }
}
