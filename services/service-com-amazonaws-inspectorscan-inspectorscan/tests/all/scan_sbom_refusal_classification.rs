// SPDX-License-Identifier: CC0-1.0

//! How a refused `ScanSbom` tells one class of defect from another, end-to-end
//! over HTTP.
//!
//! RULE: a refusal of this operation states the class of defect in its SENTENCE
//! and nowhere else — the HTTP 400 `ValidationException` body carries `message`
//! alone — so the clause after the fixed prefix is the whole classification: it
//! names the condition that failed and, where the defect is located at a member
//! of the submitted document, that member as CycloneDX spells it. Two documents
//! failing the same condition at the same member are therefore answered the
//! identical body, however differently they fail it (the member absent, carrying
//! a value it cannot hold, or stating something no scan reads), and two failing
//! at different members are told apart by that clause.
//!
//! The rows differ along what the rule generalises over: the member the defect
//! sits at (the document's own and a component's), the form the defect takes at
//! it, the JSON type sent, the nesting level, and the component count.
//!
//! `scan_sbom_refusals.rs` pins the sentence per class,
//! `scan_sbom_refusal_member_set.rs` the member set over every class and
//! `scan_sbom_refusal_body.rs` the whole document for one request shape.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` through the `super` path the test
//! crate root gives it.

use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// The fixed text every input-SBOM refusal's `message` opens with.
const PREFIX: &str = "Input SBOM failed validation: ";

/// The error code the model gives an input refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The component ceiling the handler enforces, as `scan_sbom_refusals.rs`
/// states it: one past it is refused for the `components` member.
const COMPONENT_LIMIT: usize = 5000;

/// The clause a request carrying no readable BOM document is refused with.
const INVALID_JSON: &str = "Invalid json";

/// The clause a member stating something no scan reads — or holding a value it
/// cannot hold — is refused with.
fn invalid_value(member: &str) -> String {
    format!("Invalid value for \"{member}\"")
}

