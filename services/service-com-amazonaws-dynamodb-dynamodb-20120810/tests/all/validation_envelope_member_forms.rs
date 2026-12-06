// SPDX-License-Identifier: CC0-1.0

//! WHICH MEMBER a `ValidationException` names, and WHAT of the rejected value it states.
//!
//! Four rules about the refusal envelope, each over a TABLE of inputs rather than one
//! recorded request:
//!
//! 1. the list of attribute names a READ narrows its result to (`AttributesToGet`, whose
//!    target declares `@length{min:1}` — `smithy_query(query="shape",
//!    shape="com.amazonaws.dynamodb#AttributeNameList")`) is, where its clause is the whole
//!    refusal, named by the API-cased member path with NO value rendered beside it,
//!    whichever operation carried it;
//! 2. a clause about the member that NAMES the table states the form a table NAME must take
//!    — 3..=255 characters of `[a-zA-Z0-9_.-]`, one clause per rule the submitted name
//!    breaks — rather than the wider bound the member that also admits a table's ARN
//!    declares (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#TableArn")` gives
//!    `@length` 1..1024), wherever that clause stands beside other members' clauses — except
//!    for the ONE value that bound turns down, the name of no characters, which the
//!    operations that answer an unusable selector themselves report by that bound;
//! 3. a transactional action list past the `@length` maximum the model declares for it
//!    (`TransactGetItemList` and `TransactWriteItemList`, both `@length{min:1,max:100}`) is
//!    refused with the member named by the path the request validator builds and the
//!    rejected list QUOTED in the object rendering this service states a refused structure
//!    value in, while the same member's EMPTY case names the member as the API spells it and
//!    quotes nothing;
//! 4. the collection a duplicate-set-member refusal names is rendered by the SURFACE that
//!    carried the set — the members plain where the set is an attribute of an item a request
//!    WRITES, and each member quoted where the request only reads or compares with it — over
//!    the members collected before the repeat, in that set type's own order.
//!
//! The rows differ along what each rule generalises over: the OPERATION (the keyed read,
//! both paged reads, the batched read, the single-item writes, both transactions and a
//! control-plane update), the MEMBER's depth in the request (a top-level member and one
//! nested under the caller's own map key), WHAT ELSE the same request breaks (nothing, an
//! absent required member, an out-of-set enumerated member), the submitted name (empty, too
//! short, outside the pattern, at each published bound), how far past a cap a list went, and
//! the set TYPE and member order. Every bound and value set named here comes from the Smithy
//! model through `smithy_query`, and every published bound is driven AT the bound as well as
//! past it.

use serde_json::{json, Value};

use crate::coral_value_rendering::{transact_get_items, transact_write_items};
use crate::emulator::{call, emulator, error_code, message, ok, validation_envelope};
use crate::table_items::create_active_table;

/// The table the rows address: one string partition key, so a `Key` is one attribute and a
/// set is never part of the key schema.
const TABLE: &str = "EnvelopeMemberForms";

/// That key attribute.
const KEY: &str = "pk";

/// The cap both transactional action lists declare.
const CAP: usize = 100;

/// An emulator holding one ACTIVE table of that name.
async fn seeded() -> smithy_server_runtime::MultiServiceRouter {
    let router = emulator();
    create_active_table(&router, TABLE, &[(KEY, "HASH", "S")]).await;
    router
}

/// The refusal `request` earns, asserted to be a 400 `ValidationException` first so another
/// refusal cannot pass for this one.
async fn refusal(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> String {
    let (status, body) = call(router, operation, request).await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation}): expected 400 ValidationException, got {status} with {body}"
    );
    message(&body)
}

