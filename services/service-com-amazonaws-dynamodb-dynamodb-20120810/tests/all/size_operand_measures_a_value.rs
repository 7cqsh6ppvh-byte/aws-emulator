// SPDX-License-Identifier: CC0-1.0

//! What the expression language's `size` call may be given, and what it answers.
//!
//! RULE under test: `size` reports the size of the operand it is given — "size (path) —
//! Returns a number representing an attribute's size" (the `ConditionExpression` function
//! reference) — and that operand may be a VALUE the request carried as well as a document
//! path: a bound value is measured as it stands, so the call answers a number and the
//! comparison around it is evaluated, never refused. Only the types that HAVE a size can
//! be measured — the bytes of a string, the bytes of a binary value, the members of a set,
//! the elements of a list, the entries of a map — so a bound value of a type with no size
//! (a number, a boolean, a null) could only have been meant as a location, and that is the
//! one refusal left: HTTP 400 `ValidationException` stating "Operator or function requires
//! a document path; operator or function: size".
//!
//! The rows differ along what the rule generalises over: the TYPE of the measured value
//! (every member of the model's `AttributeValue` union), the operand FORM (a bound value, a
//! grouped bound value, a document path), the comparison the call stands in (`=`, `<>`,
//! `<`, `>=`, `BETWEEN`), the expression MEMBER the text arrived in (`FilterExpression`,
//! `ConditionExpression`) and the operation carrying it (both table walks and the three
//! single-item writes). The predicate `size(:value) = :number` reads nothing off the item,
//! so what it selects is a fact of the request alone: the seeded item is answered when it
//! holds and no item is when it does not — which is how a row tells an EVALUATED call from
//! a refused one.
//!
//! The type codes and their values come from this service's Smithy model, the members of
//! the `AttributeValue` union
//! (`smithy_query(query="shape", shape="AttributeValue")`); the sizes a row expects are the
//! documented ones for each of them.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row addresses: one string partition key, one seeded item.
const TABLE: &str = "SizeOperandDomain";

/// The envelope a refusal about a WRITE's own intent member is stated inside.
const ENVELOPE: &str = "1 validation error detected: ";

/// The key of the one seeded item.
fn key() -> Value {
    json!({"pk": {"S": "k1"}})
}

/// The emulator with the table and one item in place, so no row is refused for its table
/// or its key instead of for the rule under test.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({"TableName": TABLE, "BillingMode": "PAY_PER_REQUEST",
               "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
               "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}]}),
    )
    .await;
    describe_when_active(&router, TABLE, TABLE).await;
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE,
               "Item": {"pk": {"S": "k1"}, "s": {"S": "hello"},
                        "set": {"SS": ["a", "b", "c"]},
                        "lst": {"L": [{"S": "x"}, {"S": "y"}]},
                        "map": {"M": {"a": {"S": "b"}}},
                        "bin": {"B": ::aws_smithy_types::base64::encode([1u8, 2, 3, 4])}}}),
    )
    .await;
    router
}

/// Every `AttributeValue` type that HAS a size, as a request binds it, with the number
/// `size` answers for that value: a string's and a binary value's bytes, and a set's, a
/// list's and a map's member count.
fn values_with_a_size() -> Vec<(&'static str, Value, i64)> {
    vec![
        ("S", json!({"S": "hello"}), 5),
        ("S empty", json!({"S": ""}), 0),
        (
            "B",
            json!({"B": ::aws_smithy_types::base64::encode([7u8, 8, 9])}),
            3,
        ),
        ("SS", json!({"SS": ["a", "b"]}), 2),
        ("NS", json!({"NS": ["1", "2", "3"]}), 3),
        (
            "BS",
            json!({"BS": [::aws_smithy_types::base64::encode([1u8])]}),
            1,
        ),
        ("L", json!({"L": [{"S": "a"}, {"N": "2"}]}), 2),
        ("M", json!({"M": {"a": {"S": "b"}, "c": {"N": "1"}}}), 2),
        ("L empty", json!({"L": []}), 0),
        ("M empty", json!({"M": {}}), 0),
    ]
}

/// Every `AttributeValue` type that has NO size, as a request binds it.
fn values_without_a_size() -> Vec<(&'static str, Value)> {
    vec![
        ("N", json!({"N": "12345"})),
        ("BOOL", json!({"BOOL": true})),
        ("NULL", json!({"NULL": true})),
    ]
}

/// AWS's fixed sentence for an operand position that could only have been a location.
fn needs_a_path() -> String {
    "Operator or function requires a document path; operator or function: size".to_string()
}

/// That sentence as the expression `member` states it, enveloped where the member is a
/// write's own intent.
fn clause(member: &str, enveloped: bool) -> String {
    let envelope = if enveloped { ENVELOPE } else { "" };
    format!("{envelope}Invalid {member}: {}", needs_a_path())
}

