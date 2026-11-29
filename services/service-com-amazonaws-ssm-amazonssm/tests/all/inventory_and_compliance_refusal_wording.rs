// SPDX-License-Identifier: CC0-1.0

//! How the Inventory, OpsData and Compliance entry points REFUSE a request, and the one read
//! projection that states members whatever the resource holds.
//!
//! The rules asserted here, each over a set of inputs rather than over one recorded request:
//!
//! 1. **A `GetInventory` query answers ONE aggregation**, so a list naming more than one
//!    top-level aggregator is refused before any of them is looked up: as the aggregator fault
//!    it is when the list asks by ONE aggregation facet throughout, and as the inventory-GROUP
//!    fault when it combines the facets — an aggregator asking by several of them, or
//!    aggregators asking by different ones.
//! 2. **A list past a modelled `@length` is quoted back as the list the caller sent**, each
//!    structure printed over EVERY member its shape declares, in declaration order, with a
//!    member the request left unset stated as `null` — the form the validating front end in
//!    front of the service prints a modelled structure in.
//! 3. **Each operation words its own refusal of a type name that names no inventory type**: a
//!    read states the naming rules with the name in them, and the DELETE states that the name
//!    names no valid type.
//! 4. **A value outside SEVERAL constraints of one member is stated against each of them**, in
//!    the order the service states that member's set: the expression first and the length
//!    bound second, with the expression quoted as the service publishes it — the whole-value
//!    anchors included for the two inventory members whose expressions it publishes that way.
//! 5. **An OpsData filter key whose type resolves and whose attribute that type does not
//!    define is refused naming both**, and
//! 6. **every `AWS:OpsItem` content row states the five attributes OpsData always carries**,
//!    with the empty value where the OpsItem holds none.
//! 7. **A `Filters` entry a compliance read cannot narrow by is a fault in the SHAPE of the
//!    request**, refused as `ValidationException` in the one sentence those reads word it
//!    with — the same refusal from each of the three reads that take such a filter.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router — and every OpsItem, inventory item and compliance item a
//! case reads was written by a call of the same suite, so an answer that is not computed from
//! persisted state cannot pass. The ONE thing seeded through the engine is a registered
//! managed node, because no call of this service registers one.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::custom_inventory::register;
use crate::parameter_store::{call, error_code, error_message, router_with_engine, REGION};

/// The node every inventory write here is about, of the 17-character EC2 form the modelled
/// `InstanceId` pattern admits.
const NODE: &str = "i-0123456789abcdef0";

/// The one inventory type whose attributes this service counts over, which the aggregator
/// rows build their expressions on.
const INSTANCE_INFORMATION: &str = "AWS:InstanceInformation";

/// An attribute of that type an aggregator may count over
/// (`smithy_query(query="doc", shape="GetInventorySchemaRequest", member="Aggregator")`).
const COUNTABLE: &str = "PlatformType";

/// A second one, so a list can name two aggregators that are both countable on their own.
const SECOND_COUNTABLE: &str = "PlatformName";

/// The custom type the inventory writes here use, well formed under the custom-name pattern
/// `^(Custom:)([a-zA-Z0-9]{3,93})$`.
const CUSTOM_TYPE: &str = "Custom:RackInfo";

/// A capture time in the form the modelled `InventoryItemCaptureTime` spells.
const CAPTURED: &str = "2024-03-04T05:06:07Z";

/// The schema version an inventory write names (`InventoryItemSchemaVersion`, pattern
/// `^([0-9]{1,6})(\.[0-9]{1,6})$`).
const VERSION: &str = "1.0";

/// The expression the service publishes for an inventory type name, the whole-value anchors
/// included — written out here independently of the service
/// (`smithy_query(query="shape", shape="InventoryItemTypeName")`).
const TYPE_NAME_PATTERN: &str = "^(AWS|Custom):.*$";

/// The expression the service publishes for an inventory item's capture time, the whole-value
/// anchors included (`smithy_query(query="shape", shape="InventoryItemCaptureTime")`).
const CAPTURE_TIME_PATTERN: &str = "^(20)[0-9][0-9]-(0[1-9]|1[012])-([12][0-9]|3[01]|0[1-9])(T)(2[0-3]|[0-1][0-9])(:[0-5][0-9])(:[0-5][0-9])(Z)$";

