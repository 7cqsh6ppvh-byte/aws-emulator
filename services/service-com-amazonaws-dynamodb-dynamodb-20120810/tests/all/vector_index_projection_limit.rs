// SPDX-License-Identifier: CC0-1.0

//! HOW MANY attributes ONE VECTOR INDEX may project, over both members that declare one.
//!
//! RULE: a vector index's `Projection` shares its budget of projected non-key attributes
//! "across the vector attribute (counts as 1) and `INLINE_FILTER` search schema elements (each
//! counts as 1)", while "`HASH` search schema elements do not count toward this limit"
//! (`smithy_query(query="doc", shape="CreateTableInput", member="VectorIndexes")`) — and that
//! budget is [`MAX_VECTOR_PROJECTED`] per index. So what is counted is the names the
//! projection lists PLUS the index's own attributes, a declaration past the limit is refused
//! `ValidationException` (HTTP 400) with `One or more parameter values were invalid: Number of
//! projected attributes for a vector index exceeds limit of 20, number of projected
//! attributes:<count>` — fixed text apart from the count, which is derived from the request —
//! and nothing is left behind: no table from a refused create, and no index on the table a
//! refused update addressed.
//!
//! The rows are a TABLE spanning what the rule generalises over: the member the declaration
//! arrived in (a create's `VectorIndexes` and an update's `VectorIndexUpdates` `Create`), and
//! WHAT spends the budget — the projected names alone, and names beside an `INLINE_FILTER`
//! element, which reaches the same count from fewer names. The count the sentence carries is
//! asserted per row, and the largest declaration INSIDE the limit is served on both members.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, describe_when_active, emulator, error_code, message, ok};

/// The most projected non-key attributes one vector index may have, counting the attributes
/// the index itself holds. Recorded behaviour: the refusal states the limit it enforced.
const MAX_VECTOR_PROJECTED: usize = 20;

/// The attribute every row's index is built over, and the ones an `INLINE_FILTER` row filters
/// on.
const VECTOR_ATTRIBUTE: &str = "emb";
const FILTER_ATTRIBUTES: [&str; 2] = ["hue", "size"];

/// `count` projected attribute names, each of them a name no key of the table has.
fn names(count: usize) -> Vec<String> {
    (0..count).map(|at| format!("col{at:02}")).collect()
}

/// One vector index declaration: `projected` names under an `INCLUDE` projection, and a search
/// schema carrying `filters` `INLINE_FILTER` elements.
fn declaration(index: &str, projected: usize, filters: usize) -> Value {
    let mut body = json!({
        "IndexName": index,
        "VectorAttribute": {"AttributeName": VECTOR_ATTRIBUTE},
        "Dimensions": 4,
        "DistanceFunction": "COSINE",
        "Projection": {"ProjectionType": "INCLUDE", "NonKeyAttributes": names(projected)},
    });
    if filters > 0 {
        body["SearchSchema"] = Value::Array(
            FILTER_ATTRIBUTES
                .iter()
                .take(filters)
                .map(|attribute| {
                    json!({"AttributeName": attribute,
                           "SearchSchemaElementType": "INLINE_FILTER"})
                })
                .collect(),
        );
    }
    body
}

/// The attribute definitions a declaration with `filters` inline filters needs: the table's
/// key, and the attribute each `INLINE_FILTER` element names (a search schema partitions and
/// filters by that attribute's value, so its type has to be declared).
fn definitions(filters: usize) -> Value {
    let mut declared = vec![json!({"AttributeName": "pk", "AttributeType": "S"})];
    for attribute in FILTER_ATTRIBUTES.iter().take(filters) {
        declared.push(json!({"AttributeName": attribute, "AttributeType": "S"}));
    }
    Value::Array(declared)
}

/// The `CreateTable` body declaring `index` on a new on-demand table.
fn create(table: &str, filters: usize, index: Value) -> Value {
    json!({
        "TableName": table,
        "BillingMode": "PAY_PER_REQUEST",
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
        "AttributeDefinitions": definitions(filters),
        "VectorIndexes": [index],
    })
}

/// The `UpdateTable` body adding `index` to an existing table, carrying the definitions the
/// declaration's inline filters need.
fn add(table: &str, filters: usize, index: Value) -> Value {
    let mut body = json!({"TableName": table, "VectorIndexUpdates": [{"Create": index}]});
    if filters > 0 {
        body["AttributeDefinitions"] = definitions(filters);
    }
    body
}

/// AWS's sentence for a declaration past the limit: fixed text apart from the count.
fn over_the_limit(projected: usize) -> String {
    format!(
        "One or more parameter values were invalid: Number of projected attributes for a vector \
         index exceeds limit of {MAX_VECTOR_PROJECTED}, number of projected \
         attributes:{projected}"
    )
}

