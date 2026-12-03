// SPDX-License-Identifier: CC0-1.0

//! How this service states a constraint one of a COLLECTION's elements, or one of a MAP's
//! values, broke.
//!
//! The rule: such a failure is reported ONCE, at the COLLECTION MEMBER the request carried,
//! and states what every element of it has to satisfy — the element shape's WHOLE declared
//! constraint set, nested inside `Member must satisfy constraint: [ … ]` for a list and
//! `Map value must satisfy constraint: [ … ]` for a map, with no value — rather than one error
//! per constraint at the offending element's own position
//! (`<collection>.<1-based position>.member`, `<map member>.<key>`). So one collection
//! breaking several of its element shape's constraints, in however many of its elements, is
//! ONE validation error about one member, and the count the envelope states follows.
//!
//! Two members' clauses are stated in the order AWS states them: ascending by member path,
//! rather than in the order the validating walk reached them, which is the input shape's own
//! member order.
//!
//! Three more rules about the SUBJECT of a clause ride along here, each holding for the
//! members the recordings name it for: the log-group filter of the anomaly-detector listing
//! QUOTES the value it rejected, a BLANK subscription-filter destination is reported as the
//! null the service treats one as, and the field-index filter of the log-group listing is
//! held to — and states — the character class the LIVE service admits, which is wider than the
//! model snapshot's.
//!
//! Every expected message below is BUILT from the rule (the envelope over the clause over the
//! element set) rather than transcribed, so a row can only pass by stating the set the model
//! declares for that member's elements. Each set is cited from the shape it is declared on.
//! The rows span the class the rule generalises over: list members and map members, elements
//! of six different shapes, a collection nested inside a structure element, one offending
//! element and two, one broken constraint and several, and the values the same members carry
//! inside their constraints, which are served.

use serde_json::{json, Value};

use crate::harness::Logs;

/// The code the delivery, scheduled-query and configuration-template operations declare for a
/// refusal — the only refusal shape in their modelled error set.
const VALIDATION: &str = "ValidationException";

/// The code every other operation below declares: CloudWatch Logs' own error for a parameter
/// it will not accept.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// An ARN-typed member this service declares no constraint on (`Arn` carries neither
/// `@length` nor `@pattern`), so a row about another member is refused for THAT member alone.
const SOME_ARN: &str = "arn:aws:logs:eu-west-2:000000000000:delivery-destination:probe";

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

