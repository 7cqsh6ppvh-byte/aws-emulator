// SPDX-License-Identifier: CC0-1.0

//! How a secondary index whose provisioned capacity does not match its table's capacity
//! MODE is refused, driven end to end over the wire.
//!
//! THE RULE — a global secondary index's capacity mode is its table's ("You must use either
//! OnDemandThroughput or ProvisionedThroughput based on your table's capacity mode",
//! `smithy_query(query="shape", shape="com.amazonaws.dynamodb#GlobalSecondaryIndex")`), so a
//! `PROVISIONED` table's index carries a `ProvisionedThroughput` of its own, a
//! `PAY_PER_REQUEST` table's index carries none, and a declaration that breaks either half
//! is refused with a `ValidationException` at HTTP 400 naming the index at fault.
//!
//! A `PROVISIONED` table's index that carries none is named in the words of the DECLARATION
//! it arrived in: an index declared WITH the table it belongs to is told the member its
//! declaration left out (`ProvisionedThroughput is not specified for index: <name>`, the
//! template every member a secondary-index declaration omits is reported in, the same one
//! `AttributeDefinitions` is reported in), while an index declared against a table that
//! ALREADY EXISTS is told the two capacity members it has to carry (`Both ReadCapacityUnits
//! and WriteCapacityUnits must be specified for index: <name>`). An index that carries a
//! pair its table's mode has no setting for is told the member, the index and the mode that
//! rules it out (`ProvisionedThroughput should not be specified for index: <name> when
//! BillingMode is PAY_PER_REQUEST`), wherever it was declared.
//!
//! Each half is asserted over a TABLE of inputs rather than one request: the create rows
//! span the member the capacity mode was stated through (`BillingMode`,
//! `TableThroughputMode`, and the mode a request states through neither), the index's name
//! and key schema, how many indexes the declaration carries and WHICH of them is at fault;
//! the existing-table rows span the entry that adds an index and the switch of a table's
//! capacity mode that leaves an index it already carries without one. The controls are the
//! declarations that are SERVED — an index that states its capacity, read back through
//! `DescribeTable`, and an on-demand table's index, which carries none by design — and every
//! refusal is checked to have written nothing.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{
    call, describe_when_active, emulator, error_code, message, ok, table_when, REGION,
};

/// The clause every parameter-value refusal of this service opens with, which both
/// sentences below carry.
const INVALID_PARAMETER: &str = "One or more parameter values were invalid";

/// The sentence an index DECLARED WITH ITS TABLE earns for stating no capacity: the member
/// the declaration left out, and the index that needed it.
fn not_specified(index: &str) -> String {
    format!("{INVALID_PARAMETER}: ProvisionedThroughput is not specified for index: {index}")
}

/// The sentence an index declared against a table that ALREADY EXISTS earns for the same
/// rule: the two capacity members, and the index they are missing from.
fn both_members_required(index: &str) -> String {
    format!(
        "{INVALID_PARAMETER}: Both ReadCapacityUnits and WriteCapacityUnits must be specified \
         for index: {index}"
    )
}

/// The sentence an index that carries a provisioned pair its table's capacity mode has no
/// setting for earns: the member, the index that carried it and the mode that rules it out.
fn should_not_be_specified(index: &str) -> String {
    format!(
        "{INVALID_PARAMETER}: ProvisionedThroughput should not be specified for index: {index} \
         when BillingMode is PAY_PER_REQUEST"
    )
}

/// The table's own partition key, which every body below declares.
const TABLE_KEY: &str = "pk";

/// One global secondary index over `keys` (each an attribute name and a key type), carrying
/// `capacity` as its `ProvisionedThroughput` or none at all.
fn global_index(name: &str, keys: &[(&str, &str)], capacity: Option<(i64, i64)>) -> Value {
    let mut index = json!({
        "IndexName": name,
        "KeySchema": keys
            .iter()
            .map(|(attribute, key_type)| json!({"AttributeName": attribute,
                                                "KeyType": key_type}))
            .collect::<Vec<Value>>(),
        "Projection": {"ProjectionType": "KEYS_ONLY"},
    });
    if let Some((read, write)) = capacity {
        index["ProvisionedThroughput"] =
            json!({"ReadCapacityUnits": read, "WriteCapacityUnits": write});
    }
    index
}

