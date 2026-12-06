// SPDX-License-Identifier: CC0-1.0

//! The rules a WRITE of an OpsItem is held to, and how OpsCenter words refusing them —
//! plus what a QUERY of OpsItems reports of the operational data a write persisted.
//!
//! Four rules under test, each applied to both writes of an OpsItem (`CreateOpsItem` and
//! `UpdateOpsItem`) rather than to the one request a recorded unit happened to send:
//!
//! 1. an operational-data key beginning with one of the strings a key may not begin with is
//!    refused `OpsItemInvalidParameterException`, and the refusal NAMES those strings;
//! 2. a `Severity` outside the published range is refused with the sentence stating the
//!    range;
//! 3. a planned or actual workflow time is "supported only for the OpsItem type
//!    /aws/changerequest" (`smithy_query(query="doc", shape="CreateOpsItemRequest",
//!    member="PlannedStartTime")`), so an OpsItem of any other type carrying one is refused;
//! 4. every refusal this service words itself carries the envelope an AWS SDK renders —
//!    ` (Service: AmazonSSM; Status Code: <status>; Error Code: <code>; Request ID: <id>;
//!    Proxy: null)` — whose request id is the one the response itself reports;
//! 5. an `OpsItemSummary`'s `OperationalData` holds the SEARCHABLE entries alone, because
//!    "searchable data means that all users with access to the OpsItem Overview page (as
//!    provided by the DescribeOpsItems API operation) can view and search on the specified
//!    data. Operational data that isn't searchable is only viewable by users who have access
//!    to the OpsItem (as provided by the GetOpsItem API operation)"
//!    (`smithy_query(query="doc", shape="CreateOpsItemRequest", member="OperationalData")`).
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — so nothing reaches into the state struct and every
//! read follows a write.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ops_items::{create_ok, get_ok, minimal};
use crate::parameter_store::{call, error_code, error_message, router};

/// The error class a write of an OpsItem reports a member it may not carry under
/// (`smithy_query(query="operation", operation="CreateOpsItem")`: httpError 400).
const INVALID_PARAMETER: &str = "OpsItemInvalidParameterException";

/// The sentence Systems Manager answers for an operational-data key that begins with one of
/// the strings such a key may not begin with. It NAMES those strings and interpolates
/// nothing of the request, so every rejected key reads the same.
const FORBIDDEN_KEY_SENTENCE: &str = "One or more Operational data keys includes the \
                                      following forbidden strings: '/amazon', '/aws', \
                                      '/amzn', '/ssm', 'amazon', 'aws', 'ssm', or 'amzn'.";

/// Where the SDK envelope that trails such a refusal closes: the proxy field, which an
/// in-process answer came through none of.
const ENVELOPE_TAIL: &str = "; Proxy: null)";

/// The sentence Systems Manager answers for a workflow time an OpsItem's type does not take
/// — fixed text naming the attribute family at fault rather than the member or the value.
const INVALID_WORKFLOW_TIME: &str =
    "Request contains invalid attributes related to planned or actual time";

/// The OpsItem type a planned workflow time may be carried by (the `PlannedStartTime` doc:
/// "currently supported only for the OpsItem type /aws/changerequest").
const CHANGE_REQUEST: &str = "/aws/changerequest";

/// The `OpsItemDataType` that makes an entry part of what a QUERY reports
/// (`smithy_query(query="shape", shape="OpsItemDataType")`: `SearchableString | String`).
const SEARCHABLE: &str = "SearchableString";

/// The other `OpsItemDataType`, whose entries `GetOpsItem` alone reports.
const PLAIN: &str = "String";

/// The envelope a refusal of `code` at `status` must carry, up to the request id it names.
fn envelope_head(status: u16, code: &str) -> String {
    format!(" (Service: AmazonSSM; Status Code: {status}; Error Code: {code}; Request ID: ")
}

