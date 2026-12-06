// SPDX-License-Identifier: CC0-1.0

//! The DETAIL a DynamoDB refusal states after the sentence that classifies it, driven end to
//! end over the wire.
//!
//! A DynamoDB refusal message is a sentence that says WHICH class of defect was found,
//! followed — where that class has more than one cause — by the clause that says WHICH cause
//! it was, and the clause is part of the contract a client matches on. Five rules, each
//! asserted over a TABLE of inputs rather than one request:
//!
//! RULE A — a resume token the read cannot place in the schema being paged is refused with
//! the invalid-token sentence AND the reason clause for the defect found: a token that is no
//! key of that schema states the mismatch the schema states ("The provided key element does
//! not match the schema"), so the prefix never stands alone. The rows span HOW the token
//! fails to be that key, the schema being paged and the read carrying it.
//!
//! RULE B — a constraint clause about a capped list of request OBJECTS quotes the rejected
//! list, in the object rendering this service renders a refused structure value in
//! ([`crate::coral_value_rendering`] builds it from the request), beside the member path the
//! request validator reports and the bound from the model
//! (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#TransactWriteItemList")` is
//! `@length{min:1,max:100}`). The rows span the four actions a transactional write carries
//! and the members each of them states.
//!
//! RULE C — the legacy `AttributeUpdates` action that needs a value and was given none is
//! refused with AWS's fixed sentence inside the `<N> validation error(s) detected: `
//! envelope, naming NO attribute: the sentence states the rule ("Only DELETE action is
//! allowed when no attribute value is specified") and nothing of the entry that broke it.
//! The rows span the actions that need a value and the attribute names the entries are keyed
//! by, with `DELETE` as the control that needs none.
//!
//! RULE D — a legacy `KeyConditions` entry whose `AttributeValueList` mixes `AttributeValue`
//! types is refused for THAT, before the comparison it names is held to anything: a list that
//! is not of one type is the operands of no comparison, so a caller is not told to change the
//! operator instead. The rows span the comparisons a key condition may and may not be stated
//! with and the type pairs the list mixes, with a single-type list as the control that does
//! reach the operator rule.
//!
//! RULE E — the documented nesting quota is stated with its detail clause wherever it is
//! raised, the per-statement `Error` of a PartiQL batch included: "Nesting Levels have
//! exceeded supported limits: Attributes in the item have nested levels beyond supported
//! limit". The rows span the surface (a batch slot, a single statement, an item write) and
//! how the value reached it.
//!
//! Every call goes over the wire (`POST /` with
//! `X-Amz-Target: DynamoDB_20120810.<Operation>`) through the same `MultiServiceRouter` the
//! emulator's front doors use.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::coral_value_rendering::transact_write_items;
use crate::emulator::{call, emulator, error_code, message, ok};

/// The table the rows address: a string partition key and a number sort key, so a token can
/// leave an element out and a key element can carry the other key's type.
const TABLE: &str = "RefusalReasonClauses";

/// A global secondary index with a key space of its own, so a cursor is read through two
/// schemas.
const INDEX: &str = "ByTenant";

/// The `@length` maximum the model declares on both transactional action lists.
const CAP: usize = 100;

/// The envelope AWS counts one violated member in.
const ONE_VIOLATION: &str = "1 validation error detected: ";

/// The clause every refusal of a parameter VALUE in this service opens with.
const INVALID_PARAMETER: &str = "One or more parameter values were invalid";

/// The invalid-token sentence every refusal of an unusable resume token opens with.
const START_KEY_INVALID: &str = "The provided starting key is invalid";

/// The reason clause a token that is no key of the schema being paged earns.
const NOT_THE_SCHEMA: &str = "The provided key element does not match the schema";

/// The whole refusal such a token earns.
fn start_key_not_the_schema() -> String {
    format!("{START_KEY_INVALID}: {NOT_THE_SCHEMA}")
}