/// RULE 1: an empty projected-name list is refused by the API-cased member path with nothing
/// rendered where the submitted list would stand, on every operation that carries the member.
#[tokio::test]
async fn an_empty_projected_name_list_is_named_by_its_api_cased_member_alone() {
    let router = seeded().await;

    // (case, operation, request, the member path the clause must name).
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "a keyed read",
            "GetItem",
            json!({"TableName": TABLE, "Key": {KEY: {"S": "one"}}, "AttributesToGet": []}),
            "AttributesToGet".to_string(),
        ),
        (
            "a table walk",
            "Scan",
            json!({"TableName": TABLE, "AttributesToGet": []}),
            "AttributesToGet".to_string(),
        ),
        (
            "a keyed query",
            "Query",
            json!({"TableName": TABLE, "AttributesToGet": [],
                   "KeyConditionExpression": "pk = :p",
                   "ExpressionAttributeValues": {":p": {"S": "one"}}}),
            "AttributesToGet".to_string(),
        ),
        (
            // Nested under the table name the CALLER keyed the request map by, which is the
            // path the validating walk builds for it.
            "a batched read, under the caller's own map key",
            "BatchGetItem",
            json!({"RequestItems": {TABLE: {"Keys": [{KEY: {"S": "one"}}],
                                            "AttributesToGet": []}}}),
            format!("RequestItems.{TABLE}.member.AttributesToGet"),
        ),
    ];

    for (case, operation, request, path) in rows {
        let stated = refusal(&router, case, operation, request).await;
        let expected = validation_envelope(&[format!(
            "Value at '{path}' failed to satisfy constraint: Member must have length greater \
             than or equal to 1"
        )]);
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected the message {expected:?}, got {stated:?}"
        );
        // Neither the lowerCamel path the request validator builds nor any rendering of the
        // submitted list.
        for absent in ["'attributesToGet'", "Value '[]'", "Value ''"] {
            assert!(
                !stated.contains(absent),
                "case {case:?} ({operation}): the refusal must not state {absent:?}, got \
                 {stated:?}"
            );
        }
    }

    // The other side of the same bound: a list AT its minimum is no constraint violation —
    // it is read as the projection it is.
    for (case, operation, request) in [
        (
            "a keyed read at the list's minimum",
            "GetItem",
            json!({"TableName": TABLE, "Key": {KEY: {"S": "one"}},
                   "AttributesToGet": [KEY]}),
        ),
        (
            "a table walk at the list's minimum",
            "Scan",
            json!({"TableName": TABLE, "AttributesToGet": [KEY]}),
        ),
    ] {
        let (status, body) = call(&router, operation, request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (200, "<no __type>"),
            "case {case:?} ({operation}): a list at its published minimum is served, got \
             {status} with {body}"
        );
    }
}

