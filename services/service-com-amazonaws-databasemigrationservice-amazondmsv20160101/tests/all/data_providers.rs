// SPDX-License-Identifier: CC0-1.0

//! `CreateDataProvider`, and `DescribeDataProviders` — the reader a created data provider is
//! read back through.
//!
//! The rules under test:
//!
//! 1. A create persists ONE data provider built from the request and answers with it: the
//!    minted `data-provider` ARN that "uniquely identifies the data provider", the instant
//!    it was created, the engine the request named, the settings it supplied, and every
//!    other member only where the request carried one — the `DataProvider` shape publishes
//!    a default for none of them.
//! 2. Every later reading reports that same record: a describe answers exactly what the
//!    create answered, narrowed by the one filter name the `Filters` member doc publishes
//!    ("data-provider-identifier – The data provider name or ARN"), which therefore selects
//!    on either handle, and paged by `MaxRecords` and `Marker`.
//! 3. A request DMS cannot accept persists nothing: an `Engine` outside the catalog its
//!    member doc publishes, a name outside the identifier grammar, and a name another
//!    provider already holds are each refused, and the providers the account holds are
//!    unchanged afterwards. A create past the store's own ceiling is refused with the quota
//!    the operation models.
//!
//! The rows span what the rules generalise over: every engine the `Engine` doc publishes,
//! each paired with the settings union member that locates that engine's data store; which
//! optional members a request carries (none of them, one at a time, all at once); whether
//! the provider is virtual; and how many providers the account holds (fewer and more than
//! one page).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::{
    DATA_PROVIDER_ENGINES, MAX_DATA_PROVIDERS, MAX_RECORDS_MAX, MAX_RECORDS_MIN,
};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};

/// Every member the model declares on the `DataProvider` shape.
///
/// The catalog's source is the shape itself:
/// `smithy_query(query="shape",shape="DataProvider",model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`.
/// It declares no status member and no tag list, so a provider reports neither.
const PROVIDER_MEMBERS: &[&str] = &[
    "DataProviderName",
    "DataProviderArn",
    "DataProviderCreationTime",
    "Description",
    "Engine",
    "Virtual",
    "Settings",
];

/// The members every provider reports, whatever else the request carried: its handle, the
/// instant it was created, and the two members the create requires.
const ALWAYS_REPORTED: &[&str] = &[
    "DataProviderArn",
    "DataProviderCreationTime",
    "Engine",
    "Settings",
];

/// The error code the framework answers a request that breaks a rule the model does not
/// express with.
const VALIDATION: &str = "ValidationException";

/// The error code DMS answers a parameter whose value it does not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The member names of the JSON object `value`, or an empty set when it is not one.
fn member_names(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}

/// The names in `catalog`, as a set to compare a reported object against.
fn declared(catalog: &[&str]) -> BTreeSet<String> {
    catalog.iter().map(|name| (*name).to_string()).collect()
}