/// The clause a LIST member is refused with for a constraint its ELEMENTS broke: the member,
/// and the element shape's whole set nested in the element-set wrapper, with no value.
fn element_set_clause(member: &str, requirements: &[String]) -> String {
    format!(
        "Value at '{member}' failed to satisfy constraint: Member must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The clause a MAP member is refused with for a constraint its VALUES broke.
fn map_value_set_clause(member: &str, requirements: &[String]) -> String {
    format!(
        "Value at '{member}' failed to satisfy constraint: Map value must satisfy constraint: \
         [{}]",
        requirements.join(", ")
    )
}

/// The envelope one clause is wrapped in.
fn one(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The constraint set `AccountIds`' elements are held to. Source: the model's `AccountId`
/// shape (`@length` 12..12, `@pattern ^\d{12}$`), the element of `AccountIds`.
fn account_id_set() -> Vec<String> {
    vec![max_length(12), min_length(12), pattern(r"^\d{12}$")]
}

/// The constraint set `DeliverySourceNames`' and `DeliveryDestinationNames`' elements are held
/// to. Source: the model's `DeliverySourceName` and `DeliveryDestinationName` shapes
/// (`@length` 1..60, `@pattern ^[\w-]*$`), whose published expression drops the anchors.
fn delivery_name_set() -> Vec<String> {
    vec![max_length(60), min_length(1), pattern(r"[\w-]*")]
}

/// The constraint set `RecordFields`' elements are held to. Source: the model's `FieldHeader`
/// shape (`@length` 1..64, no `@pattern`), the element of `RecordFields`.
fn record_field_set() -> Vec<String> {
    vec![max_length(64), min_length(1)]
}

/// The constraint set `TagKeyList`'s elements are held to. Source: the model's `TagKey` shape
/// (`@length` 1..128, `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$`).
fn tag_key_set() -> Vec<String> {
    vec![
        max_length(128),
        min_length(1),
        pattern(r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]+)$"),
    ]
}

/// The constraint set `LogTypes`' elements are held to. Source: the model's `LogType` shape
/// (`@length` 1..255, `@pattern ^[\w]*$`), whose published expression drops the anchors.
fn log_type_set() -> Vec<String> {
    vec![max_length(255), min_length(1), pattern(r"[\w]*")]
}

/// The constraint set a `Tags` map's VALUES are held to. Source: the model's `TagValue` shape
/// (`@length` 0..256, `@pattern ^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`).
fn tag_value_set() -> Vec<String> {
    vec![
        max_length(256),
        min_length(0),
        pattern(r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$"),
    ]
}

/// The constraint set a `DeliverySourceConfiguration` map's VALUES are held to. Source: the
/// model's `DeliverySourceConfigurationValue` shape (`@length` 1..255, no `@pattern`).
fn delivery_source_configuration_set() -> Vec<String> {
    vec![max_length(255), min_length(1)]
}

/// The constraint set a `TagFilter`'s `values` list is held to. Source: the model's
/// `TagFilterValue` shape (`@length` 0..259,
/// `@pattern ^!?\*?([\p{L}\p{Z}\p{N}_.:/=+\-@]*)\*?$`).
fn tag_filter_value_set() -> Vec<String> {
    vec![
        max_length(259),
        min_length(0),
        pattern(r"^!?\*?([\p{L}\p{Z}\p{N}_.:/=+\-@]*)\*?$"),
    ]
}

/// One refused request: the member under test, the body, the code the served operation
/// declares and the whole message the rule requires.
struct Case {
    name: &'static str,
    operation: &'static str,
    body: Value,
    code: &'static str,
    message: String,
}

/// Every row: one collection whose contents break a constraint, across the operations,
/// element shapes and collection kinds the rule holds for.
fn cases() -> Vec<Case> {
    vec![
        // A LIST of constrained strings, on two operations that reach the same shape: one
        // element too short AND outside the pattern is ONE error naming the member.
        Case {
            name: "an account identifier of a summary listing, too short for its shape",
            operation: "ListAggregateLogGroupSummaries",
            body: json!({"groupBy": "DATA_SOURCE_NAME_AND_TYPE", "accountIdentifiers": ["1"]}),
            code: INVALID_PARAMETER,
            message: one(&element_set_clause("accountIdentifiers", &account_id_set())),
        },
        Case {
            name: "an account identifier of a log-group listing, not all digits",
            operation: "DescribeLogGroups",
            body: json!({"accountIdentifiers": ["00000000000x"]}),
            code: INVALID_PARAMETER,
            message: one(&element_set_clause("accountIdentifiers", &account_id_set())),
        },
        // TWO offending elements of one list, each breaking a different constraint: still one
        // validation error about one member.
        Case {
            name: "two offending account identifiers in one list",
            operation: "DescribeLogGroups",
            body: json!({"accountIdentifiers": ["1", "00000000000x"]}),
            code: INVALID_PARAMETER,
            message: one(&element_set_clause("accountIdentifiers", &account_id_set())),
        },
        // An element at a position far from the first, which the walk would have named by
        // index.
        Case {
            name: "the thirty-first record field of a delivery create",
            operation: "CreateDelivery",
            body: json!({
                "deliverySourceName": "a-source",
                "deliveryDestinationArn": SOME_ARN,
                "recordFields": (0..30)
                    .map(|index| format!("field-{index}"))
                    .chain(std::iter::once("f".repeat(65)))
                    .collect::<Vec<_>>(),
            }),
            code: VALIDATION,
            message: one(&element_set_clause("recordFields", &record_field_set())),
        },
        Case {
            name: "an empty record field of a delivery create",
            operation: "CreateDelivery",
            body: json!({
                "deliverySourceName": "a-source",
                "deliveryDestinationArn": SOME_ARN,
                "recordFields": [""],
            }),
            code: VALIDATION,
            message: one(&element_set_clause("recordFields", &record_field_set())),
        },
        // The same rule on a list whose element shape publishes its expression UNANCHORED.
        Case {
            name: "a delivery source name of a delivery listing, outside its class",
            operation: "DescribeDeliveries",
            body: json!({"deliverySourceNames": ["not a valid name!"]}),
            code: VALIDATION,
            message: one(&element_set_clause(
                "deliverySourceNames",
                &delivery_name_set(),
            )),
        },
        Case {
            name: "a delivery destination name of a destination listing, past its maximum",
            operation: "DescribeDeliveryDestinations",
            body: json!({"names": ["n".repeat(61)]}),
            code: VALIDATION,
            message: one(&element_set_clause("names", &delivery_name_set())),
        },
        Case {
            name: "a tag key of an untag, past its maximum",
            operation: "UntagResource",
            body: json!({"resourceArn": SOME_ARN, "tagKeys": ["k".repeat(129)]}),
            code: INVALID_PARAMETER,
            message: one(&element_set_clause("tagKeys", &tag_key_set())),
        },
        Case {
            name: "a log type of a configuration-template listing, outside its class",
            operation: "DescribeConfigurationTemplates",
            body: json!({"logTypes": ["ACCESS-LOGS"]}),
            code: VALIDATION,
            message: one(&element_set_clause("logTypes", &log_type_set())),
        },
        // A MAP, whose VALUES are the constrained half: the clause names the map member and
        // never the key the request chose.
        Case {
            name: "a tag value of a tagging call, past its maximum",
            operation: "TagResource",
            body: json!({"resourceArn": SOME_ARN, "tags": {"owner": "v".repeat(257)}}),
            code: INVALID_PARAMETER,
            message: one(&map_value_set_clause("tags", &tag_value_set())),
        },
        Case {
            name: "a tag value of a delivery create, outside its class",
            operation: "CreateDelivery",
            body: json!({
                "deliverySourceName": "a-source",
                "deliveryDestinationArn": SOME_ARN,
                "tags": {"owner": "not a tag value!"},
            }),
            code: VALIDATION,
            message: one(&map_value_set_clause("tags", &tag_value_set())),
        },
        Case {
            name: "a delivery source configuration value, below its minimum",
            operation: "PutDeliverySource",
            body: json!({
                "name": "a-source",
                "resourceArn": SOME_ARN,
                "logType": "ACCESS_LOGS",
                "deliverySourceConfiguration": {"samplingRate": ""},
            }),
            code: VALIDATION,
            message: one(&map_value_set_clause(
                "deliverySourceConfiguration",
                &delivery_source_configuration_set(),
            )),
        },
        Case {
            name: "two offending entries of one configuration map",
            operation: "PutDeliverySource",
            body: json!({
                "name": "a-source",
                "resourceArn": SOME_ARN,
                "logType": "ACCESS_LOGS",
                "deliverySourceConfiguration": {
                    "samplingRate": "",
                    "another.key": "v".repeat(256),
                },
            }),
            code: VALIDATION,
            message: one(&map_value_set_clause(
                "deliverySourceConfiguration",
                &delivery_source_configuration_set(),
            )),
        },
        // A collection NESTED inside a structure element of another list: the clause is
        // stated at the nested member, at the position the walk reached its holder.
        Case {
            name: "a tag filter's value, nested inside a structure element",
            operation: "ListLogGroups",
            body: json!({
                "logGroupTags": [{"key": "owner", "values": ["v".repeat(260)]}],
            }),
            code: INVALID_PARAMETER,
            message: one(&element_set_clause(
                "logGroupTags.1.member.values",
                &tag_filter_value_set(),
            )),
        },
    ]
}

/// RULE: a constraint one of a collection's elements, or one of a map's values, broke is
/// stated ONCE at the collection member, with the whole set its contents have to satisfy.
#[tokio::test]
async fn a_collections_contents_are_refused_at_the_collection_member() {
    let logs = Logs::new();
    for case in cases() {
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
/// are refused for what their collections held rather than for the member they name.
#[tokio::test]
async fn a_collection_inside_its_constraints_is_served() {
    let logs = Logs::new();
    // (case, operation, body) — one value at each end of an element's bounds, and one list
    // with no element at all.
    let served: Vec<(&str, &str, Value)> = vec![
        (
            "an account identifier of exactly twelve digits",
            "DescribeLogGroups",
            json!({"accountIdentifiers": ["000000000000"]}),
        ),
        (
            "no account identifier at all",
            "DescribeLogGroups",
            json!({"accountIdentifiers": []}),
        ),
        (
            "delivery source names at either length bound",
            "DescribeDeliveries",
            json!({"deliverySourceNames": ["a", "n".repeat(60)]}),
        ),
        (
            "a tag filter value at its maximum",
            "ListLogGroups",
            json!({"logGroupTags": [{"key": "owner", "values": ["v".repeat(259)]}]}),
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

/// RULE: two members' clauses are stated in ascending order of the member path, whatever
/// order the input shape declares them in.
#[tokio::test]
async fn two_members_are_stated_in_ascending_member_order() {
    let logs = Logs::new();
    // `DescribeConfigurationTemplatesRequest` declares `logTypes` BEFORE `limit`, so the
    // walk reaches them in that order; the refusal states `limit` first.
    let (code, message) = logs
        .refusal(
            "DescribeConfigurationTemplates",
            &json!({"logTypes": [""], "limit": 0}),
        )
        .await;
    assert_eq!(
        code, VALIDATION,
        "expected {VALIDATION}, got {code} / {message:?}"
    );
    let expected = format!(
        "2 validation errors detected: Value at 'limit' failed to satisfy constraint: Member \
         must have value greater than or equal to 1; {}",
        element_set_clause("logTypes", &log_type_set())
    );
    assert_eq!(
        message, expected,
        "expected {expected:?}, got {message:?}"
    );
}

/// RULE: the field-index filter of a log-group listing is held to the character class the LIVE
/// service admits — every letter, mark, number, punctuation, symbol and space separator —
/// which is the class a refusal of one states, and which is WIDER than the model snapshot's
/// `^[\.\-_/#A-Za-z0-9]+$`.
#[tokio::test]
async fn a_field_index_name_is_held_to_the_published_character_class() {
    let logs = Logs::new();

    // The published set: the model's `@length` 1..512 over that class.
    let published = vec![
        max_length(512),
        min_length(1),
        pattern(r"[\p{L}\p{M}\p{N}\p{P}\p{S}\p{Zs}]+"),
    ];
    let expected = one(&element_set_clause("fieldIndexNames", &published));

    // Admitted: names the snapshot's narrower class does not hold — a space, an at sign, a
    // non-ASCII letter, a bracket — and a name at the maximum length.
    for (case, names) in [
        ("a plain name", vec!["level".to_string()]),
        (
            "a name carrying a space, an at sign and a bracket",
            vec!["@message detail[0]".to_string()],
        ),
        ("a non-ASCII name", vec!["caf\u{e9}-niveau".to_string()]),
        ("a name at the maximum length", vec!["n".repeat(512)]),
        (
            "the most field indexes one listing may require",
            (0..20).map(|index| format!("field-{index}")).collect(),
        ),
    ] {
        let (status, parsed) = logs
            .call("ListLogGroups", &json!({"fieldIndexNames": names}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing served, got {status} {parsed}"
        );
    }

    // Refused with that very set: a name outside the class, one past the maximum, and an
    // empty one.
    for (case, names) in [
        ("a name carrying a control character", vec!["tab\there".to_string()]),
        ("a name one past the maximum", vec!["n".repeat(513)]),
        ("an empty name", vec![String::new()]),
    ] {
        let (code, message) = logs
            .refusal("ListLogGroups", &json!({"fieldIndexNames": names}))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {code} / {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The list's own modelled `@length` (1..20) still holds, stated at the member.
    let names: Vec<String> = (0..21).map(|index| format!("field-{index}")).collect();
    let (code, message) = logs
        .refusal("ListLogGroups", &json!({"fieldIndexNames": names}))
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case too many field indexes: expected {INVALID_PARAMETER}, got {code} / {message:?}"
    );
    let bound = one(&format!(
        "Value at 'fieldIndexNames' failed to satisfy constraint: {}",
        max_length(20)
    ));
    assert_eq!(
        message, bound,
        "case too many field indexes: expected {bound:?}, got {message:?}"
    );
}

/// RULE: the subject of a clause names the position alone everywhere but the members the
/// recordings state otherwise for — the anomaly-detector listing's log-group filter, which
/// QUOTES the value it rejected, and the subscription-filter destination, whose BLANK value is
/// reported as the null the service treats one as.
#[tokio::test]
async fn the_members_with_a_subject_of_their_own_state_it() {
    let logs = Logs::new();

    // The log-group filter: the value is quoted, whichever value it is.
    for rejected in [
        "arn:aws:logs:eu-west-2:000000000000:log-group:probe:*",
        "not an*arn",
        "{}",
    ] {
        let (code, message) = logs
            .refusal(
                "ListLogAnomalyDetectors",
                &json!({"filterLogGroupArn": rejected}),
            )
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {rejected:?}: expected {INVALID_PARAMETER}, got {code} / {message:?}"
        );
        let expected = one(&format!(
            "Value '{rejected}' at 'filterLogGroupArn' failed to satisfy constraint: {}",
            pattern(r"[\w#+=/:,.@-]*")
        ));
        assert_eq!(
            message, expected,
            "case {rejected:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The subscription-filter destination: a blank value is reported as the null it is,
    // never as the length bound it failed.
    let (code, message) = logs
        .refusal(
            "PutSubscriptionFilter",
            &json!({
                "logGroupName": "subject/probe",
                "filterName": "probe",
                "filterPattern": "",
                "destinationArn": "",
            }),
        )
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case a blank destination: expected {INVALID_PARAMETER}, got {code} / {message:?}"
    );
    let expected = one(
        "Value null at 'destinationArn' failed to satisfy constraint: Member must not be null",
    );
    assert_eq!(
        message, expected,
        "case a blank destination: expected {expected:?}, got {message:?}"
    );

    // Every other member states the position alone: the same blank value at another
    // required member of the same shape.
    let (code, message) = logs
        .refusal(
            "PutSubscriptionFilter",
            &json!({
                "logGroupName": "subject/probe",
                "filterName": "",
                "filterPattern": "",
                "destinationArn": SOME_ARN,
            }),
        )
        .await;
    assert_eq!(
        code, INVALID_PARAMETER,
        "case a blank filter name: expected {INVALID_PARAMETER}, got {code} / {message:?}"
    );
    let expected = one(&format!(
        "Value at 'filterName' failed to satisfy constraint: {}",
        min_length(1)
    ));
    assert_eq!(
        message, expected,
        "case a blank filter name: expected {expected:?}, got {message:?}"
    );
}
