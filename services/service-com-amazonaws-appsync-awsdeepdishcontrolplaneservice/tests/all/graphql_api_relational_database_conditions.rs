// SPDX-License-Identifier: CC0-1.0

//! The CONDITIONS a resolver over a `RELATIONAL_DATABASE` data source holds its statements
//! over, the rows an answer reports, and what the cluster's endpoint answers about a statement
//! the database raised on — driven end to end over the API's own published `GRAPHQL` endpoint,
//! with the Amazon RDS control plane, the Data API, Secrets Manager, KMS and IAM on the same
//! engine, so every statement is run against the database that owns it.
//!
//! The rules these cases assert, each one level above the one case that was recorded:
//!
//! > A `not` names either ONE condition or a LIST of conditions, and what it negates is the
//! > whole of what it names — the conjunction of the conditions of a list — so the rows it
//! > selects are exactly the complement of the rows those same conditions select.
//!
//! > A condition names its comparison with an operator the relational-database helper module
//! > publishes, and a condition naming any other operator is REFUSED where the statement is
//! > built: nothing is run, so the rows the statement would have touched are unchanged.
//!
//! > A write names the columns it REPORTS, and the rows it answers are the rows it changed,
//! > carrying exactly those columns.
//!
//! > A row of a result reports every column that HOLDS a value, each under the label of its
//! > column, and no member at all for a column whose value is NULL.
//!
//! > A refusal the cluster's HTTP endpoint ANSWERED is reported to the field by that answer:
//! > its status line is the `errorType` of the failure and its body travels in the message,
//! > behind the tag naming the endpoint that answered — so a client reads which class of
//! > refusal it was and what the owner of the database said.
//!
//! The cases span what the rules generalise over: the form a `not` states what it negates in
//! (one condition, a list of one, a list of two, a group of them), the arguments the
//! conditions compare against, which text search a condition asks with, which operator a
//! condition reaches for that the module publishes none of, where in a condition it sits (a
//! plain comparison, inside a negation), the statement kind it sits in (a selection and an
//! update), which columns a write reports and how many rows it changed, which columns of a
//! row hold nothing, the engine the addressed cluster runs (both of Aurora's), and which class
//! of refusal the endpoint answered.
//!
//! Everything a case needs belongs to the service that OWNS it, and the helpers that create
//! those resources are this crate's own
//! ([`crate::graphql_api_relational_database_data_source`]), so there is one reading of how a
//! relational data source is set up rather than one per suite.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_api_data_plane::appsync;
use crate::graphql_api_mapping_template_resolvers::{
    install_schema, try_post_answer, GRAPHQL_PATH, REGION,
};
use crate::graphql_api_relational_database_data_source::{
    allowing, authority_of, emulator, execute, given_cluster, given_role, Cluster, DATABASE,
    RUNTIME,
};

/// The imports every resolver of this suite begins with: the helpers AppSync's own
/// relational-database resolvers import, with the renderer of EACH dialect this suite drives
/// (the sibling suite's own copy imports the one it drives,
/// [`crate::graphql_api_relational_database_data_source::IMPORTS`]).
const IMPORTS: &str = "import { util } from '@aws-appsync/utils';\n\
                       import { select, insert, update, remove, createMySQLStatement, \
                       createPgStatement, toJsonObject } from '@aws-appsync/utils/rds';\n";
/// The table every statement of this suite is about, and the rows it is created with: one
/// row per (id, name, magnitude, note), where the NOTE is the column that holds nothing in
/// some rows — and holds the EMPTY text, which is a value, in another.
///
/// The two columns the conditions of this suite compare (`name` and `mag`) hold a value in
/// every row, so a negated condition over them is the plain complement of it.
const TABLE: &str = "probes";
const SEEDED: &[(i64, &str, i64, Option<&str>)] = &[
    (1, "pioneer", 4, Some("flyby")),
    (2, "voyager", 7, None),
    (3, "cassini", 2, Some("orbiter")),
    (4, "juno", 9, None),
    (5, "galileo", 5, Some("")),
];

/// The name of the data source every resolver of this suite resolves against.
const DATA_SOURCE: &str = "probesDb";

/// The engine the second cluster of this suite runs and the master user it is created with:
/// the dialect whose SQL carries the clause a write reports the rows it changed through.
const POSTGRES_ENGINE: &str = "aurora-postgresql";
const POSTGRES_MASTER_USER: &str = "pgadmin";

/// The `errorType` a refusal the endpoint answered with HTTP 400 is reported under, the tag
/// the message of such a refusal carries, and the `errorType` a fault of the resolver's own
/// code is reported under. The service's own copies are
/// `service::graphql_api::relational_database`'s `status_line` and `ANSWERED_MESSAGE_PREFIX`,
/// and `service::graphql_api::data_source_role::REQUEST_FAULT_ERROR_TYPE`.
const DATABASE_REFUSAL_ERROR_TYPE: &str = "400 Bad Request";
const ANSWERED_MESSAGE_PREFIX: &str = "RDSHttp:";
const CODE_FAULT_ERROR_TYPE: &str = "Code";

