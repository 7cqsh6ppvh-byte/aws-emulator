// SPDX-License-Identifier: CC0-1.0

//! WHERE a constraint declared on the CONTENTS of a collection is stated, and WHAT it states,
//! for the contents whose constraint is an ENUMERATED VALUE SET or a MAP VALUE's whole set.
//!
//! RULE: a constraint declared on the ELEMENT shape of a list member, or on the VALUE shape of
//! a map member, is stated ONCE at the CONTAINER MEMBER the request carried — never at the
//! element's own position (`<member>.<1-based position>.member`) nor under the key the caller
//! chose (`<member>.<key>`) — and it states every requirement that element or value shape
//! declares, nested inside `Member must satisfy constraint: [ … ]` for a list and
//! `Map value must satisfy constraint: [ … ]` for a map, rather than the one requirement the
//! offending value happened to miss. So the member path a refusal reports is a path the
//! request contains, it does not vary with caller data, and a caller is told what every element
//! or value of that collection has to satisfy.
//!
//! The rule is about the shape the constraint is DECLARED on, so a constraint broken by a
//! MEMBER OF A STRUCTURE nested inside a list is not covered by it: that member has a position
//! of its own and keeps it ([`a_structure_member_nested_in_a_list_keeps_its_element_path`]).
//!
//! `tests/all/collection_constraint_set_clauses.rs` states the same rule over element shapes
//! whose set is a `@length` and a `@pattern`; the rows here span what it generalises over
//! beyond that — the ENUMERATED set, across every list-of-enum member this service's inputs
//! declare and the three refusal codes they answer under, and a MAP whose value shape declares
//! three constraints of which only one fails, over keys of several forms. Every expected
//! message is BUILT from the rule rather than transcribed, and each constraint set is cited
//! from the shape that declares it.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so what is
//! asserted here is what a client reads off the wire.

use serde_json::{json, Value};

use crate::harness::Logs;

/// CloudWatch Logs' own error for a parameter it will not accept, which every operation below
/// but the scheduled-query read declares.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The refusal error the scheduled-query family declares instead — the only refusal shape in
/// its modelled error set.
const VALIDATION: &str = "ValidationException";

/// `cloudwatchlogs#ImportStatus` as this service states it. Source:
/// `smithy_query(query="shape", shape="ImportStatus")` — declared `IN_PROGRESS`, `CANCELLED`,
/// `COMPLETED`, `FAILED`, published in this order.
const IMPORT_STATUS_SET: &str = "IN_PROGRESS, COMPLETED, CANCELLED, FAILED";

/// `cloudwatchlogs#IndexCategory` as this service states it. Source:
/// `smithy_query(query="shape", shape="IndexCategory")` — declared `DEFAULT`, `CUSTOM`, `AUTO`,
/// `INACTIVE`.
const INDEX_CATEGORY_SET: &str = "DEFAULT, INACTIVE, AUTO, CUSTOM";

/// `cloudwatchlogs#ExecutionStatus` as this service states it. Source:
/// `smithy_query(query="shape", shape="ExecutionStatus")` — declared `Running`, `InvalidQuery`,
/// `Complete`, `Failed`, `Timeout`.
const EXECUTION_STATUS_SET: &str = "Timeout, InvalidQuery, Complete, Failed, Running";

/// The log group the rows that name one address.
const GROUP: &str = "container-member-clauses";

/// An `importId` in the form an import id is written in, so a row about the status filter is
/// not refused for the form of the id it names.
const IMPORT_ID: &str = "7c1b9b3e-0000-4000-8000-00000000000c";

/// The requirement a value longer than `characters` failed.
fn max_length(characters: usize) -> String {
    format!("Member must have length less than or equal to {characters}")
}

/// The requirement a value shorter than `characters` failed.
fn min_length(characters: usize) -> String {
    format!("Member must have length greater than or equal to {characters}")
}

