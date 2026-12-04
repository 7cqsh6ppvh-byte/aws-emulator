// SPDX-License-Identifier: CC0-1.0

//! The log types a DB INSTANCE may be asked to export to CloudWatch Logs, per DB engine.
//!
//! `CreateDBInstanceMessage$EnableCloudwatchLogsExports` is "the list of log types to enable
//! for exporting to CloudWatch Logs", and the member publishes WHICH types each engine
//! exports — "the following values are valid for each DB engine"
//! (`smithy_query(query="doc",shape="CreateDBInstanceMessage",member="EnableCloudwatchLogsExports")`):
//!
//! * RDS for Db2 — `diag.log | notify.log | iam-db-auth-error`
//! * RDS for MariaDB — `audit | error | general | slowquery | iam-db-auth-error`
//! * RDS for Microsoft SQL Server — `agent | error`
//! * RDS for MySQL — `audit | error | general | slowquery | iam-db-auth-error`
//! * RDS for Oracle — `alert | audit | listener | trace | oemagent`
//! * RDS for PostgreSQL — `postgresql | upgrade | iam-db-auth-error`
//!
//! A log type outside the list of the engine the request names is a log that engine does not
//! write, so there is nothing to export: the caller answers it with `InvalidParameterValue`
//! and creates nothing.
//!
//! The engines the member publishes no list for are held to nothing here — "this setting
//! doesn't apply to the following DB instances: Amazon Aurora (CloudWatch Logs exports are
//! managed by the DB cluster), RDS Custom", and the graph and document control planes this
//! front door also serves publish the member in their own models. Refusing a type no
//! published list carries would refuse types AWS accepts, exactly as
//! [`super::check_master_username`] says of the same kind of clause.
//!
//! This is the list the REQUEST is held to, which is not the same publication as the
//! `ExportableLogTypes` an engine VERSION reports
//! (`crate::ops::describe_db_engine_versions`): that one is a property of the version and
//! carries no `iam-db-auth-error`, while this one is what the member accepts.

/// The log types RDS for Db2 exports.
const DB2_LOG_EXPORTS: &[&str] = &["diag.log", "notify.log", "iam-db-auth-error"];

/// The log types RDS for MariaDB and RDS for MySQL export — one list, because the member
/// publishes the same values for both.
const MYSQL_LOG_EXPORTS: &[&str] = &[
    "audit",
    "error",
    "general",
    "slowquery",
    "iam-db-auth-error",
];

/// The log types RDS for Microsoft SQL Server exports.
const SQLSERVER_LOG_EXPORTS: &[&str] = &["agent", "error"];

/// The log types RDS for Oracle exports.
const ORACLE_LOG_EXPORTS: &[&str] = &["alert", "audit", "listener", "trace", "oemagent"];

/// The log types RDS for PostgreSQL exports.
const POSTGRES_LOG_EXPORTS: &[&str] = &["postgresql", "upgrade", "iam-db-auth-error"];

/// The log types `EnableCloudwatchLogsExports` publishes for `engine`, or `None` for an
/// engine the member publishes no list for.
#[must_use]
pub fn instance_exportable_log_types(engine: &str) -> Option<&'static [&'static str]> {
    let engine = engine.to_ascii_lowercase();
    match engine.as_str() {
        "mysql" | "mariadb" => Some(MYSQL_LOG_EXPORTS),
        "postgres" => Some(POSTGRES_LOG_EXPORTS),
        _ if engine.starts_with("db2-") => Some(DB2_LOG_EXPORTS),
        // The RDS Custom for SQL Server engines are the `custom-sqlserver-*` ones, which the
        // member excludes along with the rest of RDS Custom, so only the RDS for SQL Server
        // engines carry this list.
        _ if engine.starts_with("sqlserver") => Some(SQLSERVER_LOG_EXPORTS),
        _ if engine.starts_with("oracle") => Some(ORACLE_LOG_EXPORTS),
        _ => None,
    }
}