/// The schema every field of this suite is driven through: each field answers the rows its
/// statement reported, as the JSON text of them, so a case reads the row map itself rather
/// than a shape GraphQL re-selected.
const SCHEMA: &str = "schema { query: Query mutation: Mutation }\n\
                      \n\
                      type Query {\n  \
                      excludingBoth(name: String!, mag: Int!): AWSJSON\n  \
                      includingBoth(name: String!, mag: Int!): AWSJSON\n  \
                      excludingOne(name: String!): AWSJSON\n  \
                      includingOne(name: String!): AWSJSON\n  \
                      excludingEither(name: String!, mag: Int!): AWSJSON\n  \
                      includingEither(name: String!, mag: Int!): AWSJSON\n  \
                      excludingNothing: AWSJSON\n  \
                      everything: AWSJSON\n  \
                      matching(value: String!): AWSJSON\n  \
                      notMatching(value: String!): AWSJSON\n  \
                      starting(value: String!): AWSJSON\n  \
                      named(prefix: String!): AWSJSON\n}\n\
                      \n\
                      type Mutation {\n  \
                      renameMatching(name: String!, to: String!): AWSJSON\n  \
                      renameMisspelled(name: String!, to: String!): AWSJSON\n  \
                      renameNegated(name: String!, to: String!): AWSJSON\n  \
                      add(id: Int!, name: String!, mag: Int!): AWSJSON\n  \
                      addReporting(id: Int!, name: String!, mag: Int!): AWSJSON\n  \
                      renameReporting(id: Int!, to: String!): AWSJSON\n  \
                      removeReporting(id: Int!): AWSJSON\n}\n";

#[tokio::test]
async fn a_not_filter_negates_every_condition_it_names() {
    let router = emulator();
    let cluster = given_cluster(&router, "probes-negated").await;
    given_table(&router, &cluster).await;
    let role = given_role(&router, "appsync-probes-negated", Some(&allowing(&cluster.arn))).await;
    let api = create_api(&router, "negated", &cluster, &role, mysql_resolvers()).await;

    /// One row: the two fields holding the same conditions — one NEGATING them, one stating
    /// them as they are — the arguments they are called with, and the ids the negation must
    /// report.
    struct Row<'a> {
        case: &'a str,
        negated: &'a str,
        stated: &'a str,
        variables: Value,
        expected: Vec<i64>,
    }
    let rows: &[Row] = &[
        Row {
            case: "a list of two conditions, negated together",
            negated: "excludingBoth",
            stated: "includingBoth",
            variables: json!({"name": "voyager", "mag": 5}),
            // Every row but the one that is BOTH named so and that dim.
            expected: vec![1, 3, 4, 5],
        },
        Row {
            case: "a list of two conditions no row satisfies together",
            negated: "excludingBoth",
            stated: "includingBoth",
            variables: json!({"name": "cassini", "mag": 8}),
            expected: vec![1, 2, 3, 4, 5],
        },
        Row {
            case: "a list of two conditions, negated over other arguments",
            negated: "excludingBoth",
            stated: "includingBoth",
            variables: json!({"name": "juno", "mag": 9}),
            expected: vec![1, 2, 3, 5],
        },
        Row {
            case: "one condition stated as a list of it",
            negated: "excludingOne",
            stated: "includingOne",
            variables: json!({"name": "pioneer"}),
            expected: vec![2, 3, 4, 5],
        },
        Row {
            case: "one condition stated as a list of it, matching no row",
            negated: "excludingOne",
            stated: "includingOne",
            variables: json!({"name": "nothing-by-that-name"}),
            expected: vec![1, 2, 3, 4, 5],
        },
        Row {
            case: "a group of conditions, of which either holds",
            negated: "excludingEither",
            stated: "includingEither",
            variables: json!({"name": "cassini", "mag": 7}),
            // Every row that is neither named so nor that dim.
            expected: vec![1, 5],
        },
    ];
    for row in rows {
        let case = row.case;
        let excluded = ids(
            case,
            &answer(
                case,
                &api,
                &json!({
                    "query": operation("query", row.negated, &row.variables),
                    "variables": row.variables,
                }),
                row.negated,
            )
            .await,
        );
        assert_eq!(
            excluded, row.expected,
            "case {case:?}: expected the rows {:?}, got {excluded:?}",
            row.expected
        );
        // And the negation is the COMPLEMENT of the same conditions stated as they are: the
        // two together report every row of the table, and no row twice.
        let included = ids(
            case,
            &answer(
                case,
                &api,
                &json!({
                    "query": operation("query", row.stated, &row.variables),
                    "variables": row.variables,
                }),
                row.stated,
            )
            .await,
        );
        let mut together: Vec<i64> = excluded.iter().chain(included.iter()).copied().collect();
        together.sort_unstable();
        let every: Vec<i64> = SEEDED.iter().map(|(id, _, _, _)| *id).collect();
        assert_eq!(
            together, every,
            "case {case:?}: the negation and the conditions themselves partition the table, \
             got {excluded:?} beside {included:?}"
        );
    }

    // A `not` naming no condition at all states nothing about any row, so the selection is
    // the whole table rather than a refusal.
    let case = "a negation of nothing at all";
    let every: Vec<i64> = SEEDED.iter().map(|(id, _, _, _)| *id).collect();
    let answered = ids(
        case,
        &answer(
            case,
            &api,
            &json!({"query": "query { excludingNothing }"}),
            "excludingNothing",
        )
        .await,
    );
    assert_eq!(
        answered, every,
        "case {case:?}: expected every row, got {answered:?}"
    );
}

