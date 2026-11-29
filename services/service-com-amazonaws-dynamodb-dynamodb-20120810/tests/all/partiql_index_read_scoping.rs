// SPDX-License-Identifier: CC0-1.0

//! How a PartiQL `SELECT` is SCOPED to the source its `FROM` clause names, driven end to end
//! over the wire.
//!
//! Three rules, each asserted over the class it generalises over rather than over one
//! statement:
//!
//! * an ORDER is served over ONE partition of the source the `FROM` clause names — the
//!   index's own where it names an index — so the equality that names that partition has to
//!   stand in the `WHERE` clause, and a statement that states no such equality is refused
//!   with AWS's fixed sentence for the clause it is missing: the one for a statement with no
//!   `WHERE` clause at all, and the one for a clause that pins no hash key
//!   (`smithy_query(query="doc",shape="ExecuteStatement")` is where "ORDER BY clause can only
//!   be used on a key attribute" comes from);
//! * a disjunction whose every branch states the partition-key equality that makes it a read
//!   of its own is served as the UNION of those reads, whatever each branch says about the
//!   sort key — a negation included — while a disjunction whose branches do not each name a
//!   partition has to be served by one range read, and a branch of it that narrows the sort
//!   key is the overlapping-range refusal;
//! * a filter on an attribute a secondary index does not project is refused only where the
//!   index's own key condition holds for the WHOLE read (it stands in the clause's top-level
//!   conjunction), which is the query of the index the read is served as; where the clause
//!   states no such condition the read walks the index and judges each entry, so the
//!   unprojected attribute reads as absent and matches nothing.
//!
//! Every statement goes over the wire (`POST /` with `X-Amz-Target:
//! DynamoDB_20120810.ExecuteStatement`) through the same `MultiServiceRouter` the emulator's
//! front doors use.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The table every row reads: a partition and a sort key, with one index of each kind so the
/// rules can be read against a source whose key schema is NOT the table's.
const TABLE: &str = "PartiqlReadScoping";

/// The global secondary index, keyed by its own attributes and projecting one non-key
/// attribute (`proj_attr`) and not the other (`not_proj_attr`).
const GSI: &str = "gsi1";

/// The local secondary index, which shares the table's partition key and has its own sort
/// key, projecting the same one non-key attribute.
const LSI: &str = "lsi1";

/// AWS's fixed sentence for an order asked for with no `WHERE` clause at all.
const ORDER_WITHOUT_WHERE: &str =
    "Must have WHERE clause in the statement when using ORDER BY clause.";

/// AWS's fixed sentence for an order asked for over a clause that pins no hash key of the
/// source the statement reads.
const ORDER_WITHOUT_HASH_KEY: &str = "Must have at least one non-optional hash key condition \
                                      in WHERE clause when using ORDER BY clause.";

/// AWS's fixed sentence for a disjunction that asks for more than one range of the source's
/// sort key inside one read.
const OVERLAPPING_RANGE_KEYS: &str =
    "Overlapping conditions with range keys are not supported in where clause";

/// The sentence a read through `index` earns for a filter on attributes it does not project.
fn unprojected_filter(index: &str, attributes: &str) -> String {
    format!(
        "One or more parameter values were invalid: Secondary index {index} does not project \
         one or more filter attributes: [{attributes}]"
    )
}

/// The emulator holding that table, with three items in one partition that reach every
/// index.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    ok(
        &router,
        "CreateTable",
        json!({
            "TableName": TABLE,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [
                {"AttributeName": "pk", "KeyType": "HASH"},
                {"AttributeName": "sk", "KeyType": "RANGE"},
            ],
            "AttributeDefinitions": [
                {"AttributeName": "pk", "AttributeType": "S"},
                {"AttributeName": "sk", "AttributeType": "S"},
                {"AttributeName": "gpk", "AttributeType": "S"},
                {"AttributeName": "gsk", "AttributeType": "S"},
                {"AttributeName": "lsk", "AttributeType": "S"},
            ],
            "GlobalSecondaryIndexes": [{
                "IndexName": GSI,
                "KeySchema": [
                    {"AttributeName": "gpk", "KeyType": "HASH"},
                    {"AttributeName": "gsk", "KeyType": "RANGE"},
                ],
                "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["proj_attr"]},
            }],
            "LocalSecondaryIndexes": [{
                "IndexName": LSI,
                "KeySchema": [
                    {"AttributeName": "pk", "KeyType": "HASH"},
                    {"AttributeName": "lsk", "KeyType": "RANGE"},
                ],
                "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": ["proj_attr"]},
            }],
        }),
    )
    .await;
    describe_when_active(&router, "the scoping table", TABLE).await;
    for sk in ["1", "2", "3"] {
        ok(
            &router,
            "PutItem",
            json!({"TableName": TABLE, "Item": {
                "pk": {"S": "p"},
                "sk": {"S": sk},
                "gpk": {"S": "g1"},
                "gsk": {"S": format!("g{sk}")},
                "lsk": {"S": format!("l{sk}")},
                "proj_attr": {"S": format!("m{sk}")},
                "not_proj_attr": {"S": format!("np-{sk}")},
            }}),
        )
        .await;
    }
    router
}

