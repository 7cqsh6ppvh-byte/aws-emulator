// SPDX-License-Identifier: CC0-1.0

//! How a refused `ScanSbom` CLASSIFIES the failure, end-to-end over HTTP.
//!
//! RULE: a refusal of client input is answered through the service's own
//! modeled error shape with every member the model marks required filled — so
//! the HTTP 400 `ValidationException` body carries the sentence, the
//! `reason` naming the class of defect from the model's own
//! `ValidationExceptionReason` enum, and, where the defect is located at a
//! named member, a `fields` entry naming that member and stating what failed
//! there. The three classifications this operation can draw are the three
//! distinctions the class of defect makes:
//!
//! * nothing the request carries reads as a BOM document at all ->
//!   `CANNOT_PARSE`, with no member to name;
//! * the document STATES a BOM format or revision this operation does not scan
//!   -> `UNSUPPORTED_SBOM_TYPE`, naming the member that states it;
//! * a member is absent where the specification requires it, carries a value it
//!   cannot hold, or holds more than it may -> `FIELD_VALIDATION_FAILED`,
//!   naming that member.
//!
//! The rows differ along what the rule generalises over: the class of defect,
//! the JSON type the request sent, the member that failed (the document's own
//! and a component's), the nesting level it failed at, whether the member is
//! absent or wrongly valued, and the component count.
//!
//! `scan_sbom_refusals.rs` pins the sentence per class and
//! `scan_sbom_refusal_body.rs` the whole document for one request shape; this
//! suite pins the classification and the member list, against the model's own
//! enum (`ops::types::VALIDATION_EXCEPTION_REASON_VALUES`, from
//! `smithy_query(query="shape", shape="ValidationExceptionReason")`).
//!
//! Shares the HTTP helpers of `scan_sbom.rs` through the `super` path the test
//! crate root gives it.

use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Value};
use service_com_amazonaws_inspectorscan_inspectorscan::ops::types::VALIDATION_EXCEPTION_REASON_VALUES;
use std::collections::BTreeSet;

/// The fixed text every input-SBOM refusal's `message` opens with.
const PREFIX: &str = "Input SBOM failed validation: ";

/// The error code the model gives an input refusal.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The classification of a document nothing a BOM can be read out of.
const CANNOT_PARSE: &str = "CANNOT_PARSE";

/// The classification of a document stating a BOM type no scan reads.
const UNSUPPORTED_SBOM_TYPE: &str = "UNSUPPORTED_SBOM_TYPE";

/// The classification of one member whose value failed validation.
const FIELD_VALIDATION_FAILED: &str = "FIELD_VALIDATION_FAILED";

/// The members the modeled `ValidationException` declares
/// (`smithy_query(query="shape", shape="ValidationException")`): nothing else
/// may appear in a refusal body beside the protocol's `__type` discriminator.
const DECLARED_MEMBERS: &[&str] = &["message", "reason", "fields"];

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

/// One row: a `sbom` value, the clause the sentence states for it, the
/// classification the refusal must carry, and the member it must name (none,
/// where the defect is the document itself).
#[derive(Debug)]
struct Case {
    what: &'static str,
    sbom: Value,
    condition: String,
    reason: &'static str,
    field: Option<&'static str>,
}

/// A component whose every member is readable, so a row's defect is the only
/// one in the document.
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

/// A row for a document nothing a BOM is read out of.
fn cannot_parse(what: &'static str, sbom: Value) -> Case {
    Case {
        what,
        sbom,
        condition: INVALID_JSON.to_string(),
        reason: CANNOT_PARSE,
        field: None,
    }
}

/// A row for a document STATING a BOM format or revision no scan reads at
/// `member`.
fn unsupported_type(what: &'static str, sbom: Value, member: &'static str) -> Case {
    Case {
        what,
        sbom,
        condition: invalid_value(member),
        reason: UNSUPPORTED_SBOM_TYPE,
        field: Some(member),
    }
}

