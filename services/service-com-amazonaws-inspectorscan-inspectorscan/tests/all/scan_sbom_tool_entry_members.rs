// SPDX-License-Identifier: CC0-1.0

//! The ONE type rule of the submitted document, at the members of a deprecated
//! 1.4-style `metadata.tools[]` entry.
//!
//! A `ScanSbom` report ADDS to the submitted document, and the deprecated array
//! form of `metadata.tools` is carried over into the 1.5 object form's
//! `components[]` — so every member of such an entry is a member the report is
//! built from, and the rule the rest of the document is read by holds for it:
//!
//! * a member carrying a JSON type the CycloneDX schema does not allow there is
//!   REFUSED, HTTP 400 `ValidationException`, naming that member — the same
//!   sentence the identically named member of a `components[]` entry is refused
//!   with, and in every `outputFormat`, because the validity of a document is a
//!   property of the document rather than of the form the answer is rendered in;
//! * a well-typed entry is CARRIED OVER as submitted: `vendor` reported at the
//!   component `publisher` the mapping names, every other member under the name
//!   the caller sent it under — including one the tool object does not declare,
//!   which is preserved rather than dropped — and the classification the entry
//!   states none of stamped as the one a tool is reported under.
//!
//! The rows below differ along the member, the JSON type sent for it, the
//! entry's position in the array and the `outputFormat` asked for, so a row is
//! one instance of the rule and not the rule itself.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` and the refusal wording of
//! `scan_sbom_refusals.rs` through the `super` path the test crate root gives
//! them.

use super::scan_sbom::{bom, component, emulator, post_scan};
use super::scan_sbom_refusals::{invalid_value, named_format, OUTPUT_FORMATS};
use serde_json::{json, Value};

/// A valid document carrying one clean component, with `metadata.tools` set to
/// the deprecated array form holding `entries`.
///
/// `pub(crate)` so a suite covering another rule of that same deprecated form
/// builds the document the same way rather than spelling it again.
pub(crate) fn document_with_tool_entries(entries: Vec<Value>) -> Value {
    let mut sbom = bom(vec![component(
        "ref-clean",
        "left-pad",
        "1.0.0",
        "pkg:npm/left-pad@1.0.0",
    )]);
    sbom["metadata"]["tools"] = Value::Array(entries);
    sbom
}

/// One refused row: the tool entries submitted, and the member the refusal
/// clause must name.
#[derive(Debug)]
struct MistypedCase {
    what: &'static str,
    entries: Vec<Value>,
    member: &'static str,
}

