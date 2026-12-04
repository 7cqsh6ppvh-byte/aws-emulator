// SPDX-License-Identifier: CC0-1.0

//! The APPSYNC_JS and VTL resolver RUNTIME over an `AMAZON_DYNAMODB` data source, driven over
//! the socket an `AWS_IAM` GraphQL API publishes.
//!
//! Five rules, each one level above the recorded case it was filed from:
//!
//! > 1. The `@aws-appsync/utils/dynamodb` module a resolver imports exports ONE helper per call
//! >    that data source serves — the single-item and selection calls beside `batchGet`,
//! >    `batchPut`, `batchDelete`, `transactGet` and `transactWrite` — and the typed-value
//! >    helpers for the three SETS a plain JSON value cannot state (`toStringSet`,
//! >    `toNumberSet`, `toBinarySet`), each building its call from the plain values the payload
//! >    carried.
//! > 2. Every definition the API runs reads the API's own environment variables as `ctx.env`,
//! >    the map `PutGraphqlApiEnvironmentVariables` stores and
//! >    `GetGraphqlApiEnvironmentVariables` answers.
//! > 3. A data-source call that FAILED is handed to the step's response half as `ctx.error`, and
//! >    what that half answers decides the field: a half that returns a value has handled the
//! >    failure, so the field carries that value and the result reports no error. A request
//! >    object the data source cannot act on is no such failure — no call was made — and reaches
//! >    the caller.
//! > 4. Every expression of ONE request object is parameterised in placeholders of its own, so a
//! >    key condition and the filter beside it name different entries of the one
//! >    `expressionNames`/`expressionValues` map the call carries.
//! > 5. A null value a `$util.dynamodb` helper marshals is the NULL attribute DynamoDB holds, so
//! >    a template writing an absent argument writes `{"NULL": true}`.
//!
//! The rows of each case span what its rule generalises over — the helper, the key of the
//! environment map, which half of a resolver handles the failure, whether a query carries a
//! filter and a projection and which way it reads, and the shape a null is marshalled from.
//! What the tables hold is read back through DynamoDB's OWN api, so a write that did not reach
//! it cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_endpoint_dns_records::published_authority;
use crate::graphql_api_iam_realtime_dynamodb_flow::{
    create_role, create_table, dynamodb, emulator, sigv4_material, GRAPHQL_PATH, KEY_ATTRIBUTE,
    REGION, TABLE,
};
use crate::graphql_api_mapping_template_resolvers::{install_schema, try_post_answer};

/// The SECOND table these cases reach: a batch and a transaction state the table of each entry
/// themselves, and the environment map names one, so what a resolver reaches is not limited to
/// the table the data source was configured with.
const LEDGER: &str = "appsync-runtime-ledger";

/// The table keyed on a PARTITION and a SORT key, which is what a key condition stating both
/// halves selects over.
const ROWS: &str = "appsync-runtime-rows";
const PARTITION_ATTRIBUTE: &str = "pk";
const SORT_ATTRIBUTE: &str = "sk";

/// The name of the `AMAZON_DYNAMODB` data source every resolver of this suite is bound to.
const DATA_SOURCE: &str = "Items";

/// The `runtime` the code-defined resolvers are stored under. Source: `AppSyncRuntime`'s own
/// values (`smithy_query(query="shape",shape="AppSyncRuntime,RuntimeName")`).
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// How long a poll loop waits for a state the clock owes, and how often it looks again.
/// Generous: what is under test is what the endpoint answers, never how fast the host runs.
const SETTLE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);
const POLL_SPACING: std::time::Duration = std::time::Duration::from_millis(25);

/// The schema every API of this suite is created with. Every field answers JSON TEXT, so one
/// scalar field can carry the whole document a call came to, and most of them take the payload
/// their helper is called with — which is what lets one field drive every row of a case.
const SCHEMA: &str = "type Query {\n  \
                      batchRead(payload: String!): String\n  \
                      transactRead(payload: String!): String\n  \
                      selected(payload: String!): String\n}\n\
                      \n\
                      type Mutation {\n  \
                      batchWrite(payload: String!): String\n  \
                      batchRemove(payload: String!): String\n  \
                      transactWrite(payload: String!): String\n  \
                      handled(payload: String!): String\n  \
                      raised(payload: String!): String\n  \
                      sets(id: String!, numbers: String!, words: String!, blobs: String!): \
                      String\n  \
                      envWrite(id: String!, note: String!): String\n  \
                      vtlWrite(id: String!, note: String): String\n}\n";