/// The requirement a value outside `expression` failed.
fn pattern(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The requirement a value outside an enum's admissible set failed, around the set as this
/// service lists it.
fn enum_value_set(values: &str) -> String {
    format!("Member must satisfy enum value set: [{values}]")
}

/// The whole message a LIST member is refused with for a constraint its ELEMENTS broke: the
/// envelope over one clause at that member, with the element shape's whole set nested in the
/// element-set wrapper and no value stated.
fn element_set_message(member: &str, requirements: &[String]) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: Member \
         must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The whole message a MAP member is refused with for a constraint its VALUES broke.
fn map_value_set_message(member: &str, requirements: &[String]) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: Map \
         value must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The constraint set a `Tags` map's VALUES are held to. Source: the model's `TagValue` shape
/// (`@length` 0..256, `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`), the value of `Tags`.
fn tag_value_set() -> Vec<String> {
    vec![
        max_length(256),
        min_length(0),
        pattern(r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$"),
    ]
}

/// A `tags` map as a request carries it, built from `(key, value)` pairs so a case can state a
/// key no JSON literal spells conveniently — a dotted one, or one at the key shape's maximum.
fn tag_map(entries: &[(String, String)]) -> Value {
    Value::Object(
        entries
            .iter()
            .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            .collect(),
    )
}

/// One refused request: the body, the code the served operation declares, and the whole
/// message the rule requires.
struct Case {
    name: &'static str,
    operation: &'static str,
    body: Value,
    code: &'static str,
    message: String,
}

/// Every list member of this service's inputs whose ELEMENT shape is an enum, each over the
/// ways an element can miss that set: an unknown value, a declared value in the wrong case, the
/// empty string, an offending element after an admitted one (which the walk reports at position
/// two), and two offending elements at once.
///
/// Source: the model — `ImportStatusList` (`DescribeImportTaskBatches$batchImportStatus`),
/// `IndexCategories` (`DescribeFieldIndexes$indexCategories`) and `ExecutionStatusList`
/// (`GetScheduledQueryHistory$executionStatuses`) are the list shapes whose member targets an
/// enum, as `smithy_query(query="shape", …)` of each states.
fn enum_element_cases() -> Vec<Case> {
    let import_set = element_set_message(
        "batchImportStatus",
        &[enum_value_set(IMPORT_STATUS_SET)],
    );
    let category_set =
        element_set_message("indexCategories", &[enum_value_set(INDEX_CATEGORY_SET)]);
    let execution_set =
        element_set_message("executionStatuses", &[enum_value_set(EXECUTION_STATUS_SET)]);
    vec![
        Case {
            name: "an import batch status no enum value spells",
            operation: "DescribeImportTaskBatches",
            body: json!({"importId": IMPORT_ID, "batchImportStatus": ["NOT_A_STATUS"]}),
            code: INVALID_PARAMETER,
            message: import_set.clone(),
        },
        Case {
            name: "an import batch status in the wrong case",
            operation: "DescribeImportTaskBatches",
            body: json!({"importId": IMPORT_ID, "batchImportStatus": ["in_progress"]}),
            code: INVALID_PARAMETER,
            message: import_set.clone(),
        },
        Case {
            name: "an empty import batch status",
            operation: "DescribeImportTaskBatches",
            body: json!({"importId": IMPORT_ID, "batchImportStatus": [""]}),
            code: INVALID_PARAMETER,
            message: import_set.clone(),
        },
        Case {
            name: "an offending import batch status at the second position",
            operation: "DescribeImportTaskBatches",
            body: json!({
                "importId": IMPORT_ID,
                "batchImportStatus": ["IN_PROGRESS", "NOT_A_STATUS"],
            }),
            code: INVALID_PARAMETER,
            message: import_set.clone(),
        },
        Case {
            name: "two offending import batch statuses in one list",
            operation: "DescribeImportTaskBatches",
            body: json!({
                "importId": IMPORT_ID,
                "batchImportStatus": ["NOT_A_STATUS", "nor-this-one"],
            }),
            code: INVALID_PARAMETER,
            message: import_set,
        },
        Case {
            name: "an index category no enum value spells",
            operation: "DescribeFieldIndexes",
            body: json!({"logGroupIdentifiers": [GROUP], "indexCategories": ["NOT_A_CATEGORY"]}),
            code: INVALID_PARAMETER,
            message: category_set.clone(),
        },
        Case {
            name: "an index category in the wrong case",
            operation: "DescribeFieldIndexes",
            body: json!({"logGroupIdentifiers": [GROUP], "indexCategories": ["default"]}),
            code: INVALID_PARAMETER,
            message: category_set.clone(),
        },
        Case {
            name: "an offending index category after two admitted ones",
            operation: "DescribeFieldIndexes",
            body: json!({
                "logGroupIdentifiers": [GROUP],
                "indexCategories": ["DEFAULT", "AUTO", "NOT_A_CATEGORY"],
            }),
            code: INVALID_PARAMETER,
            message: category_set.clone(),
        },
        Case {
            name: "two offending index categories in one list",
            operation: "DescribeFieldIndexes",
            body: json!({
                "logGroupIdentifiers": [GROUP],
                "indexCategories": ["inactive", "NOT_A_CATEGORY"],
            }),
            code: INVALID_PARAMETER,
            message: category_set,
        },
        Case {
            name: "an execution status no enum value spells",
            operation: "GetScheduledQueryHistory",
            body: json!({
                "identifier": "container-member-query",
                "startTime": 0,
                "endTime": 1,
                "executionStatuses": ["NOT_A_STATUS"],
            }),
            code: VALIDATION,
            message: execution_set.clone(),
        },
        Case {
            name: "an execution status in the wrong case",
            operation: "GetScheduledQueryHistory",
            body: json!({
                "identifier": "container-member-query",
                "startTime": 0,
                "endTime": 1,
                "executionStatuses": ["RUNNING"],
            }),
            code: VALIDATION,
            message: execution_set.clone(),
        },
        Case {
            name: "an offending execution status after an admitted one",
            operation: "GetScheduledQueryHistory",
            body: json!({
                "identifier": "container-member-query",
                "startTime": 0,
                "endTime": 1,
                "executionStatuses": ["Complete", "NOT_A_STATUS"],
            }),
            code: VALIDATION,
            message: execution_set,
        },
    ]
}

/// RULE: an enumerated value set declared on a list's ELEMENT shape is stated once at the LIST
/// member, inside the element-set wrapper — whatever the offending element was, wherever in the
/// list it sat, and however many of them there were.
#[tokio::test]
async fn an_enum_element_set_is_stated_once_at_the_list_member() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    for case in enum_element_cases() {
        let (code, message) = logs.refusal(case.operation, &case.body).await;
        assert_eq!(
            code, case.code,
            "case {:?}: expected {}, got {code} / {message:?}",
            case.name, case.code
        );
        assert_eq!(
            message, case.message,
            "case {:?}: expected {:?}, got {message:?}",
            case.name, case.message
        );
    }
}

/// The same members carrying values their element shapes ADMIT are served, so the rows above
/// are refused for what their lists held rather than for the member they name.
#[tokio::test]
async fn a_list_of_admitted_enum_values_is_served() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
    // (case, operation, body) — one admitted value, several, and no element at all.
    let served: Vec<(&str, &str, Value)> = vec![
        (
            "one index category",
            "DescribeFieldIndexes",
            json!({"logGroupIdentifiers": [GROUP], "indexCategories": ["DEFAULT"]}),
        ),
        (
            "every index category the enum declares",
            "DescribeFieldIndexes",
            json!({
                "logGroupIdentifiers": [GROUP],
                "indexCategories": ["DEFAULT", "INACTIVE", "AUTO", "CUSTOM"],
            }),
        ),
        (
            "no index category at all",
            "DescribeFieldIndexes",
            json!({"logGroupIdentifiers": [GROUP], "indexCategories": []}),
        ),
    ];
    for (case, operation, body) in served {
        let (status, parsed) = logs.call(operation, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the request served, got {status} {parsed}"
        );
    }
}