#[tokio::test]
async fn a_where_operator_the_module_does_not_publish_is_refused_and_runs_nothing() {
    let router = emulator();
    let cluster = given_cluster(&router, "probes-operators").await;
    given_table(&router, &cluster).await;
    let role = given_role(&router, "appsync-probes-operators", Some(&allowing(&cluster.arn)))
        .await;
    let api = create_api(&router, "operators", &cluster, &role, mysql_resolvers()).await;

    // (case, the field, the request that drives it, the operator the condition reached for)
    let rows: &[(&str, &str, Value, &str)] = &[
        (
            "a selection by an operator the module publishes none of",
            "named",
            json!({"query": "query { named(prefix: \"pio\") }"}),
            "startsWith",
        ),
        (
            "an update whose condition names an operator it publishes none of",
            "renameMatching",
            json!({
                "query": "mutation { renameMatching(name: \"pio\", to: \"renamed\") }"
            }),
            "like",
        ),
        (
            "an update whose condition misspells one the module does publish",
            "renameMisspelled",
            json!({
                "query": "mutation { renameMisspelled(name: \"pioneer\", to: \"renamed\") }"
            }),
            "equals",
        ),
        (
            "a negation holding a condition that names such an operator",
            "renameNegated",
            json!({
                "query": "mutation { renameNegated(name: \"pioneer\", to: \"renamed\") }"
            }),
            "startsWith",
        ),
    ];
    for (case, field, document, operator) in rows {
        let answered = post(case, &api, document).await;
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: expected the statement to be refused, got {answered}"
        );
        let message = errors[0]["message"].as_str().unwrap_or_default();
        // The refusal is a fault of the resolver's own CODE: it is of that class, it words
        // what to correct — the column the condition is about and the operator it named —
        // and it states WHERE in the code the refused call sits.
        assert_eq!(
            errors[0]["errorType"].as_str(),
            Some(CODE_FAULT_ERROR_TYPE),
            "case {case:?}: expected a fault of the resolver's own code, got {answered}"
        );
        let (at, sentence) = located(case, message);
        let expected = format!("Unsupported condition name.{operator}.");
        assert_eq!(
            sentence, expected,
            "case {case:?}: expected {expected:?}, got {answered}"
        );
        // The position is the CALL the refusal was raised in, read out of the code the case
        // submitted rather than written out here.
        let code = code_of(field);
        let expected = position_of(&code, MY_SQL_RENDERER_CALL);
        assert_eq!(
            at, expected,
            "case {case:?}: expected the position {expected:?} of the refused call, got \
             {message:?} for {code}"
        );
        assert_eq!(
            answered["data"][*field],
            Value::Null,
            "case {case:?}: a field whose statement was refused carries no value, got \
             {answered}"
        );
        // Nothing ran, so every row still holds the name it was created with — read back
        // through the service that owns the database.
        for (id, name, _, _) in SEEDED {
            let held = held(&router, &cluster, *id).await;
            assert_eq!(
                held.as_deref(),
                Some(*name),
                "case {case:?}: expected the row {id} to be unchanged, got {held:?}"
            );
        }
    }
}