/// The response half every resolver but the handling one carries: a call the data source
/// refused is RAISED as the field's own error, carrying the class of the refusal and the value
/// it reported beside it, and anything else is the result the call answered, as JSON text.
const RAISING_RESPONSE: &str = "export function response(ctx) {\n  \
                                if (ctx.error) {\n    \
                                util.error(ctx.error.message, ctx.error.type, ctx.result);\n  \
                                }\n  \
                                return JSON.stringify(ctx.result);\n}\n";

/// The response half of the one field that HANDLES a failure instead of raising it: it reports
/// what went wrong as data of its own, which is the documented way to turn a conditional or
/// transactional failure into application data.
const HANDLING_RESPONSE: &str = "export function response(ctx) {\n  \
                                 return JSON.stringify({\n    \
                                 failure: ctx.error ? \
                                 {type: ctx.error.type, message: ctx.error.message} : null,\n    \
                                 result: ctx.result === undefined ? null : ctx.result,\n  \
                                 });\n}\n";

#[tokio::test]
async fn each_helper_the_dynamodb_module_exports_builds_the_call_its_resolver_makes() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    create_keyed(&router, LEDGER, &[(KEY_ATTRIBUTE, "HASH")]).await;
    let role = create_role(&router, "appsync-runtime-helpers", &every_table(&table_arn)).await;
    let api = create_api(&router, "runtime-helpers", &role, TABLE).await;

    // A write batch over TWO tables: the items are plain values and the call stores them as the
    // attribute values DynamoDB holds them as, keyed per table by the table's own name.
    let written = answered(
        "a write batch over two tables",
        &api.graphql,
        "batchWrite",
        &json!({"tables": {
            TABLE: [{KEY_ATTRIBUTE: "B-1", "note": "first", "votes": 2}],
            LEDGER: [{KEY_ATTRIBUTE: "B-1", "other": true}],
        }}),
    )
    .await;
    assert_eq!(
        written,
        json!({
            "data": {
                TABLE: [{KEY_ATTRIBUTE: "B-1", "note": "first", "votes": 2}],
                LEDGER: [{KEY_ATTRIBUTE: "B-1", "other": true}],
            },
            "unprocessedItems": {TABLE: [], LEDGER: []},
        }),
        "case \"a write batch over two tables\": expected what each table carried, keyed by \
         that table's name, got {written}"
    );
    assert_eq!(
        held(&router, TABLE, "B-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "B-1"}, "note": {"S": "first"}, "votes": {"N": "2"}})),
        "case \"a write batch over two tables\": the first table must hold what the batch wrote"
    );
    assert_eq!(
        held(&router, LEDGER, "B-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "B-1"}, "other": {"BOOL": true}})),
        "case \"a write batch over two tables\": the second table must hold its own item"
    );

    // A read batch answers one slot per key it asked for, per table, PROJECTED onto the
    // attributes each table named — and `null` for a key no item stood at.
    let read = answered(
        "a read batch projecting one table and reading another consistently",
        &api.graphql,
        "batchRead",
        &json!({"tables": {
            TABLE: {
                "keys": [{KEY_ATTRIBUTE: "B-1"}, {KEY_ATTRIBUTE: "never-written"}],
                "projection": [KEY_ATTRIBUTE, "votes"],
            },
            LEDGER: {"keys": [{KEY_ATTRIBUTE: "B-1"}], "consistentRead": true},
        }}),
    )
    .await;
    assert_eq!(
        read,
        json!({
            "data": {
                TABLE: [{KEY_ATTRIBUTE: "B-1", "votes": 2}, Value::Null],
                LEDGER: [{KEY_ATTRIBUTE: "B-1", "other": true}],
            },
            "unprocessedKeys": {TABLE: [], LEDGER: []},
        }),
        "case \"a read batch projecting one table and reading another consistently\": the \
         projection must trim only its own table, got {read}"
    );

    // A read TRANSACTION answers one slot per entry, in the order the payload stated them, and
    // the EMPTY item where no item stood at that entry's key.
    let transacted = answered(
        "a read transaction across two tables whose middle key was never written",
        &api.graphql,
        "transactRead",
        &json!({"items": [
            {"table": LEDGER, "key": {KEY_ATTRIBUTE: "B-1"}},
            {"table": TABLE, "key": {KEY_ATTRIBUTE: "never-written"}},
            {"table": TABLE, "key": {KEY_ATTRIBUTE: "B-1"}, "projection": ["note"]},
        ]}),
    )
    .await;
    assert_eq!(
        transacted["items"],
        json!([
            {KEY_ATTRIBUTE: "B-1", "other": true},
            {},
            {"note": "first"},
        ]),
        "case \"a read transaction across two tables whose middle key was never written\": \
         expected one slot per entry in payload order, got {transacted}"
    );

    // A write TRANSACTION performs the action each entry names, on the table it names.
    let settled = answered(
        "a write transaction of a put and an update",
        &api.graphql,
        "transactWrite",
        &json!({"items": [
            {
                "table": TABLE,
                "operation": "PutItem",
                "key": {KEY_ATTRIBUTE: "T-1"},
                "item": {"note": "transacted"},
            },
            {
                "table": LEDGER,
                "operation": "UpdateItem",
                "key": {KEY_ATTRIBUTE: "B-1"},
                "update": {"other": false},
            },
        ]}),
    )
    .await;
    assert_eq!(
        settled["keys"],
        json!([{KEY_ATTRIBUTE: "T-1"}, {KEY_ATTRIBUTE: "B-1"}]),
        "case \"a write transaction of a put and an update\": expected the keys its entries \
         addressed, got {settled}"
    );
    assert_eq!(
        held(&router, TABLE, "T-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "T-1"}, "note": {"S": "transacted"}})),
        "case \"a write transaction of a put and an update\": the put must have been applied"
    );
    assert_eq!(
        held(&router, LEDGER, "B-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "B-1"}, "other": {"BOOL": false}})),
        "case \"a write transaction of a put and an update\": the update must have been applied"
    );

    // A delete batch removes the keys each table states.
    let removed = answered(
        "a delete batch over one table",
        &api.graphql,
        "batchRemove",
        &json!({"tables": {TABLE: [{KEY_ATTRIBUTE: "T-1"}]}}),
    )
    .await;
    assert_eq!(
        removed["unprocessedKeys"],
        json!({TABLE: []}),
        "case \"a delete batch over one table\": the batch got to every key, got {removed}"
    );
    assert_eq!(
        held(&router, TABLE, "T-1").await,
        None,
        "case \"a delete batch over one table\": the item must be gone"
    );

    // And the three SET helpers: each states which set DynamoDB holds the elements of its list
    // as, so the stored attribute is that set rather than the list or the map a plain value
    // would have become. The rows of this case are the three set types and the values each
    // carries — whole numbers beside a fractional one, two words, two encodings.
    let stored = answered(
        "the three set helpers over one item",
        &api.graphql,
        "sets",
        &json!({
            "id": "S-1",
            "numbers": json!([23, 1, 4.5]).to_string(),
            "words": json!(["gold", "blue"]).to_string(),
            "blobs": json!(["YQ==", "Yg=="]).to_string(),
        }),
    )
    .await;
    assert_eq!(
        stored[KEY_ATTRIBUTE],
        json!("S-1"),
        "case \"the three set helpers over one item\": the write answers the item it stored, \
         got {stored}"
    );
    let item = held(&router, TABLE, "S-1")
        .await
        .unwrap_or_else(|| panic!("the set write must have stored an item"));
    // A set has no order of its own, so each is compared as the MEMBERS it holds.
    let members = |attribute: &str, datatype: &str| -> Vec<String> {
        let mut held: Vec<String> = item[attribute][datatype]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .map(|value| value.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        held.sort();
        held
    };
    assert_eq!(
        members("ns", "NS"),
        vec!["1", "23", "4.5"],
        "case \"the three set helpers over one item\": toNumberSet stores a NUMBER set, got \
         {item}"
    );
    assert_eq!(
        members("ss", "SS"),
        vec!["blue", "gold"],
        "case \"the three set helpers over one item\": toStringSet stores a STRING set, got \
         {item}"
    );
    assert_eq!(
        members("bs", "BS"),
        vec!["YQ==", "Yg=="],
        "case \"the three set helpers over one item\": toBinarySet stores a BINARY set, got \
         {item}"
    );
}

#[tokio::test]
async fn a_resolver_reads_the_apis_own_environment_variables_as_ctx_env() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    create_keyed(&router, LEDGER, &[(KEY_ATTRIBUTE, "HASH")]).await;
    let role = create_role(&router, "appsync-runtime-env", &every_table(&table_arn)).await;
    let api = create_api(&router, "runtime-env", &role, TABLE).await;

    /// One row: the map the API's environment variables are STORED as, and the table the
    /// resolver that reads `ctx.env.TARGET` then writes into.
    struct Row {
        case: &'static str,
        stored: Value,
        id: &'static str,
        table: &'static str,
    }
    // The rows differ along the entries the map carries and along the value the key the
    // resolver reads holds, and they run in order: the second REPLACES the map, so what the
    // resolver reaches is what the control plane holds at the time of the call rather than
    // whatever the API was created with.
    let rows = &[
        Row {
            case: "the map naming the configured table",
            stored: json!({"TARGET": TABLE, "SHELF": "named-but-unread"}),
            id: "E-1",
            table: TABLE,
        },
        Row {
            case: "the map replaced to name another table",
            stored: json!({"TARGET": LEDGER}),
            id: "E-2",
            table: LEDGER,
        },
    ];
    for row in rows {
        let case = row.case;
        let (status, put) = appsync(
            &router,
            "PUT",
            &format!("/v1/apis/{}/environmentVariables", api.api_id),
            Some(json!({"environmentVariables": row.stored})),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: PutGraphqlApiEnvironmentVariables must answer 200, got {put}"
        );
        let (status, got) = appsync(
            &router,
            "GET",
            &format!("/v1/apis/{}/environmentVariables", api.api_id),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetGraphqlApiEnvironmentVariables must answer 200, got {got}"
        );
        assert_eq!(
            got["environmentVariables"], row.stored,
            "case {case:?}: the stored map must round-trip, got {got}"
        );
        // The resolver names the table it writes into by reading that map, so a write that
        // landed proves the resolver was handed it.
        let written = answered(
            case,
            &api.graphql,
            "envWrite",
            &json!({"id": row.id, "note": case}),
        )
        .await;
        assert_eq!(
            written["unprocessedItems"][row.table],
            json!([]),
            "case {case:?}: the batch the resolver built must name the table ctx.env held, got \
             {written}"
        );
        assert_eq!(
            held(&router, row.table, row.id).await,
            Some(json!({KEY_ATTRIBUTE: {"S": row.id}, "note": {"S": case}})),
            "case {case:?}: the table ctx.env named must hold what the resolver wrote"
        );
    }
}

#[tokio::test]
async fn a_response_half_that_answers_a_value_handles_the_failure_the_call_came_to() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-runtime-handled", &every_table(&table_arn)).await;
    let api = create_api(&router, "runtime-handled", &role, TABLE).await;
    // One item to hold the conditional write and the cancelled transaction against.
    answered(
        "the item the failures are weighed against",
        &api.graphql,
        "batchWrite",
        &json!({"tables": {TABLE: [{KEY_ATTRIBUTE: "H-1", "note": "stored"}]}}),
    )
    .await;

    // A conditional write whose condition cannot hold, and a transaction cancelled for the same
    // reason: the rows differ along the call that failed and along the class the called service
    // refused it under.
    let failures: &[(&str, Value, &str)] = &[
        (
            "a conditional PutItem the stored item does not satisfy",
            json!({
                "operation": "PutItem",
                "key": {KEY_ATTRIBUTE: {"S": "H-1"}},
                "attributeValues": {"note": {"S": "overwritten"}},
                "condition": {
                    "expression": "attribute_not_exists(#k)",
                    "expressionNames": {"#k": KEY_ATTRIBUTE},
                },
            }),
            "DynamoDB:ConditionalCheckFailedException",
        ),
        (
            "a transaction one entry of which cannot be applied",
            json!({
                "operation": "TransactWriteItems",
                "transactItems": [
                    {
                        "table": TABLE,
                        "operation": "PutItem",
                        "key": {KEY_ATTRIBUTE: {"S": "H-2"}},
                    },
                    {
                        "table": TABLE,
                        "operation": "ConditionCheck",
                        "key": {KEY_ATTRIBUTE: {"S": "H-1"}},
                        "condition": {
                            "expression": "attribute_not_exists(#k)",
                            "expressionNames": {"#k": KEY_ATTRIBUTE},
                        },
                    },
                ],
            }),
            "DynamoDB:TransactionCanceledException",
        ),
    ];
    for (case, request, class) in failures {
        // The half that HANDLES it: the field carries the value that half answered and the
        // result reports no error at all.
        let handled = answered(case, &api.graphql, "handled", request).await;
        assert_eq!(
            handled["failure"]["type"].as_str(),
            Some(*class),
            "case {case:?}: the handling half must be handed what went wrong, got {handled}"
        );
        assert!(
            handled["failure"]["message"]
                .as_str()
                .is_some_and(|stated| !stated.is_empty()),
            "case {case:?}: the handling half must be handed the sentence, got {handled}"
        );
        // And the half that RAISES it: the field resolves to nothing and the error is the
        // class the called service refused the call under.
        let (reported, _) = refused(case, &api.graphql, "raised", request).await;
        assert_eq!(
            reported, *class,
            "case {case:?}: a half that raises reports the class of the refusal"
        );
    }
    // Neither write landed: a call that failed wrote nothing, whichever half ran over it.
    assert_eq!(
        held(&router, TABLE, "H-1").await,
        Some(json!({KEY_ATTRIBUTE: {"S": "H-1"}, "note": {"S": "stored"}})),
        "a handled failure must still leave the stored item untouched"
    );
    assert_eq!(
        held(&router, TABLE, "H-2").await,
        None,
        "the put of a cancelled transaction must not have been applied"
    );

    // A request object the data source cannot ACT ON is no such failure: no call was made, so
    // there is nothing for a response half to handle and the field reports it — even for the
    // half that answers a value of its own.
    let faults: &[(&str, Value)] = &[
        (
            "a request object naming an operation this data source does not serve",
            json!({"operation": "Nope"}),
        ),
        (
            "a GetItem addressing no key at all",
            json!({"operation": "GetItem"}),
        ),
    ];
    for (case, request) in faults {
        for field in ["handled", "raised"] {
            let (reported, _) = refused(case, &api.graphql, field, request).await;
            assert_eq!(
                reported, REQUEST_FAULT_CLASS,
                "case {case:?}: a request object the data source cannot act on reaches the \
                 caller through the {field:?} half"
            );
        }
    }
}

#[tokio::test]
async fn every_expression_of_one_request_object_names_placeholders_of_its_own() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    create_keyed(
        &router,
        ROWS,
        &[(PARTITION_ATTRIBUTE, "HASH"), (SORT_ATTRIBUTE, "RANGE")],
    )
    .await;
    let role = create_role(&router, "appsync-runtime-query", &every_table(&table_arn)).await;
    let api = create_api(&router, "runtime-query", &role, ROWS).await;

    // Six rows of one partition, written through the batch helper: the sort keys a prefix
    // selects, one the prefix does not, and a second partition nothing must select.
    answered(
        "the rows a key condition selects over",
        &api.graphql,
        "batchWrite",
        &json!({"tables": {ROWS: [
            {PARTITION_ATTRIBUTE: "shop", SORT_ATTRIBUTE: "order#01", "open": true},
            {PARTITION_ATTRIBUTE: "shop", SORT_ATTRIBUTE: "order#03", "open": true},
            {PARTITION_ATTRIBUTE: "shop", SORT_ATTRIBUTE: "order#10", "open": true},
            {PARTITION_ATTRIBUTE: "shop", SORT_ATTRIBUTE: "order#07", "open": false},
            {PARTITION_ATTRIBUTE: "shop", SORT_ATTRIBUTE: "quote#01", "open": true},
            {PARTITION_ATTRIBUTE: "other", SORT_ATTRIBUTE: "order#01", "open": true},
        ]}}),
    )
    .await;

    /// One row: the payload `ddb.query` is called with and the sort keys the page must carry,
    /// in order.
    struct Row {
        case: &'static str,
        payload: Value,
        selected: Vec<&'static str>,
    }
    // The rows differ along which expressions ONE request object carries beside its key
    // condition — none, a filter, a filter and a projection — and along the direction the page
    // reads: every one of them has to name the partition key the key condition states.
    let rows = vec![
        Row {
            case: "a key condition alone, ascending",
            payload: json!({
                "query": {PARTITION_ATTRIBUTE: {"eq": "shop"},
                          SORT_ATTRIBUTE: {"beginsWith": "order#"}},
                "consistentRead": true,
            }),
            selected: vec!["order#01", "order#03", "order#07", "order#10"],
        },
        Row {
            case: "a key condition and a filter, descending",
            payload: json!({
                "query": {PARTITION_ATTRIBUTE: {"eq": "shop"},
                          SORT_ATTRIBUTE: {"beginsWith": "order#"}},
                "filter": {"open": {"eq": true}},
                "scanIndexForward": false,
                "consistentRead": true,
            }),
            selected: vec!["order#10", "order#03", "order#01"],
        },
        Row {
            case: "a key condition, a filter and a projection",
            payload: json!({
                "query": {PARTITION_ATTRIBUTE: {"eq": "shop"},
                          SORT_ATTRIBUTE: {"beginsWith": "order#"}},
                "filter": {"open": {"eq": false}},
                "projection": [SORT_ATTRIBUTE],
                "consistentRead": true,
            }),
            selected: vec!["order#07"],
        },
        Row {
            case: "a key condition over the other partition",
            payload: json!({
                "query": {PARTITION_ATTRIBUTE: {"eq": "other"},
                          SORT_ATTRIBUTE: {"beginsWith": "order#"}},
                "consistentRead": true,
            }),
            selected: vec!["order#01"],
        },
    ];
    for row in &rows {
        let case = row.case;
        let page = answered(case, &api.graphql, "selected", &row.payload).await;
        let selected: Vec<&str> = page["items"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item[SORT_ATTRIBUTE].as_str())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            selected, row.selected,
            "case {case:?}: expected the matching sort keys in order, got {page}"
        );
    }
}

