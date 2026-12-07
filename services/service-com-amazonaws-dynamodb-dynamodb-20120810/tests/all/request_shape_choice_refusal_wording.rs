// SPDX-License-Identifier: CC0-1.0

//! Six refusal WORDINGS this service states about the shape of a request, each driven over
//! a table of inputs rather than over one recorded request.
//!
//! RULE 1: a `WriteRequest` of a batched write states EXACTLY ONE of its two operation
//! members — "you can only request one of these operations, not both, in a single
//! WriteRequest" (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#WriteRequest")`
//! gives `PutRequest DeleteRequest`, neither of them required) — and an element that states
//! neither of them, or both, is refused 400 `ValidationException` with the fixed sentence
//! this service states for a value held to that exactly-one-member constraint, stated BARE,
//! with no member path and no counting envelope.
//!
//! RULE 2: a CHARACTER the expression grammar has no token for is refused as the syntax
//! error it is, quoting a window of the expression's own text: the token BEFORE the
//! offending character, the character, and the token AFTER it. A token is a run of word
//! characters — an `#alias` or `:placeholder` prefix with the name that follows it, and a
//! run that BEGINS with a digit ending where its digits do, a number being no name — and
//! every other character on its own, so a run of three characters the grammar has no token
//! for is three tokens and the window quotes two of them rather than the whole run.
//!
//! RULE 3: a refusal that reports nothing but values outside their members' own sets states
//! each clause in the form that member's check words — the capacity and item-collection
//! members by the member path with the rejected value echoed, the returned-values member as
//! the requirement alone — in the order the service states those three members, and counted
//! in one envelope. A refusal that reports anything ELSE is the validating walk's, and
//! states every clause in that walk's own form.
//!
//! RULE 4: an operation observed to answer an absent table-name member with the validating
//! WALK's clause — the control-plane table UPDATE and the single-item WRITE among them — is
//! refused with that clause inside the envelope that counts it, naming the member by the
//! lowerCamel path the walk reports it under.
//!
//! RULE 5: the paths one `ProjectionExpression` names are held to the OVERLAP rule — no two
//! of them may address one location, or one inside another — before an `#alias` the request
//! never defined is reported, so two paths that address one location are the mistake whatever
//! the names in them would have resolved through. An alias no path overlaps is reported as
//! the undefined alias it is, and a FILTER's undefined alias is reported where it stands.
//!
//! RULE 6: a batched write whose `RequestItems` states no write for one of its tables is
//! refused by THAT clause alone, at the path down to that list, masking every other member
//! the same request got wrong — while a KEY of the same map that names no table is counted
//! BESIDE those members' clauses, in front of them, quoting the map as the JSON the request
//! carried.
//!
//! The rows differ along what each rule generalises over: which operations an element states
//! and how it states them, where the offending character sits and what stands either side of
//! it, which of the report members are outside their sets, the form the absence takes, and
//! how the paths of a projection overlap (written out, behind a defined alias, behind an
//! undefined one).
//!
//! Every call goes over the wire through the same `MultiServiceRouter` the emulator's front
//! doors use, from `crate::emulator`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, message, ok, validation_envelope};
use crate::table_items::create_active_table;

/// The table every row addresses.
const TABLE: &str = "RequestShapeChoices";

/// The refusal `operation` answers `request` with: a 400 `ValidationException`, reported as
/// the message it carried.
async fn refusal(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    request: Value,
) -> String {
    let (status, answered) = call(router, operation, request).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
         {answered}"
    );
    message(&answered)
}

// ===========================================================================
// RULE 1. One `WriteRequest` states exactly one operation
// ===========================================================================

/// The sentence this service states for a `WriteRequest` that does not state exactly one of
/// its two operation members, as AWS words that class: the ambiguous half of the
/// exactly-one-member constraint, whichever way the element breaks the choice.
const BROKEN_CHOICE: &str = "Supplied AttributeValue has more than one datatypes set, must \
                             contain exactly one of the supported datatypes";

