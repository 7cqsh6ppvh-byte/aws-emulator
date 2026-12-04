// SPDX-License-Identifier: CC0-1.0

//! The ONE classification rule of a submitted component's `type`, driven
//! end-to-end at BOTH sites a component of the report is built from.
//!
//! RULE: a submitted object's `type` states the component's classification, and
//! the scan reads it one way wherever a component is built — a `components[]`
//! entry and a deprecated 1.4 `metadata.tools[]` entry alike: a value of the
//! specification's classification enumeration is accepted and carried over into
//! the report as submitted, and a PRESENT value outside that enumeration (one of
//! another JSON type, or a string naming no classification) is refused, HTTP 400
//! `ValidationException`, naming `type`. The two sites differ in ONE thing only:
//! a `components[]` entry must STATE a classification, while a tool entry may
//! state none and is reported under the one a tool is reported under.
//!
//! The rows differ along what the rule generalises over: which classification is
//! stated (every value the enumeration holds), how a value falls outside it
//! (wrong case, a separator the values are not spelled with, a plural, surrounding
//! space, the empty string, each JSON type the member cannot hold) and which of
//! the two component sites carries it.
//!
//! The classification enumeration listed below is the CycloneDX 1.5 schema's
//! `classification` enumeration for a component's `type` member — the table
//! `CYCLONEDX_COMPONENT_TYPES` in `src/ops/scan_sbom.rs` holds, read there
//! through the one accessor both sites read this member with. (`sbom` is a Smithy
//! `document`, so the member is the CycloneDX schema's rather than the model's.)
//!
//! Shares the HTTP helpers of `scan_sbom.rs` and the refusal wording of
//! `scan_sbom_refusals.rs` through the `super` path the test crate root gives
//! them.

use super::scan_sbom::{bom, component, emulator, post_scan};
use super::scan_sbom_refusals::invalid_value;
use serde_json::{json, Value};

/// Every classification the CycloneDX 1.5 `classification` enumeration states
/// for a component's `type`, in the specification's own order.
const CLASSIFICATIONS: &[&str] = &[
    "application",
    "framework",
    "library",
    "container",
    "platform",
    "operating-system",
    "device",
    "device-driver",
    "firmware",
    "file",
    "machine-learning-model",
    "data",
];

/// The classification a tool entry stating none is reported under.
const TOOL_CLASSIFICATION: &str = "application";

/// The output format whose report carries the submitted components, so what the
/// scan read off `type` is visible in the answer.
const CYCLONEDX_FORMAT: &str = "CYCLONE_DX_1_5";