/// Assert that `message` is `sentence` followed by the SDK envelope naming `code` at
/// `status`, and answer the request id that envelope states.
fn envelope_of(case: &str, message: &str, sentence: &str, status: u16, code: &str) -> String {
    let head = format!("{sentence}{}", envelope_head(status, code));
    let request_id = message
        .strip_prefix(head.as_str())
        .and_then(|rest| rest.strip_suffix(ENVELOPE_TAIL))
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected {head:?}<request id>{ENVELOPE_TAIL:?}, got {message:?}"
            )
        });
    assert!(
        !request_id.is_empty() && request_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'),
        "case {case}: expected the envelope to name a request id, got {request_id:?}"
    );
    request_id.to_string()
}

/// A create body carrying `member` set to `value` beside the three required members.
fn create_with(title: &str, members: &[(&str, Value)]) -> Value {
    let mut body = minimal(title);
    for (member, value) in members {
        body[*member] = value.clone();
    }
    body
}

/// `CreateOpsItem` of `body`, asserting it was refused 400 with `INVALID_PARAMETER`, and
/// answering the refusal body.
async fn create_refused(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, response) = call(router, "CreateOpsItem", body).await;
    assert_eq!(
        status, 400,
        "case {case}: CreateOpsItem must be refused, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        INVALID_PARAMETER,
        "case {case}: expected {INVALID_PARAMETER}, got {response}"
    );
    response
}

/// `UpdateOpsItem` of `body`, asserting the same.
async fn update_refused(router: &MultiServiceRouter, case: &str, body: &Value) -> Value {
    let (status, response) = call(router, "UpdateOpsItem", body).await;
    assert_eq!(
        status, 400,
        "case {case}: UpdateOpsItem must be refused, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        INVALID_PARAMETER,
        "case {case}: expected {INVALID_PARAMETER}, got {response}"
    );
    response
}

/// An operational-data key beginning with one of the forbidden strings is refused by BOTH
/// writes of an OpsItem, naming `OperationalData` and stating the forbidden strings.
///
/// The rows span the prefixed and unprefixed spellings, a key that is exactly a forbidden
/// string, keys the issue did not cite (`ssmNotes`, `amznTag`) and the casings of a key the
/// service itself defines — the axis the rule generalises over is the KEY, not one value.
#[tokio::test]
async fn a_reserved_operational_data_key_is_refused_with_the_forbidden_strings() {
    let router = router();
    let keys = [
        "awsRunbook",
        "aws",
        "/aws/runbook",
        "amazonTag",
        "/amazon",
        "amznTag",
        "/amzn/notes",
        "ssmNotes",
        "/ssm/notes",
        "AWS/Thing",
        "/AWS/dedup",
    ];

    // The OpsItem an edit is held against: created with no reserved key at all.
    let held = create_ok(&router, "the edited OpsItem", &minimal("An OpsItem to edit")).await;
    let ops_item_id = held["OpsItemId"]
        .as_str()
        .unwrap_or_else(|| panic!("the create reports an OpsItemId, got {held}"))
        .to_string();

    for key in keys {
        let data = json!({ key: { "Value": "whatever", "Type": PLAIN } });
        let response = create_refused(
            &router,
            key,
            &create_with(
                &format!("An OpsItem keyed with {key}"),
                &[("OperationalData", data.clone())],
            ),
        )
        .await;
        assert_eq!(
            response["ParameterNames"],
            json!(["OperationalData"]),
            "case {key}: expected the refusal to name OperationalData, got {response}"
        );
        envelope_of(
            key,
            &error_message(&response),
            FORBIDDEN_KEY_SENTENCE,
            400,
            INVALID_PARAMETER,
        );

        let edited = update_refused(
            &router,
            &format!("an edit adding {key}"),
            &json!({ "OpsItemId": ops_item_id, "OperationalData": data }),
        )
        .await;
        envelope_of(
            &format!("an edit adding {key}"),
            &error_message(&edited),
            FORBIDDEN_KEY_SENTENCE,
            400,
            INVALID_PARAMETER,
        );
    }

    // The OpsItem the edits were held against still carries no operational data at all: a
    // refused write persists nothing.
    let read = get_ok(&router, "the edited OpsItem", &ops_item_id).await;
    assert_eq!(
        read["OperationalData"],
        json!({}),
        "case the edited OpsItem: a refused edit writes nothing, got {read}"
    );
}