/// One well-formed put of the item keyed `id`.
fn put(id: &str) -> Value {
    json!({"PutRequest": {"Item": {"pk": {"S": id}}}})
}

/// One well-formed delete of that key.
fn delete(id: &str) -> Value {
    json!({"DeleteRequest": {"Key": {"pk": {"S": id}}}})
}

/// A batched write asking for `requests` against the one table.
fn batch(requests: Vec<Value>) -> Value {
    json!({"RequestItems": {TABLE: requests}})
}

#[tokio::test]
async fn a_write_request_that_states_no_operation_or_several_is_refused_by_that_constraint() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The rows place an element breaking the choice at every position the rule generalises
    // over: which way it breaks it, HOW it states the absence (the member left out, or
    // carried as an explicit `null`, which states no member either), where in the per-table
    // list the element sits, and what stands beside it — including an element whose own item
    // carries a value that breaks the SAME constraint, which earns the same sentence because
    // the constraint is the one constraint.
    let rows: Vec<(&str, Value, &str)> = vec![
        (
            "an element stating neither operation",
            batch(vec![json!({})]),
            BROKEN_CHOICE,
        ),
        (
            "an element stating both operations",
            batch(vec![json!({
                "PutRequest": {"Item": {"pk": {"S": "both"}}},
                "DeleteRequest": {"Key": {"pk": {"S": "both"}}},
            })]),
            BROKEN_CHOICE,
        ),
        (
            "an element whose only operation is stated null",
            batch(vec![json!({"PutRequest": null})]),
            BROKEN_CHOICE,
        ),
        (
            "an element whose both operations are stated null",
            batch(vec![json!({"PutRequest": null, "DeleteRequest": null})]),
            BROKEN_CHOICE,
        ),
        (
            "an element stating one operation and the other null",
            batch(vec![json!({
                "PutRequest": {"Item": {"pk": {"S": "nulled"}}},
                "DeleteRequest": null,
            })]),
            // The null states no member, so this element states exactly one: what it earns
            // is nothing, and the control below asserts the write landed.
            "",
        ),
        (
            "an empty element after a well-formed one",
            batch(vec![put("first"), json!({})]),
            BROKEN_CHOICE,
        ),
        (
            "an empty element before a well-formed one",
            batch(vec![json!({}), delete("first")]),
            BROKEN_CHOICE,
        ),
        (
            "an element stating both, beside a well-formed delete",
            batch(vec![
                delete("first"),
                json!({
                    "PutRequest": {"Item": {"pk": {"S": "both"}}},
                    "DeleteRequest": {"Key": {"pk": {"S": "both"}}},
                }),
            ]),
            BROKEN_CHOICE,
        ),
        (
            "an element stating both whose item also carries two datatypes",
            batch(vec![json!({
                "PutRequest": {"Item": {"pk": {"S": "x", "N": "1"}}},
                "DeleteRequest": {"Key": {"pk": {"S": "x"}}},
            })]),
            BROKEN_CHOICE,
        ),
        (
            "an element after the one well-formed element of its list",
            json!({"RequestItems": {TABLE: [put("first"), json!({})]}}),
            BROKEN_CHOICE,
        ),
    ];

    for (case, request, expected) in rows {
        if expected.is_empty() {
            ok(&router, "BatchWriteItem", request).await;
            continue;
        }
        let stated = refusal(&router, case, "BatchWriteItem", request).await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The control: an element that states exactly ONE operation is served, whichever of the
    // two it states — so the rows above are refused for the choice and not for the batch.
    ok(&router, "BatchWriteItem", batch(vec![put("kept")])).await;
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "kept"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        read["Item"],
        json!({"pk": {"S": "kept"}}),
        "case \"a batch stating one operation per element\": expected the item it put, got {read}"
    );
    ok(&router, "BatchWriteItem", batch(vec![delete("kept")])).await;
    let read = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "kept"}}, "ConsistentRead": true}),
    )
    .await;
    assert_eq!(
        read.get("Item"),
        None,
        "case \"a batch stating a delete\": expected the item gone, got {read}"
    );

    // And nothing a refused batch asked for was written: every key the rows above named
    // holds no item, so the refusals are answered before anything lands.
    for key in ["first", "both", "x"] {
        let read = ok(
            &router,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": key}}, "ConsistentRead": true}),
        )
        .await;
        assert_eq!(
            read.get("Item"),
            None,
            "case a refused batch at {key:?}: expected nothing written, got {read}"
        );
    }
}