/// The providers a describe reported, in the order it reported them.
fn providers(response: &Value) -> Vec<Value> {
    response
        .pointer("/DataProviders")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// How many providers the account holds, read through the describe.
async fn held(emulator: &Emulator, case: &str) -> usize {
    providers(
        &emulator
            .ok(case, "DescribeDataProviders", &json!({}))
            .await,
    )
    .len()
}

/// Create a provider, asserting a 200, and answer the provider the create reports.
async fn create(emulator: &Emulator, case: &str, body: &Value) -> Value {
    emulator
        .ok(case, "CreateDataProvider", body)
        .await
        .pointer("/DataProvider")
        .cloned()
        .unwrap_or(Value::Null)
}

/// The settings union member that locates `engine`'s data store, and a location written in
/// it.
///
/// The union's members are the ones the model declares on `DataProviderSettings`
/// (`smithy_query(query="shape",shape="DataProviderSettings",…)`), and the engines are the
/// ones `CreateDataProvider$Engine` publishes: "aurora, aurora-postgresql, db2, db2-zos,
/// docdb, mariadb, mongodb, mysql, oracle, postgres, redshift, sqlserver, and sybase. A
/// value of aurora represents Amazon Aurora MySQL-Compatible Edition."
fn settings_for(engine: &str) -> Value {
    let host = format!("{engine}.data.example.com");
    match engine {
        "aurora" | "mysql" => json!({
            "MySqlSettings": {
                "ServerName": host,
                "Port": 3306,
                "SslMode": "require",
            },
        }),
        "aurora-postgresql" | "postgres" => json!({
            "PostgreSqlSettings": {
                "ServerName": host,
                "Port": 5432,
                "DatabaseName": "sales",
                "SslMode": "verify-full",
            },
        }),
        "db2" => json!({
            "IbmDb2LuwSettings": {
                "ServerName": host,
                "Port": 50000,
                "DatabaseName": "ledger",
                "SslMode": "none",
                "EncryptionAlgorithm": 3,
                "SecurityMechanism": 4,
            },
        }),
        "db2-zos" => json!({
            "IbmDb2zOsSettings": {
                "ServerName": host,
                "Port": 446,
                "DatabaseName": "ledger",
                "SslMode": "require",
            },
        }),
        "docdb" => json!({
            "DocDbSettings": {
                "ServerName": host,
                "Port": 27017,
                "DatabaseName": "catalog",
                "SslMode": "verify-ca",
            },
        }),
        "mariadb" => json!({
            "MariaDbSettings": {
                "ServerName": host,
                "Port": 3306,
                "SslMode": "none",
            },
        }),
        "mongodb" => json!({
            "MongoDbSettings": {
                "ServerName": host,
                "Port": 27017,
                "DatabaseName": "events",
                "SslMode": "none",
                "AuthType": "password",
                "AuthSource": "admin",
                "AuthMechanism": "scram_sha_1",
            },
        }),
        "oracle" => json!({
            "OracleSettings": {
                "ServerName": host,
                "Port": 1521,
                "DatabaseName": "ORCL",
                "SslMode": "none",
                "AsmServer": format!("asm.{host}"),
            },
        }),
        "redshift" => json!({
            "RedshiftSettings": {
                "ServerName": host,
                "Port": 5439,
                "DatabaseName": "warehouse",
            },
        }),
        "sqlserver" => json!({
            "MicrosoftSqlServerSettings": {
                "ServerName": host,
                "Port": 1433,
                "DatabaseName": "finance",
                "SslMode": "require",
            },
        }),
        "sybase" => json!({
            "SybaseAseSettings": {
                "ServerName": host,
                "Port": 5000,
                "DatabaseName": "legacy",
                "SslMode": "none",
                "EncryptPassword": true,
            },
        }),
        other => panic!("the suite needs a settings member for the engine {other:?}"),
    }
}

/// What a provider must report for an optional member: the value, or that the member is
/// absent.
type Expected = Option<String>;

/// One request the create rule is asserted over, with what the provider it answers must
/// report.
struct Row {
    /// What this row varies.
    case: String,
    /// The request body.
    body: Value,
    /// The name and description the provider must report.
    name: Expected,
    description: Expected,
    /// Whether the provider must report being virtual, or `None` when the request asked for
    /// nothing and the member therefore has no value to report.
    is_virtual: Option<bool>,
    /// The engine and the settings the provider must report.
    engine: String,
    settings: Value,
}

impl Row {
    /// A row naming `engine`, carrying that engine's settings, and expecting no optional
    /// member at all.
    fn new(case: impl Into<String>, engine: &str, extra: Value) -> Self {
        let settings = settings_for(engine);
        let mut body = json!({ "Engine": engine, "Settings": settings.clone() });
        if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
            for (member, value) in extra {
                body.insert(member.clone(), value.clone());
            }
        }
        Self {
            case: case.into(),
            name: body
                .get("DataProviderName")
                .and_then(Value::as_str)
                .map(str::to_string),
            description: body
                .get("Description")
                .and_then(Value::as_str)
                .map(str::to_string),
            is_virtual: body.get("Virtual").and_then(Value::as_bool),
            engine: engine.to_string(),
            settings,
            body,
        }
    }

    /// The members this row's provider must report: the always-reported ones plus every
    /// optional member the row expects a value for.
    fn members(&self) -> BTreeSet<String> {
        let mut expected = declared(ALWAYS_REPORTED);
        for (member, carried) in [
            ("DataProviderName", self.name.is_some()),
            ("Description", self.description.is_some()),
            ("Virtual", self.is_virtual.is_some()),
        ] {
            if carried {
                expected.insert(member.to_string());
            }
        }
        expected
    }
}