fn mistyped_cases() -> Vec<MistypedCase> {
    vec![
        // `vendor` is a STRING — the member the report maps onto the component
        // `publisher`.
        MistypedCase {
            what: "a tool entry's vendor sent as a number",
            entries: vec![json!({ "vendor": 7, "name": "legacy-generator" })],
            member: "vendor",
        },
        MistypedCase {
            what: "a tool entry's vendor sent as an object",
            entries: vec![json!({ "vendor": { "name": "Example" }, "name": "gen" })],
            member: "vendor",
        },
        MistypedCase {
            what: "a tool entry's vendor sent as an array",
            entries: vec![json!({ "vendor": ["Example"], "name": "gen" })],
            member: "vendor",
        },
        // `name` is a STRING, exactly as the `name` of a `components[]` entry
        // is.
        MistypedCase {
            what: "a tool entry's name sent as an object",
            entries: vec![json!({ "vendor": "Example", "name": { "generator": "acme" } })],
            member: "name",
        },
        MistypedCase {
            what: "a tool entry's name sent as an array",
            entries: vec![json!({ "name": ["acme", "gen"] })],
            member: "name",
        },
        MistypedCase {
            what: "a tool entry's name sent as a boolean",
            entries: vec![json!({ "name": true })],
            member: "name",
        },
        // `version` is a STRING on a tool entry (the DOCUMENT's own `version`
        // is the integer revision number, a different member).
        MistypedCase {
            what: "a tool entry's version sent as an array",
            entries: vec![json!({ "name": "gen", "version": [1] })],
            member: "version",
        },
        MistypedCase {
            what: "a tool entry's version sent as a number",
            entries: vec![json!({ "name": "gen", "version": 2 })],
            member: "version",
        },
        // `hashes` is an ARRAY of hash objects.
        MistypedCase {
            what: "a tool entry's hashes sent as a string",
            entries: vec![json!({ "name": "gen", "hashes": "none" })],
            member: "hashes",
        },
        MistypedCase {
            what: "a tool entry's hashes sent as an object",
            entries: vec![json!({ "name": "gen", "hashes": { "alg": "SHA-256" } })],
            member: "hashes",
        },
        // `externalReferences` is an ARRAY of external-reference objects.
        MistypedCase {
            what: "a tool entry's externalReferences sent as a string",
            entries: vec![json!({ "name": "gen", "externalReferences": "https://example.test/" })],
            member: "externalReferences",
        },
        MistypedCase {
            what: "a tool entry's externalReferences sent as a number",
            entries: vec![json!({ "name": "gen", "externalReferences": 1 })],
            member: "externalReferences",
        },
        // `publisher` is the component member the mapping targets, so an entry
        // naming it directly is read by the same rule.
        MistypedCase {
            what: "a tool entry's publisher sent as a number",
            entries: vec![json!({ "name": "gen", "publisher": 7 })],
            member: "publisher",
        },
        // `type` is the component member the entry is reported at, so an entry
        // naming it is read by the rule a `components[]` entry's `type` is: a
        // string, and one of the specification's classification enumeration.
        MistypedCase {
            what: "a tool entry's type sent as a number",
            entries: vec![json!({ "name": "gen", "type": 7 })],
            member: "type",
        },
        MistypedCase {
            what: "a tool entry's type naming no classification the specification states",
            entries: vec![json!({ "name": "gen", "type": "generator" })],
            member: "type",
        },
        // The POSITION of the defective entry does not decide the refusal: an
        // array whose second entry is mistyped is refused like one whose first
        // is.
        MistypedCase {
            what: "a second tool entry's name sent as a number, beside a well-typed first",
            entries: vec![
                json!({ "vendor": "Example", "name": "legacy-generator" }),
                json!({ "name": 7 }),
            ],
            member: "name",
        },
        MistypedCase {
            what: "a first tool entry's hashes sent as a boolean, beside a well-typed second",
            entries: vec![
                json!({ "name": "gen", "hashes": false }),
                json!({ "vendor": "Example", "name": "legacy-generator" }),
            ],
            member: "hashes",
        },
    ]
}