// ===========================================================================
// RULE 2. The window a character the grammar has no token for is quoted in
// ===========================================================================

/// The whole clause such a character earns, over the member that carried the text.
fn syntax(member: &str, token: &str, near: &str) -> String {
    format!("Invalid {member}: Syntax error; token: \"{token}\", near: \"{near}\"")
}

#[tokio::test]
async fn a_character_with_no_token_quotes_the_tokens_either_side_of_it() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The rows place the offending character at every position the window rule
    // distinguishes, and vary what stands either side of it: another character of its own
    // kind (so the run is several tokens), a word, a placeholder (whose `:` prefix belongs
    // to its token), whitespace, and the start and the end of the text.
    let projections: Vec<(&str, &str, &str, &str)> = vec![
        ("a run of three such characters", "!!!", "!", "!!"),
        ("a run of two", "!!", "!", "!!"),
        ("one on its own", "!", "!", "!"),
        ("a run after a word", "a!!!", "!", "a!!"),
        ("a run before a word", "!!!a", "!", "!!"),
        ("a run between two words", "a !!! b", "!", "a !!"),
        ("one opening the text", "%a", "%", "%a"),
        ("one closing the text", "a %", "%", "a %"),
        ("one between two words", "a % b", "%", "a % b"),
        ("one after a dotted path", "a.b ? c", "?", "b ? c"),
    ];
    for (case, expression, token, near) in projections {
        let stated = refusal(
            &router,
            case,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
                   "ProjectionExpression": expression}),
        )
        .await;
        let expected = syntax("ProjectionExpression", token, near);
        assert_eq!(
            stated, expected,
            "case {case:?} ({expression:?}): expected {expected:?}, got {stated:?}"
        );
    }

    // The same window over the one refinement the grammar makes INSIDE a run of word
    // characters: a run that begins with a digit is a NUMBER, which ends where its digits
    // do, so the letters after them are the token beside it rather than part of one word.
    // The rows vary how many digits open the run and what follows them.
    let numbers: Vec<(&str, &str, &str, &str)> = vec![
        ("a word a single digit opens", "1abc", "1", "1abc"),
        ("a word several digits open", "12ab", "12", "12ab"),
        ("a word a digit opens, after a comma", "a, 1b", "1", ", 1b"),
    ];
    for (case, expression, token, near) in numbers {
        let stated = refusal(
            &router,
            case,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
                   "ProjectionExpression": expression}),
        )
        .await;
        let expected = syntax("ProjectionExpression", token, near);
        assert_eq!(
            stated, expected,
            "case {case:?} ({expression:?}): expected {expected:?}, got {stated:?}"
        );
    }

    // The boundary of that refinement: a name that merely CONTAINS digits is one name, so a
    // projection naming it is read and served.
    ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
               "ProjectionExpression": "a1, b2c"}),
    )
    .await;

    // The same window behind the member a READ narrows its result with, where a
    // `:placeholder` stands beside the offending character: the prefix and the name after it
    // are ONE token, so the window opens at the prefix.
    let filters: Vec<(&str, &str, &str, &str)> = vec![
        (
            "a character after a placeholder",
            "a = :v ; b = :v",
            ";",
            ":v ; b",
        ),
        (
            "a character closing a run that a placeholder opened",
            "a = :v?",
            "?",
            ":v?",
        ),
        (
            "a character after an alias",
            "#a = :v ; b = :v",
            ";",
            ":v ; b",
        ),
    ];
    for (case, expression, token, near) in filters {
        let stated = refusal(
            &router,
            case,
            "Scan",
            json!({"TableName": TABLE, "FilterExpression": expression,
                   "ExpressionAttributeNames": {"#a": "a"},
                   "ExpressionAttributeValues": {":v": {"S": "x"}}}),
        )
        .await;
        let expected = syntax("FilterExpression", token, near);
        assert_eq!(
            stated, expected,
            "case {case:?} ({expression:?}): expected {expected:?}, got {stated:?}"
        );
    }

    // The control: the same texts without the offending character are read and served, so
    // the rows above are refused for that character and not for the expression members.
    ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
               "ProjectionExpression": "a.b, c"}),
    )
    .await;
    ok(
        &router,
        "Scan",
        json!({"TableName": TABLE, "FilterExpression": "#a = :v",
               "ExpressionAttributeNames": {"#a": "a"},
               "ExpressionAttributeValues": {":v": {"S": "x"}}}),
    )
    .await;
}