/// Every row: one per engine the `Engine` doc publishes, then the optional members a
/// request can carry, alone and all at once.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = DATA_PROVIDER_ENGINES
        .iter()
        .map(|engine| {
            Row::new(
                format!("the engine {engine} and its own settings member"),
                engine,
                json!({ "DataProviderName": format!("dp-{engine}") }),
            )
        })
        .collect();

    rows.push(Row::new(
        "no optional member at all, so the provider carries only the required two",
        "postgres",
        json!({}),
    ));
    rows.push(Row::new(
        "a second provider with no name, which no name can collide with",
        "mysql",
        json!({}),
    ));
    rows.push(Row::new(
        "the narrowest name the grammar allows: one letter",
        "oracle",
        json!({ "DataProviderName": "d" }),
    ));
    rows.push(Row::new(
        "a description",
        "redshift",
        json!({ "DataProviderName": "dp-described", "Description": "the warehouse" }),
    ));
    rows.push(Row::new(
        "a virtual provider",
        "sqlserver",
        json!({ "DataProviderName": "dp-virtual", "Virtual": true }),
    ));
    rows.push(Row::new(
        "a provider the request says is not virtual",
        "sybase",
        json!({ "DataProviderName": "dp-concrete", "Virtual": false }),
    ));
    rows.push(Row::new(
        "tags, which the DataProvider shape declares no member for",
        "mariadb",
        json!({
            "DataProviderName": "dp-tagged",
            "Tags": [{ "Key": "owner", "Value": "migration" }],
        }),
    ));
    rows.push(Row::new(
        "every optional member at once",
        "mongodb",
        json!({
            "DataProviderName": "dp-everything",
            "Description": "every optional member at once",
            "Virtual": true,
            "Tags": [{ "Key": "owner", "Value": "migration" }],
        }),
    ));
    rows
}

/// Assert that `provider` is what `row` asked for.
fn assert_row(row: &Row, provider: &Value) {
    let case = &row.case;
    assert_eq!(
        member_names(provider),
        row.members(),
        "case {case:?}: expected a provider to report the always-reported members plus the \
         ones the request carried, got {provider}"
    );
    for name in member_names(provider) {
        assert!(
            PROVIDER_MEMBERS.contains(&name.as_str()),
            "case {case:?}: expected only members the model declares on the DataProvider \
             shape, got {name:?} in {provider}"
        );
    }

    let arn = text(provider, "/DataProviderArn");
    let prefix = format!("arn:aws:dms:{REGION}:{ACCOUNT}:data-provider:");
    assert!(
        arn.starts_with(&prefix) && arn.len() > prefix.len(),
        "case {case:?}: expected a data-provider ARN under {prefix:?}, got {arn:?}"
    );
    assert!(
        provider
            .get("DataProviderCreationTime")
            .and_then(Value::as_f64)
            .is_some_and(|at| at > 0.0),
        "case {case:?}: expected the instant the provider was created, got {provider}"
    );

    let engine = text(provider, "/Engine");
    assert_eq!(
        engine, row.engine,
        "case {case:?}: expected the engine the request named, got {engine:?}"
    );
    assert_eq!(
        provider.get("Settings"),
        Some(&row.settings),
        "case {case:?}: expected the settings the request supplied, got {provider}"
    );

    for (member, expected) in [
        ("DataProviderName", &row.name),
        ("Description", &row.description),
    ] {
        if let Some(expected) = expected {
            let reported = text(provider, &format!("/{member}"));
            assert_eq!(
                &reported, expected,
                "case {case:?}: expected {member} {expected:?}, got {reported:?}"
            );
        }
    }
    if let Some(expected) = row.is_virtual {
        assert_eq!(
            provider.get("Virtual").and_then(Value::as_bool),
            Some(expected),
            "case {case:?}: expected Virtual {expected}, got {provider}"
        );
    }
}