/// The `Items` a served statement reported.
async fn served(router: &MultiServiceRouter, case: &str, statement: &str) -> Vec<Value> {
    let (status, body) = call(
        router,
        "ExecuteStatement",
        json!({"Statement": statement}),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?} ({statement}): expected the statement served, got {status} with {body}"
    );
    body["Items"].as_array().cloned().unwrap_or_default()
}

/// The 400 `ValidationException` message a refused statement carries.
async fn refused(router: &MultiServiceRouter, case: &str, statement: &str) -> String {
    let (status, body) = call(
        router,
        "ExecuteStatement",
        json!({"Statement": statement}),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({statement}): expected a 400 ValidationException, got {status} with \
         {body}"
    );
    message(&body)
}

/// The values the reported items carry under `attribute`, in the order they were reported.
fn values_of(items: &[Value], attribute: &str) -> Vec<String> {
    items
        .iter()
        .map(|item| item[attribute]["S"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[tokio::test]
async fn an_order_is_served_over_one_partition_of_the_source_the_from_clause_names() {
    let router = seeded().await;

    // The rows differ along the SOURCE the order is read from — the table and each kind of
    // secondary index, whose sort key is its own and not the table's — and along the
    // direction asked for, which is the stored order or its reverse.
    for (case, statement, attribute, expected) in [
        (
            "the table's own sort key, ascending",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY sk ASC"),
            "sk",
            vec!["1", "2", "3"],
        ),
        (
            "the table's own sort key, descending",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY sk DESC"),
            "sk",
            vec!["3", "2", "1"],
        ),
        (
            "the global index's sort key, ascending",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY gsk ASC"),
            "gsk",
            vec!["g1", "g2", "g3"],
        ),
        (
            "the global index's sort key, descending",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY gsk DESC"),
            "gsk",
            vec!["g3", "g2", "g1"],
        ),
        (
            "the local index's sort key, ascending",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' ORDER BY lsk ASC"),
            "lsk",
            vec!["l1", "l2", "l3"],
        ),
        (
            "the local index's sort key, descending",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' ORDER BY lsk DESC"),
            "lsk",
            vec!["l3", "l2", "l1"],
        ),
        (
            "the partition key of the index, which is one value",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY gpk ASC"),
            "gpk",
            vec!["g1", "g1", "g1"],
        ),
    ] {
        let items = served(&router, case, &statement).await;
        assert_eq!(
            values_of(&items, attribute),
            expected,
            "case {case:?} ({statement}): expected {expected:?} in that order, got {items:?}"
        );
    }
}

#[tokio::test]
async fn an_order_over_a_clause_that_names_no_partition_is_refused_in_awss_own_sentence() {
    let router = seeded().await;

    // The rows differ along the source read, the attribute ordered by and WHICH clause the
    // statement is missing: no `WHERE` at all, a clause that states only a non-key
    // condition, and a clause that pins the key of a source OTHER than the one being read.
    for (case, statement, expected) in [
        (
            "no WHERE clause over the table",
            format!("SELECT * FROM \"{TABLE}\" ORDER BY sk"),
            ORDER_WITHOUT_WHERE.to_string(),
        ),
        (
            "no WHERE clause over the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" ORDER BY gsk"),
            ORDER_WITHOUT_WHERE.to_string(),
        ),
        (
            "no WHERE clause over the local index",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" ORDER BY lsk DESC"),
            ORDER_WITHOUT_WHERE.to_string(),
        ),
        (
            "a non-key condition over the table",
            format!("SELECT * FROM \"{TABLE}\" WHERE proj_attr = 'm1' ORDER BY sk"),
            ORDER_WITHOUT_HASH_KEY.to_string(),
        ),
        (
            "a non-key condition over the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE proj_attr = 'm1' ORDER BY gsk"),
            ORDER_WITHOUT_HASH_KEY.to_string(),
        ),
        (
            "a non-key condition over the local index",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE proj_attr = 'm1' ORDER BY lsk"),
            ORDER_WITHOUT_HASH_KEY.to_string(),
        ),
        (
            "the sort key pinned but not the partition key",
            format!("SELECT * FROM \"{TABLE}\" WHERE sk = '1' ORDER BY sk"),
            ORDER_WITHOUT_HASH_KEY.to_string(),
        ),
        (
            "the TABLE's partition key pinned, reading the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE pk = 'p' ORDER BY gsk"),
            ORDER_WITHOUT_HASH_KEY.to_string(),
        ),
        (
            "the partition key bounded rather than pinned",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk > 'a' ORDER BY sk"),
            ORDER_WITHOUT_HASH_KEY.to_string(),
        ),
        (
            "an attribute that is no key of the source read",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' ORDER BY proj_attr"),
            "Attribute proj_attr in ORDER BY clause must be part of the primary key".to_string(),
        ),
        (
            "a non-key attribute of the index read",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' ORDER BY proj_attr"
            ),
            "Attribute proj_attr in ORDER BY clause must be part of the primary key".to_string(),
        ),
    ] {
        let stated = refused(&router, case, &statement).await;
        assert_eq!(
            stated, expected,
            "case {case:?} ({statement}): expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_disjunction_whose_branches_each_name_a_partition_is_served_as_their_union() {
    let router = seeded().await;

    // Each branch states the partition-key equality that makes it a read of its own, so the
    // statement is the union of those reads. The rows differ along the FORM the sort-key
    // condition takes in the branches — every negated form, an inequality, a membership
    // test, and two positive equalities — and along the source read.
    for (case, statement, expected) in [
        (
            "a negated equality beside an equality",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND NOT sk = '1' OR pk = 'p' AND sk = \
                 '2'"
            ),
            vec!["2", "3"],
        ),
        (
            "that negation parenthesised",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND NOT (sk = '1') OR pk = 'p' AND sk \
                 = '2'"
            ),
            vec!["2", "3"],
        ),
        (
            "an inequality beside an equality",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND sk <> '1' OR pk = 'p' AND sk = '2'"
            ),
            vec!["2", "3"],
        ),
        (
            "a negated begins_with beside an equality",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND NOT begins_with(sk, '1') OR pk = \
                 'p' AND sk = '2'"
            ),
            vec!["2", "3"],
        ),
        (
            "a negated membership test beside an equality",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND NOT sk IN ['1'] OR pk = 'p' AND sk \
                 = '2'"
            ),
            vec!["2", "3"],
        ),
        (
            "a negated range beside an equality",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND NOT sk > '2' OR pk = 'p' AND sk = \
                 '3'"
            ),
            vec!["1", "2", "3"],
        ),
        (
            "two equalities, each its own read",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND sk = '1' OR pk = 'p' AND sk = '3'"
            ),
            vec!["1", "3"],
        ),
        (
            "two ranges, each its own read",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND sk < '2' OR pk = 'p' AND sk > '2'"
            ),
            vec!["1", "3"],
        ),
        (
            "branches that name a partition holding nothing",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'absent' AND sk = '1' OR pk = 'p' AND sk = \
                 '2'"
            ),
            vec!["2"],
        ),
    ] {
        let items = served(&router, case, &statement).await;
        let mut reported = values_of(&items, "sk");
        reported.sort();
        assert_eq!(
            reported, expected,
            "case {case:?} ({statement}): expected the union {expected:?}, got {items:?}"
        );
    }
}