/// A `Severity` outside the published options is refused by both writes, with the sentence
/// stating the rule the member is held to — and NOT the submitted value — and the SDK
/// envelope after it.
///
/// The rows are values outside the range on each side of it, a value of another type and a
/// spelling of a severity that is not one — the range itself (`1`..`4`) is pinned as
/// accepted by `all/ops_items.rs`.
#[tokio::test]
async fn a_severity_outside_the_published_range_is_refused_with_the_range() {
    let router = router();
    let held = create_ok(&router, "the edited OpsItem", &minimal("A severity edit")).await;
    let ops_item_id = held["OpsItemId"]
        .as_str()
        .unwrap_or_else(|| panic!("the create reports an OpsItemId, got {held}"))
        .to_string();

    for severity in ["0", "5", "9", "HIGH", "1.0", "01"] {
        // One sentence whatever the rejected value was: the text states the rule and echoes
        // nothing of the request.
        let sentence = "Severity should be a number from 1 to 4.".to_string();
        let created = create_refused(
            &router,
            severity,
            &create_with(
                &format!("An OpsItem at severity {severity}"),
                &[("Severity", json!(severity))],
            ),
        )
        .await;
        assert_eq!(
            created["ParameterNames"],
            json!(["Severity"]),
            "case {severity}: expected the refusal to name Severity, got {created}"
        );
        envelope_of(
            severity,
            &error_message(&created),
            &sentence,
            400,
            INVALID_PARAMETER,
        );

        let edited = update_refused(
            &router,
            &format!("an edit to severity {severity}"),
            &json!({ "OpsItemId": ops_item_id, "Severity": severity }),
        )
        .await;
        envelope_of(
            &format!("an edit to severity {severity}"),
            &error_message(&edited),
            &sentence,
            400,
            INVALID_PARAMETER,
        );
    }

    let read = get_ok(&router, "the edited OpsItem", &ops_item_id).await;
    assert!(
        read.get("Severity").is_none() || read["Severity"].is_null(),
        "case the edited OpsItem: a refused edit leaves it without a severity, got {read}"
    );
}

/// One row of the workflow-time table: the type the OpsItem is of, and which of the planned
/// and actual times the write names.
struct PlannedRow<'a> {
    case: &'a str,
    /// The `OpsItemType` the create names, or `None` to let the create take the default type.
    ops_item_type: Option<&'a str>,
    /// The time members the write carries, in the order the write states them.
    members: &'a [(&'a str, i64)],
    /// The member the refusal must name, or `None` for a write that is served.
    refused_member: Option<&'a str>,
}

