// SPDX-License-Identifier: CC0-1.0

//! What the Amazon SQS record envelope a filtered pipe delivers reports for the MESSAGE
//! ATTRIBUTES of the record it was built from.
//!
//! Three crates have to agree for the rule to hold — EventBridge Pipes runs the pipe, Amazon SQS
//! holds the source and the target and publishes each message's attribute digest, IAM holds the
//! role whose policies admit each stage's call — so the suite lives here, and it drives the whole
//! filtered path through the harness of [`crate::pipes_filtered_sqs_delivery`] rather than a
//! second copy of it.
//!
//! RULE: an attribute of a polled message is reported inside the record envelope with exactly the
//! members that attribute carries — its `dataType`, and the value member its type names
//! (`stringValue` for a value that travelled as text, `binaryValue` for one that travelled as
//! bytes) — and with no member for a value the attribute does not carry; the whole envelope
//! reports the record's own identity, so the digest the queue published OVER those attributes is
//! the one the envelope carries.
//!
//! That sibling suite asserts which records a pipe's `FilterCriteria` admit and the envelope's own
//! member set; what is new here is the SHAPE of one attribute inside it, over the attribute forms
//! a send can take, with the differential of the filter still asserted around it — the record no
//! pattern admits reaches no target and both records are consumed from the source.
//!
//! The rows differ along what the rule generalises over: the attribute's declared type (`String`,
//! `Number`, `Binary`), which value member it therefore travels under, how many attributes one
//! record carries (none, one, two of different types), and whether the queue publishes an
//! attribute digest for the record at all.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::pipes_filtered_sqs_delivery::{
    collect_at_least, collect_during, emulator, envelope_of, given_pipe, given_queue, given_role,
    sqs, wait_for_held, Receipt, BUDGET, QUIET, SQS_EVENT_SOURCE,
};

/// The pattern every pipe below filters by: it admits the records whose body spells a document
/// saying `kind: wanted`, and no others.
const ADMITTED_PATTERN: &str = r#"{"body":{"kind":["wanted"]}}"#;

/// The body of the record every row's pipe ADMITS, which is the record whose envelope is read.
const ADMITTED_BODY: &str = r#"{"kind":"wanted","marker":"control"}"#;

/// The body of the record every row's pipe SUPPRESSES, which must reach no target.
const SUPPRESSED_BODY: &str = r#"{"kind":"unwanted","marker":"suppressed"}"#;

/// The visibility timeout each source queue is created with, so a record the pipe took and did not
/// finish with would be seen coming back rather than being invisible for the whole of a row.
const SOURCE_VISIBILITY: &str = "60";

/// The member the digest of a record's message attributes travels under on the envelope.
const ATTRIBUTE_DIGEST: &str = "md5OfMessageAttributes";

/// One message attribute a row's admitted record is sent with, beside the members the envelope has
/// to report it with.
struct Attribute {
    name: &'static str,
    /// The `DataType` the send declares.
    data_type: &'static str,
    /// The `StringValue` the send carries, for an attribute whose value travels as text.
    string: Option<&'static str>,
    /// The `BinaryValue` the send carries, as the base64 a blob travels as in JSON.
    binary: Option<&'static str>,
    /// Exactly the members the envelope must report this attribute with.
    members: &'static [&'static str],
}

/// One row of the table.
struct Row {
    /// The case, which also names the row's pipe and its queues.
    case: &'static str,
    /// The attributes the admitted record is sent with, in name order.
    attributes: &'static [Attribute],
}