#[tokio::test]
async fn each_text_search_asks_what_its_own_operator_asks() {
    let router = emulator();
    let cluster = given_cluster(&router, "probes-searches").await;
    given_table(&router, &cluster).await;
    let role = given_role(&router, "appsync-probes-searches", Some(&allowing(&cluster.arn)))
        .await;
    let api = create_api(&router, "searches", &cluster, &role, mysql_resolvers()).await;

    // (case, the field the operator is stated in, the value it compares against, the ids)
    let rows: &[(&str, &str, &str, Vec<i64>)] = &[
        (
            "a text match on a letter several names carry",
            "matching",
            "o",
            vec![1, 2, 4, 5],
        ),
        (
            "a text match on a whole name",
            "matching",
            "juno",
            vec![4],
        ),
        (
            "a text match nothing carries",
            "matching",
            "zz",
            vec![],
        ),
        (
            // The negated pattern match compares the value as the condition states it, so a
            // letter several names CARRY is matched by no name as a whole.
            "the negated pattern match on a letter several names carry",
            "notMatching",
            "o",
            vec![1, 2, 3, 4, 5],
        ),
        (
            "the negated pattern match on a whole name",
            "notMatching",
            "juno",
            vec![1, 2, 3, 5],
        ),
        (
            "a prefix no name begins with, though one carries it",
            "starting",
            "oneer",
            vec![],
        ),
        (
            "a prefix one name begins with",
            "starting",
            "ca",
            vec![3],
        ),
        (
            "a prefix every name begins with",
            "starting",
            "",
            vec![1, 2, 3, 4, 5],
        ),
    ];
    for (case, field, value, expected) in rows {
        let variables = json!({"value": value});
        let answered = ids(
            case,
            &answer(
                case,
                &api,
                &json!({
                    "query": operation("query", field, &variables),
                    "variables": variables,
                }),
                field,
            )
            .await,
        );
        assert_eq!(
            &answered, expected,
            "case {case:?}: expected the rows {expected:?}, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn a_write_reports_the_rows_it_changed_through_the_columns_it_names() {
    let router = emulator();
    let cluster = given_postgres_cluster(&router, "probes-reporting").await;
    given_table(&router, &cluster).await;
    let role = given_role(&router, "appsync-probes-reporting", Some(&allowing(&cluster.arn)))
        .await;
    let api = create_api(&router, "reporting", &cluster, &role, postgres_resolvers()).await;

    // An insert reporting EVERY column of the row it wrote — where the column holding
    // nothing is absent, as it is in any row.
    let case = "an insert reporting every column of the row it wrote";
    let inserted = answer(
        case,
        &api,
        &json!({
            "query": "mutation Add($id: Int!, $name: String!, $mag: Int!) \
                      { addReporting(id: $id, name: $name, mag: $mag) }",
            "variables": {"id": 11, "name": "horizons", "mag": 6},
        }),
        "addReporting",
    )
    .await;
    assert_eq!(
        inserted,
        json!([{"id": 11, "name": "horizons", "mag": 6}]),
        "case {case:?}: expected the row the insert wrote, got {inserted}"
    );
    assert_eq!(
        held(&router, &cluster, 11).await.as_deref(),
        Some("horizons"),
        "case {case:?}: expected the database itself to hold the inserted row"
    );

    // An update reporting the two columns it names, of the row it changed.
    let case = "an update reporting the columns it names";
    let renamed = answer(
        case,
        &api,
        &json!({
            "query": "mutation Rename($id: Int!, $to: String!) \
                      { renameReporting(id: $id, to: $to) }",
            "variables": {"id": 1, "to": "pioneer-ii"},
        }),
        "renameReporting",
    )
    .await;
    assert_eq!(
        renamed,
        json!([{"id": 1, "name": "pioneer-ii"}]),
        "case {case:?}: expected the row the update changed, got {renamed}"
    );
    assert_eq!(
        held(&router, &cluster, 1).await.as_deref(),
        Some("pioneer-ii"),
        "case {case:?}: expected the database itself to hold the changed row"
    );

    // A delete reporting the row it removed, which the database no longer holds.
    let case = "a delete reporting the row it removed";
    let removed = answer(
        case,
        &api,
        &json!({
            "query": "mutation Remove($id: Int!) { removeReporting(id: $id) }",
            "variables": {"id": 11},
        }),
        "removeReporting",
    )
    .await;
    assert_eq!(
        removed,
        json!([{"id": 11, "name": "horizons"}]),
        "case {case:?}: expected the row the delete removed, got {removed}"
    );
    assert_eq!(
        held(&router, &cluster, 11).await,
        None,
        "case {case:?}: expected the database to hold the removed row no longer"
    );

    // And a write whose condition matches no row reports no row at all.
    let case = "an update reporting the rows of a condition nothing matches";
    let nothing = answer(
        case,
        &api,
        &json!({
            "query": "mutation Rename($id: Int!, $to: String!) \
                      { renameReporting(id: $id, to: $to) }",
            "variables": {"id": 99, "to": "nobody"},
        }),
        "renameReporting",
    )
    .await;
    assert_eq!(
        nothing,
        json!([]),
        "case {case:?}: expected no row at all, got {nothing}"
    );
}

#[tokio::test]
async fn a_row_reports_every_column_that_holds_a_value_and_no_other() {
    let router = emulator();
    let cluster = given_cluster(&router, "probes-columns").await;
    given_table(&router, &cluster).await;
    let role = given_role(&router, "appsync-probes-columns", Some(&allowing(&cluster.arn))).await;
    let api = create_api(&router, "columns", &cluster, &role, mysql_resolvers()).await;

    let case = "a selection naming no column at all";
    let reported = answer(case, &api, &json!({"query": "query { everything }"}), "everything")
        .await;
    let rows = reported.as_array().cloned().unwrap_or_default();
    let expected: Vec<Value> = SEEDED
        .iter()
        .map(|(id, name, mag, note)| {
            let mut row = json!({"id": id, "name": name, "mag": mag});
            // The column that holds nothing is ABSENT from the row; one holding the empty
            // text holds a value, so it is reported.
            if let Some(note) = note {
                row["note"] = json!(note);
            }
            row
        })
        .collect();
    assert_eq!(
        rows.len(),
        expected.len(),
        "case {case:?}: expected {} rows, got {reported}",
        expected.len()
    );
    for (at, expected) in expected.iter().enumerate() {
        assert_eq!(
            &rows[at], expected,
            "case {case:?}: expected the row {expected}, got {}",
            rows[at]
        );
        let held = rows[at].as_object().cloned().unwrap_or_default();
        assert_eq!(
            held.contains_key("note"),
            expected.get("note").is_some(),
            "case {case:?}: a column holding nothing names no member of the row, got {}",
            rows[at]
        );
    }
}

#[tokio::test]
async fn a_refusal_the_endpoint_answered_is_reported_as_the_answer_that_carried_it() {
    let router = emulator();
    let cluster = given_cluster(&router, "probes-refused").await;
    given_table(&router, &cluster).await;
    let role = given_role(&router, "appsync-probes-refused", Some(&allowing(&cluster.arn))).await;
    let api = create_api(&router, "refused", &cluster, &role, mysql_resolvers()).await;

    // The insert the database SERVES, read back through the statement that reports it: the
    // row the field answers is the row the database now holds.
    let case = "an insert of a row the table does not hold";
    let added = answer(
        case,
        &api,
        &json!({
            "query": "mutation Add($id: Int!, $name: String!, $mag: Int!) \
                      { add(id: $id, name: $name, mag: $mag) }",
            "variables": {"id": 11, "name": "horizons", "mag": 6},
        }),
        "add",
    )
    .await;
    assert_eq!(
        added,
        json!([{"id": 11, "name": "horizons", "mag": 6}]),
        "case {case:?}: expected the row the database now holds, got {added}"
    );
    assert_eq!(
        held(&router, &cluster, 11).await.as_deref(),
        Some("horizons"),
        "case {case:?}: expected the database itself to hold the inserted row"
    );

    // (case, the request, what the database's own sentence names)
    let rows: &[(&str, Value, &str)] = &[
        (
            "an insert of a key the table already holds",
            json!({
                "query": "mutation Add($id: Int!, $name: String!, $mag: Int!) \
                          { add(id: $id, name: $name, mag: $mag) }",
                "variables": {"id": 1, "name": "again", "mag": 1},
            }),
            "1",
        ),
        (
            "an insert of another key the table already holds",
            json!({
                "query": "mutation Add($id: Int!, $name: String!, $mag: Int!) \
                          { add(id: $id, name: $name, mag: $mag) }",
                "variables": {"id": 11, "name": "once more", "mag": 2},
            }),
            "11",
        ),
    ];
    for (case, document, named) in rows {
        let answered = post(case, &api, document).await;
        let errors = answered["errors"].as_array().cloned().unwrap_or_default();
        assert_eq!(
            errors.len(),
            1,
            "case {case:?}: expected the statement to be refused, got {answered}"
        );
        assert_eq!(
            errors[0]["errorType"].as_str(),
            Some(DATABASE_REFUSAL_ERROR_TYPE),
            "case {case:?}: expected the status line the endpoint answered, got {answered}"
        );
        let message = errors[0]["message"].as_str().unwrap_or_default().to_string();
        let body = message
            .strip_prefix(ANSWERED_MESSAGE_PREFIX)
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the message to carry the \
                     {ANSWERED_MESSAGE_PREFIX:?} tag, got {message:?}"
                )
            });
        let answered_body: Value = serde_json::from_str(body).unwrap_or_else(|error| {
            panic!("case {case:?}: expected the answered body behind the tag, got {error}")
        });
        let sentence = answered_body["message"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            sentence.contains(named),
            "case {case:?}: expected the database's own sentence to name {named:?}, got \
             {sentence:?}"
        );
        assert_eq!(
            answered_body.as_object().map(|body| body.len()),
            Some(1),
            "case {case:?}: the answered body states its sentence and nothing else, got \
             {answered_body}"
        );
    }

    // And the rows the refused inserts would have written are not written: every row still
    // holds the name it was created with.
    for (id, name, _, _) in SEEDED {
        let held = held(&router, &cluster, *id).await;
        assert_eq!(
            held.as_deref(),
            Some(*name),
            "expected the row {id} to be unchanged by a refused insert, got {held:?}"
        );
    }
}