/// A `CreateTable` body over [`TABLE_KEY`] carrying `indexes`.
///
/// `mode` is the member the capacity mode is stated through and the value it states, or
/// `None` for a request that states the mode through neither member; `capacity` is the
/// table's own `ProvisionedThroughput`. `AttributeDefinitions` declares exactly the
/// attributes the table's key and the index key schemas name, each as a string — an
/// attribute no key schema uses is its own refusal, and these rows are about capacity.
fn create_body(
    name: &str,
    mode: Option<(&str, &str)>,
    capacity: Option<(i64, i64)>,
    indexes: &[Value],
) -> Value {
    let mut body = json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": TABLE_KEY, "KeyType": "HASH"}],
        "AttributeDefinitions": declared_attributes(indexes),
    });
    if let Some((member, value)) = mode {
        body[member] = json!(value);
    }
    if let Some((read, write)) = capacity {
        body["ProvisionedThroughput"] =
            json!({"ReadCapacityUnits": read, "WriteCapacityUnits": write});
    }
    if !indexes.is_empty() {
        body["GlobalSecondaryIndexes"] = json!(indexes);
    }
    body
}

/// The `AttributeDefinitions` such a body carries: the table's own key plus every attribute
/// the index key schemas name, once each, in the order they are first named.
fn declared_attributes(indexes: &[Value]) -> Value {
    let mut names = vec![TABLE_KEY.to_string()];
    for index in indexes {
        for element in index["KeySchema"].as_array().cloned().unwrap_or_default() {
            let name = element["AttributeName"].as_str().unwrap_or_default().to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    json!(names
        .iter()
        .map(|name| json!({"AttributeName": name, "AttributeType": "S"}))
        .collect::<Vec<Value>>())
}

/// The status, the wire error code and the message one refused call answered with.
async fn refusal(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, String, String) {
    let (status, answered) = call(router, operation, body).await;
    (status, error_code(&answered), message(&answered))
}

#[tokio::test]
async fn an_index_declared_with_its_table_is_told_the_member_it_left_out() {
    let router = emulator();

    // (case, the table the declaration creates, the body, the index at fault)
    let rows: [(&str, &str, Value, &str); 5] = [
        (
            "one index, the mode stated through BillingMode",
            "mode-member-table",
            create_body(
                "mode-member-table",
                Some(("BillingMode", "PROVISIONED")),
                Some((1, 1)),
                &[global_index("by-tag", &[("tag", "HASH")], None)],
            ),
            "by-tag",
        ),
        (
            "one index, the mode stated through neither member",
            "defaulted-mode-table",
            create_body(
                "defaulted-mode-table",
                None,
                Some((4, 7)),
                &[global_index(
                    "Index.With-Odd_Name3",
                    &[("tag", "HASH")],
                    None,
                )],
            ),
            "Index.With-Odd_Name3",
        ),
        (
            "an index whose key schema carries a sort key too",
            "sorted-index-table",
            create_body(
                "sorted-index-table",
                Some(("TableThroughputMode", "PROVISIONED")),
                Some((1, 1)),
                &[global_index(
                    "by-tag-and-note",
                    &[("tag", "HASH"), ("note", "RANGE")],
                    None,
                )],
            ),
            "by-tag-and-note",
        ),
        (
            "the second of two indexes, the first carrying capacity",
            "second-of-two-table",
            create_body(
                "second-of-two-table",
                Some(("BillingMode", "PROVISIONED")),
                Some((1, 1)),
                &[
                    global_index("has-capacity", &[("tag", "HASH")], Some((2, 3))),
                    global_index("has-none", &[("note", "HASH")], None),
                ],
            ),
            "has-none",
        ),
        (
            "the middle of three indexes",
            "middle-of-three-table",
            create_body(
                "middle-of-three-table",
                Some(("BillingMode", "PROVISIONED")),
                Some((1, 1)),
                &[
                    global_index("first-index", &[("tag", "HASH")], Some((1, 1))),
                    global_index("second-index", &[("note", "HASH")], None),
                    global_index("third-index", &[("rank", "HASH")], None),
                ],
            ),
            "second-index",
        ),
    ];

    for (case, table, body, index) in rows {
        let answered = refusal(&router, "CreateTable", body).await;
        assert_eq!(
            answered,
            (
                400,
                "ValidationException".to_string(),
                not_specified(index)
            ),
            "case {case:?}: expected the absent member named beside {index:?}, got {answered:?}"
        );
        // A refused declaration creates nothing: the name it asked for resolves to no table.
        let (status, said) = call(&router, "DescribeTable", json!({"TableName": table})).await;
        assert_eq!(
            (status, error_code(&said)),
            (400, "ResourceNotFoundException".to_string()),
            "case {case:?}: a refused create must write no table, got {status} with {said}"
        );
    }
}

#[tokio::test]
async fn an_index_declared_on_a_live_table_is_told_the_two_capacity_members() {
    let router = emulator();

    // The provisioned table an entry adds an index to, and the on-demand table whose
    // capacity mode a switch moves under the index it already carries.
    ok(
        &router,
        "CreateTable",
        create_body(
            "live-provisioned-table",
            Some(("BillingMode", "PROVISIONED")),
            Some((1, 1)),
            &[],
        ),
    )
    .await;
    describe_when_active(&router, "the table an entry adds to", "live-provisioned-table").await;
    ok(
        &router,
        "CreateTable",
        create_body(
            "switching-table",
            Some(("BillingMode", "PAY_PER_REQUEST")),
            None,
            &[global_index("carried-index", &[("tag", "HASH")], None)],
        ),
    )
    .await;
    // The switch addresses a table whose index is built: the index's own status is what the
    // switch moves, so the wait is for every index to report ACTIVE as well.
    table_when(&router, "the switched table", REGION, "switching-table", |table| {
        table["TableStatus"] == json!("ACTIVE")
            && table["GlobalSecondaryIndexes"]
                .as_array()
                .is_some_and(|indexes| {
                    indexes
                        .iter()
                        .all(|index| index["IndexStatus"] == json!("ACTIVE"))
                })
    })
    .await;

    // (case, the body, the index at fault)
    let rows: [(&str, Value, &str); 3] = [
        (
            "an entry that adds an index stating no capacity",
            json!({"TableName": "live-provisioned-table",
                   "AttributeDefinitions": [{"AttributeName": "tag", "AttributeType": "S"}],
                   "GlobalSecondaryIndexUpdates": [{"Create": {
                       "IndexName": "added-index",
                       "KeySchema": [{"AttributeName": "tag", "KeyType": "HASH"}],
                       "Projection": {"ProjectionType": "ALL"}}}]}),
            "added-index",
        ),
        (
            "an added index whose key schema carries a sort key too",
            json!({"TableName": "live-provisioned-table",
                   "AttributeDefinitions": [{"AttributeName": "tag", "AttributeType": "S"},
                                            {"AttributeName": "note", "AttributeType": "N"}],
                   "GlobalSecondaryIndexUpdates": [{"Create": {
                       "IndexName": "added.sorted-index",
                       "KeySchema": [{"AttributeName": "tag", "KeyType": "HASH"},
                                     {"AttributeName": "note", "KeyType": "RANGE"}],
                       "Projection": {"ProjectionType": "KEYS_ONLY"}}}]}),
            "added.sorted-index",
        ),
        (
            "a switch to provisioned under an index that carries none",
            json!({"TableName": "switching-table",
                   "BillingMode": "PROVISIONED",
                   "ProvisionedThroughput": {"ReadCapacityUnits": 1,
                                             "WriteCapacityUnits": 1}}),
            "carried-index",
        ),
    ];

    for (case, body, index) in rows {
        let answered = refusal(&router, "UpdateTable", body).await;
        assert_eq!(
            answered,
            (
                400,
                "ValidationException".to_string(),
                both_members_required(index)
            ),
            "case {case:?}: expected the two capacity members named beside {index:?}, got \
             {answered:?}"
        );
    }

    // Neither refusal changed a thing: the provisioned table carries no index, and the
    // switched table is still on demand with the index it was created with.
    let provisioned = describe_when_active(
        &router,
        "after the refused entries",
        "live-provisioned-table",
    )
    .await;
    assert_eq!(
        provisioned["GlobalSecondaryIndexes"],
        Value::Null,
        "case {:?}: a refused entry must add no index, got {provisioned}",
        "after the refused entries"
    );
    let switched = describe_when_active(&router, "after the refused switch", "switching-table").await;
    assert_eq!(
        (
            switched["BillingModeSummary"]["BillingMode"].clone(),
            switched["GlobalSecondaryIndexes"][0]["IndexName"].clone()
        ),
        (json!("PAY_PER_REQUEST"), json!("carried-index")),
        "case {:?}: a refused switch must leave the mode and the index alone, got {switched}",
        "after the refused switch"
    );
}

#[tokio::test]
async fn an_index_that_states_a_pair_its_mode_has_no_setting_for_is_told_the_mode() {
    let router = emulator();

    // The other half of the same rule: an index of an ON-DEMAND table has no provisioned
    // pair to set, so a declaration that states one is refused naming the member, the index
    // and the mode. The rows span the declaration the index arrived in, the index's name and
    // key schema, how many indexes the declaration carries and which of them states a pair.
    ok(
        &router,
        "CreateTable",
        create_body(
            "live-on-demand-table",
            Some(("BillingMode", "PAY_PER_REQUEST")),
            None,
            &[],
        ),
    )
    .await;
    describe_when_active(&router, "the table an entry adds to", "live-on-demand-table").await;

    // (case, the operation, the body, the index at fault)
    let rows: [(&str, &str, Value, &str); 4] = [
        (
            "one index declared with an on-demand table",
            "CreateTable",
            create_body(
                "on-demand-paired-table",
                Some(("BillingMode", "PAY_PER_REQUEST")),
                None,
                &[global_index("by-tag", &[("tag", "HASH")], Some((2, 3)))],
            ),
            "by-tag",
        ),
        (
            "the second of two, the first carrying no pair",
            "CreateTable",
            create_body(
                "on-demand-second-table",
                Some(("TableThroughputMode", "PAY_PER_REQUEST")),
                None,
                &[
                    global_index("has-none", &[("tag", "HASH")], None),
                    global_index(
                        "Paired.Index-2",
                        &[("note", "HASH"), ("rank", "RANGE")],
                        Some((1, 1)),
                    ),
                ],
            ),
            "Paired.Index-2",
        ),
        (
            "an entry that adds an index stating a pair",
            "UpdateTable",
            json!({"TableName": "live-on-demand-table",
                   "AttributeDefinitions": [{"AttributeName": "tag", "AttributeType": "S"}],
                   "GlobalSecondaryIndexUpdates": [{"Create": {
                       "IndexName": "added-paired-index",
                       "KeySchema": [{"AttributeName": "tag", "KeyType": "HASH"}],
                       "Projection": {"ProjectionType": "ALL"},
                       "ProvisionedThroughput": {"ReadCapacityUnits": 5,
                                                 "WriteCapacityUnits": 6}}}]}),
            "added-paired-index",
        ),
        (
            "an entry that adds an index stating the smallest pair there is",
            "UpdateTable",
            json!({"TableName": "live-on-demand-table",
                   "AttributeDefinitions": [{"AttributeName": "note", "AttributeType": "N"}],
                   "GlobalSecondaryIndexUpdates": [{"Create": {
                       "IndexName": "added.other-index",
                       "KeySchema": [{"AttributeName": "note", "KeyType": "HASH"}],
                       "Projection": {"ProjectionType": "KEYS_ONLY"},
                       "ProvisionedThroughput": {"ReadCapacityUnits": 1,
                                                 "WriteCapacityUnits": 1}}}]}),
            "added.other-index",
        ),
    ];

    for (case, operation, body, index) in rows {
        let answered = refusal(&router, operation, body).await;
        assert_eq!(
            answered,
            (
                400,
                "ValidationException".to_string(),
                should_not_be_specified(index)
            ),
            "case {case:?} ({operation}): expected the member, {index:?} and the mode named, \
             got {answered:?}"
        );
    }

    // The refusals wrote nothing: the live table still carries no index.
    let described =
        describe_when_active(&router, "after the refused entries", "live-on-demand-table").await;
    assert_eq!(
        described["GlobalSecondaryIndexes"],
        Value::Null,
        "case {:?}: a refused entry must add no index, got {described}",
        "after the refused entries"
    );
}

#[tokio::test]
async fn an_index_whose_capacity_its_mode_admits_is_created_and_reported() {
    let router = emulator();

    // The CONTROL for the provisioned half: each index states its own pair, and the table's
    // description reports exactly the figures it was declared with.
    ok(
        &router,
        "CreateTable",
        create_body(
            "served-provisioned-table",
            Some(("BillingMode", "PROVISIONED")),
            Some((1, 1)),
            &[
                global_index("by-tag", &[("tag", "HASH")], Some((2, 3))),
                global_index("by-note", &[("note", "HASH")], Some((4, 5))),
            ],
        ),
    )
    .await;
    let described =
        describe_when_active(&router, "a provisioned create", "served-provisioned-table").await;
    for (case, index, read, write) in [
        ("the first index's declared pair", "by-tag", 2, 3),
        ("the second index's declared pair", "by-note", 4, 5),
    ] {
        let reported = described["GlobalSecondaryIndexes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|described| described["IndexName"] == json!(index))
            .unwrap_or(Value::Null);
        assert_eq!(
            (
                reported["ProvisionedThroughput"]["ReadCapacityUnits"].clone(),
                reported["ProvisionedThroughput"]["WriteCapacityUnits"].clone()
            ),
            (json!(read), json!(write)),
            "case {case:?}: expected {index:?} to report {read}/{write}, got {reported}"
        );
    }

    // The CONTROL for the other capacity mode: an ON-DEMAND table's index carries no
    // provisioned pair at all, so a declaration that states none is served.
    ok(
        &router,
        "CreateTable",
        create_body(
            "served-on-demand-table",
            Some(("BillingMode", "PAY_PER_REQUEST")),
            None,
            &[global_index("by-tag", &[("tag", "HASH")], None)],
        ),
    )
    .await;
    let on_demand =
        describe_when_active(&router, "an on-demand create", "served-on-demand-table").await;
    assert_eq!(
        on_demand["GlobalSecondaryIndexes"][0]["IndexName"],
        json!("by-tag"),
        "case {:?}: an on-demand index needs no capacity, got {on_demand}",
        "an on-demand create"
    );
}
