// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHAT a constraint refusal of this service states: where a constraint
//! broken by one ELEMENT of a collection is reported, which requirements one clause lists,
//! which values a clause states, and which code and sentence a SURFACE words a refusal of its
//! own with.
//!
//! The rules under test, one suite each:
//!
//! * a constraint broken by an element of a collection is stated ONCE at the collection
//!   member, carrying every requirement the ELEMENT shape declares inside
//!   `Member must satisfy constraint: [ … ]` — so two offending elements, and one element
//!   outside two of its constraints, are one validation error about one member;
//! * a member carrying a PREFIX of a log name is held to its own modelled bound and reported
//!   with the constraint clause, while a member carrying a NAME keeps the service's own
//!   sentence for the bound it holds both log names to;
//! * the data-protection delete PRE-FLIGHTS its `logGroupIdentifier` as a log group name or an
//!   ARN, and words each with the sentence and the code that class carries;
//! * the generic resource-tagging surface refuses an ARN outside the form its member declares
//!   with its own fixed sentence, whichever of the three operations was called;
//! * `GetLogObject` STATES the value submitted at the member it refuses, where every other
//!   refusal of this service names the position alone;
//! * a `status` filter is held to the set the service publishes for `QueryStatus`, which is
//!   the set the refusal lists and the set the read admits;
//! * EVERY constraint a value breaks is reported, each in its own clause;
//! * a `recordFields` selection naming one field twice is refused by the create and by the
//!   configuration update alike.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a message
//! a handler does not actually answer cannot pass. Each table spans what its rule generalises
//! over (the operation, the member, the collection's depth, the form of the value), rather
//! than the one request any single report cites, which is one row of each.

use serde_json::{json, Value};

use crate::harness::{Logs, REGION};

/// The code CloudWatch Logs answers when a parameter is specified incorrectly.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The code the newer families answer a request-validation failure with.
const VALIDATION: &str = "ValidationException";

/// The log group the rows that need one name.
const GROUP: &str = "/clause/rules";

/// The element constraint set `AccountId` declares (`@length` 12..12, `@pattern ^\d{12}$`).
const ACCOUNT_ID_SET: &str = "Member must satisfy constraint: [Member must have length less than \
                              or equal to 12, Member must have length greater than or equal to \
                              12, Member must satisfy regular expression pattern: ^\\d{12}$]";

/// The element constraint set `TagKey` declares (`@length` 1..128 and its class).
const TAG_KEY_SET: &str = "Member must satisfy constraint: [Member must have length less than or \
                           equal to 128, Member must have length greater than or equal to 1, \
                           Member must satisfy regular expression pattern: \
                           ^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]+)$]";

/// The element constraint set `ResourceType` declares (`@length` 1..255 and its class, whose
/// expression this service publishes unanchored).
const RESOURCE_TYPE_SET: &str = "Member must satisfy constraint: [Member must have length less \
                                 than or equal to 255, Member must have length greater than or \
                                 equal to 1, Member must satisfy regular expression pattern: \
                                 [\\w-_]*]";

/// The element constraint set `WithKey` declares: its `@length` minimum alone.
const WITH_KEY_SET: &str =
    "Member must satisfy constraint: [Member must have length greater than or equal to 1]";

/// The element constraint set `LogStreamName` declares (`@length` 1..512 and its class, which
/// this service publishes unanchored).
const LOG_STREAM_NAME_SET: &str = "Member must satisfy constraint: [Member must have length less \
                                   than or equal to 512, Member must have length greater than \
                                   or equal to 1, Member must satisfy regular expression \
                                   pattern: [^:*]*]";

/// The element constraint set `LogGroupIdentifier` declares (`@length` 1..2048 and its class,
/// which this service publishes unanchored).
const LOG_GROUP_IDENTIFIER_SET: &str = "Member must satisfy constraint: [Member must have length \
                                        less than or equal to 2048, Member must have length \
                                        greater than or equal to 1, Member must satisfy regular \
                                        expression pattern: [\\w#+=/:,.@-]*]";

