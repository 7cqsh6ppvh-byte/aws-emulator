// SPDX-License-Identifier: CC0-1.0

//! The WIRE FORM of this service's timestamps, end to end over the real request path —
//! `MultiServiceRouter::dispatch` with `POST /`, `X-Amz-Target: RedshiftServerless.<Op>`
//! and an awsJson1_1 body — so the protocol codec takes part exactly as it does for an SDK
//! client.
//!
//! RULE: a timestamp member whose model declares `@timestampFormat("date-time")` is carried
//! as an RFC 3339 date-time STRING, and a timestamp member whose model declares no format
//! keeps the `awsJson1_1` default, the epoch-seconds NUMBER. The rule is the MEMBER's, not
//! one response's, so it holds wherever that member is reported.
//!
//! Two tests:
//!
//! 1. The list of members the service corrects
//!    (`crate::service::date_time_members::DATE_TIME_MEMBERS`, the one this service's
//!    protocol is built with) is re-derived from the model file itself: every member the
//!    model marks `date-time`, and no other. A refreshed model that adds, drops or
//!    reformats a timestamp member fails here rather than on a client.
//! 2. Every instant this emulator can be driven to report is asserted over the wire, for
//!    each resource KIND that carries one — a namespace, a workgroup and a snapshot — and
//!    through every operation that reports it; and a timestamp member the model marks with
//!    no format keeps the protocol's epoch-seconds number, which `ListSnapshots`'s own
//!    window members are.
//!
//! The namespace and workgroup creation dates are also asserted in
//! `tests/all/namespace_response_fidelity.rs`; what is added here is the member list
//! against the model, and the shapes beyond those two.

use aws_smithy_types::date_time::Format;
use aws_smithy_types::DateTime;
use serde_json::{json, Value};
use service_com_amazonaws_redshiftserverless_redshiftserverless::service::date_time_members::DATE_TIME_MEMBERS;

use crate::namespace_workgroup_lifecycle::{call, create_namespace, create_workgroup, emulator};

/// The model this service is generated from, embedded at compile time so the member list is
/// checked against the model rather than against a copy of it.
const MODEL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-redshiftserverless-redshiftserverless.json"
));

/// The one `@timestampFormat` value this service corrects for.
const DATE_TIME: &str = "date-time";

/// Every `"<namespace>#<Shape>$<member>"` the model marks `@timestampFormat("date-time")`,
/// read out of the model document itself.
fn model_date_time_members() -> Vec<String> {
    let parsed: Value = serde_json::from_str(MODEL).expect("the model document is JSON");
    let shapes = parsed["shapes"]
        .as_object()
        .expect("the model document carries a shapes object");
    let declares_date_time =
        |declaration: &Value| declaration["traits"]["smithy.api#timestampFormat"] == DATE_TIME;
    let mut members: Vec<String> = Vec::new();
    for (shape_id, shape) in shapes {
        // A structure's or a union's members, each named as its member schema is.
        for (member, declaration) in shape["members"].as_object().into_iter().flatten() {
            if declares_date_time(declaration) {
                members.push(format!("{shape_id}${member}"));
            }
        }
        // A list's single element declaration, whose member schema is named `member`.
        if declares_date_time(&shape["member"]) {
            members.push(format!("{shape_id}$member"));
        }
    }
    members.sort();
    members
}

/// A timestamp value asserted to be the RFC 3339 string the model's `date-time` format is.
fn assert_date_time_string(case: &str, value: &Value) {
    let text = value.as_str().unwrap_or_else(|| {
        panic!("case {case:?}: a date-time member must be a string, got {value}")
    });
    DateTime::from_str(text, Format::DateTime).unwrap_or_else(|error| {
        panic!("case {case:?}: {text:?} must be an RFC 3339 date-time: {error}")
    });
}

#[test]
fn the_corrected_member_list_is_the_models_own_date_time_members() {
    let modelled = model_date_time_members();
    let mut declared: Vec<String> = DATE_TIME_MEMBERS
        .iter()
        .map(|member| (*member).to_string())
        .collect();
    declared.sort();
    assert_eq!(
        declared, modelled,
        "the corrected member list must be the model's own `date-time` members; declared \
         {declared:?}, the model marks {modelled:?}"
    );
}

#[tokio::test]
async fn every_modelled_date_time_member_is_a_string_on_the_wire() {
    let router = emulator();

    // A namespace and a workgroup: `Namespace$creationDate` and `Workgroup$creationDate`.
    let namespace = create_namespace(&router, "wire-form-ns").await;
    assert_date_time_string("CreateNamespace namespace", &namespace["creationDate"]);
    let workgroup = create_workgroup(&router, "wire-form-wg", "wire-form-ns").await;
    assert_date_time_string("CreateWorkgroup workgroup", &workgroup["creationDate"]);

    // A snapshot of that namespace: `Snapshot$snapshotCreateTime`, plus
    // `Snapshot$snapshotRetentionStartTime` once the snapshot carries a retention period.
    let (status, created) = call(
        &router,
        "CreateSnapshot",
        json!({
            "namespaceName": "wire-form-ns",
            "snapshotName": "wire-form-snap",
            "retentionPeriod": 7,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateSnapshot expected 200, got {status} with {created}"
    );
    for (case, value) in [
        ("CreateSnapshot snapshotCreateTime", &created["snapshot"]["snapshotCreateTime"]),
        (
            "CreateSnapshot snapshotRetentionStartTime",
            &created["snapshot"]["snapshotRetentionStartTime"],
        ),
    ] {
        assert_date_time_string(case, value);
    }

    // The same snapshot read back and listed: the form belongs to the member, so every
    // reader reports it the same way.
    let (status, read) = call(
        &router,
        "GetSnapshot",
        json!({ "snapshotName": "wire-form-snap" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "GetSnapshot expected 200, got {status} with {read}"
    );
    assert_date_time_string(
        "GetSnapshot snapshotCreateTime",
        &read["snapshot"]["snapshotCreateTime"],
    );
    assert_eq!(
        read["snapshot"]["snapshotCreateTime"], created["snapshot"]["snapshotCreateTime"],
        "a snapshot's create time is stable across reads, got {:?} then {:?}",
        created["snapshot"]["snapshotCreateTime"], read["snapshot"]["snapshotCreateTime"]
    );
    let (status, listed) = call(&router, "ListSnapshots", json!({})).await;
    assert_eq!(
        status, 200,
        "ListSnapshots expected 200, got {status} with {listed}"
    );
    assert_date_time_string(
        "ListSnapshots snapshots[0].snapshotCreateTime",
        &listed["snapshots"][0]["snapshotCreateTime"],
    );

    // A timestamp member the model marks with NO format keeps the protocol's own form, the
    // epoch-seconds number: `ListSnapshots`'s own window members are such members, and a
    // request that submits one as a number is served rather than refused.
    let created_at = listed["snapshots"][0]["snapshotCreateTime"]
        .as_str()
        .and_then(|text| DateTime::from_str(text, Format::DateTime).ok())
        .map(|instant| instant.as_secs_f64())
        .expect("the listed snapshot carries a date-time create time");
    let (status, window) = call(
        &router,
        "ListSnapshots",
        json!({ "namespaceName": "wire-form-ns", "startTime": created_at - 60.0 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListSnapshots with an epoch-seconds startTime expected 200, got {status} with {window}"
    );
    assert_eq!(
        window["snapshots"][0]["snapshotName"], json!("wire-form-snap"),
        "the window must admit the snapshot taken inside it, got {window}"
    );
}