/// One condition, with the unlike documents that fail it: every one of them is
/// answered the same sentence, and so the same body.
struct Group {
    what: &'static str,
    condition: String,
    documents: Vec<(&'static str, Value)>,
}

/// A component whose every member is readable, so a row's defect is the only one
/// in its document.
fn clean_component() -> Value {
    component("ref-clean", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0")
}

/// A JSON document nested `levels` arrays deep: more than this operation can
/// take in, so nothing of a BOM document is read out of it.
fn deeply_nested(levels: usize) -> Value {
    let mut value = json!({ "bomFormat": "CycloneDX", "specVersion": "1.5" });
    for _ in 0..levels {
        value = Value::Array(vec![value]);
    }
    value
}

/// `count` distinct clean components.
fn many_components(count: usize) -> Vec<Value> {
    (0..count)
        .map(|i| {
            component(
                &format!("ref-{i}"),
                "left-pad",
                "1.0.0",
                "pkg:npm/left-pad@1.0.0",
            )
        })
        .collect()
}

/// A scannable document whose `member` carries `value`: everything else about it
/// is readable, so that member is the only defect in it.
fn with_member(member: &str, value: Value) -> Value {
    let mut sbom = bom(vec![clean_component()]);
    sbom[member] = value;
    sbom
}

fn groups() -> Vec<Group> {
    vec![
        Group {
            what: "nothing a BOM document is read out of",
            condition: INVALID_JSON.to_string(),
            documents: vec![
                ("a string document", json!("not-a-cyclonedx-sbom")),
                ("an array document", json!([1, 2, 3])),
                ("a number document", json!(7)),
                ("a boolean document", json!(true)),
                ("nested deeper than it can be parsed", deeply_nested(96)),
            ],
        },
        Group {
            what: "the document's bomFormat member",
            condition: invalid_value("bomFormat"),
            documents: vec![
                (
                    "naming another SBOM standard",
                    json!({ "bomFormat": "SPDX", "specVersion": "1.5", "components": [] }),
                ),
                (
                    "naming CycloneDX in the wrong case",
                    json!({ "bomFormat": "cyclonedx", "specVersion": "1.5", "components": [] }),
                ),
                ("absent altogether", json!({})),
                (
                    "sent as a number",
                    json!({ "bomFormat": 1, "specVersion": "1.5", "components": [] }),
                ),
            ],
        },
        Group {
            what: "the document's specVersion member",
            condition: invalid_value("specVersion"),
            documents: vec![
                (
                    "naming an earlier CycloneDX revision",
                    json!({ "bomFormat": "CycloneDX", "specVersion": "1.4", "components": [] }),
                ),
                (
                    "naming a later CycloneDX revision",
                    json!({ "bomFormat": "CycloneDX", "specVersion": "1.6", "components": [] }),
                ),
                (
                    "absent altogether",
                    json!({ "bomFormat": "CycloneDX", "components": [] }),
                ),
                (
                    "sent as a number",
                    json!({ "bomFormat": "CycloneDX", "specVersion": 1.5, "components": [] }),
                ),
            ],
        },
        Group {
            what: "the components member",
            condition: invalid_value("components"),
            documents: vec![
                (
                    "sent as an object",
                    json!({ "bomFormat": "CycloneDX", "specVersion": "1.5", "components": {} }),
                ),
                (
                    "carrying an entry that is not an object",
                    bom(vec![json!("left-pad@1.0.0")]),
                ),
                (
                    "nested inside an assembly and not an array",
                    bom(vec![json!({
                        "type": "application",
                        "bom-ref": "ref-app",
                        "name": "app",
                        "version": "1.0.0",
                        "components": { "name": "left-pad" },
                    })]),
                ),
            ],
        },
        Group {
            what: "a component's type member",
            condition: invalid_value("type"),
            documents: vec![
                (
                    "absent altogether",
                    bom(vec![json!({ "name": "left-pad", "version": "1.0.0" })]),
                ),
                (
                    "naming no CycloneDX classification",
                    bom(vec![json!({
                        "type": "package",
                        "name": "left-pad",
                        "version": "1.0.0",
                    })]),
                ),
            ],
        },
        Group {
            what: "a component's name member",
            condition: invalid_value("name"),
            documents: vec![
                (
                    "empty",
                    bom(vec![json!({ "type": "library", "name": "", "version": "1.0.0" })]),
                ),
                (
                    "absent altogether",
                    bom(vec![json!({ "type": "library", "version": "1.0.0" })]),
                ),
            ],
        },
        Group {
            what: "the document's serialNumber member",
            condition: invalid_value("serialNumber"),
            documents: vec![
                ("sent as a number", with_member("serialNumber", json!(42))),
                (
                    "sent as an array",
                    with_member("serialNumber", json!(["urn:uuid:0"])),
                ),
            ],
        },
        Group {
            what: "the document's metadata member",
            condition: invalid_value("metadata"),
            documents: vec![
                (
                    "sent as a string",
                    with_member("metadata", json!("generated by acme")),
                ),
                ("sent as a number", with_member("metadata", json!(7))),
            ],
        },
        Group {
            what: "more components than one scan accepts",
            condition: format!("Max number of components exceeded ({COMPONENT_LIMIT})"),
            documents: vec![
                (
                    "one past the ceiling at the top level",
                    bom(many_components(COMPONENT_LIMIT + 1)),
                ),
                (
                    "one past the ceiling through an assembly",
                    bom(vec![json!({
                        "type": "application",
                        "bom-ref": "ref-assembly",
                        "name": "assembly",
                        "version": "1.0.0",
                        "components": many_components(COMPONENT_LIMIT),
                    })]),
                ),
            ],
        },
    ]
}

/// Every document failing one condition is answered the identical body: the
/// error code and the sentence for that condition, and no member beside it.
#[tokio::test]
async fn one_condition_is_answered_one_body() {
    let (_engine, router) = emulator();
    let expected_members: BTreeSet<String> = ["message"].into_iter().map(str::to_string).collect();
    for group in groups() {
        let expected = json!({
            "__type": VALIDATION_EXCEPTION,
            "message": format!("{PREFIX}{}", group.condition),
        });
        for (form, document) in &group.documents {
            let case = format!("{} {form}", group.what);
            let (status, response) = post_scan(&router, &json!({ "sbom": document })).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status}: {response}"
            );
            let members: BTreeSet<String> = response
                .as_object()
                .map(|body| {
                    body.keys()
                        .filter(|key| *key != "__type")
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                members, expected_members,
                "case {case:?}: expected the members {expected_members:?}, got {members:?} in \
                 {response}"
            );
            assert_eq!(
                response, expected,
                "case {case:?}: expected the body {expected}, got {response}"
            );
        }
    }
}

/// Each condition has its own sentence, so the classification a refusal no
/// longer states as a member is still what the clause says: two defects at
/// different members, or failing different conditions, are told apart.
#[test]
fn every_condition_has_its_own_sentence() {
    let groups = groups();
    let sentences: BTreeSet<String> = groups
        .iter()
        .map(|group| format!("{PREFIX}{}", group.condition))
        .collect();
    assert_eq!(
        sentences.len(),
        groups.len(),
        "each condition states its own sentence, got {sentences:?} for {:?}",
        groups.iter().map(|group| group.what).collect::<Vec<_>>()
    );
}
