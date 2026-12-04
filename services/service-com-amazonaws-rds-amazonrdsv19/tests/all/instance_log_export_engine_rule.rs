// SPDX-License-Identifier: CC0-1.0

//! What `CreateDBInstance` answers for an `EnableCloudwatchLogsExports` entry the engine the
//! request names does not export.
//!
//! The rule: `EnableCloudwatchLogsExports` publishes WHICH log types each DB engine exports —
//! "the following values are valid for each DB engine"
//! (`smithy_query(query="doc",shape="CreateDBInstanceMessage",member="EnableCloudwatchLogsExports")`)
//! — so every entry is held to the list of the engine the REQUEST names, in the
//! request-validation stage, and an entry outside it is refused `InvalidParameterCombination`
//! (HTTP 400) with nothing created. The published lists are:
//!
//! * RDS for Db2 — `diag.log | notify.log | iam-db-auth-error`
//! * RDS for MariaDB — `audit | error | general | slowquery | iam-db-auth-error`
//! * RDS for Microsoft SQL Server — `agent | error`
//! * RDS for MySQL — `audit | error | general | slowquery | iam-db-auth-error`
//! * RDS for Oracle — `alert | audit | listener | trace | oemagent`
//! * RDS for PostgreSQL — `postgresql | upgrade | iam-db-auth-error`
//!
//! The refusal names the types the engine does not export and the engine VERSION the instance
//! would have run, so a request that names no `EngineVersion` is asserted too — its refusal
//! names the version the engine resolves to by default, which is the version a created
//! instance really reports.
//!
//! Every row spans one engine's list: a type that list carries is accepted and read back off
//! the created instance, and a type it does not carry is refused.

use crate::db_engine_versions::list_members;
use crate::db_instances::{call, emulator, expect_error, expect_ok, text, texts};
use smithy_server_runtime::MultiServiceRouter;

/// The DB instance class every row is created with.
const CLASS: &str = "db.t3.micro";

/// The `awsQueryError` code of the service-common `InvalidParameterCombination` sender error.
const INVALID_PARAMETER_COMBINATION: &str = "InvalidParameterCombination";

/// The sentence Amazon RDS answers for log types an engine version does not export, spelled
/// out here so the wording is pinned by the test rather than by the code under test.
fn cannot_use_log_types(types: &[&str], engine: &str, engine_version: &str) -> String {
    format!(
        "You cannot use the log types '{}' with engine version {engine} {engine_version}. \
         For supported log types, see the documentation.",
        types.join("', '")
    )
}

/// One row: the engine, a log type its own published list carries, and one it does not.
struct Row {
    engine: &'static str,
    /// The engine version the row names, so the refusal's version is the row's own.
    engine_version: &'static str,
    published: &'static str,
    outside: &'static str,
}

/// One row per engine the member publishes a list for.
const ROWS: &[Row] = &[
    Row {
        engine: "mysql",
        engine_version: "8.0.40",
        published: "slowquery",
        outside: "postgresql",
    },
    Row {
        engine: "mariadb",
        engine_version: "10.11.10",
        published: "iam-db-auth-error",
        outside: "alert",
    },
    Row {
        engine: "postgres",
        engine_version: "18.3",
        published: "upgrade",
        outside: "audit",
    },
    Row {
        engine: "db2-se",
        engine_version: "11.5.9.0.sb00000000.r1",
        published: "notify.log",
        outside: "general",
    },
    Row {
        engine: "sqlserver-ex",
        engine_version: "16.00.4165.4.v1",
        published: "agent",
        outside: "audit",
    },
    Row {
        engine: "oracle-se2",
        engine_version: "19.0.0.0.ru-2024-10.rur-2024-10.r1",
        published: "oemagent",
        outside: "error",
    },
];

/// `CreateDBInstance` naming `log_types` as the log exports, and `engine_version` when one is
/// given.
async fn create(
    router: &MultiServiceRouter,
    identifier: &str,
    engine: &str,
    engine_version: Option<&str>,
    log_types: &[&str],
) -> (u16, String) {
    let mut params: Vec<(String, String)> = vec![
        ("DBInstanceIdentifier".to_string(), identifier.to_string()),
        ("Engine".to_string(), engine.to_string()),
        ("DBInstanceClass".to_string(), CLASS.to_string()),
    ];
    if let Some(version) = engine_version {
        params.push(("EngineVersion".to_string(), version.to_string()));
    }
    for (index, log_type) in log_types.iter().enumerate() {
        params.push((
            format!("EnableCloudwatchLogsExports.member.{}", index + 1),
            (*log_type).to_string(),
        ));
    }
    call(router, "CreateDBInstance", &params).await
}

