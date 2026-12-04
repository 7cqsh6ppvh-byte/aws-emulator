// SPDX-License-Identifier: CC0-1.0

//! What a refused `ScanSbom` body does NOT depend on, end-to-end over HTTP.
//!
//! RULE: a refusal of this operation reports the failure in the members the modeled shape
//! declares — the HTTP 400 `ValidationException` body carries the sentence, the `reason`
//! classifying the defect and, where the defect is located at a named member, the `fields`
//! entry naming it — and that body is a function of the CLASS of defect alone, so nothing
//! else about the call can add a member to it or change one.
//!
//! The modeled shape is what makes this worth pinning: `ValidationException` declares
//! `message` (required), `reason` (required, an enum) and `fields` (a list of
//! `{name, message}`) —
//! `smithy_query(query="shape", shape="ValidationException,ValidationExceptionField")` — and
//! nothing else, so a body carrying a member outside that set, or one whose classification
//! turned on something other than the defect, would report something the modeled shape cannot
//! state.
//!
//! `scan_sbom_refusals.rs` pins the sentence per class, `scan_sbom_refusal_reason.rs` the
//! member set over that table, `scan_sbom_refusal_classification.rs` the classification per
//! class and `scan_sbom_refusal_body.rs` the whole document for one request shape. This suite
//! varies what the rule says is IRRELEVANT to the body — the
//! `outputFormat` the call asks the report in (absent, and each value the model's own
//! `OutputFormat` enum allows) and the repeat of the same refused call — and requires one
//! body per defect class across all of it.
//!
//! Shares the HTTP helpers of `scan_sbom.rs` through the `super` path the test crate root
//! gives it.

use super::scan_sbom::{bom, component, emulator, post_scan};
use serde_json::{json, Map, Value};
use service_com_amazonaws_inspectorscan_inspectorscan::ops::types::OUTPUT_FORMAT_VALUES;
use smithy_server_runtime::MultiServiceRouter;
use std::collections::BTreeSet;

/// The error code the model gives an input-SBOM refusal, as the protocol's discriminator
/// carries it.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The fixed text every input-SBOM refusal's `message` opens with.
const PREFIX: &str = "Input SBOM failed validation: ";

/// The clause a request carrying no readable BOM document is refused with: the one class of
/// defect that is located at no member of a BOM, so no field list is listed with it.
const INVALID_JSON: &str = "Invalid json";

/// The members the modeled `ValidationException` declares
/// (`smithy_query(query="shape", shape="ValidationException")`): a refusal of this operation
/// states these and nothing beside them, whatever the defect or the call.
const DECLARED_MEMBERS: &[&str] = &["message", "reason", "fields"];

/// One class of defect: a document that fails it, the clause the sentence states, and the
/// classification the refusal carries.
struct Class {
    what: &'static str,
    condition: &'static str,
    reason: &'static str,
    document: Value,
}

/// A component whose every member is readable, so a class's defect is the only one in its
/// document.
fn clean_component() -> Value {
    component("ref-clean", "left-pad", "1.0.0", "pkg:npm/left-pad@1.0.0")
}

/// The classes of defect, one document each — the three the recorded refusals cover (nothing a
/// BOM is read out of, a stated format no scan reads, a required member absent) plus a member
/// carrying a value it cannot hold, at the document level and inside a component.
fn classes() -> Vec<Class> {
    vec![
        Class {
            what: "nothing a BOM document is read out of",
            condition: INVALID_JSON,
            reason: "CANNOT_PARSE",
            document: json!("not-an-sbom"),
        },
        Class {
            what: "a bomFormat naming a standard no scan reads",
            condition: "Invalid value for \"bomFormat\"",
            reason: "UNSUPPORTED_SBOM_TYPE",
            document: json!({ "bomFormat": "SPDX", "specVersion": "1.5", "components": [] }),
        },
        Class {
            what: "a document stating no bomFormat",
            condition: "Invalid value for \"bomFormat\"",
            reason: "FIELD_VALIDATION_FAILED",
            document: json!({ "specVersion": "1.5", "components": [] }),
        },
        Class {
            what: "a specVersion naming another CycloneDX revision",
            condition: "Invalid value for \"specVersion\"",
            reason: "UNSUPPORTED_SBOM_TYPE",
            document: json!({ "bomFormat": "CycloneDX", "specVersion": "1.4", "components": [] }),
        },
        Class {
            what: "a components member carrying a value it cannot hold",
            condition: "Invalid value for \"components\"",
            reason: "FIELD_VALIDATION_FAILED",
            document: json!({ "bomFormat": "CycloneDX", "specVersion": "1.5", "components": {} }),
        },
        Class {
            what: "a component stating no type",
            condition: "Invalid value for \"type\"",
            reason: "FIELD_VALIDATION_FAILED",
            document: bom(vec![json!({ "name": "left-pad", "version": "1.0.0" })]),
        },
    ]
}