/// RULE: the constraints a MAP's VALUE shape declares are stated once at the MAP member, all of
/// them, and the key the caller chose reaches the message nowhere.
#[tokio::test]
async fn a_map_values_whole_declared_set_is_stated_once_at_the_map_member() {
    let logs = Logs::new();
    let expected = map_value_set_message("tags", &tag_value_set());
    // (case, the tag entries the request carries) — a value outside the pattern, one past the
    // maximum, a key carrying dots (the separator a member path is spelled with), a key at the
    // key shape's own maximum, and two offending entries at once.
    let rows: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            "a value outside the character class",
            vec![("team".to_string(), "no*pe".to_string())],
        ),
        (
            "a value past the maximum",
            vec![("team".to_string(), "v".repeat(257))],
        ),
        (
            "a dotted key",
            vec![("a.dotted.key".to_string(), "no*pe".to_string())],
        ),
        (
            "a key at its own maximum",
            vec![("k".repeat(128), "no*pe".to_string())],
        ),
        (
            "two offending entries",
            vec![
                ("one".to_string(), "no*pe".to_string()),
                ("two".to_string(), "v".repeat(257)),
            ],
        ),
    ];
    for (index, (case, entries)) in rows.into_iter().enumerate() {
        let body = json!({
            "logGroupName": format!("tagged/group-{index}"),
            "tags": tag_map(&entries),
        });
        let (code, message) = logs.refusal("CreateLogGroup", &body).await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {code} / {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        for (key, _value) in &entries {
            assert!(
                !message.contains(key.as_str()),
                "case {case:?}: the key {key:?} must not reach the message, got {message:?}"
            );
        }
    }

    // A map whose values its value shape ADMITS is served, so the rows above are refused for
    // what the map held: a value at the minimum length (zero characters) and one at the
    // maximum.
    let served = json!({
        "logGroupName": "tagged/served",
        "tags": tag_map(&[
            ("empty".to_string(), String::new()),
            ("full".to_string(), "v".repeat(256)),
        ]),
    });
    let (status, parsed) = logs.call("CreateLogGroup", &served).await;
    assert_eq!(
        status, 200,
        "case an admitted tag map: expected the create served, got {status} {parsed}"
    );
}