/// Create one Aurora PostgreSQL cluster through the RDS control plane's own `CreateDBCluster`,
/// with its HTTP endpoint on and RDS managing the master user password — so the secret is
/// RDS's own — and answer the ARNs a data source names it by.
///
/// The sibling helper creates the cluster of the OTHER engine
/// ([`crate::graphql_api_relational_database_data_source::given_cluster`]); this suite drives
/// both, because which SQL a statement is rendered in is the engine the addressed cluster
/// runs.
async fn given_postgres_cluster(router: &MultiServiceRouter, identifier: &str) -> Cluster {
    let callback = smithy_server_runtime::EmbeddedEmulator::from_router(router.clone());
    let config = aws_sdk_rds::Config::builder()
        .behavior_version(aws_sdk_rds::config::BehaviorVersion::latest())
        .region(aws_sdk_rds::config::Region::new(REGION.to_string()))
        .endpoint_url(format!("https://rds.{REGION}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        .retry_config(aws_sdk_rds::config::retry::RetryConfig::disabled())
        .timeout_config(aws_sdk_rds::config::timeout::TimeoutConfig::disabled())
        .identity_cache(aws_sdk_rds::config::IdentityCache::no_cache())
        .stalled_stream_protection(aws_sdk_rds::config::StalledStreamProtectionConfig::disabled())
        .build();
    let created = aws_sdk_rds::Client::from_conf(config.clone())
        .create_db_cluster()
        .db_cluster_identifier(identifier)
        .engine(POSTGRES_ENGINE)
        .master_username(POSTGRES_MASTER_USER)
        .manage_master_user_password(true)
        .database_name(DATABASE)
        .enable_http_endpoint(true)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!(
                "CreateDBCluster for {identifier} must be served: {}",
                aws_smithy_types::error::display::DisplayErrorContext(&error)
            )
        });
    // A Data API call is RUN by a DB instance of the cluster, so the cluster is given the
    // writer AWS needs before any statement is sent: `db.serverless` is the class an
    // Aurora Serverless v2 member is created with (`CreateDBInstance$DBInstanceClass`).
    aws_sdk_rds::Client::from_conf(config)
        .create_db_instance()
        .db_instance_identifier(format!("{identifier}-writer"))
        .db_cluster_identifier(identifier)
        .engine(POSTGRES_ENGINE)
        .db_instance_class("db.serverless")
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!(
                "CreateDBInstance for {identifier} must be served: {}",
                aws_smithy_types::error::display::DisplayErrorContext(&error)
            )
        });
    let cluster = created
        .db_cluster()
        .unwrap_or_else(|| panic!("CreateDBCluster for {identifier} reports its cluster"));
    Cluster {
        arn: cluster
            .db_cluster_arn()
            .unwrap_or_else(|| panic!("a created cluster carries its ARN"))
            .to_string(),
        secret_arn: cluster
            .master_user_secret()
            .and_then(aws_sdk_rds::types::MasterUserSecret::secret_arn)
            .unwrap_or_else(|| panic!("a managed-password cluster reports its secret"))
            .to_string(),
    }
}