/// RULE 2: wherever a clause about the table-naming member stands beside another member's,
/// it states the form a table NAME takes — one clause per rule the submitted name breaks,
/// with the name echoed — and not the wider bound the member declares, for every name that
/// bound admits; on the operations that answer an unusable selector themselves the form states
/// the first rule alone where the name is the whole refusal, and on the operations recorded to
/// state an absent member alone nothing of the form stands beside that absence.
#[tokio::test]
async fn a_table_name_beside_another_member_is_held_to_the_name_form() {
    let router = seeded().await;

    // The clauses the form states, over the submitted name.
    let too_short = |name: &str| {
        format!(
            "Value '{name}' at 'tableName' failed to satisfy constraint: Member must have \
             length greater than or equal to 3"
        )
    };
    let outside_the_pattern = |name: &str| {
        format!(
            "Value '{name}' at 'tableName' failed to satisfy constraint: Member must satisfy \
             regular expression pattern: [a-zA-Z0-9_.-]+"
        )
    };
    let absent = |member: &str| {
        format!("Value null at '{member}' failed to satisfy constraint: Member must not be null")
    };
    // The capacity figures a control-plane update states beside the name, so its rows report
    // the name's own clauses and not a member the request left out.
    let capacity = json!({"ReadCapacityUnits": 1, "WriteCapacityUnits": 1});

    // (case, operation, request, the clauses the refusal must state, in order).
    let rows: Vec<(&str, &str, Value, Vec<String>)> = vec![
        (
            // An empty name breaks BOTH rules on an operation whose refusal of that member is
            // the validator's own: it is shorter than the form's minimum and no expression
            // admitting a character is satisfied by it.
            "a control-plane update beside an empty name",
            "UpdateTable",
            json!({"TableName": "", "ProvisionedThroughput": capacity.clone()}),
            vec![too_short(""), outside_the_pattern("")],
        ),
        (
            // A one-character name is INSIDE the bound the member declares (`@length` min 1)
            // and below the form's own minimum, so the form answers for it and the pattern it
            // satisfies states nothing.
            "a control-plane update beside a one-character name",
            "UpdateTable",
            json!({"TableName": "a", "ProvisionedThroughput": capacity.clone()}),
            vec![too_short("a")],
        ),
        (
            "a control-plane update beside a name outside the pattern",
            "UpdateTable",
            json!({"TableName": "bad name!", "ProvisionedThroughput": capacity}),
            vec![outside_the_pattern("bad name!")],
        ),
        (
            // The same names beside a member the request states NO VALUE for: the keyed READ
            // counts the form's clauses about the name beside that absence, while the keyed
            // UPDATE and the single-item WRITE state the absence alone (`src/service.rs`'s
            // masked-form list).
            "a keyed read with no key, beside a name outside the pattern",
            "GetItem",
            json!({"TableName": "bad name!"}),
            vec![outside_the_pattern("bad name!"), absent("key")],
        ),
        (
            "a keyed update with no key, beside a name outside the pattern",
            "UpdateItem",
            json!({"TableName": "bad name!"}),
            vec![absent("key")],
        ),
        (
            "a single-item write with no item, beside a name outside the pattern",
            "PutItem",
            json!({"TableName": "bad name!"}),
            vec![absent("item")],
        ),
        (
            "a single-item write with no item, beside a name below the form's minimum",
            "PutItem",
            json!({"TableName": "ab"}),
            vec![absent("item")],
        ),
    ];

    for (case, operation, request, clauses) in rows {
        let stated = refusal(&router, case, operation, request).await;
        let expected = validation_envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected the message {expected:?}, got {stated:?}"
        );
        // Never the wider bound the member that also admits an ARN declares.
        for absent in [
            "greater than or equal to 1",
            "less than or equal to 1024",
        ] {
            assert!(
                !stated.contains(absent),
                "case {case:?} ({operation}): the refusal must not state {absent:?}, got \
                 {stated:?}"
            );
        }
    }

    // The other side: a name INSIDE the form breaks no rule of it, so what is reported is
    // the absent member alone — at each published bound of the form.
    let at_the_maximum = "a".repeat(255);
    for (case, name) in [
        ("a name at the form's minimum", "abc"),
        ("a name at the form's maximum", at_the_maximum.as_str()),
    ] {
        let stated = refusal(&router, case, "PutItem", json!({"TableName": name})).await;
        let expected = validation_envelope(&[absent("item")]);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the absent member alone, got {stated:?}"
        );
    }
}

/// RULE 2, the other half: WHICH ORDER the clauses of one refusal are stated in is a fact of
/// the OPERATION — the keyed read states its members in the order the model declares them,
/// while the keyed write states the same three members in an order of its own.
#[tokio::test]
async fn two_operations_state_the_same_three_members_in_their_own_orders() {
    let router = seeded().await;

    let below_the_floor = "Value '' at 'tableName' failed to satisfy constraint: Member must \
                           have length greater than or equal to 1";
    let absent_key =
        "Value null at 'key' failed to satisfy constraint: Member must not be null".to_string();
    let capacity = "Value 'BOGUS' at 'returnConsumedCapacity' failed to satisfy constraint: \
                    Member must satisfy enum value set: [INDEXES, TOTAL, NONE]";

    // The same three members broken by the same values, on the two operations that carry
    // them: only the ORDER differs.
    let rows: Vec<(&str, &str, Vec<String>)> = vec![
        (
            "a keyed read",
            "GetItem",
            vec![
                below_the_floor.to_string(),
                absent_key.clone(),
                capacity.to_string(),
            ],
        ),
        (
            "a keyed write",
            "UpdateItem",
            vec![
                capacity.to_string(),
                below_the_floor.to_string(),
                absent_key.clone(),
            ],
        ),
    ];

    for (case, operation, clauses) in rows {
        let stated = refusal(
            &router,
            case,
            operation,
            json!({"TableName": "", "ReturnConsumedCapacity": "BOGUS"}),
        )
        .await;
        let expected = validation_envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected the message {expected:?}, got {stated:?}"
        );
    }
}