#[tokio::test]
async fn a_null_a_typed_value_helper_marshals_is_the_null_attribute_dynamodb_holds() {
    let router = emulator();
    let table_arn = create_table(&router).await;
    let role = create_role(&router, "appsync-runtime-null", &every_table(&table_arn)).await;
    let api = create_api(&router, "runtime-null", &role, TABLE).await;

    // The rows differ along the value the argument the template marshals carries: the null a
    // caller states for an optional field, and a value of its own — so what a null becomes is
    // not what every value becomes.
    let rows: &[(&str, &str, Option<&str>, Value)] = &[
        (
            "an argument the caller stated as null",
            "N-1",
            None,
            json!({"NULL": true}),
        ),
        (
            "an argument the caller stated a value for",
            "N-2",
            Some("written"),
            json!({"S": "written"}),
        ),
    ];
    for (case, id, note, expected) in rows {
        let written = answered(
            case,
            &api.graphql,
            "vtlWrite",
            &json!({"id": id, "note": note}),
        )
        .await;
        assert_eq!(
            written[KEY_ATTRIBUTE],
            json!(id),
            "case {case:?}: the write answers the item it stored, got {written}"
        );
        let item = held(&router, TABLE, id)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: the template's write must have landed"));
        assert_eq!(
            item["note"], *expected,
            "case {case:?}: expected the attribute the argument marshals to, got {item}"
        );
        // And the attribute the template marshalled with `toNull` itself, which is a NULL
        // attribute whatever the arguments carried.
        assert_eq!(
            item["blank"],
            json!({"NULL": true}),
            "case {case:?}: toNull stores the NULL attribute DynamoDB holds, got {item}"
        );
    }
}

