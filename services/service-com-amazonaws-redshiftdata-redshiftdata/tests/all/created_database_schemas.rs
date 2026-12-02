// SPDX-License-Identifier: CC0-1.0

//! The schemas a database of a data warehouse is CREATED with, driven
//! end-to-end over the wire.
//!
//! The RULE: every database of an Amazon Redshift data warehouse holds, from
//! the moment it exists, the schemas Redshift creates a database with — the
//! `public` schema a user's own tables go in ("PUBLIC schema … Every database
//! created in Amazon Redshift has a schema named PUBLIC") beside the two catalog
//! schemas a PostgreSQL-derived server creates every database with,
//! `information_schema` and `pg_catalog`. It holds them whether the warehouse's
//! own control plane PROVISIONED it or a `CREATE DATABASE` statement made it, so
//! `ListSchemas` lists them for either — in name order, across every page of the
//! listing — and a schema a statement then creates joins them.

use serde_json::{json, Value};

use super::emulator::{list, Warehouses};

/// The schemas every database is created with, in the name order a listing
/// reports them in (`state::schema_catalogue::STANDARD_SCHEMAS`).
const STANDARD_SCHEMAS: [&str; 3] = ["information_schema", "pg_catalog", "public"];

/// How long a submission waits for its statement, so the response already
/// reports the terminal status.
const WAIT_SECONDS: i32 = 30;

/// One row: a warehouse of one KIND, the database its own control plane
/// provisioned it with, and the database a statement creates on it.
struct Row {
    /// The case this row is reported under.
    label: &'static str,
    /// The warehouse's name, which is also the name of the Data API selector it
    /// is addressed by.
    warehouse: &'static str,
    /// Whether it is a serverless workgroup; a provisioned cluster otherwise,
    /// so the rows span both compute targets the Data API addresses.
    serverless: bool,
    /// The database the warehouse was created with.
    home: &'static str,
    /// The database a `CREATE DATABASE` statement makes on it.
    created: &'static str,
}

/// The compute-target selector `row` is addressed by.
fn target(row: &Row) -> Value {
    if row.serverless {
        json!({"WorkgroupName": row.warehouse, "DbUser": "awsuser"})
    } else {
        json!({"ClusterIdentifier": row.warehouse, "DbUser": "awsuser"})
    }
}

/// That selector, connected to `database`.
fn connect(row: &Row, database: &str) -> Value {
    let mut request = target(row);
    request["Database"] = json!(database);
    request
}

/// Run `sql` on `database` of the warehouse `row` names and require that it
/// finishes.
async fn run(warehouses: &Warehouses, row: &Row, database: &str, sql: &str) {
    let mut request = connect(row, database);
    request["Sql"] = json!(sql);
    request["WaitTimeSeconds"] = json!(WAIT_SECONDS);
    let submitted = warehouses.data_ok("ExecuteStatement", &request).await;
    assert_eq!(
        submitted["Status"], "FINISHED",
        "case {}: {sql} must finish, got {submitted}",
        row.label
    );
}

/// Every schema `ListSchemas` reports for `database`, read `page_size` at a time
/// and following every `NextToken` to the end of the listing.
async fn schemas_of(
    warehouses: &Warehouses,
    row: &Row,
    database: &str,
    page_size: i32,
) -> Vec<String> {
    let mut collected: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    let mut pages = 0_usize;
    loop {
        let mut request = connect(row, database);
        request["MaxResults"] = json!(page_size);
        if let Some(token) = &next_token {
            request["NextToken"] = json!(token);
        }
        let page = warehouses.data_ok("ListSchemas", &request).await;
        collected.extend(
            list(&page, "Schemas")
                .iter()
                .map(|schema| schema.as_str().unwrap_or_default().to_string()),
        );
        pages += 1;
        match page.get("NextToken").and_then(Value::as_str) {
            Some(token) => next_token = Some(token.to_string()),
            None => return collected,
        }
        assert!(
            pages < 20,
            "case {}: the listing of {database} must run out of pages, collected {collected:?}",
            row.label
        );
    }
}

/// A database a statement CREATES holds the schemas a database is created with,
/// exactly as the database the warehouse was provisioned with does — and a
/// schema a later statement creates in it joins them.
#[tokio::test]
async fn a_created_database_holds_the_schemas_a_database_is_created_with() {
    let warehouses = Warehouses::new();

    // The rows differ along the KIND of warehouse the database belongs to and
    // the names it and its warehouse carry.
    let rows: &[Row] = &[
        Row {
            label: "a provisioned cluster",
            warehouse: "ledger-cluster",
            serverless: false,
            home: "ledgerhome",
            created: "reporting_db",
        },
        Row {
            label: "a serverless workgroup",
            warehouse: "ledger-workgroup",
            serverless: true,
            home: "warehouse",
            created: "analytics_db",
        },
    ];

    for row in rows {
        let label = row.label;
        if row.serverless {
            warehouses
                .create_workgroup_with_database(row.warehouse, Some(row.home))
                .await;
        } else {
            warehouses
                .create_cluster_with_database(row.warehouse, Some(row.home))
                .await;
        }

        // The database the warehouse was provisioned with holds them, read one
        // page at a time so the listing is followed to its end.
        assert_eq!(
            schemas_of(&warehouses, row, row.home, 1).await,
            STANDARD_SCHEMAS.map(ToString::to_string).to_vec(),
            "case {label}: the database {} was created with must hold the schemas a database is \
             created with",
            row.home
        );

        // A database a statement creates is a database of the warehouse: it is
        // listed, and it holds the same schemas.
        run(
            &warehouses,
            row,
            row.home,
            &format!("create database {}", row.created),
        )
        .await;
        let databases: Vec<String> = list(
            &warehouses
                .data_ok("ListDatabases", &connect(row, row.home))
                .await,
            "Databases",
        )
        .iter()
        .map(|name| name.as_str().unwrap_or_default().to_string())
        .collect();
        assert!(
            databases.iter().any(|name| name == row.created),
            "case {label}: a created database is a database of the warehouse, got {databases:?}"
        );
        assert_eq!(
            schemas_of(&warehouses, row, row.created, 2).await,
            STANDARD_SCHEMAS.map(ToString::to_string).to_vec(),
            "case {label}: a newly created database must hold the schemas a database is created \
             with"
        );

        // The round trip: a schema a statement creates in that database joins
        // the ones it was created with, and nothing of it is lost.
        run(&warehouses, row, row.created, "create schema marketing").await;
        let mut expected = STANDARD_SCHEMAS.map(ToString::to_string).to_vec();
        expected.push("marketing".to_string());
        expected.sort();
        assert_eq!(
            schemas_of(&warehouses, row, row.created, 3).await,
            expected,
            "case {label}: a created schema joins the ones the database was created with"
        );

        // A pattern narrows that listing to the catalog schemas, which says the
        // names are really in the catalogue rather than appended to an answer.
        let mut narrowed = connect(row, row.created);
        narrowed["SchemaPattern"] = json!("%schema%");
        let matched = warehouses.data_ok("ListSchemas", &narrowed).await;
        assert_eq!(
            list(&matched, "Schemas")
                .iter()
                .map(|schema| schema.as_str().unwrap_or_default().to_string())
                .collect::<Vec<String>>(),
            vec!["information_schema".to_string()],
            "case {label}: the pattern admits the catalog schema it names, got {matched}"
        );
    }
}