/// How a call asked for its report: no `outputFormat` member at all, or one of the values the
/// model's `OutputFormat` enum allows.
fn requested_formats() -> Vec<Option<&'static str>> {
    std::iter::once(None)
        .chain(OUTPUT_FORMAT_VALUES.iter().copied().map(Some))
        .collect()
}

/// The `ScanSbom` request body for `document`, asking for `format` when one is named.
fn request(document: &Value, format: Option<&str>) -> Value {
    let mut body = Map::new();
    body.insert("sbom".to_string(), document.clone());
    if let Some(format) = format {
        body.insert(
            "outputFormat".to_string(),
            Value::String(format.to_string()),
        );
    }
    Value::Object(body)
}

/// Post `document` asking for `format`, assert the refusal states `condition` with the
/// classification `reason` and nothing outside the modeled members, and hand back the whole
/// body so the caller can compare bodies to each other.
async fn refusal(
    router: &MultiServiceRouter,
    case: &str,
    document: &Value,
    format: Option<&str>,
    condition: &str,
    reason: &str,
) -> Value {
    let (status, response) = post_scan(router, &request(document, format)).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status}: {response}"
    );
    assert_eq!(
        response["__type"].as_str(),
        Some(VALIDATION_EXCEPTION),
        "case {case:?}: expected the {VALIDATION_EXCEPTION} error code, got {response}"
    );
    let expected_message = format!("{PREFIX}{condition}");
    assert_eq!(
        response["message"].as_str(),
        Some(expected_message.as_str()),
        "case {case:?}: expected message {expected_message:?}, got {response}"
    );
    assert_eq!(
        response["reason"].as_str(),
        Some(reason),
        "case {case:?}: expected the classification {reason:?}, got {response}"
    );
    // `__type` is the protocol's error discriminator; every other member is one the modeled
    // shape declares, and the optional field list is there exactly when the defect was
    // located at a member — a document nothing was read out of locates it at none.
    let stated: BTreeSet<String> = response
        .as_object()
        .map(|body| {
            body.keys()
                .filter(|key| *key != "__type")
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut expected: BTreeSet<String> =
        ["message", "reason"].into_iter().map(str::to_string).collect();
    if condition != INVALID_JSON {
        expected.insert("fields".to_string());
    }
    assert_eq!(
        stated, expected,
        "case {case:?}: expected the members {expected:?}, got {stated:?} in {response}"
    );
    response
}

/// Whatever report format the call asked for, one defect class is refused with one body: the
/// same sentence, the same classification and the same field list.
#[tokio::test]
async fn a_refusal_body_does_not_depend_on_the_requested_output_format() {
    let (_engine, router) = emulator();
    for class in classes() {
        let mut bodies: Vec<(String, Value)> = Vec::new();
        for format in requested_formats() {
            let case = format!("{} as {}", class.what, format.unwrap_or("no outputFormat"));
            let body = refusal(
                &router,
                &case,
                &class.document,
                format,
                class.condition,
                class.reason,
            )
            .await;
            bodies.push((case, body));
        }
        let (first_case, first) = bodies
            .first()
            .cloned()
            .expect("every class is driven for at least one requested format");
        for (case, body) in &bodies {
            assert_eq!(
                body, &first,
                "case {case:?}: the body of a {:?} refusal is the body case {first_case:?} \
                 got, expected {first}, got {body}",
                class.what
            );
        }
    }
}

/// A repeat of the same refused call is answered the identical body: a refusal accrues nothing
/// a later one could report, so no member appears on the second attempt that was absent on the
/// first.
#[tokio::test]
async fn repeating_a_refused_call_answers_the_identical_body() {
    let (_engine, router) = emulator();
    for class in classes() {
        let case = format!("{} (first attempt)", class.what);
        let first = refusal(
            &router,
            &case,
            &class.document,
            None,
            class.condition,
            class.reason,
        )
        .await;
        for attempt in 2..=3 {
            let case = format!("{} (attempt {attempt})", class.what);
            let again = refusal(
                &router,
                &case,
                &class.document,
                None,
                class.condition,
                class.reason,
            )
            .await;
            assert_eq!(
                again, first,
                "case {case:?}: a repeat is answered the identical body, expected {first}, \
                 got {again}"
            );
        }
    }
}

/// The control: a readable CycloneDX 1.5 document is still scanned in every format the model
/// allows, so the bodies above are what defective input gets and not what every call gets.
#[tokio::test]
async fn a_readable_document_is_scanned_in_every_requested_format() {
    let (_engine, router) = emulator();
    let document = bom(vec![clean_component()]);
    for format in requested_formats() {
        let case = format.unwrap_or("no outputFormat");
        let (status, response) = post_scan(&router, &request(&document, format)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: a readable CycloneDX 1.5 document is scanned, got {status}: \
             {response}"
        );
        for member in DECLARED_MEMBERS.iter().copied().chain(["__type"]) {
            assert!(
                response.get(member).is_none(),
                "case {case:?}: a scanned document carries no refusal member, got {member:?} \
                 in {response}"
            );
        }
    }
}