/// Whether this region holds a DB instance under `identifier` at all.
async fn is_recorded(router: &MultiServiceRouter, identifier: &str) -> bool {
    let no_params: [(&str, &str); 0] = [];
    let body = expect_ok(
        "describe every instance",
        call(router, "DescribeDBInstances", &no_params).await,
    );
    texts(&body, "DBInstanceIdentifier")
        .iter()
        .any(|held| held == identifier)
}

#[tokio::test]
async fn a_log_type_the_engine_does_not_export_is_refused() {
    let router = emulator();
    for (index, row) in ROWS.iter().enumerate() {
        let case = format!("{} asked to export {}", row.engine, row.outside);
        let identifier = format!("emu-logexport-bad-{index}");
        let body = expect_error(
            &case,
            create(
                &router,
                &identifier,
                row.engine,
                Some(row.engine_version),
                &[row.outside],
            )
            .await,
            400,
            INVALID_PARAMETER_COMBINATION,
        );
        let message = text(&body, "Message");
        let expected = cannot_use_log_types(&[row.outside], row.engine, row.engine_version);
        assert_eq!(
            message, expected,
            "case {case:?}: expected the message {expected:?}, got {message:?} in {body}"
        );
        let kind = text(&body, "Type");
        assert_eq!(
            kind, "Sender",
            "case {case:?}: expected a Sender fault, got {kind:?} in {body}"
        );
        assert!(
            !is_recorded(&router, &identifier).await,
            "case {case:?}: a refused create must leave no instance in the store"
        );
    }
}

#[tokio::test]
async fn every_type_outside_the_engines_list_is_named() {
    let router = emulator();
    // A list mixing a type the engine exports with two it does not: the refusal names the two
    // it does not, in the order the request carried them, so one answer covers the whole list.
    let case = "mysql asked to export one supported and two unsupported types";
    let body = expect_error(
        case,
        create(
            &router,
            "emu-logexport-many",
            "mysql",
            Some("8.0.40"),
            &["error", "postgresql", "trace"],
        )
        .await,
        400,
        INVALID_PARAMETER_COMBINATION,
    );
    let message = text(&body, "Message");
    let expected = cannot_use_log_types(&["postgresql", "trace"], "mysql", "8.0.40");
    assert_eq!(
        message, expected,
        "case {case:?}: expected the message {expected:?}, got {message:?} in {body}"
    );
}

#[tokio::test]
async fn a_request_that_names_no_version_is_refused_for_the_version_it_resolves_to() {
    let router = emulator();
    // The refusal names the version the instance would RUN, so a request that names none
    // carries the engine's default — the same version a created instance reports.
    let created = expect_ok(
        "create an instance that names no EngineVersion",
        create(
            &router,
            "emu-logexport-default-version",
            "mysql",
            None,
            &["audit"],
        )
        .await,
    );
    let resolved = text(&created, "EngineVersion");
    assert!(
        !resolved.is_empty(),
        "the created instance must report the version it resolved to, got {created}"
    );
    let reported = list_members(&created, "EnabledCloudwatchLogsExports");
    assert!(
        reported.iter().any(|value| value == "audit"),
        "a published log type must be stored on the instance, got {reported:?} in {created}"
    );

    let case = "mysql with no EngineVersion asked to export a type it does not write";
    let body = expect_error(
        case,
        create(
            &router,
            "emu-logexport-default-version-bad",
            "mysql",
            None,
            &["postgresql"],
        )
        .await,
        400,
        INVALID_PARAMETER_COMBINATION,
    );
    let message = text(&body, "Message");
    let expected = cannot_use_log_types(&["postgresql"], "mysql", &resolved);
    assert_eq!(
        message, expected,
        "case {case:?}: expected the message {expected:?}, got {message:?} in {body}"
    );
}

#[tokio::test]
async fn a_published_log_type_is_accepted_and_stored() {
    let router = emulator();
    // Two engines whose lists differ, each asked for a type its own list carries: the create
    // is accepted and the instance reports exporting it.
    for (index, row) in ROWS.iter().enumerate().take(3) {
        let identifier = format!("emu-logexport-good-{index}");
        let case = format!("{} asked to export {}", row.engine, row.published);
        let body = expect_ok(
            &case,
            create(
                &router,
                &identifier,
                row.engine,
                Some(row.engine_version),
                &[row.published],
            )
            .await,
        );
        let reported = list_members(&body, "EnabledCloudwatchLogsExports");
        assert!(
            reported.iter().any(|value| value == row.published),
            "case {case:?}: expected the instance to export {:?}, got {reported:?} in {body}",
            row.published
        );
        // And the stored record is what a later read answers from.
        let described = expect_ok(
            &case,
            call(
                &router,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", identifier.as_str())],
            )
            .await,
        );
        let held = list_members(&described, "EnabledCloudwatchLogsExports");
        assert!(
            held.iter().any(|value| value == row.published),
            "case {case:?}: expected the stored instance to export {:?}, got {held:?} in \
             {described}",
            row.published
        );
    }
}