/// An emulator holding that table, with the index above and one stored item.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "KeySchema": [
                {"AttributeName": "pk", "KeyType": "HASH"},
                {"AttributeName": "sk", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "pk", "AttributeType": "S"},
                {"AttributeName": "sk", "AttributeType": "N"},
                {"AttributeName": "tenant", "AttributeType": "S"},
            ],
            "GlobalSecondaryIndexes": [{
                "IndexName": INDEX,
                "KeySchema": [{"AttributeName": "tenant", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "ALL"},
            }],
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    crate::emulator::describe_when_active(&router, "seed the reason-clause table", TABLE).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "p"}, "sk": {"N": "1"},
                                            "tenant": {"S": "OPEN"}, "data": {"S": "stored"}}}),
    )
    .await;
    router
}

/// Drive one call that must be refused, answering the message it was refused with.
async fn refused(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> String {
    let (status, answered) = call(router, operation, body).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
         {answered}"
    );
    message(&answered)
}

// ===========================================================================
// RULE A. An unusable resume token states the reason it is unusable
// ===========================================================================

#[tokio::test]
async fn an_unusable_resume_token_states_the_reason_after_the_invalid_token_sentence() {
    let router = seeded().await;

    // Each row: HOW the token fails to be a key of the schema being paged, and the index the
    // read pages (none for the base table). Every one of them is a map that is not that
    // schema's key, so every one earns the same reason clause.
    let rows: Vec<(&str, Option<&str>, Value)> = vec![
        (
            "an attribute the base-table schema declares no key for",
            None,
            json!({"nope": {"S": "x"}}),
        ),
        (
            "a declared key element left out",
            None,
            json!({"pk": {"S": "p"}}),
        ),
        (
            "a spare attribute beside the key",
            None,
            json!({"pk": {"S": "p"}, "sk": {"N": "1"}, "spare": {"S": "x"}}),
        ),
        (
            "a key element carrying the other key's type",
            None,
            json!({"pk": {"S": "p"}, "sk": {"S": "1"}}),
        ),
        ("no attribute at all", None, json!({})),
        (
            "an index cursor missing the table's half",
            Some(INDEX),
            json!({"tenant": {"S": "OPEN"}}),
        ),
        (
            "an index cursor carrying an attribute neither schema declares",
            Some(INDEX),
            json!({"tenant": {"S": "OPEN"}, "pk": {"S": "p"}, "sk": {"N": "1"},
                   "spare": {"S": "x"}}),
        ),
    ];

    let expected = start_key_not_the_schema();
    for (case, index, token) in rows {
        for operation in ["Query", "Scan"] {
            let case = format!("{case} on {operation}");
            let mut request = json!({"TableName": TABLE, "ExclusiveStartKey": token.clone()});
            if let Some(index) = index {
                request["IndexName"] = json!(index);
            }
            if operation == "Query" {
                let (attribute, value) = match index {
                    Some(_) => ("tenant", json!({"S": "OPEN"})),
                    None => ("pk", json!({"S": "p"})),
                };
                request["KeyConditionExpression"] = json!(format!("{attribute} = :p"));
                request["ExpressionAttributeValues"] = json!({":p": value});
            }
            let stated = refused(&router, &case, operation, request).await;
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            assert_ne!(
                stated, START_KEY_INVALID,
                "case {case:?}: the invalid-token sentence must not stand alone, got {stated:?}"
            );
        }
    }

    // The control: the token the page itself reported resumes the read rather than earning
    // any reason, so the rows above are about the token's shape and not about paging.
    let page = ok(
        &router,
        "Scan",
        json!({"TableName": TABLE, "Limit": 1, "ConsistentRead": true}),
    )
    .await;
    let resumed = ok(
        &router,
        "Scan",
        json!({"TableName": TABLE, "ConsistentRead": true,
               "ExclusiveStartKey": page["LastEvaluatedKey"].clone()}),
    )
    .await;
    assert_eq!(
        resumed["Count"],
        json!(0),
        "case the reported token: it resumes strictly after the only item, got {resumed}"
    );
}