/// The characters a log group name and a log stream name may each be long. Source: the model's
/// `LogGroupName` and `LogStreamName` shapes (`@length` 1..512 on each).
const MAX_LOG_NAME_CHARS: usize = 512;

/// The whole message an over-long log group or log stream NAME is refused with.
const LOG_NAME_LENGTH_TEXT: &str =
    "Invalid LogGroup or LogStream, both must have length less than or equal to 512.";

/// One clause inside the envelope AWS wraps a single violation in.
fn one_violation(member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// The same envelope, over a clause that STATES the collection the request submitted.
fn one_violation_quoting(member: &str, value: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value '{value}' at '{member}' failed to satisfy \
         constraint: {requirement}"
    )
}

/// Create the log group the rows that need one name.
async fn create_group(logs: &Logs) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;
}

/// A constraint broken by an ELEMENT of a collection is stated once at the collection member,
/// with every requirement the element shape declares nested in it — whichever operation
/// carried the collection, whatever the element broke, however many elements broke it, and
/// however deeply the collection is nested.
#[tokio::test]
async fn an_elements_constraint_is_stated_once_at_the_collection() {
    let logs = Logs::new();
    create_group(&logs).await;
    let over_long_type = "t".repeat(256);

    // (case, operation, body, the code, the whole message)
    let rows: Vec<(&str, &str, Value, &str, String)> = vec![
        (
            "one account identifier of thirteen digits, which breaks two of its constraints",
            "DescribeLogGroups",
            json!({"accountIdentifiers": ["1234567890123"], "includeLinkedAccounts": true}),
            INVALID_PARAMETER,
            one_violation("accountIdentifiers", ACCOUNT_ID_SET),
        ),
        (
            "two account identifiers, each outside the same constraints",
            "DescribeLogGroups",
            json!({"accountIdentifiers": ["1234567890123", "12345"]}),
            INVALID_PARAMETER,
            one_violation("accountIdentifiers", ACCOUNT_ID_SET),
        ),
        (
            "a tag key outside its class on the generic untag",
            "UntagResource",
            json!({
                "resourceArn": format!("arn:aws:logs:{REGION}:000000000000:log-group:{GROUP}"),
                "tagKeys": ["kept", "bad*key"],
            }),
            INVALID_PARAMETER,
            one_violation("tagKeys", TAG_KEY_SET),
        ),
        (
            "a tag key outside its class on the deprecated untag",
            "UntagLogGroup",
            json!({"logGroupName": GROUP, "tags": ["kept", "bad#key"]}),
            INVALID_PARAMETER,
            one_violation("tags", TAG_KEY_SET),
        ),
        (
            "a resource type past its length bound",
            "DescribeConfigurationTemplates",
            json!({"resourceTypes": [over_long_type.clone()]}),
            VALIDATION,
            one_violation("resourceTypes", RESOURCE_TYPE_SET),
        ),
        (
            "an empty key inside a processor's key list, two collections deep",
            "PutTransformer",
            json!({
                "logGroupIdentifier": GROUP,
                "transformerConfig": [{"deleteKeys": {"withKeys": [""]}}],
            }),
            INVALID_PARAMETER,
            one_violation(
                "transformerConfig.1.member.deleteKeys.withKeys",
                WITH_KEY_SET,
            ),
        ),
        (
            "a log stream name outside its class inside a list",
            "FilterLogEvents",
            json!({"logGroupName": GROUP, "logStreamNames": ["fine", "has*star"]}),
            INVALID_PARAMETER,
            one_violation("logStreamNames", LOG_STREAM_NAME_SET),
        ),
    ];

    for (case, operation, body, expected_code, expected) in rows {
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (expected_code, expected.as_str()),
            "case {case:?}: expected ({expected_code}, {expected:?}), got ({code}, {message:?})"
        );
    }

    // The operation that holds its own request when it words the refusal states the collection
    // it was submitted as well, which is the only report a caller gets of what it sent there.
    let wildcard = format!("arn:aws:logs:{REGION}:000000000000:log-group:{GROUP}:*");
    let (code, message) = logs
        .refusal("StartLiveTail", &json!({"logGroupIdentifiers": [&wildcard]}))
        .await;
    let expected = one_violation_quoting(
        "logGroupIdentifiers",
        &format!("[{wildcard}]"),
        LOG_GROUP_IDENTIFIER_SET,
    );
    assert_eq!(
        (code.as_str(), message.as_str()),
        (INVALID_PARAMETER, expected.as_str()),
        "case \"an identifier outside its class on the live tail\": expected {expected:?}, got \
         ({code}, {message:?})"
    );
}