/// Create [`TABLE`] with the rows of [`SEEDED`] in `cluster`'s database, through the Data API
/// that owns it.
async fn given_table(router: &MultiServiceRouter, cluster: &Cluster) {    execute(
        router,
        cluster,
        &format!(
            "CREATE TABLE {TABLE} (id INT NOT NULL PRIMARY KEY, name VARCHAR(64) NOT NULL, \
             mag INT NOT NULL, note VARCHAR(64))"
        ),
    )
    .await;
    for (id, name, mag, note) in SEEDED {
        let note = match note {
            Some(note) => format!("'{note}'"),
            None => "NULL".to_string(),
        };
        execute(
            router,
            cluster,
            &format!(
                "INSERT INTO {TABLE} (id, name, mag, note) VALUES ({id}, '{name}', {mag}, \
                 {note})"
            ),
        )
        .await;
    }
}

/// The name the database itself holds for the row `id`, read through the service that owns the
/// database, and `None` for a row it does not hold.
async fn held(router: &MultiServiceRouter, cluster: &Cluster, id: i64) -> Option<String> {
    let answered = execute(
        router,
        cluster,
        &format!("SELECT name FROM {TABLE} WHERE id = {id}"),
    )
    .await;
    answered["records"][0][0]["stringValue"]
        .as_str()
        .map(str::to_string)
}

/// The code one field's resolver of [`mysql_resolvers`] was created with, which a diagnostic
/// of a refused call states a position in.
fn code_of(field: &str) -> String {
    mysql_resolvers()
        .into_iter()
        .find(|(_, resolver)| resolver["fieldName"].as_str() == Some(field))
        .and_then(|(_, resolver)| resolver["code"].as_str().map(str::to_string))
        .unwrap_or_else(|| panic!("this suite attaches a resolver to {field}"))
}

/// The position a LOCATED diagnostic states and the sentence behind it: a diagnostic of the
/// resolver's code reads `code.js:<line>:<column>: <sentence>`, each position counted from
/// one.
fn located(case: &str, message: &str) -> ((usize, usize), String) {
    let stated = message.strip_prefix("code.js:").unwrap_or_else(|| {
        panic!("case {case:?}: expected a diagnostic of the code, got {message:?}")
    });
    let mut parts = stated.splitn(3, ':');
    let read = |part: Option<&str>| {
        part.and_then(|part| part.trim().parse::<usize>().ok())
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a position in the code, got {message:?}")
            })
    };
    let line = read(parts.next());
    let column = read(parts.next());
    let sentence = parts
        .next()
        .map(|sentence| sentence.trim().to_string())
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a sentence behind the position, got {message:?}")
        });
    ((line, column), sentence)
}

/// Where the call `called` sits in `code`: the line and the column, each counted from one, as
/// a diagnostic of that code states a position.
fn position_of(code: &str, called: &str) -> (usize, usize) {
    let at = code
        .find(called)
        .unwrap_or_else(|| panic!("the code calls {called}: {code}"));
    let before = &code[..at];
    let opened = before.rfind('\n').map_or(0, |found| found + 1);
    (before.matches('\n').count() + 1, at - opened + 1)
}

/// The GraphQL document one field of this suite is driven by: the operation declares one
/// variable per value the case states, typed by that value's own JSON type, and passes each
/// to the field under its own name.
fn operation(kind: &str, field: &str, variables: &Value) -> String {
    let stated = variables.as_object().cloned().unwrap_or_default();
    if stated.is_empty() {
        return format!("{kind} {{ {field} }}");
    }
    let declared: Vec<String> = stated
        .iter()
        .map(|(name, value)| {
            let named = match value {
                Value::Number(_) => "Int!",
                _ => "String!",
            };
            format!("${name}: {named}")
        })
        .collect();
    let passed: Vec<String> = stated
        .keys()
        .map(|name| format!("{name}: ${name}"))
        .collect();
    format!(
        "{kind} Driven({}) {{ {field}({}) }}",
        declared.join(", "),
        passed.join(", ")
    )
}

/// The value `field` resolved to, as the rows its statement reported: every field of this
/// suite answers the JSON text of them, which is what a client reads the row map out of.
async fn answer(case: &str, api: &Api, document: &Value, field: &str) -> Value {
    let answered = post(case, api, document).await;
    assert_eq!(
        answered["errors"].as_array(),
        None,
        "case {case:?}: a statement the database runs reports no error, got {answered}"
    );
    let reported = answered["data"][field]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected the rows of {field}, got {answered}"))
        .to_string();
    serde_json::from_str(&reported).unwrap_or_else(|error| {
        panic!("case {case:?}: expected the rows of {field} as JSON, got {error}")
    })
}

/// The ids of the rows `reported` holds, in the order it reported them.
fn ids(case: &str, reported: &Value) -> Vec<i64> {
    reported
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a list of rows, got {reported}"))
        .iter()
        .map(|row| {
            row["id"]
                .as_i64()
                .unwrap_or_else(|| panic!("case {case:?}: expected a row with an id, got {row}"))
        })
        .collect()
}