// ===========================================================================
// RULE 3. The report members a single-item write names, outside their sets
// ===========================================================================

/// The clause the capacity member's own check states for `value`.
fn capacity_clause(value: &str) -> String {
    format!(
        "Value '{value}' at 'returnConsumedCapacity' failed to satisfy constraint: Member must \
         satisfy enum value set: [INDEXES, TOTAL, NONE]"
    )
}

/// The clause the item-collection member's states.
fn metrics_clause(value: &str) -> String {
    format!(
        "Value '{value}' at 'returnItemCollectionMetrics' failed to satisfy constraint: Member \
         must satisfy enum value set: [SIZE, NONE]"
    )
}

/// The clause the returned-values member's states: the requirement ALONE, over the set that
/// check names.
const RETURN_VALUES_CLAUSE: &str = "Failed to satisfy constraint: Member must satisfy enum \
                                    value set: [ALL_OLD, UPDATED_OLD, ALL_NEW, UPDATE_NEW, NONE]";

/// One row of the report-member table: the case, the members it states outside their sets
/// as `(member, value)` pairs, and the clauses its refusal must state in order.
type ReportRow<'a> = (&'a str, Vec<(&'a str, &'a str)>, Vec<String>);

#[tokio::test]
async fn the_report_members_outside_their_sets_are_stated_in_one_fixed_order() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // One write that states nothing but the item it stores, so each row differs only in the
    // report members it names and the values it names them with.
    let write = |members: Vec<(&str, &str)>| {
        let mut request = json!({"TableName": TABLE, "Item": {"pk": {"S": "one"}}});
        for (member, value) in members {
            request[member] = json!(value);
        }
        request
    };

    // The rows span which of the three members are outside their sets and in which order the
    // request states them, so the order the refusal states its clauses in is the service's
    // and not the body's. The values are the request's own and are echoed where that
    // member's clause echoes one.
    let rows: Vec<ReportRow<'_>> = vec![
        (
            "all three report members outside their sets",
            vec![
                ("ReturnValues", "BOGUS_RV"),
                ("ReturnConsumedCapacity", "BOGUS_RCC"),
                ("ReturnItemCollectionMetrics", "BOGUS_RICM"),
            ],
            vec![
                capacity_clause("BOGUS_RCC"),
                RETURN_VALUES_CLAUSE.to_string(),
                metrics_clause("BOGUS_RICM"),
            ],
        ),
        (
            "the same three stated in the reverse order",
            vec![
                ("ReturnItemCollectionMetrics", "RICM2"),
                ("ReturnConsumedCapacity", "RCC2"),
                ("ReturnValues", "RV2"),
            ],
            vec![
                capacity_clause("RCC2"),
                RETURN_VALUES_CLAUSE.to_string(),
                metrics_clause("RICM2"),
            ],
        ),
        (
            "the capacity member and the returned-values member",
            vec![
                ("ReturnValues", "BOGUS_RV"),
                ("ReturnConsumedCapacity", "BOGUS_RCC"),
            ],
            vec![
                capacity_clause("BOGUS_RCC"),
                RETURN_VALUES_CLAUSE.to_string(),
            ],
        ),
        (
            "the capacity member and the item-collection member",
            vec![
                ("ReturnItemCollectionMetrics", "BOGUS_RICM"),
                ("ReturnConsumedCapacity", "BOGUS_RCC"),
            ],
            vec![
                capacity_clause("BOGUS_RCC"),
                metrics_clause("BOGUS_RICM"),
            ],
        ),
        (
            "the returned-values member alone",
            vec![("ReturnValues", "BOGUS_RV")],
            vec![RETURN_VALUES_CLAUSE.to_string()],
        ),
        (
            "the capacity member alone",
            vec![("ReturnConsumedCapacity", "BOGUS_RCC")],
            vec![capacity_clause("BOGUS_RCC")],
        ),
    ];

    for (case, members, clauses) in rows {
        let stated = refusal(&router, case, "PutItem", write(members)).await;
        let expected = validation_envelope(&clauses);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The BOUNDARY of the same rule: a refusal that reports a bound the validating WALK found
    // beside one of those members is the walk's, so every clause of it is in the walk's own
    // form — the returned-values member included, with its path named and its value echoed
    // over the set the model declares.
    let stated = refusal(
        &router,
        "a report member beside a member the request states no value for",
        "UpdateItem",
        json!({"TableName": TABLE, "ReturnConsumedCapacity": "BOGUS_RCC",
               "ReturnValues": "BOGUS_RV"}),
    )
    .await;
    let expected = validation_envelope(&[
        capacity_clause("BOGUS_RCC"),
        "Value 'BOGUS_RV' at 'returnValues' failed to satisfy constraint: Member must satisfy \
         enum value set: [ALL_NEW, UPDATED_OLD, ALL_OLD, NONE, UPDATED_NEW]"
            .to_string(),
        "Value null at 'key' failed to satisfy constraint: Member must not be null".to_string(),
    ]);
    assert_eq!(
        stated, expected,
        "case \"a report member beside an absent member\": expected the walk's own form, got \
         {stated:?}"
    );

    // The control: the values the sets DO admit are served, so the rows above are refused for
    // the values and not for the members.
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "one"}},
               "ReturnValues": "ALL_OLD",
               "ReturnConsumedCapacity": "TOTAL",
               "ReturnItemCollectionMetrics": "SIZE"}),
    )
    .await;
}