/// A member carrying a PREFIX of a log name is held to its own modelled bound and reported
/// with the constraint clause, while a member carrying a NAME keeps the service's own sentence
/// for the bound it holds the two log names to.
#[tokio::test]
async fn a_prefix_is_reported_with_the_clause_and_a_name_with_the_services_sentence() {
    let logs = Logs::new();
    create_group(&logs).await;
    let over_long = "p".repeat(MAX_LOG_NAME_CHARS + 1);
    let bound_clause = format!("Member must have length less than or equal to {MAX_LOG_NAME_CHARS}");

    // (case, operation, body, the member the clause names)
    let prefixes: Vec<(&str, &str, Value, &str)> = vec![
        (
            "a log group name prefix past the bound",
            "DescribeLogGroups",
            json!({"logGroupNamePrefix": over_long.clone()}),
            "logGroupNamePrefix",
        ),
        (
            "a log stream name prefix past the bound on a read",
            "DescribeLogStreams",
            json!({"logGroupName": GROUP, "logStreamNamePrefix": over_long.clone()}),
            "logStreamNamePrefix",
        ),
        (
            "a log stream name prefix past the bound on an export",
            "CreateExportTask",
            json!({
                "logGroupName": GROUP,
                "destination": "a-bucket",
                "from": 0,
                "to": 1,
                "logStreamNamePrefix": over_long.clone(),
            }),
            "logStreamNamePrefix",
        ),
    ];
    for (case, operation, body, member) in prefixes {
        let (code, message) = logs.refusal(operation, &body).await;
        let expected = one_violation(member, &bound_clause);
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected.as_str()),
            "case {case:?}: expected {expected:?}, got ({code}, {message:?})"
        );
    }

    // The live tail carries its prefixes in a LIST, so its clause is the collection's: the
    // element shape's whole set, over the collection the request submitted.
    let (code, message) = logs
        .refusal(
            "StartLiveTail",
            &json!({
                "logGroupIdentifiers": [GROUP],
                "logStreamNamePrefixes": [over_long.clone()],
            }),
        )
        .await;
    let expected = one_violation_quoting(
        "logStreamNamePrefixes",
        &format!("[{over_long}]"),
        LOG_STREAM_NAME_SET,
    );
    assert_eq!(
        (code.as_str(), message.as_str()),
        (INVALID_PARAMETER, expected.as_str()),
        "case \"a stream name prefix past the bound on the live tail\": expected {expected:?}, \
         got ({code}, {message:?})"
    );

    // A NAME at the same length keeps the sentence the service states for that pair of names.
    for (case, operation, body) in [
        (
            "a log group name past the bound",
            "CreateLogGroup",
            json!({"logGroupName": "g".repeat(MAX_LOG_NAME_CHARS + 1)}),
        ),
        (
            "a log stream name past the bound",
            "CreateLogStream",
            json!({
                "logGroupName": GROUP,
                "logStreamName": "s".repeat(MAX_LOG_NAME_CHARS + 1),
            }),
        ),
    ] {
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, LOG_NAME_LENGTH_TEXT),
            "case {case:?}: expected {LOG_NAME_LENGTH_TEXT:?}, got ({code}, {message:?})"
        );
    }

    // And a prefix AT the bound reaches the operation, so the clause above is the bound and
    // not the member.
    logs.ok(
        "DescribeLogGroups",
        &json!({"logGroupNamePrefix": "p".repeat(MAX_LOG_NAME_CHARS)}),
    )
    .await;
}