/// The response half every resolver of this suite shares: it re-raises what went wrong with
/// the call, so a failure reaches the caller, and otherwise answers the rows of the statement
/// at `at` — which the field's own `AWSJSON` type carries as the JSON text of them.
fn responds_with_rows(at: usize) -> String {
    format!(
        "export function response(ctx) {{\n\
         if (ctx.error) {{ util.error(ctx.error.message, ctx.error.type); }}\n\
         return toJsonObject(ctx.result)[{at}];\n\
         }}\n"
    )
}

/// Every resolver this suite attaches to the API on its Aurora MySQL cluster: the type it
/// belongs to and the create call for it.
fn mysql_resolvers() -> Vec<(&'static str, Value)> {
    let selection = |condition: &str| selecting(MY_SQL_RENDERER, condition);
    let rename = |condition: &str| renaming(MY_SQL_RENDERER, condition);
    vec![
        // The same two conditions, negated together as a LIST and stated as they are.
        coded(
            "Query",
            "excludingBoth",
            selection("{not: [{name: {eq: ctx.args.name}}, {mag: {ge: ctx.args.mag}}]}"),
            0,
        ),
        coded(
            "Query",
            "includingBoth",
            selection("{and: [{name: {eq: ctx.args.name}}, {mag: {ge: ctx.args.mag}}]}"),
            0,
        ),
        // One condition, stated as a list of it.
        coded(
            "Query",
            "excludingOne",
            selection("{not: [{name: {eq: ctx.args.name}}]}"),
            0,
        ),
        coded(
            "Query",
            "includingOne",
            selection("{name: {eq: ctx.args.name}}"),
            0,
        ),
        // A GROUP of conditions, which the negation names as one condition of its own.
        coded(
            "Query",
            "excludingEither",
            selection("{not: {or: [{name: {eq: ctx.args.name}}, {mag: {ge: ctx.args.mag}}]}}"),
            0,
        ),
        coded(
            "Query",
            "includingEither",
            selection("{or: [{name: {eq: ctx.args.name}}, {mag: {ge: ctx.args.mag}}]}"),
            0,
        ),
        coded("Query", "excludingNothing", selection("{not: []}"), 0),
        // A selection naming no columns at all, which reports every column of each row.
        coded(
            "Query",
            "everything",
            format!(
                "export function request(ctx) {{\n\
                 return {MY_SQL_RENDERER}(select({{\n\
                 table: '{TABLE}',\n\
                 orderBy: [{{column: 'id', dir: 'ASC'}}],\n\
                 }}));\n\
                 }}\n"
            ),
            0,
        ),
        // The three text searches, each asking what its own operator asks.
        coded(
            "Query",
            "matching",
            selection("{name: {contains: ctx.args.value}}"),
            0,
        ),
        coded(
            "Query",
            "notMatching",
            selection("{name: {notContains: ctx.args.value}}"),
            0,
        ),
        coded(
            "Query",
            "starting",
            selection("{name: {beginsWith: ctx.args.value}}"),
            0,
        ),
        // The conditions that name an operator the module publishes none of.
        coded(
            "Query",
            "named",
            selection("{name: {startsWith: ctx.args.prefix}}"),
            0,
        ),
        coded(
            "Mutation",
            "renameMatching",
            rename("{name: {like: ctx.args.name}}"),
            1,
        ),
        coded(
            "Mutation",
            "renameMisspelled",
            rename("{name: {equals: ctx.args.name}}"),
            1,
        ),
        coded(
            "Mutation",
            "renameNegated",
            rename("{not: [{name: {startsWith: ctx.args.name}}]}"),
            1,
        ),
        // The insert whose key the table may already hold, with the read that reports it.
        coded(
            "Mutation",
            "add",
            format!(
                "export function request(ctx) {{\n\
                 return {MY_SQL_RENDERER}(\n\
                 insert({{table: '{TABLE}', values: {{id: ctx.args.id, name: ctx.args.name, \
                 mag: ctx.args.mag}}}}),\n\
                 select({{table: '{TABLE}', columns: ['id', 'name', 'mag'], \
                 where: {{id: {{eq: ctx.args.id}}}}}})\n\
                 );\n\
                 }}\n"
            ),
            1,
        ),
    ]
}

/// Every resolver this suite attaches to the API on its Aurora PostgreSQL cluster: the writes
/// that name the columns they REPORT, which is the clause that dialect's SQL carries.
fn postgres_resolvers() -> Vec<(&'static str, Value)> {
    vec![
        coded(
            "Mutation",
            "addReporting",
            format!(
                "export function request(ctx) {{\n\
                 return {POSTGRES_RENDERER}(insert({{\n\
                 table: '{TABLE}',\n\
                 values: {{id: ctx.args.id, name: ctx.args.name, mag: ctx.args.mag}},\n\
                 returning: '*',\n\
                 }}));\n\
                 }}\n"
            ),
            0,
        ),
        coded(
            "Mutation",
            "renameReporting",
            format!(
                "export function request(ctx) {{\n\
                 return {POSTGRES_RENDERER}(update({{\n\
                 table: '{TABLE}',\n\
                 values: {{name: ctx.args.to}},\n\
                 where: {{id: {{eq: ctx.args.id}}}},\n\
                 returning: ['id', 'name'],\n\
                 }}));\n\
                 }}\n"
            ),
            0,
        ),
        coded(
            "Mutation",
            "removeReporting",
            format!(
                "export function request(ctx) {{\n\
                 return {POSTGRES_RENDERER}(remove({{\n\
                 table: '{TABLE}',\n\
                 where: {{id: {{eq: ctx.args.id}}}},\n\
                 returning: ['id', 'name'],\n\
                 }}));\n\
                 }}\n"
            ),
            0,
        ),
    ]
}