// ===========================================================================
// RULE B. A capped action list is quoted back as the objects it carried
// ===========================================================================

/// One `TransactWriteItems` element per action the model declares, each stating every member
/// that action carries, so the rendering is driven over all four frames and over the members
/// a request can leave set or unset.
fn one_of_each_action(index: usize) -> Value {
    let key = json!({"pk": {"S": format!("k{index}")}, "sk": {"N": index.to_string()}});
    match index % 4 {
        0 => json!({"Put": {
            "TableName": TABLE,
            "Item": {"pk": {"S": format!("k{index}")}, "sk": {"N": index.to_string()},
                     "note": {"S": "written"}, "tags": {"SS": ["a", "b"]},
                     "doc": {"M": {"leaf": {"L": [{"N": "1"}, {"BOOL": true}]}}},
                     "blob": {"B": "YQ=="}, "gone": {"NULL": true}},
            "ConditionExpression": "attribute_not_exists(#n)",
            "ExpressionAttributeNames": {"#n": "note"},
            "ReturnValuesOnConditionCheckFailure": "ALL_OLD",
        }}),
        1 => json!({"Delete": {"TableName": TABLE, "Key": key}}),
        2 => json!({"Update": {
            "TableName": TABLE,
            "Key": key,
            "UpdateExpression": "SET note = :n",
            "ExpressionAttributeValues": {":n": {"S": "updated"}},
        }}),
        _ => json!({"ConditionCheck": {
            "TableName": TABLE,
            "Key": key,
            "ConditionExpression": "attribute_exists(pk)",
        }}),
    }
}

/// One row of the capped-list table: the case, how many actions the request carries, and the
/// element it builds at each position.
type CappedRow = (&'static str, usize, fn(usize) -> Value);

#[tokio::test]
async fn a_capped_action_list_is_quoted_back_as_the_objects_the_request_carried() {
    let router = seeded().await;

    // The rows differ along how far past the cap the list went and along the actions it
    // carries: one kind alone, and all four interleaved.
    let rows: Vec<CappedRow> = vec![
        ("one past the cap, all four actions", CAP + 1, one_of_each_action),
        ("half again past the cap, all four actions", CAP + CAP / 2, one_of_each_action),
        (
            "one past the cap, puts alone",
            CAP + 1,
            |index| one_of_each_action(index * 4),
        ),
    ];

    for (case, count, element) in rows {
        let actions: Vec<Value> = (0..count).map(element).collect();
        let stated = refused(
            &router,
            case,
            "TransactWriteItems",
            json!({"TransactItems": Value::Array(actions.clone())}),
        )
        .await;
        let expected = format!(
            "{ONE_VIOLATION}Value '{}' at 'transactItems' failed to satisfy constraint: Member \
             must have length less than or equal to {CAP}",
            transact_write_items(&actions)
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the rejected list quoted, got {stated:?}"
        );
    }

    // Nothing of the refused transactions was applied: the list is refused while the request
    // is read.
    let scanned = ok(
        &router,
        "Scan",
        json!({"TableName": TABLE, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        scanned["Count"],
        json!(1),
        "case a refused transaction: it writes nothing, got {scanned}"
    );
}

// ===========================================================================
// RULE C. The legacy update action that needs a value names no attribute
// ===========================================================================

#[tokio::test]
async fn a_legacy_update_action_that_needs_a_value_states_the_rule_and_no_attribute() {
    let router = seeded().await;

    // The actions the `AttributeValueUpdate` doc defines that need a value (`PUT` writes one,
    // `ADD` adds one), crossed with the attribute names an entry can be keyed by — including
    // the default, which is `PUT` for an entry stating no action at all.
    let expected = format!(
        "{ONE_VIOLATION}{INVALID_PARAMETER}: Only DELETE action is allowed when no attribute \
         value is specified"
    );
    for attribute in ["data", "other", "a.very.long.attribute.name"] {
        for action in [Some("PUT"), Some("ADD"), None] {
            let case = format!("the action {action:?} on {attribute:?} with no value");
            let mut entry = json!({});
            if let Some(action) = action {
                entry["Action"] = json!(action);
            }
            let stated = refused(
                &router,
                &case,
                "UpdateItem",
                json!({"TableName": TABLE, "Key": {"pk": {"S": "p"}, "sk": {"N": "1"}},
                       "AttributeUpdates": {attribute: entry}}),
            )
            .await;
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            assert!(
                !stated.contains(attribute),
                "case {case:?}: the sentence names no attribute, got {stated:?}"
            );
        }
    }

    // The control: `DELETE` is the one action that needs no value, and it removes the
    // attribute instead of being refused.
    ok(
        &router,
        "UpdateItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "p"}, "sk": {"N": "1"}},
               "AttributeUpdates": {"data": {"Action": "DELETE"}}}),
    )
    .await;
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "p"}, "sk": {"N": "1"}},
               "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        read["Item"].get("data"),
        None,
        "case the DELETE control: the attribute is removed, got {read}"
    );
}