// ===========================================================================
// RULE 4. An operation of the clause group that names no table
// ===========================================================================

#[tokio::test]
async fn an_absent_table_name_states_the_walks_counted_clause() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    let expected = validation_envelope(&[
        "Value null at 'tableName' failed to satisfy constraint: Member must not be null"
            .to_string(),
    ]);

    // The clause is about the member carrying no VALUE, so the same answer is owed whichever
    // way the body states that: the member left out of an empty body, left out of the rest of
    // a well-formed request, or carried as an explicit `null` — which is how a client marshals
    // a member it is not stating. The rows span the control-plane UPDATE and the single-item
    // WRITE, whose every other required member each request carries, so the absence is the
    // one fault.
    let rows: Vec<(&str, &str, Value)> = vec![
        ("an empty update body", "UpdateTable", json!({})),
        (
            "an update's other members and no table name",
            "UpdateTable",
            json!({"BillingMode": "PAY_PER_REQUEST"}),
        ),
        (
            "an update's table name stated null",
            "UpdateTable",
            json!({"TableName": null, "BillingMode": "PAY_PER_REQUEST"}),
        ),
        (
            "a write's other members and no table name",
            "PutItem",
            json!({"Item": {"pk": {"S": "one"}}}),
        ),
        (
            "a write's table name stated null",
            "PutItem",
            json!({"TableName": null, "Item": {"pk": {"S": "one"}}}),
        ),
        (
            "a write's table name stated null beside a report member it admits",
            "PutItem",
            json!({"TableName": null, "Item": {"pk": {"S": "one"}},
                   "ReturnConsumedCapacity": "TOTAL"}),
        ),
    ];
    for (case, operation, request) in rows {
        let stated = refusal(&router, case, operation, request).await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({operation}): expected the walk's counted clause, got {stated:?}"
        );
        // The path a client reads out of the message is the lowerCamel one, so the
        // PascalCase name the shape spells appears nowhere in it.
        assert!(
            !stated.contains("TableName") && !stated.contains("is required but was not"),
            "case {case:?}: expected the lowerCamel path alone, got {stated:?}"
        );
    }

    // The BOUNDARY of the same rule: a value the request DID state is not an absence, so what
    // it earns is the rule that value broke.
    let stated = refusal(
        &router,
        "a table name the update states",
        "UpdateTable",
        json!({"TableName": "", "BillingMode": "PAY_PER_REQUEST"}),
    )
    .await;
    assert!(
        !stated.contains("must not be null"),
        "case \"a table name the update states\": expected the bound the value broke, got \
         {stated:?}"
    );

    // The control: the same calls naming the table are served.
    ok(
        &router,
        "PutItem",
        json!({"TableName": TABLE, "Item": {"pk": {"S": "one"}}}),
    )
    .await;
    let updated = ok(
        &router,
        "UpdateTable",
        json!({"TableName": TABLE, "BillingMode": "PAY_PER_REQUEST"}),
    )
    .await;
    assert_eq!(
        updated["TableDescription"]["TableName"],
        json!(TABLE),
        "case \"an update naming the table\": expected it served, got {updated}"
    );
}