/// The two renderers a resolver turns its statements into a request with, one per dialect of
/// the engine the addressed cluster runs, and the CALL of the MySQL one, which is what a
/// refused statement of this suite is rendered by.
const MY_SQL_RENDERER: &str = "createMySQLStatement";
const POSTGRES_RENDERER: &str = "createPgStatement";
const MY_SQL_RENDERER_CALL: &str = "createMySQLStatement(";

/// One coded resolver of this suite: the request half `request`, the response half every
/// resolver shares, and the statement of the request whose rows the field answers.
fn coded(
    type_name: &'static str,
    field: &str,
    request: String,
    at: usize,
) -> (&'static str, Value) {
    (
        type_name,
        json!({
            "fieldName": field,
            "kind": "UNIT",
            "dataSourceName": DATA_SOURCE,
            "code": format!("{IMPORTS}{request}{}", responds_with_rows(at)),
            "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        }),
    )
}

/// A request half selecting every column of the rows `condition` holds over, in id order,
/// rendered by `renderer`.
fn selecting(renderer: &str, condition: &str) -> String {
    format!(
        "export function request(ctx) {{\n\
         return {renderer}(select({{\n\
         table: '{TABLE}',\n\
         where: {condition},\n\
         orderBy: [{{column: 'id', dir: 'ASC'}}],\n\
         }}));\n\
         }}\n"
    )
}

/// A request half renaming the rows `condition` holds over and reading them back, rendered by
/// `renderer`.
fn renaming(renderer: &str, condition: &str) -> String {
    format!(
        "export function request(ctx) {{\n\
         return {renderer}(\n\
         update({{table: '{TABLE}', values: {{name: ctx.args.to}}, where: {condition}}}),\n\
         select({{table: '{TABLE}', columns: ['id', 'name'], where: {condition}}})\n\
         );\n\
         }}\n"
    )
}

/// One created GraphQL API of this suite: the address its `GRAPHQL` endpoint is served on and
/// a live API key to present to it.
struct Api {
    graphql: String,
    api_key: String,
}

/// Create one GraphQL API with an API key, [`SCHEMA`], a `RELATIONAL_DATABASE` data source on
/// `cluster` under `role_arn`, and every resolver of `resolvers`.
async fn create_api(
    router: &MultiServiceRouter,
    name: &str,
    cluster: &Cluster,
    role_arn: &str,
    resolvers: Vec<(&'static str, Value)>,
) -> Api {
    let (status, created) = appsync(
        router,
        "POST",
        "/v1/apis",
        Some(json!({
            "name": format!("probes-{name}"),
            "authenticationType": "API_KEY",
        })),
    )
    .await;
    assert_eq!(status, 200, "CreateGraphqlApi must answer 200, got {created}");
    let api = &created["graphqlApi"];
    let api_id = api["apiId"].as_str().unwrap_or_default().to_string();
    let published = api["uris"]["GRAPHQL"]
        .as_str()
        .unwrap_or_else(|| panic!("a created API publishes its GRAPHQL endpoint, got {created}"))
        .to_string();
    let (status, key) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/apikeys"),
        Some(json!({"description": "the suite's key"})),
    )
    .await;
    assert_eq!(status, 200, "CreateApiKey must answer 200, got {key}");
    install_schema(router, &api_id, SCHEMA).await;
    let (status, data_source) = appsync(
        router,
        "POST",
        &format!("/v1/apis/{api_id}/datasources"),
        Some(json!({
            "name": DATA_SOURCE,
            "type": "RELATIONAL_DATABASE",
            "serviceRoleArn": role_arn,
            "relationalDatabaseConfig": {
                "relationalDatabaseSourceType": "RDS_HTTP_ENDPOINT",
                "rdsHttpEndpointConfig": {
                    "awsRegion": REGION,
                    "dbClusterIdentifier": cluster.arn,
                    "databaseName": DATABASE,
                    "awsSecretStoreArn": cluster.secret_arn,
                },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateDataSource must answer 200, got {data_source}"
    );
    for (type_name, resolver) in resolvers {
        let (status, created) = appsync(
            router,
            "POST",
            &format!("/v1/apis/{api_id}/types/{type_name}/resolvers"),
            Some(resolver.clone()),
        )
        .await;
        assert_eq!(status, 200, "CreateResolver must answer 200, got {created}");
    }
    Api {
        graphql: authority_of(&published),
        api_key: key["apiKey"]["id"].as_str().unwrap_or_default().to_string(),
    }
}

/// POST one GraphQL request to the address the API published, as a client does, and answer the
/// document it was served.
async fn post(case: &str, api: &Api, document: &Value) -> Value {
    let (status, _, answered) = try_post_answer(
        case,
        &api.graphql,
        GRAPHQL_PATH,
        "POST",
        document,
        &[("x-api-key", api.api_key.as_str())],
    )
    .await
    .unwrap_or_else(|| {
        panic!(
            "case {case:?}: the published GraphQL endpoint {:?} must answer this request",
            api.graphql
        )
    });
    assert_eq!(
        status, 200,
        "case {case:?}: a GraphQL request is answered 200, got {status} and {answered}"
    );
    answered
}