// ===========================================================================
// RULE D. A mixed operand list is diagnosed before the comparison it names
// ===========================================================================

#[tokio::test]
async fn a_mixed_operand_list_is_diagnosed_before_the_comparison_it_names() {
    let router = seeded().await;

    // Each row: the comparison the entry names, whether a KEY condition may be stated with it
    // at all ("for KeyConditions, only the following comparison operators are supported: EQ |
    // LE | LT | GE | GT | BEGINS_WITH | BETWEEN" — the `Condition` doc), and the mixed list it
    // carries. The comparisons that take several operands are the ones a list can mix types
    // in: `BETWEEN` takes two and `IN` as many as the request chooses.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a comparison no index can be read through, mixing a string and a number",
            "IN",
            json!([{"S": "a"}, {"N": "1"}]),
        ),
        (
            "the same comparison mixing a string and a binary value",
            "IN",
            json!([{"S": "a"}, {"B": "YQ=="}]),
        ),
        (
            "the same comparison mixing a number and a string set",
            "IN",
            json!([{"N": "1"}, {"SS": ["a"]}]),
        ),
        (
            "an indexable comparison mixing a string and a number",
            "BETWEEN",
            json!([{"S": "a"}, {"N": "1"}]),
        ),
        (
            "an indexable comparison mixing a number and a string",
            "BETWEEN",
            json!([{"N": "1"}, {"S": "a"}]),
        ),
    ];

    let expected = format!(
        "{INVALID_PARAMETER}: AttributeValues inside AttributeValueList must be of same type"
    );
    for (case, operator, operands) in rows {
        let stated = refused(
            &router,
            case,
            "Query",
            json!({"TableName": TABLE, "KeyConditions": {
                "pk": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "p"}]},
                "sk": {"ComparisonOperator": operator, "AttributeValueList": operands},
            }}),
        )
        .await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({operator}): expected {expected:?}, got {stated:?}"
        );
    }

    // The control: a list of ONE type IS the operands of a comparison, so the entry is then
    // held to the comparisons a key condition may be stated with — which is where a
    // non-indexable comparison is reported, and only there.
    let not_indexable = format!(
        "{INVALID_PARAMETER}: Attempted conditional constraint is not an indexable operation"
    );
    let stated = refused(
        &router,
        "a non-indexable comparison over one type",
        "Query",
        json!({"TableName": TABLE, "KeyConditions": {
            "pk": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "p"}]},
            "sk": {"ComparisonOperator": "IN", "AttributeValueList": [{"N": "1"}, {"N": "2"}]},
        }}),
    )
    .await;
    assert_eq!(
        stated, not_indexable,
        "case a non-indexable comparison over one type: expected {not_indexable:?}, got \
         {stated:?}"
    );

    // And an indexable comparison over one type is SERVED, so neither refusal is about the
    // member itself.
    let answered = ok(
        &router,
        "Query",
        json!({"TableName": TABLE, "KeyConditions": {
            "pk": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "p"}]},
            "sk": {"ComparisonOperator": "BETWEEN",
                   "AttributeValueList": [{"N": "0"}, {"N": "9"}]},
        }}),
    )
    .await;
    assert_eq!(
        answered["Count"],
        json!(1),
        "case an indexable comparison over one type: it is served, got {answered}"
    );
}

