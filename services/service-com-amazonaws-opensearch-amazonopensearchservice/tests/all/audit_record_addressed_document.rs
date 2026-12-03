// SPDX-License-Identifier: CC0-1.0

//! WHICH document a transport-layer audit record says the cluster's decision was about, read
//! back out of the CloudWatch Logs group the domain publishes `AUDIT_LOGS` to through that
//! service's own `FilterLogEvents` — so what is asserted is what a reader of the log group
//! sees.
//!
//! The RULE the rows assert, one level above any single route:
//!
//! > A decision of the cluster's transport layer is about an action over RESOURCES, so the
//! > security plugin's record of that decision names the resources it was taken about: the
//! > indexes the action resolved to and, where the request addresses exactly one document of
//! > one index by its own id, that document — the id as the caller named it, not as the path
//! > encoded it. A request that addresses no single document carries no such member. A reader
//! > of the group can therefore tell WHICH document was read, written or removed, while the
//! > record still says nothing about how the request was answered.
//!
//! Without the document, every record of a request about a document reads alike whichever
//! document it was about: a reader waiting for the record of one document's read cannot find
//! it among the group's other records at all.
//!
//! The rows span what the rule generalises over: WHICH document route the request takes (the
//! document itself, the write that must not replace one, the partial update of one), the
//! METHOD it is sent with (a read, a write, an update, a delete), whether the operation found
//! what it addressed (a served read and a missed one), the FORM of the id (a plain one and one
//! whose characters have to be percent-encoded to travel in a path), and the routes that
//! address no single document at all (a search, an index create, the cluster's own health).
//!
//! The harness — the audited domain, the request taken as its master user, and the reader of
//! the delivered records — is the sibling suite's
//! ([`crate::audit_record_transport_requests`]), which states what an audited estate is; this
//! suite adds no second copy of it.

use serde_json::{json, Value};

use crate::audit_record_transport_requests::{
    as_master, audit_records, given_audited_domain, transport_record, ABSENT, DOCUMENT, INDEX,
};
use crate::domain_lifecycle::Emulator;

/// The member a record names the document the decided action was about under, as the security
/// plugin names it.
const DOC_ID: &str = "audit_trace_doc_id";

/// The member a record of a REST-layer decision names the request by, which carries the whole
/// path the caller addressed.
const REST_PATH: &str = "audit_rest_request_path";

/// An id whose characters cannot travel in a path as they are written: a client that keys its
/// documents by anything hierarchical addresses them by exactly such an id, and the record
/// names the id rather than the escapes it travelled as.
const ENCODED_ID: &str = "2026/01#7";

/// That id as a path segment carries it.
const ENCODED_SEGMENT: &str = "2026%2F01%237";

/// One row: the request the domain is driven with, the status it must be answered, and the
/// document the record of the cluster's transport decision must name — `None` for a request
/// that addresses no single document.
struct Row {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    document: Option<&'static str>,
}

/// The rows, in the order they are driven: each later row may address what an earlier one
/// left behind.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a document the index holds, read",
            method: "GET",
            path: format!("/{INDEX}/_doc/{DOCUMENT}"),
            body: None,
            status: 200,
            document: Some(DOCUMENT),
        },
        Row {
            // The same read of an id the index does not hold: the cluster decided alike, so
            // the record names that id just as surely.
            case: "an id the index does not hold, read",
            method: "GET",
            path: format!("/{INDEX}/_doc/{ABSENT}"),
            body: None,
            status: 404,
            document: Some(ABSENT),
        },
        Row {
            case: "a document written under its own id",
            method: "PUT",
            path: format!("/{INDEX}/_doc/second"),
            body: Some(json!({ "title": "another audited document" })),
            status: 201,
            document: Some("second"),
        },
        Row {
            case: "a document created through the route that must not replace one",
            method: "PUT",
            path: format!("/{INDEX}/_create/third"),
            body: Some(json!({ "title": "a created document" })),
            status: 201,
            document: Some("third"),
        },
        Row {
            case: "a document partially updated",
            method: "POST",
            path: format!("/{INDEX}/_update/{DOCUMENT}"),
            body: Some(json!({ "doc": { "title": "an updated document" } })),
            status: 200,
            document: Some(DOCUMENT),
        },
        Row {
            case: "a document deleted",
            method: "DELETE",
            path: format!("/{INDEX}/_doc/second"),
            body: None,
            status: 200,
            document: Some("second"),
        },
        Row {
            // An id that travels percent-encoded: the record names the value the segment
            // stands for.
            case: "an id whose characters travel percent-encoded",
            method: "GET",
            path: format!("/{INDEX}/_doc/{ENCODED_SEGMENT}"),
            body: None,
            status: 404,
            document: Some(ENCODED_ID),
        },
        Row {
            // A read that selects its own documents rather than addressing one.
            case: "a search over the index",
            method: "POST",
            path: format!("/{INDEX}/_search"),
            body: Some(json!({})),
            status: 200,
            document: None,
        },
        Row {
            case: "an index created",
            method: "PUT",
            path: "/invoices".to_string(),
            body: None,
            status: 200,
            document: None,
        },
        Row {
            case: "the cluster's health",
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 200,
            document: None,
        },
    ]
}