/// The `errorType` a request object the data source cannot act on is reported under: the fault
/// is the resolver's own definition rather than anything a call answered. The service's own copy
/// is `service::graphql_api::data_source_role::REQUEST_FAULT_ERROR_TYPE`.
const REQUEST_FAULT_CLASS: &str = "Code";

/// The `data` one field answered, parsed back out of the JSON text its response half rendered
/// it as — asserting the request was answered 200 and carried no errors.
async fn answered(case: &str, api: &str, field: &str, arguments: &Value) -> Value {
    let document = posted(case, api, field, arguments).await;
    assert_eq!(
        document.get("errors"),
        None,
        "case {case:?}: expected no errors, got {document}"
    );
    let text = document["data"][field]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the result as text, got {document}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("case {case:?}: {text:?} must be JSON: {error}"))
}

/// The ONE error a refused request reported — its class and its sentence — and the assertion
/// that the field itself resolved to nothing.
async fn refused(case: &str, api: &str, field: &str, arguments: &Value) -> (String, String) {
    let document = posted(case, api, field, arguments).await;
    let errors = document["errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(
        errors.len(),
        1,
        "case {case:?}: expected one error, got {document}"
    );
    assert_eq!(
        document["data"][field],
        Value::Null,
        "case {case:?}: a refused field resolves to nothing, got {document}"
    );
    let error = &errors[0];
    (
        error["errorType"].as_str().unwrap_or_default().to_string(),
        error["message"].as_str().unwrap_or_default().to_string(),
    )
}