#[tokio::test]
async fn a_created_data_provider_reports_the_record_and_reads_back_identically() {
    let emulator = Emulator::new();

    let mut created: Vec<Value> = Vec::new();
    let mut arns: BTreeSet<String> = BTreeSet::new();
    for row in rows() {
        let provider = create(&emulator, &row.case, &row.body).await;
        assert_row(&row, &provider);

        let arn = text(&provider, "/DataProviderArn");
        assert!(
            arns.insert(arn.clone()),
            "case {:?}: expected an ARN no other provider holds, got {arn:?} twice",
            row.case
        );

        // The ROUND TRIP, over both handles the one documented filter name resolves: "the
        // data provider name or ARN".
        let mut handles = vec![arn];
        handles.extend(row.name.clone());
        for handle in handles {
            let described = emulator
                .ok(
                    &row.case,
                    "DescribeDataProviders",
                    &json!({
                        "Filters": [{
                            "Name": "data-provider-identifier",
                            "Values": [handle],
                        }],
                    }),
                )
                .await;
            assert_eq!(
                providers(&described),
                vec![provider.clone()],
                "case {:?}: expected the filter {handle:?} to select the provider the create \
                 answered, got {described}",
                row.case
            );
        }

        created.push(provider);
    }

    // Every provider the account holds, in the order the describe reports them, each exactly
    // as its create answered.
    let described = emulator
        .ok("every provider", "DescribeDataProviders", &json!({}))
        .await;
    assert_eq!(
        providers(&described),
        created,
        "case \"every provider\": expected the describe to report every provider the account \
         holds as its create answered, got {described}"
    );
    assert!(
        described.get("Marker").is_none(),
        "case \"every provider\": expected no Marker when one page covers the account, got \
         {described}"
    );

    // The reading is stable: a second describe of an unchanged account answers identically.
    let again = emulator
        .ok("read twice", "DescribeDataProviders", &json!({}))
        .await;
    assert_eq!(
        again, described,
        "case \"read twice\": expected an unchanged account to read back identically, got \
         {again}"
    );
}

#[tokio::test]
async fn a_request_dms_cannot_accept_persists_no_data_provider() {
    let emulator = Emulator::new();

    let taken = create(
        &emulator,
        "the name another provider holds",
        &json!({
            "DataProviderName": "dp-taken",
            "Engine": "postgres",
            "Settings": settings_for("postgres"),
        }),
    )
    .await;
    let taken_arn = text(&taken, "/DataProviderArn");
    let before = held(&emulator, "before the refusals").await;

    // A request carrying a name, an engine and that engine's settings, with only the member
    // under test changed.
    let request = |name: &str, engine: &str| {
        json!({
            "DataProviderName": name,
            "Engine": engine,
            "Settings": settings_for("postgres"),
        })
    };

    // The grammar is the one this model publishes for the identifier a later operation names
    // a provider by: "Identifiers must begin with a letter and must contain only ASCII
    // letters, digits, and hyphens. They can't end with a hyphen, or contain two consecutive
    // hyphens" (`CreateMigrationProject$InstanceProfileIdentifier`).
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "a name with an underscore",
            request("dp_underscore", "postgres"),
            VALIDATION,
            "DataProviderName must contain only ASCII letters, digits and hyphens: \
             dp_underscore"
                .to_string(),
        ),
        (
            "a name beginning with a digit",
            request("1-provider", "postgres"),
            VALIDATION,
            "DataProviderName must begin with a letter: 1-provider".to_string(),
        ),
        (
            "a name ending with a hyphen",
            request("dp-trailing-", "postgres"),
            VALIDATION,
            "DataProviderName must not end with a hyphen: dp-trailing-".to_string(),
        ),
        (
            "a name with two consecutive hyphens",
            request("dp--double", "postgres"),
            VALIDATION,
            "DataProviderName must not contain two consecutive hyphens: dp--double".to_string(),
        ),
        (
            "an empty name",
            request("", "postgres"),
            VALIDATION,
            "DataProviderName must not be empty".to_string(),
        ),
        (
            "an engine outside the published catalog",
            request("dp-cassandra", "cassandra"),
            INVALID_PARAMETER_VALUE,
            "Invalid value cassandra for Engine".to_string(),
        ),
        (
            "a published engine in upper case",
            request("dp-upper", "POSTGRES"),
            INVALID_PARAMETER_VALUE,
            "Invalid value POSTGRES for Engine".to_string(),
        ),
        (
            // `s3` is an endpoint engine, not one a data provider can stand for.
            "an engine this service knows for another resource",
            request("dp-s3", "s3"),
            INVALID_PARAMETER_VALUE,
            "Invalid value s3 for Engine".to_string(),
        ),
        (
            "a name another provider of the account already holds",
            request("dp-taken", "postgres"),
            "ResourceAlreadyExistsFault",
            format!("data provider dp-taken already exists as {taken_arn}"),
        ),
    ];

    for (case, body, code, message) in rows {
        let (status, response) = emulator.call("CreateDataProvider", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, code.to_string(), message.clone()),
            "case {case:?}: expected the create to be refused with {code} {message:?}, got \
             {status} {response}"
        );
        // `ResourceAlreadyExistsFault` declares a second member beside the message, the ARN of
        // the resource that already exists, so the refusal carries the handle a caller needs to
        // reach the provider holding the name.
        if code == "ResourceAlreadyExistsFault" {
            assert_eq!(
                text(&response, "/resourceArn"),
                taken_arn,
                "case {case:?}: expected the fault to name the provider holding the name, got \
                 {response}"
            );
        }
    }

    let after = held(&emulator, "after the refusals").await;
    assert_eq!(
        after, before,
        "expected a refused create to persist nothing, so the account still holds {before} \
         provider(s), got {after}"
    );
}

