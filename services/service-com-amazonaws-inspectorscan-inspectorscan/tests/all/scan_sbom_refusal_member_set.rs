// SPDX-License-Identifier: CC0-1.0

//! WHICH members a refused `ScanSbom` body states, end-to-end over HTTP.
//!
//! RULE: this operation refuses client input through its message-only error channel — the
//! HTTP 400 `ValidationException` body states the sentence and NO other member, whatever
//! class of defect the document has and wherever the defect was found. The sentence itself is
//! the fixed text `Input SBOM failed validation: ` followed by the clause for the class of
//! defect, which `scan_sbom_refusals.rs` pins per class.
//!
//! That the model ALSO declares a classifying `reason` and a `fields` list on
//! `ValidationException` (`smithy_query(query="shape", shape="ValidationException")`) does not
//! put them in the body: the service does not state them, and a client that branches on their
//! presence, round-trips the body, or decodes it strictly must behave the same way here as it
//! does against the service.
//!
//! The rows differ along what the rule generalises over: the class of defect (nothing a BOM
//! is read out of, a BOM type no scan reads, a member absent where the specification requires
//! it, a member carrying a value it cannot hold, more components than one scan accepts), the
//! JSON type the request sent, the member that failed (the document's own and a component's),
//! the nesting level it failed at, and the component count. The member set is the SAME for
//! every row — that is the rule — so the rows are what could make it differ.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` through the `super` path the test crate root
//! gives it.

use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// The fixed text every input-SBOM refusal's `message` opens with.
const PREFIX: &str = "Input SBOM failed validation: ";

/// The error code the model gives an input refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The members a refusal body states, beside the protocol's `__type` discriminator: the
/// sentence alone.
const STATED_MEMBERS: &[&str] = &["message"];

/// The members the modeled shape declares that the service does NOT state — the
/// classification and the field list — plus the report a refused call never carries.
const UNSTATED_MEMBERS: &[&str] = &["reason", "fields", "sbom"];

/// The component ceiling the handler enforces, as `scan_sbom_refusals.rs` states it: one past
/// it is refused for the `components` member.
const COMPONENT_LIMIT: usize = 5000;

/// The clause a request carrying no readable BOM document is refused with.
const INVALID_JSON: &str = "Invalid json";

/// The clause a member stating something no scan reads — or holding a value it cannot hold —
/// is refused with.
fn invalid_value(member: &str) -> String {
    format!("Invalid value for \"{member}\"")
}

/// One row: a `sbom` value and the clause the refusal's sentence has to end with for it.
#[derive(Debug)]
struct Case {
    what: &'static str,
    sbom: Value,
    condition: String,
}