/// POST one operation naming `field` to the address the API publishes, as a signed client does,
/// and answer the GraphQL document it was served.
///
/// A field whose single argument is the helper's PAYLOAD is handed it as text, which is what
/// lets one field drive every row of a case; every other field declares the arguments it takes
/// and is handed `arguments` as the variables of its own.
async fn posted(case: &str, api: &str, field: &str, arguments: &Value) -> Value {
    let (query, variables) = match declared(field) {
        Some(query) => (query, arguments.clone()),
        None => (
            format!(
                "{} Call($payload: String!) {{ {field}(payload: $payload) }}",
                operation_of(field)
            ),
            json!({"payload": arguments.to_string()}),
        ),
    };
    let (status, _, document) = try_post_answer(
        case,
        api,
        GRAPHQL_PATH,
        "POST",
        &json!({"query": query, "variables": variables}),
        &[("authorization", &sigv4_material())],
    )
    .await
    .unwrap_or_else(|| panic!("case {case:?}: the published endpoint {api:?} must answer"));
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {document}"
    );
    document
}

/// Which root operation type `field` belongs to in [`SCHEMA`].
fn operation_of(field: &str) -> &'static str {
    match field {
        "batchRead" | "transactRead" | "selected" => "query",
        _ => "mutation",
    }
}