/// Refuse an `EnableCloudwatchLogsExports` entry the engine the request names does not
/// export.
///
/// `engine_version` is the version the DB instance would run, which the refusal names beside
/// the engine; `None` for a request whose version this service could not resolve, where the
/// sentence names the engine alone.
///
/// Returns the sentence to refuse the request with; the CALLER answers it with
/// `InvalidParameterCombination` — the log types and the engine version cannot hold together,
/// which is the Query API common error for exactly that, and the code recorded for this
/// refusal. Every entry outside the engine's published list is named, in the order the
/// request carried them, so one answer tells the caller about the whole list rather than only
/// its first defect.
pub fn check_instance_log_exports(
    engine: &str,
    engine_version: Option<&str>,
    requested: &[String],
) -> Result<(), String> {
    let Some(published) = instance_exportable_log_types(engine) else {
        return Ok(());
    };
    let unsupported: Vec<&str> = requested
        .iter()
        .filter(|value| !published.contains(&value.as_str()))
        .map(String::as_str)
        .collect();
    if unsupported.is_empty() {
        return Ok(());
    }
    Err(unsupported_log_types_message(
        engine,
        engine_version,
        &unsupported,
    ))
}

/// How Amazon RDS refuses a request that asks an engine to export a log it does not write.
///
/// Recorded behavior: the sentence's fixed text is `You cannot use the log types '`,
/// `' with engine version `, and `. For supported log types, see the documentation.` Its
/// variable parts are the log types the request carried that the engine does not export and
/// the engine version the DB instance would run — the engine and the version together, as the
/// service names a version.
#[must_use]
pub fn unsupported_log_types_message(
    engine: &str,
    engine_version: Option<&str>,
    unsupported: &[&str],
) -> String {
    let named = match engine_version {
        Some(version) => format!("{engine} {version}"),
        None => engine.to_string(),
    };
    format!(
        "You cannot use the log types '{}' with engine version {named}. For supported log \
         types, see the documentation.",
        unsupported.join("', '")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each engine's own published list is what its request is held to: a type the list
    /// carries is accepted and one it does not is refused, naming that type and the engine.
    #[test]
    fn a_log_type_is_held_to_the_list_its_engine_publishes() {
        let rows: [(&str, &str, &str); 6] = [
            ("mysql", "slowquery", "postgresql"),
            ("mariadb", "iam-db-auth-error", "alert"),
            ("postgres", "upgrade", "audit"),
            ("db2-se", "notify.log", "general"),
            ("sqlserver-ex", "agent", "audit"),
            ("oracle-se2", "oemagent", "error"),
        ];
        for (engine, published, outside) in rows {
            assert_eq!(
                check_instance_log_exports(engine, Some("1.2.3"), &[published.to_string()]),
                Ok(()),
                "case {engine}/{published}: a published log type must be accepted"
            );
            assert_eq!(
                check_instance_log_exports(engine, Some("1.2.3"), &[outside.to_string()]),
                Err(unsupported_log_types_message(
                    engine,
                    Some("1.2.3"),
                    &[outside]
                )),
                "case {engine}/{outside}: a log type the engine does not export must be \
                 refused"
            );
        }
    }

    /// Every entry outside the engine's list is named, in the order the request carried them.
    #[test]
    fn every_unsupported_entry_is_named() {
        let requested = [
            "error".to_string(),
            "postgresql".to_string(),
            "trace".to_string(),
        ];
        assert_eq!(
            check_instance_log_exports("mysql", Some("8.4.4"), &requested),
            Err(unsupported_log_types_message(
                "mysql",
                Some("8.4.4"),
                &["postgresql", "trace"]
            )),
            "both entries outside the engine's list must be named"
        );
    }

    /// An engine the member publishes no list for is held to nothing here.
    #[test]
    fn an_engine_with_no_published_list_is_held_to_nothing() {
        for engine in ["aurora-mysql", "aurora-postgresql", "custom-oracle-ee", "docdb"] {
            assert_eq!(
                check_instance_log_exports(engine, Some("1.2.3"), &["anything".to_string()]),
                Ok(()),
                "case {engine}: an engine with no published list establishes no refusal"
            );
        }
    }
}