/// The data-protection delete reads its `logGroupIdentifier` as a log group NAME or an ARN
/// before it looks anything up, and words each class it will not read with that class's own
/// sentence and code — while an identifier outside the member's character class keeps the
/// modelled clause under the code that surface answers a request-validation failure with.
#[tokio::test]
async fn the_data_protection_delete_words_its_own_identifier_refusals() {
    let logs = Logs::new();
    create_group(&logs).await;

    let past_name_bound = "n".repeat(MAX_LOG_NAME_CHARS + 1);
    let far_past_name_bound = "n".repeat(2049);
    let past_member_bound = format!(
        "arn:aws:logs:{REGION}:000000000000:log-group:{}",
        "n".repeat(2049)
    );

    // (case, the identifier, the code, the whole message)
    let rows: Vec<(&str, String, &str, String)> = vec![
        (
            "a name one character past the bound a log group name is held to",
            past_name_bound,
            INVALID_PARAMETER,
            LOG_NAME_LENGTH_TEXT.to_string(),
        ),
        (
            "a name past the member's own bound as well",
            far_past_name_bound,
            INVALID_PARAMETER,
            LOG_NAME_LENGTH_TEXT.to_string(),
        ),
        (
            "an ARN past the member's own bound, which parses as no ARN",
            past_member_bound,
            VALIDATION,
            "Could not parse value as a valid ARN.".to_string(),
        ),
        (
            "an identifier outside the member's character class",
            "bad!identifier".to_string(),
            VALIDATION,
            one_violation(
                "logGroupIdentifier",
                "Member must satisfy regular expression pattern: [\\w#+=/:,.@-]*",
            ),
        ),
    ];

    for (case, identifier, expected_code, expected) in rows {
        let (code, message) = logs
            .refusal(
                "DeleteDataProtectionPolicy",
                &json!({"logGroupIdentifier": identifier}),
            )
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (expected_code, expected.as_str()),
            "case {case:?}: expected ({expected_code}, {expected:?}), got ({code}, {message:?})"
        );
    }

    // An identifier the member admits reaches the operation, which answers for the policy the
    // group holds rather than for the identifier's form.
    let (code, _message) = logs
        .refusal(
            "DeleteDataProtectionPolicy",
            &json!({"logGroupIdentifier": GROUP}),
        )
        .await;
    assert_eq!(
        code, "ResourceNotFoundException",
        "case \"an identifier the member admits\": expected the missing policy, got {code}"
    );
}

/// The generic resource-tagging surface reads its `resourceArn` as an ARN before it resolves
/// anything, so a value outside the form that member declares is refused with the surface's own
/// fixed sentence — on each of the three operations that carry it, and for each ARN form a `*`
/// appears in.
#[tokio::test]
async fn the_tagging_surface_refuses_an_arn_outside_the_form_it_reads() {
    let logs = Logs::new();
    create_group(&logs).await;

    let group_wildcard = format!("arn:aws:logs:{REGION}:000000000000:log-group:{GROUP}:*");
    let query_result = format!("arn:aws:logs:{REGION}:000000000000:query-result:*");

    for arn in [&group_wildcard, &query_result] {
        for (operation, body) in [
            ("ListTagsForResource", json!({"resourceArn": arn})),
            (
                "TagResource",
                json!({"resourceArn": arn, "tags": {"team": "logs"}}),
            ),
            (
                "UntagResource",
                json!({"resourceArn": arn, "tagKeys": ["team"]}),
            ),
        ] {
            let (code, message) = logs.refusal(operation, &body).await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (VALIDATION, "Invalid resourceArn"),
                "case {operation} with {arn}: expected the surface's own sentence, got \
                 ({code}, {message:?})"
            );
        }
    }

    // The ARN form that member DOES admit reaches the operation, so the sentence above is
    // about the form and not about the surface.
    let plain = format!("arn:aws:logs:{REGION}:000000000000:log-group:{GROUP}");
    logs.ok("ListTagsForResource", &json!({"resourceArn": plain}))
        .await;
}

