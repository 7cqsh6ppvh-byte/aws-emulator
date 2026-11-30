// SPDX-License-Identifier: CC0-1.0

//! The submitted `serialNumber`, read once: the CycloneDX report the scan
//! renders and the scan the audit store records state the SAME reading of that
//! member.
//!
//! One rule: the member is a string naming the BOM instance, so a document that
//! carries one of another JSON type is refused before anything is scanned, a
//! member absent or present as `null` states no instance name, and the value a
//! document does state is the one both the rendered report and the recorded scan
//! answer with — the report stamping its own content-derived `urn:uuid:` serial
//! exactly when the document names no instance (none, or an empty name, which
//! identifies nothing).
//!
//! The rows differ along the FORM the member takes — absent, `null`, a URN, an
//! opaque non-URN name, an empty name — and each is driven through both paths:
//! the `CYCLONE_DX_1_5` report (which carries the serial on the wire) and the
//! `INSPECTOR` report (which does not, so only the recorded scan shows what was
//! read).
//!
//! Shares the HTTP helpers of `scan_sbom.rs` and the refusal wording of
//! `scan_sbom_refusals.rs` through the `super` path the test crate root gives
//! them.

use super::scan_sbom::{bom, component, emulator, post_scan};
use super::scan_sbom_refusals::invalid_value;
use serde_json::{json, Value};
use service_com_amazonaws_inspectorscan_inspectorscan::state::{
    ComAmazonawsInspectorscanInspectorscanState, OutputFormat,
};

/// The two `outputFormat` values this suite drives every row through: the one
/// whose report carries `serialNumber` and one whose report does not.
const FORMATS: [(&str, OutputFormat); 2] = [
    ("CYCLONE_DX_1_5", OutputFormat::CycloneDx15),
    ("INSPECTOR", OutputFormat::Inspector),
];

/// A component the advisory data rules on, so every row is a document the scan
/// reports on rather than one it refuses for its components.
fn scannable_component() -> Value {
    component("ref-lodash", "lodash", "4.17.20", "pkg:npm/lodash@4.17.20")
}

/// A valid CycloneDX 1.5 document whose `serialNumber` member is `value`, or
/// which carries no such member at all when `value` is `None`.
fn document_with_serial(value: Option<Value>) -> Value {
    let mut sbom = bom(vec![scannable_component()]);
    if let Some(value) = value {
        sbom["serialNumber"] = value;
    }
    sbom
}

/// One row: the `serialNumber` the document carries, what the one reading of
/// that member yields, and whether the report preserves it.
struct SerialCase {
    what: &'static str,
    /// The member as sent; `None` means the document carries no such member.
    sent: Option<Value>,
    /// The instance name the member states: what the recorded scan must carry.
    read: Option<&'static str>,
    /// Does the document name an instance the report preserves? When it does
    /// not, the report stamps its own `urn:uuid:` serial.
    names_an_instance: bool,
}

/// The forms the member can take, each read the one way.
fn serial_cases() -> Vec<SerialCase> {
    vec![
        SerialCase {
            what: "no serialNumber member",
            sent: None,
            read: None,
            names_an_instance: false,
        },
        SerialCase {
            what: "serialNumber present as null",
            sent: Some(Value::Null),
            read: None,
            names_an_instance: false,
        },
        SerialCase {
            // The form CycloneDX writes an instance name in.
            what: "a urn:uuid serialNumber",
            sent: Some(json!("urn:uuid:3e671687-395b-41f5-a30f-a58921a69b79")),
            read: Some("urn:uuid:3e671687-395b-41f5-a30f-a58921a69b79"),
            names_an_instance: true,
        },
        SerialCase {
            // Any string is a name: the member is typed a string, not a URN.
            what: "an opaque non-URN serialNumber",
            sent: Some(json!("bom-instance-7")),
            read: Some("bom-instance-7"),
            names_an_instance: true,
        },
        SerialCase {
            // Present, so it is what the document states, but it identifies
            // nothing — so the report stamps its own.
            what: "an empty serialNumber",
            sent: Some(json!("")),
            read: Some(""),
            names_an_instance: false,
        },
    ]
}

#[tokio::test]
async fn the_report_and_the_recorded_scan_state_one_reading_of_the_submitted_serial_number() {
    for case in serial_cases() {
        for (wire_format, recorded_format) in FORMATS {
            // A fresh emulator per case, so the audit store holds exactly the
            // record this request wrote.
            let (engine, router) = emulator();
            let sbom = document_with_serial(case.sent.clone());
            let (status, response) = post_scan(
                &router,
                &json!({ "sbom": sbom, "outputFormat": wire_format }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?} ({wire_format}): expected HTTP 200, got {status}: {response}",
                case.what
            );

            // The rendered report, for the format that carries the member.
            if recorded_format == OutputFormat::CycloneDx15 {
                let reported = response["sbom"]["serialNumber"].as_str();
                if case.names_an_instance {
                    assert_eq!(
                        reported, case.read,
                        "case {:?} ({wire_format}): the report must preserve the submitted \
                         serial number, got {:?}",
                        case.what, reported
                    );
                } else {
                    assert!(
                        reported.is_some_and(|serial| serial.starts_with("urn:uuid:")),
                        "case {:?} ({wire_format}): a document naming no instance must be \
                         stamped a urn:uuid serial number, got {:?}",
                        case.what,
                        reported
                    );
                }
            }

            // The recorded scan, which is the other path that reads the member.
            let store = engine.state::<ComAmazonawsInspectorscanInspectorscanState>();
            let store = store.lock();
            let scans = store.scans();
            assert_eq!(
                scans.len(),
                1,
                "case {:?} ({wire_format}): one scan must be recorded, got {scans:?}",
                case.what
            );
            let record = scans[0];
            assert_eq!(
                record.output_format, recorded_format,
                "case {:?} ({wire_format}): the recorded scan names the format it answered, \
                 got {:?}",
                case.what, record.output_format
            );
            assert_eq!(
                record.sbom_serial_number.as_deref(),
                case.read,
                "case {:?} ({wire_format}): the recorded scan must carry the one reading of \
                 the submitted serial number, got {:?}",
                case.what,
                record.sbom_serial_number
            );
        }
    }
}

/// The non-string forms of the member: refused for the member they are, for
/// every `outputFormat`, before either reading path runs — so no scan is
/// recorded either.
#[tokio::test]
async fn a_serial_number_of_another_json_type_is_refused_and_records_no_scan() {
    let mistyped: Vec<(&str, Value)> = vec![
        ("a number", json!(42)),
        ("a boolean", json!(true)),
        ("an object", json!({ "uuid": "x" })),
        ("an array", json!(["urn:uuid:0"])),
    ];
    for (what, value) in mistyped {
        for (wire_format, _) in FORMATS {
            let (engine, router) = emulator();
            let sbom = document_with_serial(Some(value.clone()));
            let (status, response) = post_scan(
                &router,
                &json!({ "sbom": sbom, "outputFormat": wire_format }),
            )
            .await;
            assert_eq!(
                status, 400,
                "case {what:?} ({wire_format}): expected HTTP 400, got {status}: {response}"
            );
            assert_eq!(
                response["message"].as_str(),
                Some(invalid_value("serialNumber").as_str()),
                "case {what:?} ({wire_format}): expected message {:?}, got {response}",
                invalid_value("serialNumber")
            );

            let store = engine.state::<ComAmazonawsInspectorscanInspectorscanState>();
            let store = store.lock();
            let scans = store.scans();
            assert!(
                scans.is_empty(),
                "case {what:?} ({wire_format}): a refused document records no scan, \
                 got {scans:?}"
            );
        }
    }
}