/// A component whose every member is readable, so a row's defect is the only one in the
/// document.
fn clean_component() -> Value {
    component("ref-clean", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0")
}

/// A JSON document nested `levels` arrays deep: more than this operation can take in, so
/// nothing of a BOM document is read out of it.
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

/// A row whose clause is the one a document nothing a BOM is read out of gets.
fn cannot_parse(what: &'static str, sbom: Value) -> Case {
    Case {
        what,
        sbom,
        condition: INVALID_JSON.to_string(),
    }
}

/// A row whose clause names `member` — the member stating a BOM type no scan reads, or the one
/// absent or wrongly valued.
fn at_member(what: &'static str, sbom: Value, member: &str) -> Case {
    Case {
        what,
        sbom,
        condition: invalid_value(member),
    }
}

fn cases() -> Vec<Case> {
    vec![
        // Nothing a BOM document can be read out of: whatever JSON type was sent instead, and
        // JSON too deep to be taken in.
        cannot_parse("a string document", json!("not-a-cyclonedx-sbom")),
        cannot_parse("an array document", json!([1, 2, 3])),
        cannot_parse("a number document", json!(7)),
        cannot_parse("a boolean document", json!(true)),
        cannot_parse(
            "a document nested deeper than it can be parsed",
            deeply_nested(96),
        ),
        // A document STATING a BOM type this operation does not scan: the format and the
        // revision, each rejected both outright and in the wrong case.
        at_member(
            "a bomFormat naming another SBOM standard",
            json!({ "bomFormat": "SPDX", "specVersion": "1.5", "components": [] }),
            "bomFormat",
        ),
        at_member(
            "a bomFormat in the wrong case",
            json!({ "bomFormat": "cyclonedx", "specVersion": "1.5", "components": [] }),
            "bomFormat",
        ),
        at_member(
            "an earlier CycloneDX revision",
            json!({ "bomFormat": "CycloneDX", "specVersion": "1.4", "components": [] }),
            "specVersion",
        ),
        at_member(
            "a later CycloneDX revision",
            json!({ "bomFormat": "CycloneDX", "specVersion": "1.6", "components": [] }),
            "specVersion",
        ),
        // A member absent where the specification requires it.
        at_member("an empty document, stating no bomFormat", json!({}), "bomFormat"),
        at_member(
            "a document stating no specVersion",
            json!({ "bomFormat": "CycloneDX", "components": [] }),
            "specVersion",
        ),
        // A member carrying a value it cannot hold: the document's own members and a
        // component's, at the top level and one level down.
        at_member(
            "a bomFormat sent as a number",
            json!({ "bomFormat": 1, "specVersion": "1.5", "components": [] }),
            "bomFormat",
        ),
        at_member(
            "a specVersion sent as a number",
            json!({ "bomFormat": "CycloneDX", "specVersion": 1.5, "components": [] }),
            "specVersion",
        ),
        at_member(
            "components sent as an object",
            json!({ "bomFormat": "CycloneDX", "specVersion": "1.5", "components": {} }),
            "components",
        ),
        at_member(
            "a component entry that is not an object",
            bom(vec![json!("left-pad@1.0.0")]),
            "components",
        ),
        at_member(
            "a nested components member that is not an array",
            bom(vec![json!({
                "type": "application",
                "bom-ref": "ref-app",
                "name": "app",
                "version": "1.0.0",
                "components": { "name": "left-pad" },
            })]),
            "components",
        ),
        at_member(
            "a component stating no type",
            bom(vec![json!({ "name": "left-pad", "version": "1.0.0" })]),
            "type",
        ),
        at_member(
            "a component whose type is not a CycloneDX component type",
            bom(vec![json!({
                "type": "package",
                "name": "left-pad",
                "version": "1.0.0",
            })]),
            "type",
        ),
        at_member(
            "a component whose name is empty",
            bom(vec![json!({ "type": "library", "name": "", "version": "1.0.0" })]),
            "name",
        ),
        at_member(
            "a purl that is not a package URL",
            bom(vec![json!({
                "type": "library",
                "name": "left-pad",
                "version": "1.0.0",
                "purl": "left-pad@1.0.0",
            })]),
            "purl",
        ),
        at_member(
            "two components sharing one bom-ref",
            bom(vec![
                component("same", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0"),
                component("same", "minimist", "1.2.5", "pkg:npm/minimist@1.2.5"),
            ]),
            "bom-ref",
        ),
        at_member(
            "a metadata member sent as a string",
            {
                let mut sbom = bom(vec![clean_component()]);
                sbom["metadata"] = json!("generated by acme");
                sbom
            },
            "metadata",
        ),
        at_member(
            "a serialNumber sent as a number",
            {
                let mut sbom = bom(vec![clean_component()]);
                sbom["serialNumber"] = json!(42);
                sbom
            },
            "serialNumber",
        ),
        // More entries than the `components` member may hold, at the top level and inside an
        // assembly: the clause states the limit rather than the count sent.
        Case {
            what: "one component more than a scan accepts",
            sbom: bom(many_components(COMPONENT_LIMIT + 1)),
            condition: format!("Max number of components exceeded ({COMPONENT_LIMIT})"),
        },
        Case {
            what: "an assembly whose tree is one component over the ceiling",
            sbom: bom(vec![json!({
                "type": "application",
                "bom-ref": "ref-assembly",
                "name": "assembly",
                "version": "1.0.0",
                "components": many_components(COMPONENT_LIMIT),
            })]),
            condition: format!("Max number of components exceeded ({COMPONENT_LIMIT})"),
        },
    ]
}

/// The members of a refusal body itself: `__type` is the protocol's error discriminator, not
/// one of them.
fn stated_members(response: &Value) -> BTreeSet<String> {
    response
        .as_object()
        .map(|body| {
            body.keys()
                .filter(|key| *key != "__type")
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// Every class of defect is refused with HTTP 400 `ValidationException` whose body is the
/// sentence for that class and nothing else.
#[tokio::test]
async fn every_refusal_states_the_sentence_and_no_other_member() {
    let (_engine, router) = emulator();
    let expected_members: BTreeSet<String> =
        STATED_MEMBERS.iter().map(|m| (*m).to_string()).collect();
    for case in cases() {
        let (status, response) = post_scan(&router, &json!({ "sbom": case.sbom })).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected HTTP 400, got {status}: {response}",
            case.what
        );
        assert_eq!(
            response["__type"]
                .as_str()
                .map(|named| named.split('#').next_back().unwrap_or(named)),
            Some(VALIDATION_EXCEPTION),
            "case {:?}: expected the {VALIDATION_EXCEPTION} error code, got {response}",
            case.what
        );
        let expected_message = format!("{PREFIX}{}", case.condition);
        assert_eq!(
            response["message"].as_str(),
            Some(expected_message.as_str()),
            "case {:?}: expected message {expected_message:?}, got {response}",
            case.what
        );
        let stated = stated_members(&response);
        assert_eq!(
            stated, expected_members,
            "case {:?}: expected the members {expected_members:?}, got {stated:?} in {response}",
            case.what
        );
        for member in UNSTATED_MEMBERS {
            assert!(
                response.get(*member).is_none(),
                "case {:?}: a refusal states no {member:?}, got {response}",
                case.what
            );
        }
    }
}

/// The control: a readable CycloneDX 1.5 document is scanned, so the body above is what
/// defective input gets and not what every call gets.
#[tokio::test]
async fn a_scanned_document_carries_no_refusal_member() {
    let (_engine, router) = emulator();
    let request = json!({ "sbom": bom(vec![clean_component()]) });
    let (status, response) = post_scan(&router, &request).await;
    assert_eq!(
        status, 200,
        "a minimal valid CycloneDX 1.5 document is scanned, got {status}: {response}"
    );
    for member in STATED_MEMBERS
        .iter()
        .copied()
        .chain(["__type", "reason", "fields"])
    {
        assert!(
            response.get(member).is_none(),
            "a scanned document carries no refusal member, got {member:?} in {response}"
        );
    }
}