// ===========================================================================
// RULE 5. A projection's paths before the alias one of them dereferenced
// ===========================================================================

/// The clause two paths that address one location earn, each rendered as the bracketed token
/// list a path is reported by.
fn overlapping(one: &str, two: &str) -> String {
    format!(
        "Invalid ProjectionExpression: Two document paths overlap with each other; must remove \
         or rewrite one of these paths; path one: {one}, path two: {two}"
    )
}

/// The clause an `#alias` the request never defined earns.
fn undefined_alias(member: &str, alias: &str) -> String {
    format!(
        "Invalid {member}: An expression attribute name used in the document path is not \
         defined; attribute name: {alias}"
    )
}

#[tokio::test]
async fn a_projections_paths_are_held_to_the_overlap_rule_before_its_names_are_reported() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // The rows differ in HOW the two overlapping paths are spelled — both written out, one
    // behind an alias the request defined, one behind an alias it never defined, both behind
    // the same undefined alias — and in whether the second path is the SAME location or one
    // inside it. Every one of them earns the overlap clause, because the paths are what is
    // wrong with the expression.
    let rows: Vec<(&str, Value, String)> = vec![
        (
            "two paths written out",
            json!({"ProjectionExpression": "a, a"}),
            overlapping("[a]", "[a]"),
        ),
        (
            "a path and the same path behind a defined alias",
            json!({"ProjectionExpression": "a, #a",
                   "ExpressionAttributeNames": {"#a": "a"}}),
            overlapping("[a]", "[a]"),
        ),
        (
            "a path and the same path behind an alias the request never defined",
            json!({"ProjectionExpression": "a, #a"}),
            overlapping("[a]", "[a]"),
        ),
        (
            "the same undefined alias twice",
            json!({"ProjectionExpression": "#a, #a"}),
            overlapping("[a]", "[a]"),
        ),
        (
            "a path and a location inside it, the inner one behind an undefined alias",
            json!({"ProjectionExpression": "a, a.#b"}),
            overlapping("[a]", "[a, b]"),
        ),
    ];
    for (case, extra, expected) in rows {
        let mut request = extra;
        request["TableName"] = json!(TABLE);
        request["Key"] = json!({"pk": {"S": "one"}});
        let stated = refusal(&router, case, "GetItem", request).await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The BOUNDARY of the same rule: an undefined alias NO path overlaps is reported as the
    // undefined alias it is, and the first one the projection dereferenced is the one named.
    for (case, expression, alias) in [
        ("one undefined alias alone", "#a", "#a"),
        ("two undefined aliases naming different locations", "#a, #b", "#a"),
        ("an undefined alias beside a defined one", "#a, #b", "#a"),
    ] {
        let stated = refusal(
            &router,
            case,
            "GetItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
                   "ProjectionExpression": expression,
                   "ExpressionAttributeNames": {"#b": "x"}}),
        )
        .await;
        let expected = undefined_alias("ProjectionExpression", alias);
        assert_eq!(
            stated, expected,
            "case {case:?} ({expression:?}): expected {expected:?}, got {stated:?}"
        );
    }

    // And the member a READ narrows its RESULT with keeps the alias refusal where the alias
    // stands: no rule about two of its paths comes first, because a filter names no set of
    // locations to report.
    let stated = refusal(
        &router,
        "an undefined alias in a filter",
        "Scan",
        json!({"TableName": TABLE, "FilterExpression": "#a = #a",
               "ExpressionAttributeValues": {}}),
    )
    .await;
    let expected = undefined_alias("FilterExpression", "#a");
    assert_eq!(
        stated, expected,
        "case \"an undefined alias in a filter\": expected {expected:?}, got {stated:?}"
    );

    // The control: paths that address distinct locations, one of them behind a defined
    // alias, are read and served.
    ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "one"}},
               "ProjectionExpression": "a, #b, c.d",
               "ExpressionAttributeNames": {"#b": "b"}}),
    )
    .await;
}