/// The member `DOC_ID` of `record`, or `None` where the record does not carry it.
fn named_document(record: &Value) -> Option<&str> {
    record.get(DOC_ID).and_then(Value::as_str)
}

/// The REST record among `records`, which a request admitted by the cluster leaves exactly
/// one of.
fn rest_record(records: &[Value], case: &str) -> Value {
    let rest: Vec<&Value> = records
        .iter()
        .filter(|record| record["audit_request_layer"] == json!("REST"))
        .collect();
    assert_eq!(
        rest.len(),
        1,
        "case {case:?}: expected exactly one REST record, got {records:?}"
    );
    rest[0].clone()
}

/// The records the group took in while `row`'s request was served.
async fn records_of(emulator: &Emulator, host: &str, row: &Row) -> Vec<Value> {
    let before = audit_records(emulator).await.len();
    let answered = as_master(emulator, host, row.method, &row.path, row.body.clone()).await;
    assert_eq!(
        answered.status, row.status,
        "case {:?}: expected HTTP {}, got {} with {:?}",
        row.case, row.status, answered.status, answered.body
    );
    audit_records(emulator).await[before..].to_vec()
}

/// RULE: a transport-layer audit record names the document the decided action was about, where
/// the request addressed exactly one, and names none where it addressed none.
#[tokio::test]
async fn a_transport_audit_record_names_the_document_the_request_addressed() {
    let (emulator, host) = given_audited_domain("audit-doc-subject").await;

    for row in rows() {
        let produced = records_of(&emulator, &host, &row).await;
        let record = transport_record(&produced, row.case);
        assert_eq!(
            named_document(&record),
            row.document,
            "case {:?}: expected the transport record to name the document {:?}, got {record:?}",
            row.case,
            row.document
        );
        // The subject is the TRANSPORT layer's: a decision of the REST layer is about the
        // request itself, which that record names by the path the caller sent.
        let rest = rest_record(&produced, row.case);
        assert_eq!(
            (named_document(&rest), rest.get(REST_PATH).cloned()),
            (None, Some(json!(row.path))),
            "case {:?}: expected the REST record to name the path and no document, got {rest:?}",
            row.case
        );
        // ...and naming the document still says nothing about the answer the request got.
        let members: Vec<String> = record
            .as_object()
            .map(|members| members.keys().cloned().collect())
            .unwrap_or_default();
        assert!(
            members.iter().all(|member| {
                !member.contains("status")
                    && !member.contains("response")
                    && !member.contains("found")
                    && !member.contains("result")
                    && member != "code"
            }),
            "case {:?}: expected no member of the record to name the answer, got {members:?}",
            row.case
        );
    }
}

/// RULE, the consequence a reader of the group depends on: the record of a served read and the
/// record of a missed one are the SAME record outside the time they were taken and the
/// document each addressed — so the document is what tells the two reads apart, and the
/// outcome is not.
#[tokio::test]
async fn the_document_is_all_that_tells_a_served_read_from_a_missed_one() {
    let (emulator, host) = given_audited_domain("audit-doc-outcome").await;

    let mut taken: Vec<(&str, Value)> = Vec::new();
    for (case, id, status) in [
        ("the served read", DOCUMENT, 200_u16),
        ("the missed read", ABSENT, 404),
    ] {
        let row = Row {
            case,
            method: "GET",
            path: format!("/{INDEX}/_doc/{id}"),
            body: None,
            status,
            document: Some(id),
        };
        let produced = records_of(&emulator, &host, &row).await;
        taken.push((case, transport_record(&produced, case)));
    }

    // Every field a record of one run carries its own value of: the instant it was taken and
    // the document the request addressed.
    let volatile = ["@timestamp", DOC_ID];
    let normalised = |record: &Value| {
        let mut copy = record.clone();
        let members = copy.as_object_mut().expect("a record is an object");
        for field in volatile {
            members.remove(field);
        }
        copy
    };
    let [(served_case, served), (missed_case, missed)] = taken.as_slice() else {
        panic!("expected one record per read, got {taken:?}");
    };
    assert_eq!(
        normalised(served),
        normalised(missed),
        "case {served_case:?} against {missed_case:?}: expected the two reads' records to \
         differ only in the time and the document addressed, got {served:?} and {missed:?}"
    );
    assert_eq!(
        (named_document(served), named_document(missed)),
        (Some(DOCUMENT), Some(ABSENT)),
        "case {served_case:?} against {missed_case:?}: expected each record to name the \
         document its own read addressed, got {served:?} and {missed:?}"
    );
}