/// RULE (the other side of it): a constraint broken by a MEMBER OF A STRUCTURE nested inside a
/// list is declared on that member, not on the list's element shape, so it keeps the position
/// the walk reported it at and is stated without the element-set wrapper.
#[tokio::test]
async fn a_structure_member_nested_in_a_list_keeps_its_element_path() {
    let logs = Logs::new();
    // `ListLogGroups$logGroupTags` is a list of `TagFilter` structures whose `key` member
    // targets `TagFilterKey` (`@length` 1..128), so a key past that maximum breaks a constraint
    // of the STRUCTURE's member. Source: `smithy_query(query="shape", shape="TagFilter")`.
    // (case, the filters the request carries, the position the clause names)
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "an over-long key in the first filter",
            json!([{"key": "k".repeat(129), "values": []}]),
            "logGroupTags.1.member.key",
        ),
        (
            "an over-long key in the second filter",
            json!([
                {"key": "owner", "values": []},
                {"key": "k".repeat(129), "values": []},
            ]),
            "logGroupTags.2.member.key",
        ),
    ];
    for (case, filters, path) in rows {
        let (code, message) = logs
            .refusal("ListLogGroups", &json!({"logGroupTags": filters}))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {code} / {message:?}"
        );
        let expected = format!(
            "1 validation error detected: Value at '{path}' failed to satisfy constraint: {}",
            max_length(128)
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}