/// A planned or actual workflow time is served for a change request and refused for every
/// other OpsItem type, by both writes, naming the member at fault and stating the sentence
/// that class carries.
#[tokio::test]
async fn a_planned_time_is_served_only_for_a_change_request() {
    let router = router();
    let rows = [
        PlannedRow {
            case: "an issue with a planned start",
            ops_item_type: Some("/aws/issue"),
            members: &[("PlannedStartTime", 1_700_000_000)],
            refused_member: Some("PlannedStartTime"),
        },
        PlannedRow {
            case: "an issue with a planned end",
            ops_item_type: Some("/aws/issue"),
            members: &[("PlannedEndTime", 1_700_007_200)],
            refused_member: Some("PlannedEndTime"),
        },
        PlannedRow {
            case: "an issue with an actual start",
            ops_item_type: Some("/aws/issue"),
            members: &[("ActualStartTime", 1_700_000_000)],
            refused_member: Some("ActualStartTime"),
        },
        PlannedRow {
            case: "an issue with an actual end",
            ops_item_type: Some("/aws/issue"),
            members: &[("ActualEndTime", 1_700_003_600)],
            refused_member: Some("ActualEndTime"),
        },
        PlannedRow {
            case: "an insight with both planned times",
            ops_item_type: Some("/aws/insight"),
            members: &[
                ("PlannedStartTime", 1_700_000_000),
                ("PlannedEndTime", 1_700_007_200),
            ],
            refused_member: Some("PlannedStartTime"),
        },
        PlannedRow {
            case: "the default type with a planned start",
            ops_item_type: None,
            members: &[("PlannedStartTime", 1_700_000_000)],
            refused_member: Some("PlannedStartTime"),
        },
        PlannedRow {
            case: "a change request with all four workflow times",
            ops_item_type: Some(CHANGE_REQUEST),
            members: &[
                ("PlannedStartTime", 1_700_000_000),
                ("PlannedEndTime", 1_700_007_200),
                ("ActualStartTime", 1_700_000_000),
                ("ActualEndTime", 1_700_003_600),
            ],
            refused_member: None,
        },
        PlannedRow {
            case: "an issue with no workflow time at all",
            ops_item_type: Some("/aws/issue"),
            members: &[],
            refused_member: None,
        },
    ];

    for row in &rows {
        let mut members: Vec<(&str, Value)> = row
            .members
            .iter()
            .map(|(member, at)| (*member, json!(at)))
            .collect();
        if let Some(ops_item_type) = row.ops_item_type {
            members.push(("OpsItemType", json!(ops_item_type)));
        }
        let body = create_with(&format!("An OpsItem: {}", row.case), &members);
        match row.refused_member {
            Some(member) => {
                let response = create_refused(&router, row.case, &body).await;
                assert_eq!(
                    response["ParameterNames"],
                    json!([member]),
                    "case {}: expected the refusal to name {member}, got {response}",
                    row.case
                );
                envelope_of(
                    row.case,
                    &error_message(&response),
                    INVALID_WORKFLOW_TIME,
                    400,
                    INVALID_PARAMETER,
                );
            }
            None => {
                let created = create_ok(&router, row.case, &body).await;
                let id = created["OpsItemId"].as_str().unwrap_or_default().to_string();
                let read = get_ok(&router, row.case, &id).await;
                for (member, at) in row.members {
                    assert_eq!(
                        read[*member],
                        json!(at),
                        "case {}: expected {member} {at} to round-trip, got {read}",
                        row.case
                    );
                }
            }
        }
    }

    // An EDIT is held to the type the OpsItem already carries, because `UpdateOpsItem`
    // carries no `OpsItemType` member of its own.
    for (case, ops_item_type, refused) in [
        ("an edit of an issue", "/aws/issue", true),
        ("an edit of an insight", "/aws/insight", true),
        ("an edit of a change request", CHANGE_REQUEST, false),
    ] {
        let created = create_ok(
            &router,
            case,
            &create_with(
                &format!("An OpsItem for {case}"),
                &[("OpsItemType", json!(ops_item_type))],
            ),
        )
        .await;
        let id = created["OpsItemId"].as_str().unwrap_or_default().to_string();
        let edit = json!({ "OpsItemId": id, "PlannedStartTime": 1_700_000_000 });
        if refused {
            let response = update_refused(&router, case, &edit).await;
            assert_eq!(
                response["ParameterNames"],
                json!(["PlannedStartTime"]),
                "case {case}: expected the refusal to name PlannedStartTime, got {response}"
            );
            let read = get_ok(&router, case, &id).await;
            assert!(
                read.get("PlannedStartTime").is_none() || read["PlannedStartTime"].is_null(),
                "case {case}: a refused edit writes no planned time, got {read}"
            );
        } else {
            let (status, response) = call(&router, "UpdateOpsItem", &edit).await;
            assert_eq!(
                status, 200,
                "case {case}: the edit must succeed, got {status} {response}"
            );
            let read = get_ok(&router, case, &id).await;
            assert_eq!(
                read["PlannedStartTime"],
                json!(1_700_000_000),
                "case {case}: expected the planned start to round-trip, got {read}"
            );
        }
    }
}

/// One row of the operational-data projection table: the data a write persists, and which of
/// its keys a query may report.
struct DataRow<'a> {
    case: &'a str,
    /// The `(key, value, type)` entries the create carries.
    entries: &'a [(&'a str, &'a str, &'a str)],
}