#[tokio::test]
async fn the_account_holds_no_more_providers_than_the_store_ceiling() {
    let emulator = Emulator::new();

    // The emulator keeps every provider in memory for the life of the process and the create is
    // the only operation that adds one, so the store ceilings itself and reports reaching it as
    // the quota this operation models.
    for index in 0..MAX_DATA_PROVIDERS {
        create(
            &emulator,
            "filling the store to its ceiling",
            &json!({
                "DataProviderName": format!("dp-filled-{index:03}"),
                "Engine": "postgres",
                "Settings": settings_for("postgres"),
            }),
        )
        .await;
    }

    // One past the ceiling, with and without a name, so the refusal is the ceiling's and not
    // the duplicate-name rule's.
    for (case, body) in [
        (
            "one provider past the ceiling",
            json!({
                "DataProviderName": "dp-one-too-many",
                "Engine": "postgres",
                "Settings": settings_for("postgres"),
            }),
        ),
        (
            "one provider past the ceiling, with no name of its own",
            json!({ "Engine": "mysql", "Settings": settings_for("mysql") }),
        ),
    ] {
        let (status, response) = emulator.call("CreateDataProvider", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                "ResourceQuotaExceededFault".to_string(),
                format!(
                    "this emulator already holds the maximum of {MAX_DATA_PROVIDERS} data \
                     providers"
                )
            ),
            "case {case:?}: expected the create to be refused with the modelled quota fault, \
             got {status} {response}"
        );
    }

    let after = held(&emulator, "at the ceiling").await;
    assert_eq!(
        after, MAX_DATA_PROVIDERS,
        "expected the account to still hold exactly {MAX_DATA_PROVIDERS} providers, got {after}"
    );
}