/// The length the service holds a capture time to, which is the whole of the one instant that
/// expression admits.
const CAPTURE_TIME_LENGTH: usize = 20;

/// The OpsData type whose items are OpsCenter's OpsItems.
const TYPE_OPS_ITEM: &str = "AWS:OpsItem";

/// The OpsData type whose items are the managed nodes of a Region.
const TYPE_EC2: &str = "AWS:EC2InstanceInformation";

/// A published OpsData type this emulator has collected nothing for, so it publishes
/// attributes this emulator does not know and refuses no attribute name.
const TYPE_COMPLIANCE_SUMMARY: &str = "AWS:ComplianceSummary";

/// The five attributes every `AWS:OpsItem` content row states, whether or not the OpsItem
/// holds a value for them.
const ALWAYS_REPORTED: [&str; 5] = [
    "AccountId",
    "Description",
    "Notifications",
    "OperationalData",
    "RelatedItems",
];

/// What such an attribute carries where the OpsItem holds nothing for it.
const UNSET: &str = "";

/// A router with just this service mounted, with the one node the inventory cases write about
/// already registered.
fn service() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = router_with_engine();
    register(&engine, REGION, NODE);
    (router, engine)
}

/// One aggregator expression over an attribute of [`INSTANCE_INFORMATION`].
fn expression(attribute: &str) -> String {
    format!("{INSTANCE_INFORMATION}.{attribute}")
}

/// One aggregator that asks by an EXPRESSION alone.
fn by_expression(attribute: &str) -> Value {
    json!({ "Expression": expression(attribute) })
}

/// One aggregator that asks by GROUPS alone: one group of one filter over a countable
/// attribute.
fn by_groups(name: &str) -> Value {
    json!({
        "Groups": [{
            "Name": name,
            "Filters": [{ "Key": expression(COUNTABLE), "Values": ["Linux"] }],
        }],
    })
}

/// `GetInventory` with `body`, returning `(status, body)`.
async fn query(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "GetInventory", body).await
}

/// The refusal `body` earns from `operation`: its status, its error code and its message.
async fn refusal(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, String, String) {
    let (status, parsed) = call(router, operation, body).await;
    (status, error_code(&parsed), error_message(&parsed))
}