/// A query reports the SEARCHABLE operational data of an OpsItem and nothing else, while the
/// read of that same OpsItem reports every entry the write persisted — across a create and an
/// edit of it.
#[tokio::test]
async fn a_query_reports_the_searchable_operational_data_alone() {
    let router = router();
    let rows = [
        DataRow {
            case: "one searchable entry beside one that is not",
            entries: &[
                ("/sim2real/searchable", "disk-latency", SEARCHABLE),
                ("plainNote", "first-pass", PLAIN),
            ],
        },
        DataRow {
            case: "searchable entries alone",
            entries: &[
                ("one", "first", SEARCHABLE),
                ("two", "second", SEARCHABLE),
            ],
        },
        DataRow {
            case: "entries that are not searchable at all",
            entries: &[("only", "value", PLAIN)],
        },
        DataRow {
            case: "an entry naming no type beside a searchable one",
            entries: &[("typeless", "value", ""), ("found", "value", SEARCHABLE)],
        },
        DataRow {
            case: "no operational data at all",
            entries: &[],
        },
    ];

    for row in &rows {
        // One source per row, so the query of a row reads its own OpsItem alone.
        let source = format!("sim2real-{}", row.case.replace(' ', "-"));
        let mut data = json!({});
        for (key, value, data_type) in row.entries {
            let mut entry = json!({ "Value": value });
            if !data_type.is_empty() {
                entry["Type"] = json!(data_type);
            }
            data[*key] = entry;
        }
        let mut body = create_with(
            &format!("An OpsItem with {}", row.case),
            &[("OperationalData", data)],
        );
        body["Source"] = json!(source);
        let created = create_ok(&router, row.case, &body).await;
        let id = created["OpsItemId"].as_str().unwrap_or_default().to_string();

        // What the read reports, and what the query reports beside it — before and after an
        // edit that adds one entry of each type.
        for stage in ["after create", "after the edit"] {
            if stage == "after the edit" {
                let (status, response) = call(
                    &router,
                    "UpdateOpsItem",
                    &json!({
                        "OpsItemId": id,
                        "OperationalData": {
                            "editedSearchable": { "Value": "added", "Type": SEARCHABLE },
                            "editedPlain": { "Value": "added", "Type": PLAIN },
                        }
                    }),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {} {stage}: the edit must succeed, got {status} {response}",
                    row.case
                );
            }
            let read = get_ok(&router, row.case, &id).await;
            let held = read["OperationalData"]
                .as_object()
                .unwrap_or_else(|| panic!("case {} {stage}: {read}", row.case))
                .clone();
            let searchable: serde_json::Map<String, Value> = held
                .iter()
                .filter(|(_, value)| value["Type"] == json!(SEARCHABLE))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();

            let (status, response) = call(
                &router,
                "DescribeOpsItems",
                &json!({
                    "OpsItemFilters": [
                        { "Key": "Source", "Operator": "Equal", "Values": [source] }
                    ]
                }),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {} {stage}: the query must succeed, got {status} {response}",
                row.case
            );
            let summaries = response["OpsItemSummaries"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                summaries.len(),
                1,
                "case {} {stage}: the query reports the one OpsItem of this source, got {response}",
                row.case
            );
            assert_eq!(
                summaries[0]["OperationalData"],
                Value::Object(searchable.clone()),
                "case {} {stage}: the summary reports the searchable entries alone, got {}",
                row.case,
                summaries[0]["OperationalData"]
            );
            // And the read still reports EVERY entry the writes sent — the control for the
            // comparison above: the summary is a projection of this map, not a different one.
            let mut sent: Vec<String> = row
                .entries
                .iter()
                .map(|(key, _, _)| (*key).to_string())
                .collect();
            if stage == "after the edit" {
                sent.push("editedSearchable".to_string());
                sent.push("editedPlain".to_string());
            }
            let mut reported: Vec<String> = held.keys().cloned().collect();
            reported.sort();
            sent.sort();
            assert_eq!(
                reported, sent,
                "case {} {stage}: the read reports every entry the writes sent, got {held:?}",
                row.case
            );
        }
    }
}