/// RULE 3: a transactional action list past its cap is refused with the rejected list quoted
/// beside the member path the request validator reports it under, while the same member's
/// empty case quotes nothing.
#[tokio::test]
async fn a_transactional_action_list_past_its_cap_quotes_the_rejected_list() {
    let router = seeded().await;

    // (case, operation, how many actions, the element the row builds). One row of the table
    // below.
    struct Row {
        case: &'static str,
        operation: &'static str,
        count: usize,
        element: fn(usize) -> Value,
    }

    let rows: Vec<Row> = vec![
        Row {
            case: "a transactional read one past the cap",
            operation: "TransactGetItems",
            count: CAP + 1,
            element: |index| {
                json!({"Get": {"TableName": TABLE, "Key": {KEY: {"S": format!("k{index}")}}}})
            },
        },
        Row {
            case: "a transactional read half again past the cap",
            operation: "TransactGetItems",
            count: CAP + CAP / 2,
            element: |index| {
                json!({"Get": {"TableName": TABLE, "Key": {KEY: {"S": format!("k{index}")}}}})
            },
        },
        Row {
            case: "a transactional write one past the cap",
            operation: "TransactWriteItems",
            count: CAP + 1,
            element: |index| {
                json!({"Put": {"TableName": TABLE, "Item": {KEY: {"S": format!("k{index}")}}}})
            },
        },
    ];

    for Row {
        case,
        operation,
        count,
        element,
    } in rows
    {
        let actions: Vec<Value> = (0..count).map(element).collect();
        let stated = refusal(
            &router,
            case,
            operation,
            json!({"TransactItems": Value::Array(actions.clone())}),
        )
        .await;
        let rendered = if operation == "TransactGetItems" {
            transact_get_items(&actions)
        } else {
            transact_write_items(&actions)
        };
        let expected = validation_envelope(&[format!(
            "Value '{rendered}' at 'transactItems' failed to satisfy constraint: Member must \
             have length less than or equal to {CAP}"
        )]);
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected the rejected list quoted, got {stated:?}"
        );
        // Nothing the emulator COUNTED about the request reaches the clause: the rendering is
        // the request's own objects and not a summary of them.
        for leaked in ["101 items", "150 items", " bytes", "emulator"] {
            assert!(
                !stated.contains(leaked),
                "case {case:?} ({operation}): the clause must not state {leaked:?}, got {stated:?}"
            );
        }
    }

    // The EMPTY list is the other end of the same bound, and names the member as the API
    // spells it with nothing quoted — there is no element to render.
    for (case, operation) in [
        ("an empty transactional read", "TransactGetItems"),
        ("an empty transactional write", "TransactWriteItems"),
    ] {
        let stated = refusal(&router, case, operation, json!({"TransactItems": []})).await;
        let expected = validation_envelope(&[
            "Value at 'TransactItems' failed to satisfy constraint: Member must have length \
             greater than or equal to 1"
                .to_string(),
        ]);
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected the member and the bound alone, got {stated:?}"
        );
    }

    // And AT the cap the transaction is served, which is what makes the rows above about the
    // bound and not an off-by-one.
    let at_the_cap = |index: usize| {
        json!({"Put": {"TableName": TABLE, "Item": {KEY: {"S": format!("k{index}")}}}})
    };
    ok(
        &router,
        "TransactWriteItems",
        json!({"TransactItems": (0..CAP).map(at_the_cap).collect::<Vec<Value>>()}),
    )
    .await;
    let read_at_the_cap = |index: usize| {
        json!({"Get": {"TableName": TABLE, "Key": {KEY: {"S": format!("k{index}")}}}})
    };
    ok(
        &router,
        "TransactGetItems",
        json!({"TransactItems": (0..CAP).map(read_at_the_cap).collect::<Vec<Value>>()}),
    )
    .await;
}