#[tokio::test]
async fn a_mistyped_member_of_a_tool_entry_is_refused_rather_than_copied_into_the_report() {
    let (_engine, router) = emulator();
    for case in mistyped_cases() {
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
            let expected = invalid_value(case.member);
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

/// The same mistyping of the same member is refused with the SAME sentence
/// wherever the report is built from it: on a `components[]` entry and on a
/// deprecated tool entry alike.
#[tokio::test]
async fn one_member_mistyped_at_either_site_is_refused_with_the_same_sentence() {
    let (_engine, router) = emulator();
    // Each row: the member, and the value of a type CycloneDX does not allow it.
    let rows: &[(&str, Value)] = &[
        ("name", json!({ "generator": "acme" })),
        ("name", json!(7)),
        ("version", json!([1])),
        ("version", json!(true)),
        ("type", json!(7)),
        ("type", json!("generator")),
    ];
    for (member, value) in rows {
        let mut entry = component("ref-clean", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0");
        entry[*member] = value.clone();
        let (component_status, component_response) =
            post_scan(&router, &json!({ "sbom": bom(vec![entry]) })).await;

        let mut tool = json!({ "name": "legacy-generator", "version": "1.0.0" });
        tool[*member] = value.clone();
        let (tool_status, tool_response) = post_scan(
            &router,
            &json!({ "sbom": document_with_tool_entries(vec![tool]) }),
        )
        .await;

        assert_eq!(
            tool_status, component_status,
            "case {member:?} as {value}: a tool entry is refused the status a components[] entry \
             is ({component_status}), got {tool_status}: {tool_response}"
        );
        assert_eq!(
            tool_response["message"].as_str(),
            component_response["message"].as_str(),
            "case {member:?} as {value}: a tool entry is refused the sentence a components[] \
             entry is ({}), got {tool_response}",
            component_response["message"]
        );
        let expected = invalid_value(member);
        assert_eq!(
            tool_response["message"].as_str(),
            Some(expected.as_str()),
            "case {member:?} as {value}: expected message {expected:?}, got {tool_response}"
        );
    }
}

/// One accepted row: the tool entries submitted, and the tool components the
/// report must carry for them.
#[derive(Debug)]
struct CarriedOverCase {
    what: &'static str,
    entries: Vec<Value>,
    components: Vec<Value>,
}

fn carried_over_cases() -> Vec<CarriedOverCase> {
    vec![
        CarriedOverCase {
            what: "the vendor/name pair the deprecated form is written with",
            entries: vec![json!({ "vendor": "Example", "name": "legacy-generator" })],
            components: vec![json!({
                "type": "application",
                "publisher": "Example",
                "name": "legacy-generator",
            })],
        },
        CarriedOverCase {
            what: "every member the tool object declares, all well typed",
            entries: vec![json!({
                "vendor": "Example",
                "name": "legacy-generator",
                "version": "2.1.0",
                "hashes": [ { "alg": "SHA-256", "content": "a1b2c3" } ],
                "externalReferences": [ { "type": "website", "url": "https://example.test/gen" } ],
            })],
            components: vec![json!({
                "type": "application",
                "publisher": "Example",
                "name": "legacy-generator",
                "version": "2.1.0",
                "hashes": [ { "alg": "SHA-256", "content": "a1b2c3" } ],
                "externalReferences": [ { "type": "website", "url": "https://example.test/gen" } ],
            })],
        },
        CarriedOverCase {
            what: "an entry naming the component publisher itself",
            entries: vec![json!({ "name": "legacy-generator", "publisher": "Acme Corp" })],
            components: vec![json!({
                "type": "application",
                "publisher": "Acme Corp",
                "name": "legacy-generator",
            })],
        },
        CarriedOverCase {
            // A member outside the ones the tool object declares is part of
            // what the caller sent, so the report carries it rather than
            // dropping it.
            what: "an entry carrying a member the tool object does not declare",
            entries: vec![json!({
                "name": "legacy-generator",
                "description": "generated the submitted document",
            })],
            components: vec![json!({
                "type": "application",
                "name": "legacy-generator",
                "description": "generated the submitted document",
            })],
        },
        CarriedOverCase {
            // `null` states no value at a tool entry's members exactly as it
            // does everywhere else in the document, and is accepted.
            what: "an entry whose version states no value",
            entries: vec![json!({ "name": "legacy-generator", "version": Value::Null })],
            components: vec![json!({
                "type": "application",
                "name": "legacy-generator",
                "version": Value::Null,
            })],
        },
        CarriedOverCase {
            // A classification the entry does state is carried over; the scan
            // states one only where the entry does not.
            what: "an entry naming a classification of its own",
            entries: vec![json!({ "name": "legacy-generator", "type": "library" })],
            components: vec![json!({ "type": "library", "name": "legacy-generator" })],
        },
        CarriedOverCase {
            what: "an entry whose type states no value",
            entries: vec![json!({ "name": "legacy-generator", "type": Value::Null })],
            components: vec![json!({ "type": "application", "name": "legacy-generator" })],
        },
        CarriedOverCase {
            what: "two entries, carried over in the order they were submitted",
            entries: vec![
                json!({ "vendor": "Example", "name": "first-generator" }),
                json!({ "name": "second-generator", "version": "0.9" }),
            ],
            components: vec![
                json!({ "type": "application", "publisher": "Example", "name": "first-generator" }),
                json!({ "type": "application", "name": "second-generator", "version": "0.9" }),
            ],
        },
        CarriedOverCase {
            what: "an empty array, naming no tool at all",
            entries: vec![],
            components: vec![],
        },
    ]
}

#[tokio::test]
async fn a_well_typed_tool_entry_is_carried_over_into_the_reports_tool_components() {
    let (_engine, router) = emulator();
    for case in carried_over_cases() {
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
                // The carry-over is a member of the CycloneDX form; the other
                // forms render the findings alone, and are asserted here only
                // to pin that a well-typed entry is accepted in every form.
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
            assert!(
                tools["services"]
                    .as_array()
                    .is_some_and(|services| !services.is_empty()),
                "case {:?}: the scan still reports itself under services, got {tools}",
                case.what
            );
        }
    }
}