/// The envelope the framework's walk states one or more constraint clauses inside, written out
/// here independently of the service.
fn validation_envelope(clauses: &[String]) -> String {
    match clauses {
        [only] => format!("1 validation error detected: {only}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// One constraint clause: the value the request carried, the member it was carried at, and the
/// requirement it broke.
fn clause(value: &str, member_path: &str, requirement: &str) -> String {
    format!("Value '{value}' at '{member_path}' failed to satisfy constraint: {requirement}")
}

/// RULE 1: a query answers ONE aggregation, so a list naming more than one top-level
/// aggregator is refused for the LIST it named — as the aggregator fault when the list asks by
/// one facet throughout, and as the inventory-group fault when it combines the facets.
///
/// The rows differ along how many aggregators the list holds, which facet each asks by, and
/// whether one aggregator asks by several of them.
#[tokio::test]
async fn a_query_naming_several_top_level_aggregators_is_refused_for_the_list_it_named() {
    let (router, _engine) = service();

    /// The sentence a list asking by ONE facet throughout is refused with.
    const ONE_ONLY: &str = "One and only one top level count aggregator is supported.";
    /// The sentence a list COMBINING the aggregation facets is refused with.
    const COMBINED: &str = "Groups, Filters, SubAggregators, AttributeNames and Expressions \
                            can't be used together in multiple Aggregators.";

    // (case, the Aggregators list, the error code, the sentence)
    let rows: Vec<(&str, Value, &str, &str)> = vec![
        (
            "two aggregators asking by an expression each",
            json!([by_expression(COUNTABLE), by_expression(SECOND_COUNTABLE)]),
            "InvalidAggregatorException",
            ONE_ONLY,
        ),
        (
            "three of them",
            json!([
                by_expression(COUNTABLE),
                by_expression(SECOND_COUNTABLE),
                by_expression("PlatformVersion"),
            ]),
            "InvalidAggregatorException",
            ONE_ONLY,
        ),
        (
            "ten of them, the modelled bound of the list",
            Value::Array(
                (0..10)
                    .map(|_| by_expression(COUNTABLE))
                    .collect::<Vec<Value>>(),
            ),
            "InvalidAggregatorException",
            ONE_ONLY,
        ),
        (
            "two aggregators asking by groups each",
            json!([by_groups("by-platform"), by_groups("by-platform-again")]),
            "InvalidAggregatorException",
            ONE_ONLY,
        ),
        (
            "one asking by an expression and one by groups",
            json!([by_expression(COUNTABLE), by_groups("by-platform")]),
            "InvalidInventoryGroupException",
            COMBINED,
        ),
        (
            "the same two the other way round",
            json!([by_groups("by-platform"), by_expression(COUNTABLE)]),
            "InvalidInventoryGroupException",
            COMBINED,
        ),
        (
            "two aggregators each asking by an expression AND groups",
            json!([
                {
                    "Expression": expression(COUNTABLE),
                    "Groups": [{
                        "Name": "by-platform",
                        "Filters": [{ "Key": expression(COUNTABLE), "Values": ["Linux"] }],
                    }],
                },
                {
                    "Expression": expression(SECOND_COUNTABLE),
                    "Groups": [{
                        "Name": "by-image",
                        "Filters": [{ "Key": expression(COUNTABLE), "Values": ["Linux"] }],
                    }],
                },
            ]),
            "InvalidInventoryGroupException",
            COMBINED,
        ),
        (
            "two aggregators each asking by an expression AND a nested aggregation",
            json!([
                {
                    "Expression": expression(COUNTABLE),
                    "Aggregators": [by_expression(SECOND_COUNTABLE)],
                },
                {
                    "Expression": expression(SECOND_COUNTABLE),
                    "Aggregators": [by_expression(COUNTABLE)],
                },
            ]),
            "InvalidInventoryGroupException",
            COMBINED,
        ),
    ];

    for (case, aggregators, code, sentence) in rows {
        let (status, answered_code, message) =
            refusal(&router, "GetInventory", &json!({ "Aggregators": aggregators })).await;
        assert_eq!(
            (status, answered_code.as_str()),
            (400, code),
            "case {case:?}: expected 400 {code}, got {status} {answered_code} with \
             {message:?}"
        );
        assert_eq!(
            message, sentence,
            "case {case:?}: expected {sentence:?}, got {message:?}"
        );
    }

    // The list the rule ADMITS: ONE top-level aggregator, whatever it nests, is served — the
    // refusals above are about how many aggregations the list asks for.
    let served: Vec<(&str, Value)> = vec![
        ("one aggregator asking by an expression", json!([by_expression(COUNTABLE)])),
        ("one asking by groups", json!([by_groups("by-platform")])),
        (
            "one asking by an expression, refined by a nested aggregation",
            json!([{
                "Expression": expression(COUNTABLE),
                "Aggregators": [by_expression(SECOND_COUNTABLE)],
            }]),
        ),
    ];
    for (case, aggregators) in served {
        let (status, parsed) = query(&router, &json!({ "Aggregators": aggregators })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: one top-level aggregator is served, got {status} with {parsed}"
        );
    }
}

/// RULE 2: a list past its modelled `@length` is quoted back as the list the caller sent, each
/// structure printed over every member its shape declares with an unset one stated as `null`.
#[tokio::test]
async fn an_aggregators_list_past_its_bound_is_quoted_over_every_declared_member() {
    let (router, _engine) = service();

    // `InventoryAggregatorList` is `len 1..10`, so eleven aggregators is one past the bound —
    // and the clause quotes every element of the list the request carried.
    let aggregators: Vec<Value> = (0..11).map(|_| by_expression(COUNTABLE)).collect();
    let printed: Vec<String> = (0..11)
        .map(|_| {
            format!(
                "InventoryAggregator(expression={}, aggregators=null, groups=null)",
                expression(COUNTABLE)
            )
        })
        .collect();
    let expected = validation_envelope(&[clause(
        &format!("[{}]", printed.join(", ")),
        "aggregators",
        "Member must have length less than or equal to 10",
    )]);

    let (status, code, message) = refusal(
        &router,
        "GetInventory",
        &json!({ "Aggregators": aggregators }),
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationException"),
        "a list past the modelled bound is the boundary refusal, got {status} {code} with \
         {message:?}"
    );
    assert_eq!(
        message, expected,
        "the clause quotes the list the request carried: expected {expected:?}, got {message:?}"
    );
}

/// RULE 3: each operation words its own refusal of a name that names no inventory type — the
/// reads state the naming rules, the DELETE states that the name names no valid type.
///
/// The rows differ along WHICH naming rule the name breaks.
#[tokio::test]
async fn a_delete_words_a_name_that_names_no_inventory_type_in_its_own_sentence() {
    let (router, _engine) = service();

    let short_custom = format!("Custom:{}", "a".repeat(2));
    let rows: [(&str, &str); 5] = [
        ("a published name in the wrong case", "AWS:application"),
        ("an AWS: name of no published type", "AWS:NotAType"),
        ("a custom name carrying hyphens", "Custom:rack-info-7"),
        ("a custom name carrying a space", "Custom:rack info"),
        (
            "a custom name one short of the lower bound",
            short_custom.as_str(),
        ),
    ];

    for (case, type_name) in rows {
        let (status, code, message) = refusal(
            &router,
            "DeleteInventory",
            &json!({ "TypeName": type_name }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidTypeNameException"),
            "case {case:?}: expected 400 InvalidTypeNameException, got {status} {code} with \
             {message:?}"
        );
        let expected = format!("TypeName {type_name} is not a valid type");
        assert_eq!(
            message, expected,
            "case {case:?}: expected the delete's own sentence {expected:?}, got {message:?}"
        );

        // The same name at a READ is refused in the sentence that states the naming rules, so
        // the two sentences are the two operations' own rather than one shared text.
        let (status, code, read) = refusal(
            &router,
            "GetInventorySchema",
            &json!({ "TypeName": type_name }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidTypeNameException"),
            "case {case:?}: the read refuses the same name, got {status} {code} with {read:?}"
        );
        assert!(
            read.starts_with(&format!("Inventory type name [{type_name}] is invalid."))
                && read.contains("Type name is case sensitive")
                && read != message,
            "case {case:?}: the read states the naming rules rather than the delete's \
             sentence, got {read:?}"
        );
    }
}

/// RULE 4: a value outside SEVERAL constraints of one member is stated against each of them,
/// in the order the service states that member's set — the expression first, then the length
/// bound — with the expression quoted as the service publishes it, the anchors included.
///
/// The rows differ along which of the two constraints the value breaks and where the member
/// sits: a top-level `typeName`, and the `captureTime` of the first and of a later inventory
/// item of one write.
#[tokio::test]
async fn a_member_outside_several_constraints_is_stated_against_each_of_them() {
    let (router, _engine) = service();

    // The empty type name breaks the expression AND the length floor, and the clauses are
    // stated in that order.
    let expected = validation_envelope(&[
        clause(
            "",
            "typeName",
            &format!("Member must satisfy regular expression pattern: {TYPE_NAME_PATTERN}"),
        ),
        clause(
            "",
            "typeName",
            "Member must have length greater than or equal to 1",
        ),
    ]);
    let (status, code, message) =
        refusal(&router, "DeleteInventory", &json!({ "TypeName": "" })).await;
    assert_eq!(
        (status, code.as_str()),
        (400, "ValidationException"),
        "an empty type name is the boundary refusal, got {status} {code} with {message:?}"
    );
    assert_eq!(
        message, expected,
        "the expression is stated before the length: expected {expected:?}, got {message:?}"
    );

    // (case, the capture time, the position of the item carrying it, the constraints its
    // clauses state)
    let long = "x".repeat(CAPTURE_TIME_LENGTH + 10);
    let rows: Vec<(&str, &str, usize, Vec<String>)> = vec![
        (
            "a capture time carrying a fraction of a second, which is longer than the ceiling",
            "2026-11-24T08:15:30.000Z",
            1,
            vec![
                format!("Member must satisfy regular expression pattern: {CAPTURE_TIME_PATTERN}"),
                format!("Member must have length less than or equal to {CAPTURE_TIME_LENGTH}"),
            ],
        ),
        (
            "a value of no instant at all, well past the ceiling",
            long.as_str(),
            1,
            vec![
                format!("Member must satisfy regular expression pattern: {CAPTURE_TIME_PATTERN}"),
                format!("Member must have length less than or equal to {CAPTURE_TIME_LENGTH}"),
            ],
        ),
        (
            "an instant of the right length naming no month there is",
            "2026-13-01T00:00:00Z",
            1,
            vec![format!(
                "Member must satisfy regular expression pattern: {CAPTURE_TIME_PATTERN}"
            )],
        ),
        (
            "the same, at the SECOND item of one write",
            "2026-13-01T00:00:00Z",
            2,
            vec![format!(
                "Member must satisfy regular expression pattern: {CAPTURE_TIME_PATTERN}"
            )],
        ),
    ];

    for (case, capture_time, position, requirements) in rows {
        let item = |captured: &str| {
            json!({
                "TypeName": CUSTOM_TYPE,
                "SchemaVersion": VERSION,
                "CaptureTime": captured,
                "Content": [{ "RackLocation": "Bay B/Row 4" }],
            })
        };
        let items: Vec<Value> = (1..=position)
            .map(|at| {
                if at == position {
                    item(capture_time)
                } else {
                    item(CAPTURED)
                }
            })
            .collect();
        let member_path = format!("items.{position}.member.captureTime");
        let clauses: Vec<String> = requirements
            .iter()
            .map(|requirement| clause(capture_time, &member_path, requirement))
            .collect();
        let expected = validation_envelope(&clauses);
        let (status, code, message) = refusal(
            &router,
            "PutInventory",
            &json!({ "InstanceId": NODE, "Items": items }),
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {status} {code} with \
             {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    // The capture time the expression ADMITS is written, so the clauses above are about the
    // value rather than about the member being read at all.
    let (status, written) = call(
        &router,
        "PutInventory",
        &json!({
            "InstanceId": NODE,
            "Items": [{
                "TypeName": CUSTOM_TYPE,
                "SchemaVersion": VERSION,
                "CaptureTime": CAPTURED,
                "Content": [{ "RackLocation": "Bay B/Row 4" }],
            }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a capture time the expression admits is written, got {status} with {written}"
    );
}

/// RULE 5: an OpsData filter key whose TYPE resolves and whose attribute that type does not
/// define is refused naming both — the attribute the request submitted and the type it was
/// read against.
///
/// The rows differ along the type the key resolves to, the attribute it names, and where the
/// filter stands — among the request's own filters or among an aggregator's.
#[tokio::test]
async fn an_ops_data_filter_key_naming_no_attribute_of_its_type_names_both() {
    let (router, _engine) = service();

    // (case, the type the key names, the attribute it names)
    let rows: [(&str, &str, &str); 5] = [
        ("an attribute no OpsItem carries", TYPE_OPS_ITEM, "NotAnAttribute"),
        ("an attribute of the OTHER type", TYPE_OPS_ITEM, "PlatformType"),
        ("an OpsItem attribute in the wrong case", TYPE_OPS_ITEM, "title"),
        ("an attribute no node carries", TYPE_EC2, "NotAnAttribute"),
        ("an OpsItem attribute on the node type", TYPE_EC2, "Status"),
    ];

    for (case, type_name, attribute) in rows {
        let key = format!("{type_name}.{attribute}");
        let expected =
            format!("Attribute name '{attribute}' is not defined for type '{type_name}'.");
        // The same key is refused the same way wherever the filter it keys stands.
        let bodies: [(&str, Value); 2] = [
            (
                "the request's own filters",
                json!({ "Filters": [{ "Key": key, "Values": ["anything"] }] }),
            ),
            (
                "an aggregator's filters",
                json!({ "Aggregators": [{
                    "AggregatorType": "count",
                    "TypeName": TYPE_OPS_ITEM,
                    "AttributeName": "Status",
                    "Filters": [{ "Key": key, "Values": ["anything"] }],
                }] }),
            ),
        ];
        for (where_it_stands, body) in bodies {
            let (status, code, message) = refusal(&router, "GetOpsSummary", &body).await;
            assert_eq!(
                (status, code.as_str()),
                (400, "InvalidFilter"),
                "case {case:?} in {where_it_stands:?}: expected 400 InvalidFilter, got {status} \
                 {code} with {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?} in {where_it_stands:?}: expected {expected:?}, got {message:?}"
            );
        }
    }

    // A published type this service has collected no OpsData of publishes attributes this
    // emulator does not know, so a key over one names an attribute it may publish and is
    // served against the nothing it has reported.
    let (status, served) = call(
        &router,
        "GetOpsSummary",
        &json!({
            "Filters": [{
                "Key": format!("{TYPE_COMPLIANCE_SUMMARY}.Anything"),
                "Values": ["anything"],
            }],
            "ResultAttributes": [{ "TypeName": TYPE_COMPLIANCE_SUMMARY }],
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a key over a type that has reported nothing is served, got {status} with {served}"
    );
}

/// RULE 6: every `AWS:OpsItem` content row states the five attributes OpsData always carries
/// — the account the OpsItem belongs to, its description, the topics it notifies, its custom
/// data and its related items — with the empty value where the OpsItem holds none.
#[tokio::test]
async fn every_ops_item_content_row_states_the_attributes_ops_data_always_carries() {
    let (router, _engine) = service();

    // The OpsItem that holds none of the three OPTIONAL ones, and the one that holds each.
    let bare = open(
        &router,
        &json!({
            "Title": "disk is filling up",
            "Description": "the data volume is at 91%",
            "Source": "fleet-monitoring",
        }),
    )
    .await;
    let furnished = open(
        &router,
        &json!({
            "Title": "latency regression in checkout",
            "Description": "p99 doubled after the deploy",
            "Source": "fleet-monitoring",
            "Notifications": [{ "Arn": "arn:aws:sns:us-west-2:111122223333:ops-alerts" }],
            "OperationalData": {
                "team": { "Value": "platform", "Type": "SearchableString" },
            },
        }),
    )
    .await;
    let (status, associated) = call(
        &router,
        "AssociateOpsItemRelatedItem",
        &json!({
            "OpsItemId": furnished,
            "AssociationType": "RelatesTo",
            "ResourceType": "AWS::SSM::Document",
            "ResourceUri": "arn:aws:ssm:us-west-2:111122223333:document/RunPatchBaseline",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the related item must be associated, got {status} with {associated}"
    );

    let (status, summary) = call(&router, "GetOpsSummary", &json!({})).await;
    assert_eq!(
        status, 200,
        "the summary must be served, got {status} with {summary}"
    );
    let rows: Vec<(String, Value)> = summary["Entities"]
        .as_array()
        .expect("a summary carries Entities")
        .iter()
        .map(|entity| {
            (
                entity["Id"].as_str().unwrap_or_default().to_string(),
                entity["Data"][TYPE_OPS_ITEM]["Content"][0].clone(),
            )
        })
        .collect();
    assert_eq!(
        rows.len(),
        2,
        "the summary reports the two OpsItems that were opened, got {summary}"
    );

    for (id, content) in &rows {
        for attribute in ALWAYS_REPORTED {
            assert!(
                content[attribute].is_string(),
                "case {id}: every content row states {attribute:?}, got {content}"
            );
        }
        let holds_nothing_optional = id == &bare;
        for attribute in ["Notifications", "OperationalData", "RelatedItems"] {
            let stated = content[attribute].as_str().unwrap_or_default();
            assert_eq!(
                stated == UNSET,
                holds_nothing_optional,
                "case {id}: {attribute:?} is the empty value exactly where the OpsItem holds \
                 none, got {stated:?}"
            );
        }
        // The two the OpsItem always holds carry what it holds.
        assert!(
            content["AccountId"]
                .as_str()
                .is_some_and(|account| account.len() == 12
                    && account.chars().all(|digit| digit.is_ascii_digit())),
            "case {id}: AccountId is the account the OpsItem belongs to, got {content}"
        );
        assert!(
            content["Description"]
                .as_str()
                .is_some_and(|description| !description.is_empty()),
            "case {id}: Description is the one the OpsItem was opened with, got {content}"
        );
    }
}

/// RULE 7: a `Filters` entry a compliance read cannot narrow by is a fault in the SHAPE of the
/// request — `ValidationException` in the one sentence those reads word it with — from each of
/// the three reads that take such a filter.
#[tokio::test]
async fn a_compliance_filter_entry_the_read_cannot_narrow_by_is_a_request_shape_fault() {
    let (router, _engine) = service();

    /// The sentence the compliance reads word such a refusal with.
    const SENTENCE: &str = "A validation exception occurred, please re-check input values.";

    // (case, the Filters entry)
    let entries: Vec<(&str, Value)> = vec![
        (
            "a key naming no member of a compliance item",
            json!({ "Key": "NotAKey", "Values": ["anything"] }),
        ),
        (
            "a key naming a member in the wrong case",
            json!({ "Key": "complianceType", "Values": ["Patch"] }),
        ),
        (
            "a member with no value to search for",
            json!({ "Key": "Status", "Values": [""] }),
        ),
        ("no key at all", json!({ "Values": ["anything"] })),
    ];

    for operation in [
        "ListComplianceItems",
        "ListComplianceSummaries",
        "ListResourceComplianceSummaries",
    ] {
        for (case, entry) in &entries {
            let (status, code, message) =
                refusal(&router, operation, &json!({ "Filters": [entry] })).await;
            assert_eq!(
                (status, code.as_str()),
                (400, "ValidationException"),
                "case {case:?} at {operation}: expected 400 ValidationException, got {status} \
                 {code} with {message:?}"
            );
            assert_eq!(
                message, SENTENCE,
                "case {case:?} at {operation}: expected {SENTENCE:?}, got {message:?}"
            );
        }
    }
}

/// RULE: the published `AWS:File` schema carries that type's own attribute list, in the order
/// the published schema states it, every attribute reported with the text data type.
#[tokio::test]
async fn the_published_file_schema_carries_its_attribute_list_in_order() {
    let (router, _engine) = service();

    // AWS's published attribute list for the type, written out here independently of the
    // service: the file's own identity and timestamps, then the product it belongs to.
    let published: [&str; 12] = [
        "Name",
        "Size",
        "Description",
        "FileVersion",
        "InstalledDate",
        "ModificationTime",
        "LastAccessTime",
        "ProductName",
        "InstalledDir",
        "ProductLanguage",
        "CompanyName",
        "ProductVersion",
    ];

    let (status, reported) = call(
        &router,
        "GetInventorySchema",
        &json!({ "TypeName": "AWS:File" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "a read of the published type is served, got {status} with {reported}"
    );
    let schema = &reported["Schemas"][0];
    assert_eq!(
        schema["TypeName"].as_str(),
        Some("AWS:File"),
        "a narrowed read reports the one type it names, got {reported}"
    );
    let attributes: Vec<(String, String)> = schema["Attributes"]
        .as_array()
        .unwrap_or_else(|| panic!("a published schema carries Attributes, got {reported}"))
        .iter()
        .map(|attribute| {
            (
                attribute["Name"].as_str().unwrap_or_default().to_string(),
                attribute["DataType"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let expected: Vec<(String, String)> = published
        .iter()
        .map(|name| ((*name).to_string(), "STRING".to_string()))
        .collect();
    assert_eq!(
        attributes, expected,
        "expected the published attribute list in order, got {reported}"
    );
}

/// Open one OpsItem through the front door, answering its id.
async fn open(router: &MultiServiceRouter, body: &Value) -> String {
    let (status, response) = call(router, "CreateOpsItem", body).await;
    assert_eq!(
        status, 200,
        "CreateOpsItem {body} must succeed, got {status} {response}"
    );
    response["OpsItemId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateOpsItem {body} must report an OpsItemId, got {response}"))
        .to_string()
}