// ===========================================================================
// RULE 6. What a batched write's own request map masks, and what it joins
// ===========================================================================

#[tokio::test]
async fn a_batched_writes_request_map_decides_which_clauses_its_refusal_counts() {
    let router = emulator();
    create_active_table(&router, TABLE, &[("pk", "HASH", "S")]).await;

    // An entry given NO WRITE AT ALL asks that table for nothing, and the refusal states
    // that clause and nothing of any other member the same request got wrong — at the path
    // down to the list, echoing nothing. The rows differ in what else the request breaks and
    // in how many entries the map carries.
    let empty_list = |table: &str| {
        validation_envelope(&[format!(
            "Value at 'RequestItems.{table}.member' failed to satisfy constraint: Member must \
             have length greater than or equal to 1"
        )])
    };
    for (case, request) in [
        (
            "an entry given no write, beside a report member outside its set",
            json!({"RequestItems": {TABLE: []}, "ReturnConsumedCapacity": "BOGUS"}),
        ),
        (
            "an entry given no write, beside two report members outside their sets",
            json!({"RequestItems": {TABLE: []},
                   "ReturnConsumedCapacity": "BOGUS",
                   "ReturnItemCollectionMetrics": "NOPE"}),
        ),
    ] {
        let stated = refusal(&router, case, "BatchWriteItem", request).await;
        let expected = empty_list(TABLE);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // A KEY that names no table is NOT masking: it is counted beside the clauses of the
    // other members the same request broke, in front of them, and quotes the map as the JSON
    // the request carried.
    let stated = refusal(
        &router,
        "a key that names no table, beside a report member outside its set",
        "BatchWriteItem",
        json!({"RequestItems": {"ab": [{"PutRequest": {"Item": {"pk": {"S": "k"}}}}]},
               "ReturnConsumedCapacity": "BOGUS"}),
    )
    .await;
    let expected = validation_envelope(&[
        "Value '{\"ab\":[{\"PutRequest\":{\"Item\":{\"pk\":{\"S\":\"k\"}}}}]}' at 'requestItems' \
         failed to satisfy constraint: Map keys must satisfy constraint: [Member must have \
         length less than or equal to 255, Member must have length greater than or equal to 3, \
         Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+]"
            .to_string(),
        capacity_clause("BOGUS"),
    ]);
    assert_eq!(
        stated, expected,
        "case \"a key that names no table beside a report member\": expected {expected:?}, got \
         {stated:?}"
    );

    // The control: a map whose key names the table and whose entry carries a write is served
    // beside a report member the set admits.
    ok(
        &router,
        "BatchWriteItem",
        json!({"RequestItems": {TABLE: [{"PutRequest": {"Item": {"pk": {"S": "k"}}}}]},
               "ReturnConsumedCapacity": "TOTAL"}),
    )
    .await;
}