/// RULE: see the module docs.
#[tokio::test]
async fn a_delivered_envelope_reports_each_attribute_with_the_members_it_carries() {
    let rows = [
        Row {
            case: "a-string-attribute",
            attributes: &[Attribute {
                name: "probe",
                data_type: "String",
                string: Some("attr-good"),
                binary: None,
                members: &["dataType", "stringValue"],
            }],
        },
        Row {
            // A `Number` attribute travels under the same value member as a `String` one, so the
            // member set follows the value's form and not the declared type.
            case: "a-number-attribute",
            attributes: &[Attribute {
                name: "count",
                data_type: "Number",
                string: Some("42"),
                binary: None,
                members: &["dataType", "stringValue"],
            }],
        },
        Row {
            // A `Binary` attribute's value travels as bytes, so the envelope reports it under
            // `binaryValue` and reports no `stringValue` at all.
            case: "a-binary-attribute",
            attributes: &[Attribute {
                name: "payload",
                data_type: "Binary",
                string: None,
                binary: Some("ZGF0YQ=="),
                members: &["binaryValue", "dataType"],
            }],
        },
        Row {
            // Two attributes of two forms on one record, which is also what the queue computes the
            // attribute digest over.
            case: "two-attributes-of-two-forms",
            attributes: &[
                Attribute {
                    name: "payload",
                    data_type: "Binary",
                    string: None,
                    binary: Some("c2Vjb25k"),
                    members: &["binaryValue", "dataType"],
                },
                Attribute {
                    name: "probe",
                    data_type: "String",
                    string: Some("attr-good"),
                    binary: None,
                    members: &["dataType", "stringValue"],
                },
            ],
        },
        Row {
            // No attribute at all: the envelope reports an empty attribute map, and the queue
            // publishes no attribute digest for such a record, so the envelope carries none.
            case: "no-attribute-at-all",
            attributes: &[],
        },
    ];
    for row in &rows {
        run_row(row).await;
    }
}