// ===========================================================================
// RULE E. The nesting quota states its detail clause on every surface
// ===========================================================================

/// The documented ceiling on attribute nesting: "DynamoDB supports nested attributes up to 32
/// levels deep" (the Developer Guide's limits page).
const MAX_NESTING_LEVELS: usize = 32;

/// AWS's sentence for a value past that quota: the quota and the clause that says what about
/// the item was too deeply nested.
const NESTING_EXCEEDED: &str = "Nesting Levels have exceeded supported limits: Attributes in \
                                the item have nested levels beyond supported limit";

/// A value nesting `levels` levels deep: `levels - 1` wrapping maps around one scalar leaf.
fn nested(levels: usize) -> Value {
    let mut value = json!({"S": "leaf"});
    for _ in 1..levels {
        value = json!({"M": {"k": value}});
    }
    value
}

#[tokio::test]
async fn the_nesting_quota_states_its_detail_clause_on_every_surface() {
    let router = seeded().await;
    let past = MAX_NESTING_LEVELS + 1;

    // The PartiQL batch answers 200 and reports the refusal in the slot that carried the
    // value, so that slot's `Error` message is the only signal a client has.
    let answered = ok(
        &router,
        "BatchExecuteStatement",
        json!({"Statements": [
            {"Statement": format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': ?, 'sk': ?, 'v': ?}}"),
             "Parameters": [{"S": "deep"}, {"N": "2"}, nested(past)]},
            {"Statement": format!("INSERT INTO \"{TABLE}\" VALUE {{'pk': ?, 'sk': ?, 'v': ?}}"),
             "Parameters": [{"S": "fine"}, {"N": "3"}, nested(MAX_NESTING_LEVELS)]},
        ]}),
    )
    .await;
    assert_eq!(
        answered["Responses"][0]["Error"],
        json!({"Code": "ValidationError", "Message": NESTING_EXCEEDED}),
        "case a batch slot past the quota: expected the quota and its detail clause, got \
         {answered}"
    );
    assert_eq!(
        answered["Responses"][1].get("Error"),
        None,
        "case the slot at the quota: it is served beside the refused one, got {answered}"
    );

    // The same quota on the single-statement surface, bare, and on the item API, inside the
    // validation envelope.
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a statement parameter past the quota",
            "ExecuteStatement",
            json!({"Statement": format!(
                       "INSERT INTO \"{TABLE}\" VALUE {{'pk': ?, 'sk': ?, 'v': ?}}"),
                   "Parameters": [{"S": "deep"}, {"N": "4"}, nested(past)]}),
            NESTING_EXCEEDED.to_string(),
        ),
        (
            "an item write past the quota",
            "PutItem",
            json!({"TableName": TABLE,
                   "Item": {"pk": {"S": "deep"}, "sk": {"N": "5"}, "v": nested(past)}}),
            format!("{ONE_VIOLATION}{NESTING_EXCEEDED}"),
        ),
        (
            "a bound expression value past the quota",
            "UpdateItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "p"}, "sk": {"N": "1"}},
                   "UpdateExpression": "SET v = :v",
                   "ExpressionAttributeValues": {":v": nested(past)}}),
            format!("{ONE_VIOLATION}{NESTING_EXCEEDED}"),
        ),
    ];
    for (case, operation, body, expected) in rows {
        let stated = refused(&router, case, operation, body).await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected {expected:?}, got {stated:?}"
        );
    }
}