#[tokio::test]
async fn a_disjunction_no_branch_of_which_names_a_partition_is_refused_as_overlapping() {
    let router = seeded().await;

    // The branches have to be served by ONE read here — the partition they read is named
    // outside them, or by none of them — so a branch that narrows the sort key asks for a
    // range that overlaps what its neighbours ask for. The rows differ along where the
    // disjunction sits, the form of the narrowing branch, and the source whose sort key
    // counts.
    for (case, statement) in [
        (
            "a disjunction inside the clause that names the partition",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND (sk = '1' OR proj_attr = 'm2')"),
        ),
        (
            "both branches of such a disjunction naming the sort key",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND (sk = '1' OR sk = '2')"),
        ),
        (
            "a range in such a disjunction",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND (sk > '1' OR proj_attr = 'm2')"),
        ),
        (
            "a BETWEEN in such a disjunction",
            format!(
                "SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND (sk BETWEEN '1' AND '2' OR \
                 proj_attr = 'm2')"
            ),
        ),
        (
            "a disjunction whose branches pin no partition at all",
            format!("SELECT * FROM \"{TABLE}\" WHERE sk = '1' OR proj_attr = 'm2'"),
        ),
        (
            "one branch naming the partition and the other not",
            format!("SELECT * FROM \"{TABLE}\" WHERE pk = 'p' AND sk = '1' OR proj_attr = 'm2'"),
        ),
        (
            "the INDEX's own sort key in such a disjunction",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' AND (gsk = 'g1' OR \
                 proj_attr = 'm2')"
            ),
        ),
    ] {
        let stated = refused(&router, case, &statement).await;
        assert_eq!(
            stated, OVERLAPPING_RANGE_KEYS,
            "case {case:?} ({statement}): expected the overlapping-range sentence, got {stated:?}"
        );
    }

    // The TABLE's sort key is no key of the global index, so a disjunction over it asks for
    // no range of that index and is served as a filter over the entries the read walks — an
    // index projects the table's own key attributes, so the filter is decided from the entry.
    let items = served(
        &router,
        "a disjunction over an attribute that is no key of the index read",
        &format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' AND (sk = '1' OR sk = '2')"),
    )
    .await;
    let mut reported = values_of(&items, "sk");
    reported.sort();
    assert_eq!(
        reported,
        vec!["1", "2"],
        "the clause is served as a filter over the index's entries, got {items:?}"
    );
}