/// The document one of the fields that declares arguments of its OWN is called by, or `None`
/// for a field whose single argument is the payload its helper is called with.
fn declared(field: &str) -> Option<String> {
    let document = match field {
        "sets" => {
            "mutation Call($id: String!, $numbers: String!, $words: String!, $blobs: String!) \
             { sets(id: $id, numbers: $numbers, words: $words, blobs: $blobs) }"
        }
        "envWrite" => "mutation Call($id: String!, $note: String!) \
                       { envWrite(id: $id, note: $note) }",
        "vtlWrite" => "mutation Call($id: String!, $note: String) \
                       { vtlWrite(id: $id, note: $note) }",
        _ => return None,
    };
    Some(document.to_string())
}

/// What `table` holds for `id`, read through DynamoDB's OWN api — so it says what that service
/// holds rather than what the endpoint answered. `None` for a key holding no item.
async fn held(router: &MultiServiceRouter, table: &str, id: &str) -> Option<Value> {
    let read = dynamodb(
        router,
        "GetItem",
        json!({"TableName": table, "Key": {KEY_ATTRIBUTE: {"S": id}}}),
    )
    .await;
    read.get("Item").filter(|item| !item.is_null()).cloned()
}

/// Create one more table, keyed as `schema` states, and wait until DynamoDB first reports it
/// `ACTIVE` — a table that is not is one no call lands on. The wait is on the CONDITION that
/// service reports, so nothing here depends on how fast the host runs.
async fn create_keyed(router: &MultiServiceRouter, table: &str, schema: &[(&str, &str)]) {
    let key_schema: Vec<Value> = schema
        .iter()
        .map(|(name, kind)| json!({"AttributeName": name, "KeyType": kind}))
        .collect();
    let definitions: Vec<Value> = schema
        .iter()
        .map(|(name, _)| json!({"AttributeName": name, "AttributeType": "S"}))
        .collect();
    dynamodb(
        router,
        "CreateTable",
        json!({
            "TableName": table,
            "KeySchema": key_schema,
            "AttributeDefinitions": definitions,
            "BillingMode": "PAY_PER_REQUEST",
        }),
    )
    .await;
    let deadline = tokio::time::Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = dynamodb(router, "DescribeTable", json!({"TableName": table})).await;
        if described["Table"]["TableStatus"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "setup: {table} must become ACTIVE, last read {described}"
        );
        tokio::time::sleep(POLL_SPACING).await;
    }
}