/// `GetLogObject` states the value submitted at the member it refuses — the whole value the
/// request carried, not the framework's elision of it — while a member the request did not
/// carry at all states no value.
#[tokio::test]
async fn the_log_object_read_states_the_value_it_was_submitted() {
    let logs = Logs::new();

    // The pointer's own `@length` bounds (`LogObjectPointer` is 1..512).
    let past_max = "p".repeat(513);
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "a pointer past the maximum, whose value the clause states",
            json!({"logObjectPointer": past_max.clone()}),
            format!(
                "1 validation error detected: Value '{past_max}' at 'logObjectPointer' failed \
                 to satisfy constraint: Member must have length less than or equal to 512"
            ),
        ),
        (
            "an empty pointer, whose value the clause states too",
            json!({"logObjectPointer": ""}),
            "1 validation error detected: Value '' at 'logObjectPointer' failed to satisfy \
             constraint: Member must have length greater than or equal to 1"
                .to_string(),
        ),
        (
            "no pointer at all, which states no value",
            json!({}),
            "1 validation error detected: Value at 'logObjectPointer' failed to satisfy \
             constraint: Member must not be null"
                .to_string(),
        ),
    ];
    for (case, body, expected) in rows {
        let (code, message) = logs.refusal("GetLogObject", &body).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected.as_str()),
            "case {case:?}: expected {expected:?}, got ({code}, {message:?})"
        );
    }
}

/// A `DescribeQueries` status filter is held to the set the service PUBLISHES for
/// `QueryStatus`: the refusal lists that set in that order, every value it lists is admitted,
/// and a value the model declares but the set does not list is refused like any other.
#[tokio::test]
async fn a_query_status_filter_is_held_to_the_published_set() {
    let logs = Logs::new();

    // The set the service publishes for the enum, in the order it states it.
    const PUBLISHED: [&str; 6] = [
        "Timeout",
        "Scheduled",
        "Cancelled",
        "Complete",
        "Failed",
        "Running",
    ];
    let requirement = format!(
        "Member must satisfy enum value set: [{}]",
        PUBLISHED.join(", ")
    );
    let expected = one_violation("status", &requirement);

    // A value no CloudWatch Logs query is ever in, a value of another of this service's enums,
    // a declared value the published set does not list, and a published value in the wrong
    // case: each is outside the set the read admits.
    for status in ["Finished", "ENABLED", "Unknown", "running"] {
        let (code, message) = logs
            .refusal("DescribeQueries", &json!({"status": status}))
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected.as_str()),
            "case {status:?}: expected {expected:?}, got ({code}, {message:?})"
        );
    }

    // Every value the refusal lists is a value the read takes.
    for status in PUBLISHED {
        logs.ok("DescribeQueries", &json!({"status": status})).await;
    }
}

/// EVERY constraint a value breaks is reported, each in its own clause inside the counted
/// envelope — a token outside both its length bound and its expression, and a name pattern
/// outside both its length bound and the grammar the service publishes for it.
#[tokio::test]
async fn every_constraint_a_value_breaks_is_reported() {
    let logs = Logs::new();

    // `ClientToken` is `@length(36, 128)` with `@pattern ^\S{36,128}$`, which this service
    // publishes unanchored: a token outside the bounds breaks the expression as well.
    let token_clause = "Value at 'clientToken' failed to satisfy constraint: Member must satisfy \
                        regular expression pattern: \\S{36,128}";
    for (case, token, bound) in [
        (
            "a token one character short of the minimum",
            "t".repeat(35),
            "Member must have length greater than or equal to 36",
        ),
        (
            "a token one character past the maximum",
            "t".repeat(129),
            "Member must have length less than or equal to 128",
        ),
    ] {
        let (code, message) = logs
            .refusal(
                "PutQueryDefinition",
                &json!({
                    "name": "clauses",
                    "queryString": "fields @timestamp",
                    "clientToken": token,
                }),
            )
            .await;
        let expected = format!(
            "2 validation errors detected: Value at 'clientToken' failed to satisfy \
             constraint: {bound}; {token_clause}"
        );
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, expected.as_str()),
            "case {case:?}: expected {expected:?}, got ({code}, {message:?})"
        );
    }

    // A token the member admits is stored, so the clauses above are about the value.
    logs.ok(
        "PutQueryDefinition",
        &json!({
            "name": "admitted",
            "queryString": "fields @timestamp",
            "clientToken": "11111111-1111-4111-8111-111111111111",
        }),
    )
    .await;

    // `logGroupNamePattern` is judged by the operation itself (its grammar is the expression
    // the service publishes): a two-character pattern is both shorter than its `@length`
    // minimum and outside that grammar, and both clauses are stated, the expression first.
    for operation in ["ListLogGroups", "ListAggregateLogGroupSummaries"] {
        let mut body = json!({"logGroupNamePattern": "ab"});
        if operation == "ListAggregateLogGroupSummaries" {
            body["groupBy"] = json!("DATA_SOURCE_NAME_AND_TYPE");
        }
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(code, INVALID_PARAMETER, "case {operation}: got {code}");
        assert!(
            message.starts_with("2 validation errors detected: Value at 'logGroupNamePattern' \
                                 failed to satisfy constraint: Member must satisfy regular \
                                 expression pattern: ")
                && message.ends_with(
                    "; Value at 'logGroupNamePattern' failed to satisfy constraint: Member must \
                     have length greater than or equal to 3"
                ),
            "case {operation}: expected both clauses, the expression first, got {message:?}"
        );
    }
}