#[tokio::test]
async fn an_unprojected_filter_is_refused_only_under_the_indexs_own_key_condition() {
    let router = seeded().await;

    // The clause's top-level conjunction states what EVERY row the read answers satisfies,
    // so a condition on the index's partition key standing in it serves the read as a query
    // of that index — which cannot decide a filter on an attribute the index does not hold.
    // The rows differ along the form that condition takes and along the index read.
    for (case, statement, index) in [
        (
            "an equality on the index's partition key",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk = 'g1' AND not_proj_attr = 'np-1'"
            ),
            GSI,
        ),
        (
            "an inequality on it",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk > 'g0' AND not_proj_attr = 'np-1'"
            ),
            GSI,
        ),
        (
            "a BETWEEN over it",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gpk BETWEEN 'g0' AND 'g2' AND \
                 not_proj_attr = 'np-1'"
            ),
            GSI,
        ),
        (
            "a choice of its values inside one term of the conjunction",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE (gpk = 'g1' OR gpk = 'g2') AND \
                 not_proj_attr = 'np-1'"
            ),
            GSI,
        ),
        (
            "the local index, whose partition key is the table's",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' AND lsk BETWEEN 'l1' AND \
                 'l3' AND not_proj_attr = 'np-1'"
            ),
            LSI,
        ),
        (
            "a filter inside a disjunction beside that key condition",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE pk = 'p' AND (not_proj_attr = 'np-1' \
                 OR proj_attr = 'm3')"
            ),
            LSI,
        ),
    ] {
        let stated = refused(&router, case, &statement).await;
        assert_eq!(
            stated,
            unprojected_filter(index, "not_proj_attr"),
            "case {case:?} ({statement}): expected the unprojected-filter sentence, got {stated:?}"
        );
    }

    // With no such condition the read WALKS the index and judges each entry: an attribute the
    // index does not project is absent from every entry, so the filter on it simply matches
    // nothing — and a branch beside it that names only projected attributes still reports what
    // it matched.
    for (case, statement, expected) in [
        (
            "no key condition at all",
            format!("SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE not_proj_attr = 'np-1'"),
            Vec::<&str>::new(),
        ),
        (
            "no key condition at all, through the global index",
            format!("SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE not_proj_attr = 'np-1'"),
            Vec::new(),
        ),
        (
            "a BETWEEN over the unprojected attribute itself",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE not_proj_attr BETWEEN 'np-0' AND \
                 'np-9'"
            ),
            Vec::new(),
        ),
        (
            "the index's sort key beside it, which pins no partition",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{GSI}\" WHERE gsk = 'g1' AND not_proj_attr = 'np-1'"
            ),
            Vec::new(),
        ),
        (
            "a top-level disjunction, each branch its own read",
            format!(
                "SELECT * FROM \"{TABLE}\".\"{LSI}\" WHERE (pk = 'p' AND lsk = 'l1' AND \
                 not_proj_attr = 'np-1') OR (pk = 'p' AND lsk = 'l3' AND proj_attr = 'm3')"
            ),
            vec!["l3"],
        ),
    ] {
        let items = served(&router, case, &statement).await;
        assert_eq!(
            values_of(&items, "lsk")
                .into_iter()
                .filter(|held| !held.is_empty())
                .collect::<Vec<String>>(),
            expected,
            "case {case:?} ({statement}): expected {expected:?}, got {items:?}"
        );
    }

    // None of the reads above narrowed what the store holds: the stored item still carries the
    // attribute the index does not project.
    let whole = ok(
        &router,
        "GetItem",
        json!({"TableName": TABLE, "Key": {"pk": {"S": "p"}, "sk": {"S": "1"}}}),
    )
    .await;
    assert_eq!(
        whole["Item"]["not_proj_attr"],
        json!({"S": "np-1"}),
        "the index reads must leave the stored item whole, got {whole}"
    );
}