/// One row: how the declaration spends the budget, and the count the refusal states.
struct Row {
    case: &'static str,
    /// The names the `Projection` lists.
    projected: usize,
    /// The `INLINE_FILTER` elements beside them, each of which spends one too.
    filters: usize,
}

impl Row {
    /// What this declaration spends: the names it lists, the vector attribute, and each
    /// inline filter.
    fn spends(&self) -> usize {
        self.projected + 1 + self.filters
    }
}

/// The rows: the projected names alone at one past the limit, and the same count reached with
/// fewer names beside an `INLINE_FILTER` element — so what is counted is the index's own
/// attributes and not only the list the request carried.
const ROWS: &[Row] = &[
    Row {
        case: "twenty projected names",
        projected: 20,
        filters: 0,
    },
    Row {
        case: "nineteen projected names beside an inline filter",
        projected: 19,
        filters: 1,
    },
    Row {
        case: "eighteen projected names beside two inline filters",
        projected: 18,
        filters: 2,
    },
];

/// Create the on-demand table an update row addresses and wait out its `CREATING` span.
async fn table(router: &MultiServiceRouter, name: &str) {
    ok(
        router,
        "CreateTable",
        json!({
            "TableName": name,
            "BillingMode": "PAY_PER_REQUEST",
            "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
            "AttributeDefinitions": definitions(0),
        }),
    )
    .await;
    describe_when_active(router, name, name).await;
}

#[tokio::test]
async fn a_vector_index_projecting_past_the_limit_is_refused_by_both_members() {
    let router = emulator();

    for (at, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let sentence = over_the_limit(row.spends());

        // The CREATE member: refused, and no table is left behind.
        let created = format!("VectorProjectCreate{at}");
        let (status, body) = call(
            &router,
            "CreateTable",
            create(
                &created,
                row.filters,
                declaration("wide-ix", row.projected, row.filters),
            ),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", sentence.as_str()),
            "case {case:?} (CreateTable): expected the projection limit refusal, got {status} \
             with {body}"
        );
        let (status, missing) = call(&router, "DescribeTable", json!({"TableName": created})).await;
        assert_eq!(
            (status, error_code(&missing).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?} (CreateTable): a refused create leaves no table behind, got {status} \
             with {missing}"
        );

        // The UPDATE member: refused, and the table it addressed carries no such index.
        let updated = format!("VectorProjectUpdate{at}");
        table(&router, &updated).await;
        let (status, body) = call(
            &router,
            "UpdateTable",
            add(
                &updated,
                row.filters,
                declaration("wide-ix", row.projected, row.filters),
            ),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str(), message(&body).as_str()),
            (400, "ValidationException", sentence.as_str()),
            "case {case:?} (UpdateTable): expected the projection limit refusal, got {status} \
             with {body}"
        );
        let described = ok(&router, "DescribeTable", json!({"TableName": &updated})).await;
        assert_eq!(
            described["Table"].get("VectorIndexes"),
            None,
            "case {case:?} (UpdateTable): a refused update leaves no index behind, got \
             {described}"
        );
    }
}

#[tokio::test]
async fn the_largest_projection_inside_the_limit_is_served_by_both_members() {
    let router = emulator();

    // One short of each refused row above, so the table spends exactly the limit: the names,
    // the vector attribute and whatever inline filters stand beside them.
    for (at, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let index = "fitting-ix";
        let created = format!("VectorFitCreate{at}");
        let description = ok(
            &router,
            "CreateTable",
            create(
                &created,
                row.filters,
                declaration(index, row.projected - 1, row.filters),
            ),
        )
        .await;
        assert_eq!(
            description["TableDescription"]["VectorIndexes"][0]["IndexName"],
            json!(index),
            "case {case:?} (CreateTable): a projection inside the limit is created, got \
             {description}"
        );
        // ...and it is the table's own, read back through the reader a client polls.
        let described = describe_when_active(&router, case, &created).await;
        assert_eq!(
            described["VectorIndexes"][0]["Projection"]["NonKeyAttributes"],
            json!(names(row.projected - 1)),
            "case {case:?} (CreateTable): the stored index projects the names it was declared \
             with, got {described}"
        );

        let updated = format!("VectorFitUpdate{at}");
        table(&router, &updated).await;
        let answered = ok(
            &router,
            "UpdateTable",
            add(
                &updated,
                row.filters,
                declaration(index, row.projected - 1, row.filters),
            ),
        )
        .await;
        assert_eq!(
            answered["TableDescription"]["VectorIndexes"][0]["IndexName"],
            json!(index),
            "case {case:?} (UpdateTable): a projection inside the limit is added, got {answered}"
        );
    }
}