#[tokio::test]
async fn filters_and_pages_narrow_a_describe_to_the_data_providers_the_caller_asked_for() {
    let emulator = Emulator::new();

    // Each published bound of `MaxRecords` ("Default: 100", "Constraints: Minimum 20,
    // maximum 100"), and one value past each.
    for (case, max_records, expected) in [
        ("no MaxRecords", None, 200),
        ("one below the minimum", Some(MAX_RECORDS_MIN - 1), 400),
        ("the published minimum", Some(MAX_RECORDS_MIN), 200),
        ("the published maximum", Some(MAX_RECORDS_MAX), 200),
        ("one above the maximum", Some(MAX_RECORDS_MAX + 1), 400),
        ("zero", Some(0), 400),
        ("negative", Some(-1), 400),
    ] {
        let body = match max_records {
            Some(max_records) => json!({ "MaxRecords": max_records }),
            None => json!({}),
        };
        let (status, response) = emulator.call("DescribeDataProviders", &body).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} {response}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&response),
                VALIDATION,
                "case {case:?}: expected a ValidationException, got {response}"
            );
        }
    }

    // A filter name the operation does not document selects nothing it can narrow by, so the
    // request is refused rather than answered with providers the caller excluded.
    for (case, name) in [
        ("a filter name from another describe", "instance-profile-identifier"),
        ("the documented name in upper case", "DATA-PROVIDER-IDENTIFIER"),
    ] {
        let (status, response) = emulator
            .call(
                "DescribeDataProviders",
                &json!({ "Filters": [{ "Name": name, "Values": ["dp-paged-000"] }] }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                INVALID_PARAMETER_VALUE.to_string(),
                format!("Unrecognized filter name: {name}")
            ),
            "case {case:?}: expected the describe to be refused, got {status} {response}"
        );
    }

    // More providers than a minimum-sized page holds, so the scan has to resume.
    let page = usize::try_from(MAX_RECORDS_MIN).expect("a positive page size");
    let total = page + 3;
    for index in 0..total {
        create(
            &emulator,
            "paged scan",
            &json!({
                "DataProviderName": format!("dp-paged-{index:03}"),
                "Engine": "postgres",
                "Settings": settings_for("postgres"),
            }),
        )
        .await;
    }

    let whole = emulator
        .ok(
            "one page for the whole scan",
            "DescribeDataProviders",
            &json!({ "MaxRecords": MAX_RECORDS_MAX }),
        )
        .await;
    let whole = providers(&whole);
    assert_eq!(
        whole.len(),
        total,
        "case \"one page for the whole scan\": expected every provider, got {}",
        whole.len()
    );

    let first = emulator
        .ok(
            "first page",
            "DescribeDataProviders",
            &json!({ "MaxRecords": MAX_RECORDS_MIN }),
        )
        .await;
    let first_page = providers(&first);
    assert_eq!(
        first_page.len(),
        page,
        "case \"first page\": expected {page} providers, got {first}"
    );
    let marker = first
        .get("Marker")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !marker.is_empty(),
        "case \"first page\": expected a Marker when providers remain, got {first}"
    );
    assert!(
        !marker.contains(':'),
        "case \"first page\": expected an opaque Marker, got {marker:?}"
    );

    let second = emulator
        .ok(
            "second page",
            "DescribeDataProviders",
            &json!({ "MaxRecords": MAX_RECORDS_MIN, "Marker": marker }),
        )
        .await;
    let second_page = providers(&second);
    assert_eq!(
        second_page.len(),
        total - page,
        "case \"second page\": expected the remaining {} providers, got {second}",
        total - page
    );
    assert!(
        second.get("Marker").is_none(),
        "case \"second page\": expected no Marker on the final page, got {second}"
    );

    let paged: Vec<Value> = first_page.into_iter().chain(second_page).collect();
    assert_eq!(
        paged, whole,
        "case \"paged scan\": expected the pages to cover every provider exactly once, in the \
         order the describe reports them"
    );

    // A filter that selects no provider is an EMPTY answer, not a refusal.
    let none = emulator
        .ok(
            "a value naming no provider",
            "DescribeDataProviders",
            &json!({
                "Filters": [{
                    "Name": "data-provider-identifier",
                    "Values": ["dp-nobody-holds"],
                }],
            }),
        )
        .await;
    assert_eq!(
        providers(&none),
        Vec::<Value>::new(),
        "case \"a value naming no provider\": expected an empty list, got {none}"
    );

    // One filter naming two providers selects both, in the describe's own order.
    let two = emulator
        .ok(
            "two values naming two providers",
            "DescribeDataProviders",
            &json!({
                "Filters": [{
                    "Name": "data-provider-identifier",
                    "Values": ["dp-paged-004", "dp-paged-001"],
                }],
            }),
        )
        .await;
    let names: Vec<String> = providers(&two)
        .iter()
        .map(|provider| text(provider, "/DataProviderName"))
        .collect();
    assert_eq!(
        names,
        vec!["dp-paged-001".to_string(), "dp-paged-004".to_string()],
        "case \"two values naming two providers\": expected both providers in creation order, \
         got {names:?}"
    );

    // A marker this emulator did not mint is refused rather than silently ignored.
    for (case, marker) in [
        ("not hex", "dp-paged-000"),
        ("hex that names nothing", "6e6f742d616e2d61726e"),
    ] {
        let (status, response) = emulator
            .call(
                "DescribeDataProviders",
                &json!({ "MaxRecords": MAX_RECORDS_MIN, "Marker": marker }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, VALIDATION),
            "case {case:?}: expected the marker to be refused, got {status} {response}"
        );
    }
}