/// EVERY table of the account the role's policy admits the call on: a batch, a transaction and
/// a resolver reading the environment map each name the table themselves, so the permissions
/// weighed cover more than the one table the data source names.
fn every_table(table_arn: &str) -> String {
    let (prefix, _) = table_arn
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("setup: {table_arn:?} must name a table"));
    format!("{prefix}/*")
}

/// One created GraphQL API: its id and the authority its GraphQL endpoint is published on.
struct Api {
    api_id: String,
    graphql: String,
}

/// Create the `AWS_IAM` API with [`SCHEMA`], the `AMAZON_DYNAMODB` data source on `table`
/// reached under `role_arn`, and one resolver per field of that schema — each written against
/// the DynamoDB helper module except the one written in mapping templates.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    role_arn: &str,
    table: &str,
) -> Api {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({"name": name, "authenticationType": "AWS_IAM"})),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let graphql = published_authority(api, "GRAPHQL");
    install_schema(router, &api_id, SCHEMA).await;
    let (status, source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "AMAZON_DYNAMODB",
            "serviceRoleArn": role_arn,
            "dynamodbConfig": {"tableName": table, "awsRegion": REGION},
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateDataSource must answer 200, got {source}");
    for (type_name, field, code) in definitions() {
        let (status, resolver) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
            Some(json!({
                "fieldName": field,
                "kind": "UNIT",
                "dataSourceName": DATA_SOURCE,
                "code": code,
                "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "CreateResolver for {type_name}.{field} must answer 200, got {resolver}"
        );
    }
    // And the one resolver written in MAPPING TEMPLATES, which is where the `$util.dynamodb`
    // typed values are marshalled.
    let (status, resolver) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/types/Mutation/resolvers"),
        Some(json!({
            "fieldName": "vtlWrite",
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "requestMappingTemplate": VTL_REQUEST,
            "responseMappingTemplate": VTL_RESPONSE,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateResolver for Mutation.vtlWrite must answer 200, got {resolver}"
    );
    Api { api_id, graphql }
}

/// Every code-defined resolver of this suite: the type and the field it is defined on, and the
/// code it is defined by — one helper of the imported module per field, so a row drives the
/// helper its field names.
fn definitions() -> Vec<(&'static str, &'static str, String)> {
    let helper = |helper: &str| {
        format!(
            "import {{ util }} from '@aws-appsync/utils';\n\
             import * as ddb from '@aws-appsync/utils/dynamodb';\n\
             \n\
             export function request(ctx) {{\n  \
             return ddb.{helper}(JSON.parse(ctx.args.payload));\n}}\n{RAISING_RESPONSE}"
        )
    };
    // The two fields a FAILURE is driven through: the same request object either way, over the
    // half that handles what went wrong and the half that raises it.
    let pass_through = |response: &str| {
        format!(
            "import {{ util }} from '@aws-appsync/utils';\n\
             \n\
             export function request(ctx) {{\n  \
             return JSON.parse(ctx.args.payload);\n}}\n{response}"
        )
    };
    vec![
        ("Query", "batchRead", helper("batchGet")),
        ("Mutation", "batchWrite", helper("batchPut")),
        ("Mutation", "batchRemove", helper("batchDelete")),
        ("Query", "transactRead", helper("transactGet")),
        ("Mutation", "transactWrite", helper("transactWrite")),
        ("Query", "selected", helper("query")),
        ("Mutation", "handled", pass_through(HANDLING_RESPONSE)),
        ("Mutation", "raised", pass_through(RAISING_RESPONSE)),
        // The SETS: each helper states which set DynamoDB holds the elements of its list as,
        // and what the put writes is that set.
        (
            "Mutation",
            "sets",
            format!(
                "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
                 \n\
                 export function request(ctx) {{\n  \
                 return ddb.put({{\n    \
                 key: {{{KEY_ATTRIBUTE}: ctx.args.id}},\n    \
                 item: {{\n      \
                 ns: ddb.toNumberSet(JSON.parse(ctx.args.numbers)),\n      \
                 ss: ddb.toStringSet(JSON.parse(ctx.args.words)),\n      \
                 bs: ddb.toBinarySet(JSON.parse(ctx.args.blobs)),\n    \
                 }},\n  \
                 }});\n}}\n{RAISING_RESPONSE}"
            ),
        ),
        // The field that names the table it writes into by reading the API's own environment
        // map, which is how a resolver is configured without naming a table in its code.
        (
            "Mutation",
            "envWrite",
            format!(
                "import * as ddb from '@aws-appsync/utils/dynamodb';\n\
                 \n\
                 export function request(ctx) {{\n  \
                 const tables = {{}};\n  \
                 tables[ctx.env.TARGET] = \
                 [{{{KEY_ATTRIBUTE}: ctx.args.id, note: ctx.args.note}}];\n  \
                 return ddb.batchPut({{tables}});\n}}\n{RAISING_RESPONSE}"
            ),
        ),
    ]
}

/// The request template of the one resolver written in mapping templates: it writes the
/// argument it was handed as the typed value `$util.dynamodb.toMapValues` marshals it to, and
/// one attribute the template marshals with `toNull` itself.
const VTL_REQUEST: &str = "#set($values = $util.dynamodb.toMapValues({\"note\": $ctx.args.note}))\n\
                           $util.qr($values.put(\"blank\", $util.dynamodb.toNull()))\n\
                           {\"version\": \"2018-05-29\",\n \
                           \"operation\": \"PutItem\",\n \
                           \"key\": {\"id\": $util.dynamodb.toDynamoDBJson($ctx.args.id)},\n \
                           \"attributeValues\": $util.toJson($values)}";

/// Its response template: the refusal a call the data source could not make is RAISED, and the
/// item the write stored is answered as JSON text — rendered through the serializer twice, so
/// what the scalar field carries is the TEXT of that document.
const VTL_RESPONSE: &str = "#if($ctx.error)\n\
                            $util.error($ctx.error.message, $ctx.error.type, $ctx.result)\n\
                            #end\n\
                            $util.toJson($util.toJson($ctx.result))";