/// Drive one Scan whose filter is `expression`, answering the page it was served.
async fn scanned(
    router: &MultiServiceRouter,
    case: &str,
    expression: &str,
    values: Value,
) -> Value {
    let (status, answered) = call(
        router,
        "Scan",
        json!({"TableName": TABLE, "FilterExpression": expression,
               "ExpressionAttributeValues": values}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected a served page, got {status} with {answered}"
    );
    answered
}

/// RULE: a bound value of a type that has a size is MEASURED, so the comparison around
/// the call is evaluated — the page it selects is the one the request's own numbers decide.
#[tokio::test]
async fn a_size_call_measures_the_value_the_request_bound() {
    let router = seeded().await;

    for (datatype, value, size) in values_with_a_size() {
        // Compared with the size it IS: the predicate holds for every item the scan
        // reads, so the one seeded item is answered.
        let case = format!("a {datatype} value compared with its own size");
        let page = scanned(
            &router,
            &case,
            "size(:v) = :n",
            json!({":v": value.clone(), ":n": {"N": size.to_string()}}),
        )
        .await;
        assert_eq!(
            (page["Count"].clone(), page["ScannedCount"].clone()),
            (json!(1), json!(1)),
            "case {case:?}: expected the seeded item answered, got {page}"
        );

        // Compared with a number it is NOT: the predicate holds for nothing, which is an
        // empty page and never a refusal.
        let case = format!("a {datatype} value compared with another size");
        let page = scanned(
            &router,
            &case,
            "size(:v) = :n",
            json!({":v": value.clone(), ":n": {"N": (size + 1).to_string()}}),
        )
        .await;
        assert_eq!(
            (page["Count"].clone(), page["ScannedCount"].clone()),
            (json!(0), json!(1)),
            "case {case:?}: expected an empty page, got {page}"
        );
    }
}

/// RULE: the measured value is read through every form and comparison the grammar states
/// one in — grouped, ordered, ranged, and beside a path the same call measures.
#[tokio::test]
async fn a_measured_value_is_read_through_every_form_the_grammar_states_it_in() {
    let router = seeded().await;

    // (case, the filter, the substitutions, how many of the one seeded item it selects)
    let rows: Vec<(&str, &str, Value, i64)> = vec![
        (
            "a grouped bound value",
            "size((:v)) = :n",
            json!({":v": {"S": "hello"}, ":n": {"N": "5"}}),
            1,
        ),
        (
            "an inequality over a bound value",
            "size(:v) <> :n",
            json!({":v": {"S": "hello"}, ":n": {"N": "4"}}),
            1,
        ),
        (
            "an ordering over a bound value",
            "size(:v) > :n",
            json!({":v": {"S": "hello"}, ":n": {"N": "4"}}),
            1,
        ),
        (
            "an ordering a bound value does not satisfy",
            "size(:v) < :n",
            json!({":v": {"S": "hello"}, ":n": {"N": "4"}}),
            0,
        ),
        (
            "a range a bound value sits inside",
            "size(:v) BETWEEN :low AND :high",
            json!({":v": {"L": [{"S": "a"}, {"S": "b"}]},
                   ":low": {"N": "1"}, ":high": {"N": "3"}}),
            1,
        ),
        (
            "a bound value measured against the size of a stored attribute",
            "size(:v) = size(s)",
            json!({":v": {"S": "world"}}),
            1,
        ),
        (
            "a bound value whose size differs from the stored one",
            "size(:v) = size(bin)",
            json!({":v": {"S": "hello"}}),
            0,
        ),
        (
            "the stored forms the call has always measured",
            "size(s) = :n",
            json!({":n": {"N": "5"}}),
            1,
        ),
        (
            "a measured value beside a condition over the item",
            "size(:v) = :n AND begins_with(s, :p)",
            json!({":v": {"SS": ["a", "b", "c"]}, ":n": {"N": "3"},
                   ":p": {"S": "hel"}}),
            1,
        ),
    ];

    for (case, expression, values, selected) in rows {
        let page = scanned(&router, case, expression, values).await;
        assert_eq!(
            page["Count"],
            json!(selected),
            "case {case:?}: expected {selected} item(s) selected, got {page}"
        );
    }
}

/// RULE: a bound value of a type that has NO size leaves nothing but a location that could
/// have carried one, so the call is refused for the path it needs — in every member the
/// expression language reads a `size` call in, and on every operation that carries one.
#[tokio::test]
async fn a_value_of_a_type_with_no_size_is_refused_for_the_path_the_call_needs() {
    let router = seeded().await;

    for (datatype, value) in values_without_a_size() {
        // (case, operation, the request, the member its clause names, enveloped)
        let rows: Vec<(String, &str, Value, &str, bool)> = vec![
            (
                format!("a scan filtering on the size of a {datatype} value"),
                "Scan",
                json!({"TableName": TABLE, "FilterExpression": "size(:v) = :n",
                       "ExpressionAttributeValues": {":v": value.clone(), ":n": {"N": "1"}}}),
                "FilterExpression",
                false,
            ),
            (
                format!("a query filtering on the size of a {datatype} value"),
                "Query",
                json!({"TableName": TABLE, "KeyConditionExpression": "pk = :k",
                       "FilterExpression": "size(:v) = :n",
                       "ExpressionAttributeValues": {":k": {"S": "k1"},
                                                     ":v": value.clone(),
                                                     ":n": {"N": "1"}}}),
                "FilterExpression",
                false,
            ),
            (
                format!("a put conditioned on the size of a {datatype} value"),
                "PutItem",
                json!({"TableName": TABLE, "Item": key(),
                       "ConditionExpression": "size(:v) = :n",
                       "ExpressionAttributeValues": {":v": value.clone(), ":n": {"N": "1"}}}),
                "ConditionExpression",
                true,
            ),
            (
                format!("an update conditioned on the size of a {datatype} value"),
                "UpdateItem",
                json!({"TableName": TABLE, "Key": key(),
                       "UpdateExpression": "SET s = :written",
                       "ConditionExpression": "size(:v) = :n",
                       "ExpressionAttributeValues": {":v": value.clone(), ":n": {"N": "1"},
                                                     ":written": {"S": "written"}}}),
                "ConditionExpression",
                true,
            ),
            (
                format!("a delete conditioned on the size of a {datatype} value"),
                "DeleteItem",
                json!({"TableName": TABLE, "Key": key(),
                       "ConditionExpression": "size(:v) = :n",
                       "ExpressionAttributeValues": {":v": value.clone(), ":n": {"N": "1"}}}),
                "ConditionExpression",
                true,
            ),
            (
                format!("a scan filtering on the grouped size of a {datatype} value"),
                "Scan",
                json!({"TableName": TABLE, "FilterExpression": "size((:v)) = :n",
                       "ExpressionAttributeValues": {":v": value.clone(), ":n": {"N": "1"}}}),
                "FilterExpression",
                false,
            ),
        ];

        for (case, operation, request, member, enveloped) in rows {
            let (status, answered) = call(&router, operation, request).await;
            let expected = clause(member, enveloped);
            assert_eq!(
                (status, error_code(&answered).as_str(), message(&answered)),
                (400, "ValidationException", expected.clone()),
                "case {case:?}: expected {expected:?}, got {status} with {answered}"
            );
        }
    }

    // Every row above was refused before anything was written: the seeded item stands.
    let stored = ok(&router, "GetItem", json!({"TableName": TABLE, "Key": key()})).await;
    assert_eq!(
        stored["Item"]["s"],
        json!({"S": "hello"}),
        "case the seeded item: a refused conditional write stores nothing, got {stored}"
    );
}

/// RULE, on the WRITE surfaces: a measured value is evaluated there too, so a condition
/// over one decides whether the write lands rather than refusing it.
#[tokio::test]
async fn a_conditional_write_evaluates_the_size_of_a_bound_value() {
    let router = seeded().await;

    // The condition holds — `size(:v)` is 5 and the number it is compared with is 5 — so
    // the update is applied.
    ok(
        &router,
        "UpdateItem",
        json!({"TableName": TABLE, "Key": key(),
               "UpdateExpression": "SET s = :written",
               "ConditionExpression": "size(:v) = :n",
               "ExpressionAttributeValues": {":v": {"S": "hello"}, ":n": {"N": "5"},
                                             ":written": {"S": "applied"}}}),
    )
    .await;
    let stored = ok(&router, "GetItem", json!({"TableName": TABLE, "Key": key()})).await;
    assert_eq!(
        stored["Item"]["s"],
        json!({"S": "applied"}),
        "case a condition whose measured value holds: the update landed, got {stored}"
    );

    // And a condition the measured value does not satisfy is an unmet CONDITION, not an
    // invalid request.
    let (status, answered) = call(
        &router,
        "DeleteItem",
        json!({"TableName": TABLE, "Key": key(),
               "ConditionExpression": "size(:v) = :n",
               "ExpressionAttributeValues": {":v": {"S": "hello"}, ":n": {"N": "4"}}}),
    )
    .await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ConditionalCheckFailedException"),
        "case a condition whose measured value does not hold: expected the condition to \
         fail, got {status} with {answered}"
    );
    let stored = ok(&router, "GetItem", json!({"TableName": TABLE, "Key": key()})).await;
    assert_eq!(
        stored["Item"]["s"],
        json!({"S": "applied"}),
        "case a condition that does not hold: the delete was not applied, got {stored}"
    );
}