/// A valid document whose single `components[]` entry carries `type` as `stated`
/// (or states no `type` at all, when `stated` is `None`).
fn document_with_component_type(stated: Option<&Value>) -> Value {
    let mut entry = component("ref-clean", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0");
    let object = entry
        .as_object_mut()
        .expect("the component helper builds an object");
    match stated {
        Some(value) => {
            object.insert("type".to_string(), value.clone());
        }
        None => {
            object.remove("type");
        }
    }
    bom(vec![entry])
}

/// A valid document whose deprecated 1.4 `metadata.tools[]` holds one entry
/// carrying `type` as `stated` (or stating no `type` at all).
fn document_with_tool_type(stated: Option<&Value>) -> Value {
    let mut sbom = bom(vec![component(
        "ref-clean",
        "left-pad",
        "1.0.0",
        "pkg:npm/left-pad@1.0.0",
    )]);
    let mut tool = json!({ "name": "legacy-generator", "version": "1.0.0" });
    if let Some(value) = stated {
        tool["type"] = value.clone();
    }
    sbom["metadata"]["tools"] = json!([tool]);
    sbom
}

/// `POST /scan/sbom` for `sbom`, asking for the CycloneDX report.
async fn scan(
    router: &smithy_server_runtime::MultiServiceRouter,
    sbom: Value,
) -> (u16, serde_json::Value) {
    post_scan(
        router,
        &json!({ "sbom": sbom, "outputFormat": CYCLONEDX_FORMAT }),
    )
    .await
}

/// Every classification the specification states is accepted at both component
/// sites and carried over into the report as submitted.
#[tokio::test]
async fn every_stated_classification_is_carried_over_at_both_component_sites() {
    let (_engine, router) = emulator();
    for classification in CLASSIFICATIONS {
        let stated = json!(classification);

        let (status, response) = scan(&router, document_with_component_type(Some(&stated))).await;
        assert_eq!(
            status, 200,
            "case {classification:?} at a components[] entry: expected HTTP 200, got {status}: \
             {response}"
        );
        assert_eq!(
            response["sbom"]["components"][0]["type"].as_str(),
            Some(*classification),
            "case {classification:?} at a components[] entry: expected the classification carried \
             over, got {}",
            response["sbom"]["components"][0]
        );

        let (status, response) = scan(&router, document_with_tool_type(Some(&stated))).await;
        assert_eq!(
            status, 200,
            "case {classification:?} at a tool entry: expected HTTP 200, got {status}: {response}"
        );
        assert_eq!(
            response["sbom"]["metadata"]["tools"]["components"][0]["type"].as_str(),
            Some(*classification),
            "case {classification:?} at a tool entry: expected the classification carried over, \
             got {}",
            response["sbom"]["metadata"]["tools"]["components"][0]
        );
    }
}

/// One row: how the value falls outside the classification enumeration.
struct OutsideCase {
    what: &'static str,
    value: Value,
}

fn outside_cases() -> Vec<OutsideCase> {
    vec![
        // A classification of the enumeration spelled with the separator the
        // values are not spelled with.
        OutsideCase {
            what: "a classification spelled with an underscore",
            value: json!("operating_system"),
        },
        OutsideCase {
            what: "a classification in the wrong case",
            value: json!("Library"),
        },
        OutsideCase {
            what: "a classification pluralised",
            value: json!("libraries"),
        },
        OutsideCase {
            what: "a classification carrying surrounding space",
            value: json!(" framework "),
        },
        OutsideCase {
            what: "a classification of a later specification's own",
            value: json!("cryptographic-asset"),
        },
        OutsideCase {
            what: "the empty string",
            value: json!(""),
        },
        // A value of a JSON type the member cannot hold at all.
        OutsideCase {
            what: "a number",
            value: json!(7),
        },
        OutsideCase {
            what: "a boolean",
            value: json!(true),
        },
        OutsideCase {
            what: "an array of one classification",
            value: json!(["library"]),
        },
        OutsideCase {
            what: "an object naming a classification",
            value: json!({ "classification": "library" }),
        },
    ]
}

/// A value outside the enumeration is refused with the same status and the same
/// sentence whichever of the two component sites carries it.
#[tokio::test]
async fn a_value_outside_the_enumeration_is_refused_the_same_way_at_both_sites() {
    let (_engine, router) = emulator();
    let expected = invalid_value("type");
    for case in outside_cases() {
        let (component_status, component_response) =
            scan(&router, document_with_component_type(Some(&case.value))).await;
        assert_eq!(
            component_status, 400,
            "case {:?} at a components[] entry: expected HTTP 400, got {component_status}: {}",
            case.what, component_response
        );
        assert_eq!(
            component_response["message"].as_str(),
            Some(expected.as_str()),
            "case {:?} at a components[] entry: expected message {expected:?}, got {}",
            case.what,
            component_response
        );

        let (tool_status, tool_response) =
            scan(&router, document_with_tool_type(Some(&case.value))).await;
        assert_eq!(
            tool_status, component_status,
            "case {:?}: a tool entry is refused the status a components[] entry is \
             ({component_status}), got {tool_status}: {tool_response}",
            case.what
        );
        assert_eq!(
            tool_response["message"].as_str(),
            component_response["message"].as_str(),
            "case {:?}: a tool entry is refused the sentence a components[] entry is ({}), got {}",
            case.what,
            component_response["message"],
            tool_response
        );
        assert_eq!(
            tool_response["__type"].as_str(),
            Some("ValidationException"),
            "case {:?} at a tool entry: expected the ValidationException error code, got {}",
            case.what,
            tool_response
        );
    }
}

/// The one thing the two sites differ in: a `components[]` entry must STATE a
/// classification, while a tool entry stating none is reported under the one a
/// tool is reported under.
#[tokio::test]
async fn only_a_components_entry_requires_a_classification_to_be_stated() {
    let (_engine, router) = emulator();
    let expected = invalid_value("type");
    // `null` states no value exactly as an absent member does, at either site.
    for (what, stated) in [
        ("an absent type", None),
        ("a type stating no value", Some(Value::Null)),
    ] {
        let (status, response) = scan(&router, document_with_component_type(stated.as_ref())).await;
        assert_eq!(
            status, 400,
            "case {what:?} at a components[] entry: expected HTTP 400, got {status}: {response}"
        );
        assert_eq!(
            response["message"].as_str(),
            Some(expected.as_str()),
            "case {what:?} at a components[] entry: expected message {expected:?}, got {response}"
        );

        let (status, response) = scan(&router, document_with_tool_type(stated.as_ref())).await;
        assert_eq!(
            status, 200,
            "case {what:?} at a tool entry: expected HTTP 200, got {status}: {response}"
        );
        assert_eq!(
            response["sbom"]["metadata"]["tools"]["components"][0]["type"].as_str(),
            Some(TOOL_CLASSIFICATION),
            "case {what:?} at a tool entry: expected the classification a tool is reported under \
             ({TOOL_CLASSIFICATION:?}), got {}",
            response["sbom"]["metadata"]["tools"]["components"][0]
        );
    }
}