/// RULE 4: the collection a duplicate-member refusal names is the members collected before
/// the repeat, each double-quoted — the same rendering wherever the request carried the set,
/// in an item it writes as in a key or an operand it compares with.
#[tokio::test]
async fn a_duplicate_set_member_names_the_collection_the_surface_renders() {
    let router = seeded().await;

    // The collection is followed directly by the rest of the sentence, which is why each
    // rendering below ends in the space that separates them.
    let sentence = |collection: &str| {
        format!("One or more parameter values were invalid: Input collection {collection}contains duplicates.")
    };

    // The rows span the set's listing order (already in order, and a repeat behind an
    // out-of-order member) and how many distinct members precede the repeat.
    // (case, the set, the collection every surface names).
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "a set repeating its only member",
            json!({"SS": ["a", "a"]}),
            "[\"a\", \"a\"] ",
        ),
        (
            "a set repeating a member behind an out-of-order one",
            json!({"SS": ["z", "a", "a"]}),
            "[\"a\", \"z\", \"a\"] ",
        ),
        (
            "a set of three distinct members whose last repeats the first",
            json!({"SS": ["b", "c", "b"]}),
            "[\"b\", \"c\", \"b\"] ",
        ),
    ];

    for (case, value, collection) in rows {
        // A WRITE's item, on the single-item surface and on the batched one: the batched
        // write states the sentence alone, the single-item write inside the envelope.
        let stated = refusal(
            &router,
            case,
            "PutItem",
            json!({"TableName": TABLE, "Item": {KEY: {"S": "one"}, "tags": value.clone()}}),
        )
        .await;
        let expected = validation_envelope(&[sentence(collection)]);
        assert_eq!(
            stated, expected,
            "case {case:?} (PutItem item): expected {expected:?}, got {stated:?}"
        );

        let stated = refusal(
            &router,
            case,
            "BatchWriteItem",
            json!({"RequestItems": {TABLE: [{"PutRequest": {"Item": {
                KEY: {"S": "one"}, "tags": value.clone(),
            }}}]}}),
        )
        .await;
        let expected = sentence(collection);
        assert_eq!(
            stated, expected,
            "case {case:?} (BatchWriteItem item): expected {expected:?}, got {stated:?}"
        );

        // A READ's key and a read's filter operand: the same collection again.
        let stated = refusal(
            &router,
            case,
            "GetItem",
            json!({"TableName": TABLE, "Key": {KEY: value.clone()}}),
        )
        .await;
        let expected = sentence(collection);
        assert_eq!(
            stated, expected,
            "case {case:?} (GetItem key): expected {expected:?}, got {stated:?}"
        );

        let stated = refusal(
            &router,
            case,
            "Scan",
            json!({"TableName": TABLE, "FilterExpression": "tags = :v",
                   "ExpressionAttributeValues": {":v": value.clone()}}),
        )
        .await;
        assert_eq!(
            stated,
            sentence(collection),
            "case {case:?} (Scan filter operand): expected the quoted collection, got {stated:?}"
        );
    }

    // The other side of the rule: a set whose members are DISTINCT is stored and read back,
    // so each refusal above is the repeat and not the set.
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {KEY: {"S": "distinct"},
                                            "tags": {"SS": ["a", "b"]}}}),
    )
    .await;
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {KEY: {"S": "distinct"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        read["Item"]["tags"]["SS"].as_array().map(Vec::len),
        Some(2),
        "case \"a set of distinct members\": expected the stored set, got {read}"
    );
}