/// Keep the table honest: every row is driven by this one body.
async fn run_row(row: &Row) {
    let case = row.case;
    let router = emulator();
    let (source_url, source_arn) =
        given_queue(&router, case, &format!("{case}-src"), Some(SOURCE_VISIBILITY)).await;
    let (target_url, target_arn) = given_queue(&router, case, &format!("{case}-tgt"), None).await;
    let role_arn = given_role(
        &router,
        case,
        &format!("{case}-role"),
        &source_arn,
        &target_arn,
    )
    .await;
    given_pipe(
        &router,
        case,
        &source_arn,
        &target_arn,
        &role_arn,
        None,
        json!({
            "SqsQueueParameters": { "BatchSize": 10 },
            "FilterCriteria": { "Filters": [{ "Pattern": ADMITTED_PATTERN }] },
        }),
    )
    .await;

    // The record no pattern admits goes first, carrying an attribute of its own, so the row's
    // assertion that only one envelope arrives says something about the filter as well.
    let suppressed = send(
        &router,
        case,
        &source_url,
        SUPPRESSED_BODY,
        &[Attribute {
            name: "probe",
            data_type: "String",
            string: Some("attr-bad"),
            binary: None,
            members: &["dataType", "stringValue"],
        }],
    )
    .await;
    let admitted = send(&router, case, &source_url, ADMITTED_BODY, row.attributes).await;

    // Wait for the one delivery the pattern admits, then keep watching: the suppressed record
    // would arrive late, so the quiet window is what makes its absence an answer and not a race.
    let mut delivered = collect_at_least(&router, case, &target_url, 1, BUDGET).await;
    delivered.extend(collect_during(&router, case, &target_url, QUIET).await);
    let envelopes: Vec<Value> = delivered
        .iter()
        .map(|message| envelope_of(case, message))
        .collect();
    let bodies: BTreeSet<String> = envelopes
        .iter()
        .map(|envelope| envelope["body"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        bodies,
        [ADMITTED_BODY.to_string()].into_iter().collect::<BTreeSet<String>>(),
        "case {case:?}: expected exactly the admitted record at the target, got {bodies:?}"
    );
    assert_eq!(
        envelopes.len(),
        1,
        "case {case:?}: expected exactly one delivery, got {envelopes:?}"
    );
    for message in &delivered {
        assert!(
            message["MessageAttributes"].is_null(),
            "case {case:?}: expected the delivery to carry no message attribute of its own, got {}",
            message["MessageAttributes"]
        );
    }
    let envelope = &envelopes[0];

    // The envelope is the ADMITTED record's own: its identity is what the source reported for it,
    // never the suppressed record's and never a value computed here.
    assert_eq!(
        envelope["messageId"].as_str(),
        Some(admitted.message_id.as_str()),
        "case {case:?}: expected the envelope to report the id the send published ({:?}), got \
         {envelope}",
        admitted.message_id
    );
    assert_ne!(
        envelope["messageId"].as_str(),
        Some(suppressed.message_id.as_str()),
        "case {case:?}: the suppressed record's id reached the target: {envelope}"
    );
    assert_eq!(
        envelope["md5OfBody"].as_str(),
        Some(admitted.md5_of_body.as_str()),
        "case {case:?}: expected the envelope to report the body digest the send published \
         ({:?}), got {envelope}",
        admitted.md5_of_body
    );
    assert_eq!(
        envelope["eventSource"].as_str(),
        Some(SQS_EVENT_SOURCE),
        "case {case:?}: expected the envelope to name the Amazon SQS event source, got {envelope}"
    );
    assert_eq!(
        envelope["eventSourceARN"].as_str(),
        Some(source_arn.as_str()),
        "case {case:?}: expected the envelope to name the SOURCE queue, got {envelope}"
    );

    // The DIGEST the queue published over these attributes — present for a record that carries
    // attributes, absent for one that carries none — and then the attributes it covers.
    assert_eq!(
        envelope.get(ATTRIBUTE_DIGEST).and_then(Value::as_str),
        admitted.md5_of_message_attributes.as_deref(),
        "case {case:?}: expected the envelope to report the attribute digest the send published \
         ({:?}), got {envelope}",
        admitted.md5_of_message_attributes
    );
    let reported = envelope["messageAttributes"].as_object().unwrap_or_else(|| {
        panic!("case {case:?}: expected the envelope to report an attribute map, got {envelope}")
    });
    let present: Vec<&str> = reported.keys().map(String::as_str).collect();
    let expected: Vec<&str> = row.attributes.iter().map(|given| given.name).collect();
    assert_eq!(
        present, expected,
        "case {case:?}: expected the envelope to report the attributes {expected:?}, got \
         {envelope}"
    );
    for given in row.attributes {
        let attribute = &envelope["messageAttributes"][given.name];
        let mut members: Vec<&str> = attribute
            .as_object()
            .map(|members| members.keys().map(String::as_str).collect())
            .unwrap_or_default();
        members.sort_unstable();
        assert_eq!(
            members, given.members,
            "case {case:?}: expected the attribute {:?} to carry {:?}, got {attribute}",
            given.name, given.members
        );
        assert_eq!(
            attribute["dataType"].as_str(),
            Some(given.data_type),
            "case {case:?}: expected the attribute {:?} reported as {:?}, got {attribute}",
            given.name,
            given.data_type
        );
        if let Some(text) = given.string {
            assert_eq!(
                attribute["stringValue"].as_str(),
                Some(text),
                "case {case:?}: expected the attribute {:?} to carry the value it was sent with \
                 ({text:?}), got {attribute}",
                given.name
            );
        }
        if let Some(base64) = given.binary {
            assert_eq!(
                attribute["binaryValue"].as_str(),
                Some(base64),
                "case {case:?}: expected the attribute {:?} to carry the bytes it was sent with \
                 ({base64:?}), got {attribute}",
                given.name
            );
        }
    }

    // Both records entered the pipe and the pipe decided about both, so the source is drained of
    // the suppressed record just as it is of the delivered one.
    let held = wait_for_held(&router, case, &source_url, 0, BUDGET).await;
    assert_eq!(
        held, 0,
        "case {case:?}: expected every polled record consumed, the source still holds {held}"
    );
}

/// Send one message carrying `attributes` to the queue at `url`, answered with what Amazon SQS
/// reported for it — the id and digests that record's envelope has to report.
///
/// The sibling suite's own `send` carries one `String` attribute; this one takes the attribute
/// forms the table varies over.
async fn send(
    router: &MultiServiceRouter,
    case: &str,
    url: &str,
    body: &str,
    attributes: &[Attribute],
) -> Receipt {
    let mut request = json!({ "QueueUrl": url, "MessageBody": body });
    if !attributes.is_empty() {
        let mut sent = serde_json::Map::new();
        for attribute in attributes {
            let mut value = json!({ "DataType": attribute.data_type });
            if let Some(text) = attribute.string {
                value["StringValue"] = json!(text);
            }
            if let Some(base64) = attribute.binary {
                value["BinaryValue"] = json!(base64);
            }
            sent.insert(attribute.name.to_string(), value);
        }
        request["MessageAttributes"] = Value::Object(sent);
    }
    let (status, answered) = sqs(router, "SendMessage", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: SendMessage of {body:?} answered {status} {answered}"
    );
    Receipt {
        message_id: answered["MessageId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no MessageId in {answered}"))
            .to_string(),
        md5_of_body: answered["MD5OfMessageBody"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no MD5OfMessageBody in {answered}"))
            .to_string(),
        md5_of_message_attributes: answered["MD5OfMessageAttributes"]
            .as_str()
            .map(str::to_string),
    }
}