/// A `recordFields` selection naming one field twice asks for a record no delivery writes, so
/// the create and the configuration update both refuse it — and the delivery keeps the
/// configuration it had.
#[tokio::test]
async fn a_repeated_record_field_is_refused_by_the_create_and_the_update() {
    let logs = Logs::new();
    let group = "/clause/delivery";
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    let (_, group_arn) = logs.group_arns(group).await;
    logs.ok(
        "PutDeliverySource",
        &json!({
            "name": "clause-source",
            "resourceArn": group_arn,
            "logType": "INSIGHTS_QUERY_LOGS",
        }),
    )
    .await;
    let destination = logs
        .ok(
            "PutDeliveryDestination",
            &json!({
                "name": "clause-destination",
                "deliveryDestinationConfiguration": {
                    "destinationResourceArn": "arn:aws:s3:::clause-rules-bucket",
                },
            }),
        )
        .await;
    let destination_arn = destination["deliveryDestination"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("a put answers the destination's ARN, got {destination}"))
        .to_string();

    const REPEATED: &str = "Provided record fields contain duplicates";
    // One field named twice, and a longer selection repeating a field that is not the first:
    // the rule is the repetition and not the position.
    for (case, fields) in [
        ("the same field twice", json!(["@timestamp", "@timestamp"])),
        (
            "a repeated field after others",
            json!(["@timestamp", "@message", "@message"]),
        ),
    ] {
        let (code, message) = logs
            .refusal(
                "CreateDelivery",
                &json!({
                    "deliverySourceName": "clause-source",
                    "deliveryDestinationArn": &destination_arn,
                    "recordFields": fields,
                }),
            )
            .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (VALIDATION, REPEATED),
            "case {case:?} on the create: expected {REPEATED:?}, got ({code}, {message:?})"
        );
    }

    // The same selection with its fields DISTINCT is accepted, so the refusals above are
    // about the repetition. The fields are ones the governing template publishes as allowed,
    // which is the other rule a selection is held to.
    let created = logs
        .ok(
            "CreateDelivery",
            &json!({
                "deliverySourceName": "clause-source",
                "deliveryDestinationArn": &destination_arn,
                "recordFields": ["eventTimestamp", "queryString"],
            }),
        )
        .await;
    let id = created["delivery"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a create answers the delivery's id, got {created}"))
        .to_string();
    let stored = logs.ok("GetDelivery", &json!({"id": &id})).await;
    let fields_before = stored["delivery"]["recordFields"].clone();

    let (code, message) = logs
        .refusal(
            "UpdateDeliveryConfiguration",
            &json!({"id": &id, "recordFields": ["queryString", "queryString"]}),
        )
        .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (VALIDATION, REPEATED),
        "case \"the same field twice on the update\": expected {REPEATED:?}, got \
         ({code}, {message:?})"
    );
    let after = logs.ok("GetDelivery", &json!({"id": &id})).await;
    assert_eq!(
        after["delivery"]["recordFields"], fields_before,
        "case \"after the refused update\": the delivery keeps the selection it had, got {after}"
    );
}