/// A row for a `member` that is absent where the specification requires it or
/// carries a value it cannot hold.
fn field_failed(what: &'static str, sbom: Value, member: &'static str) -> Case {
    Case {
        what,
        sbom,
        condition: invalid_value(member),
        reason: FIELD_VALIDATION_FAILED,
        field: Some(member),
    }
}

fn cases() -> Vec<Case> {
    vec![
        // Nothing a BOM document can be read out of: whatever JSON type was
        // sent instead, and JSON too deep to be taken in. No member of a BOM
        // was reached, so none is named.
        cannot_parse("a string document", json!("not-a-cyclonedx-sbom")),
        cannot_parse("an array document", json!([1, 2, 3])),
        cannot_parse("a number document", json!(7)),
        cannot_parse("a boolean document", json!(true)),
        cannot_parse(
            "a document nested deeper than it can be parsed",
            deeply_nested(96),
        ),
        // A document STATING a BOM type this operation does not scan: the
        // format and the revision, each named and each rejected both outright
        // and in the wrong case.
        unsupported_type(
            "a bomFormat naming another SBOM standard",
            json!({ "bomFormat": "SPDX", "specVersion": "1.5", "components": [] }),
            "bomFormat",
        ),
        unsupported_type(
            "a bomFormat in the wrong case",
            json!({ "bomFormat": "cyclonedx", "specVersion": "1.5", "components": [] }),
            "bomFormat",
        ),
        unsupported_type(
            "an earlier CycloneDX revision",
            json!({ "bomFormat": "CycloneDX", "specVersion": "1.4", "components": [] }),
            "specVersion",
        ),
        unsupported_type(
            "a later CycloneDX revision",
            json!({ "bomFormat": "CycloneDX", "specVersion": "1.6", "components": [] }),
            "specVersion",
        ),
        // A member absent where the specification requires it.
        field_failed("an empty document, stating no bomFormat", json!({}), "bomFormat"),
        field_failed(
            "a document stating no specVersion",
            json!({ "bomFormat": "CycloneDX", "components": [] }),
            "specVersion",
        ),
        // A member carrying a value it cannot hold: the document's own members
        // and a component's, at the top level and one level down.
        field_failed(
            "a bomFormat sent as a number",
            json!({ "bomFormat": 1, "specVersion": "1.5", "components": [] }),
            "bomFormat",
        ),
        field_failed(
            "a specVersion sent as a number",
            json!({ "bomFormat": "CycloneDX", "specVersion": 1.5, "components": [] }),
            "specVersion",
        ),
        field_failed(
            "components sent as an object",
            json!({ "bomFormat": "CycloneDX", "specVersion": "1.5", "components": {} }),
            "components",
        ),
        field_failed(
            "a component entry that is not an object",
            bom(vec![json!("left-pad@1.0.0")]),
            "components",
        ),
        field_failed(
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
        field_failed(
            "a component stating no type",
            bom(vec![json!({ "name": "left-pad", "version": "1.0.0" })]),
            "type",
        ),
        field_failed(
            "a component whose type is not a CycloneDX component type",
            bom(vec![json!({
                "type": "package",
                "name": "left-pad",
                "version": "1.0.0",
            })]),
            "type",
        ),
        field_failed(
            "a component whose name is empty",
            bom(vec![json!({ "type": "library", "name": "", "version": "1.0.0" })]),
            "name",
        ),
        field_failed(
            "a purl that is not a package URL",
            bom(vec![json!({
                "type": "library",
                "name": "left-pad",
                "version": "1.0.0",
                "purl": "left-pad@1.0.0",
            })]),
            "purl",
        ),
        field_failed(
            "two components sharing one bom-ref",
            bom(vec![
                component("same", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0"),
                component("same", "minimist", "1.2.5", "pkg:npm/minimist@1.2.5"),
            ]),
            "bom-ref",
        ),
        field_failed(
            "a metadata member sent as a string",
            {
                let mut sbom = bom(vec![clean_component()]);
                sbom["metadata"] = json!("generated by acme");
                sbom
            },
            "metadata",
        ),
        field_failed(
            "a serialNumber sent as a number",
            {
                let mut sbom = bom(vec![clean_component()]);
                sbom["serialNumber"] = json!(42);
                sbom
            },
            "serialNumber",
        ),
        // More entries than the `components` member may hold: the ceiling is a
        // bound on that member, so that member is the one the refusal names,
        // and the clause states the limit rather than the count sent.
        Case {
            what: "one component more than a scan accepts",
            sbom: bom(many_components(COMPONENT_LIMIT + 1)),
            condition: format!("Max number of components exceeded ({COMPONENT_LIMIT})"),
            reason: FIELD_VALIDATION_FAILED,
            field: Some("components"),
        },
    ]
}

/// The modeled members of a refusal body: `__type` is the protocol's error
/// discriminator, not a member of the shape.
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

/// Every class of defect is refused with the modeled shape filled in: the
/// sentence, the classification from the model's own enum, and the member the
/// defect was found at where there is one.
#[tokio::test]
async fn every_refusal_carries_the_modeled_classification() {
    let (_engine, router) = emulator();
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
        assert_eq!(
            response["reason"].as_str(),
            Some(case.reason),
            "case {:?}: expected reason {:?}, got {response}",
            case.what,
            case.reason
        );
        match case.field {
            Some(member) => assert_eq!(
                response["fields"],
                json!([{ "name": member, "message": case.condition }]),
                "case {:?}: expected the failing member {member:?} listed with the clause \
                 {:?}, got {response}",
                case.what,
                case.condition
            ),
            None => assert!(
                response.get("fields").is_none(),
                "case {:?}: a defect located at no member names none, got {response}",
                case.what
            ),
        }
        // Nothing beside the shape's own members, and never the report the call
        // asked for.
        let stated = stated_members(&response);
        let declared: BTreeSet<String> =
            DECLARED_MEMBERS.iter().map(|m| (*m).to_string()).collect();
        assert!(
            stated.is_subset(&declared),
            "case {:?}: a refusal states only the members the model declares \
             {declared:?}, got {stated:?} in {response}",
            case.what
        );
        assert!(
            response.get("sbom").is_none(),
            "case {:?}: a refused call carries no report, got {response}",
            case.what
        );
    }
}

/// Every classification this operation answers is a value the model's own
/// `ValidationExceptionReason` enum declares, so a refusal cannot hand a client
/// a class it has no branch for.
#[test]
fn every_classification_is_one_the_model_declares() {
    let declared: BTreeSet<&str> = VALIDATION_EXCEPTION_REASON_VALUES.iter().copied().collect();
    for reason in [CANNOT_PARSE, UNSUPPORTED_SBOM_TYPE, FIELD_VALIDATION_FAILED] {
        assert!(
            declared.contains(reason),
            "case {reason:?}: expected a value of the model's enum {declared:?}"
        );
    }
}

/// The table drives every classification the handler can answer, so a class no
/// row covers cannot slip past this suite.
#[test]
fn the_table_covers_every_classification() {
    let covered: BTreeSet<&str> = cases().iter().map(|case| case.reason).collect();
    let expected: BTreeSet<&str> =
        [CANNOT_PARSE, UNSUPPORTED_SBOM_TYPE, FIELD_VALIDATION_FAILED]
            .into_iter()
            .collect();
    assert_eq!(
        covered, expected,
        "the table must drive every classification, expected {expected:?}, got {covered:?}"
    );
}

/// A document that IS a CycloneDX 1.5 BOM is still scanned, and its report
/// carries none of a refusal's members: the classification above is reached for
/// defective input only.
#[tokio::test]
async fn a_scanned_document_carries_no_refusal_members() {
    let (_engine, router) = emulator();
    let request = json!({ "sbom": bom(vec![clean_component()]) });
    let (status, response) = post_scan(&router, &request).await;
    assert_eq!(
        status, 200,
        "a minimal valid CycloneDX 1.5 document is scanned, got {status}: {response}"
    );
    for member in DECLARED_MEMBERS.iter().copied().chain(["__type"]) {
        assert!(
            response.get(member).is_none(),
            "a scanned document carries no refusal member, got {member:?} in {response}"
        );
    }
}
