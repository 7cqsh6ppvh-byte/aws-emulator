// SPDX-License-Identifier: CC0-1.0

//! The constraints `DBName` publishes, read from the ENGINE the request names.
//!
//! `CreateDBInstanceMessage$DBName` states that "the meaning of this parameter differs
//! according to the database engine you use" and then publishes one constraint list per
//! engine
//! (`smithy_query(query="doc",shape="CreateDBInstanceMessage",member="DBName")`):
//!
//! * Amazon Aurora MySQL, RDS for Db2, RDS for MariaDB and RDS for MySQL — the name of the
//!   initial DATABASE: "Must contain 1 to 64 letters or numbers", "Must begin with a letter.
//!   Subsequent characters can be letters, underscores, or digits (0-9)";
//! * Amazon Aurora PostgreSQL and RDS for PostgreSQL — the same rule with a bound of 63;
//! * RDS for Oracle — the Oracle System ID of the created instance: "Can't be longer than 8
//!   characters", and "you can't specify the string `null`, or any other reserved word";
//! * Amazon RDS Custom for Oracle — the same System ID held to "Must contain 1 to 8
//!   alphanumeric characters" and "Must contain a letter";
//! * RDS for SQL Server and Amazon RDS Custom for SQL Server — "Not applicable. Must be
//!   null."
//!
//! A value outside the list that applies is a value the member does not accept, so the
//! caller answers it with `InvalidParameterValue` and creates nothing. The engines this
//! member publishes no line for (the graph and document control planes this front door also
//! serves, whose own models document no `DBName`) are held to nothing here: refusing a name
//! no published list carries would refuse names AWS accepts, exactly as
//! [`super::check_master_username`] says of the same clause.

/// How Amazon RDS refuses a `DBName` outside the character class the member publishes for the
/// engine, or one not led by a letter.
///
/// Recorded behavior: the sentence is fixed — it names neither the member's bound nor the
/// value the request carried — and it is the answer for every way the published CHARACTER
/// rule can be broken. A name that breaks the published LENGTH bound instead is refused with
/// the sentence that states that bound ([`db_name_too_long_message`]), which is why the two
/// halves of the rule are checked in that order.
pub const INVALID_DB_NAME_MESSAGE: &str =
    "DBName must begin with a letter and contain only alphanumeric characters.";

/// How Amazon RDS refuses a `DBName` longer than the bound the engine's own line publishes.
///
/// Recorded behavior: the sentence states the bound and nothing else — not the member's other
/// constraints and not the name the request carried — so its one variable part is that bound,
/// read from the engine the request names ([`MAX_DB_NAME_LEN`],
/// [`MAX_POSTGRES_DB_NAME_LEN`], [`MAX_ORACLE_SYSTEM_ID_LEN`]).
#[must_use]
pub fn db_name_too_long_message(max_len: usize) -> String {
    format!("DBName must be less than {max_len} characters long.")
}

/// The longest initial database name the MySQL-family and Db2 lines publish: "Must contain 1
/// to 64 letters or numbers".
pub const MAX_DB_NAME_LEN: usize = 64;

/// The longest initial database name the PostgreSQL lines publish: "It must contain 1 to 63
/// alphanumeric characters".
pub const MAX_POSTGRES_DB_NAME_LEN: usize = 63;

/// The longest Oracle System ID the Oracle lines publish: "Can't be longer than 8
/// characters".
pub const MAX_ORACLE_SYSTEM_ID_LEN: usize = 8;

/// The System IDs the Oracle line names as reserved: "You can't specify the string `null`,
/// or any other reserved word, for `DBName`".
///
/// Only the word the member itself names is enforced, for the reason this module's docs give.
const RESERVED_DB_NAMES: [&str; 1] = ["null"];

/// What `DBName` names on one engine, and the rule the value it carries is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DbNameRule {
    /// The initial DATABASE's name, within the length bound that engine's line publishes.
    Database(usize),
    /// The Oracle System ID of a created DB instance: a length bound and the reserved words.
    OracleSystemId,
    /// The Oracle System ID of an RDS Custom for Oracle DB instance: "Must contain 1 to 8
    /// alphanumeric characters", "Must contain a letter".
    CustomOracleSystemId,
    /// "Not applicable. Must be null."
    NotApplicable,
}

/// The rule `engine`'s own line publishes for `DBName`, or `None` for an engine the member
/// publishes no line for.
fn db_name_rule(engine: &str) -> Option<DbNameRule> {
    let engine = engine.to_ascii_lowercase();
    match engine.as_str() {
        // Both SQL Server lines — RDS for SQL Server and RDS Custom for SQL Server — publish
        // the same one: the parameter does not apply to that engine at all.
        _ if engine.starts_with("sqlserver") || engine.starts_with("custom-sqlserver") => {
            Some(DbNameRule::NotApplicable)
        }
        _ if engine.starts_with("custom-oracle") => Some(DbNameRule::CustomOracleSystemId),
        _ if engine.starts_with("oracle") => Some(DbNameRule::OracleSystemId),
        // The Aurora PostgreSQL line and the RDS for PostgreSQL line publish the same rule:
        // `aurora-postgresql` matches on "postgres" here.
        _ if engine.contains("postgres") => Some(DbNameRule::Database(MAX_POSTGRES_DB_NAME_LEN)),
        _ if engine == "mysql" || engine == "aurora-mysql" || engine == "mariadb" => {
            Some(DbNameRule::Database(MAX_DB_NAME_LEN))
        }
        _ if engine.starts_with("db2-") => Some(DbNameRule::Database(MAX_DB_NAME_LEN)),
        _ => None,
    }
}

/// Refuse a `DBName` outside the constraints its member publishes for `engine`.
///
/// Returns the sentence to refuse the request with; the CALLER answers it with
/// `InvalidParameterValue`, the Query API common error a value outside the constraints its own
/// member publishes is reported as, and creates nothing.
pub fn check_db_name(engine: &str, value: &str) -> Result<(), String> {
    let Some(rule) = db_name_rule(engine) else {
        return Ok(());
    };
    match rule {
        DbNameRule::Database(max_len) => {
            check_length(value, max_len)?;
            if !value
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                return Err(INVALID_DB_NAME_MESSAGE.to_string());
            }
            Ok(())
        }
        DbNameRule::OracleSystemId => {
            check_length(value, MAX_ORACLE_SYSTEM_ID_LEN)?;
            check_is_not_reserved(value)
        }
        DbNameRule::CustomOracleSystemId => {
            check_length(value, MAX_ORACLE_SYSTEM_ID_LEN)?;
            if !value.chars().all(|c| c.is_ascii_alphanumeric())
                || !value.chars().any(|c| c.is_ascii_alphabetic())
            {
                return Err(INVALID_DB_NAME_MESSAGE.to_string());
            }
            check_is_not_reserved(value)
        }
        DbNameRule::NotApplicable => Err(format!("DBName must be null for engine: {engine}")),
    }
}

/// Hold `value` to the LENGTH half of its engine's line, which every one of them states as a
/// bound on the whole name: a name past the bound carries the sentence that states it, and an
/// empty name — no name at all, where every line publishes a lower bound of 1 — carries the
/// character sentence, the one a name that does not begin with a letter is refused with.
fn check_length(value: &str, max_len: usize) -> Result<(), String> {
    let length = value.chars().count();
    if length > max_len {
        return Err(db_name_too_long_message(max_len));
    }
    if length == 0 {
        return Err(INVALID_DB_NAME_MESSAGE.to_string());
    }
    Ok(())
}

/// Refuse a `DBName` that names one of the words the member states as reserved
/// ([`RESERVED_DB_NAMES`]), in the sentence this crate words a reserved name with.
fn check_is_not_reserved(value: &str) -> Result<(), String> {
    if RESERVED_DB_NAMES
        .iter()
        .any(|reserved| reserved.eq_ignore_ascii_case(value))
    {
        return Err(format!(
            "DBName {value} cannot be used as it is a reserved word used by the engine"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rule over the engines whose line publishes an initial DATABASE name: the character
    /// class, the leading letter and both published bounds.
    #[test]
    fn an_initial_database_name_is_held_to_its_engines_published_rule() {
        for engine in ["mysql", "mariadb", "db2-se", "aurora-mysql"] {
            for accepted in ["appdb", "a", "App_db9", &"a".repeat(MAX_DB_NAME_LEN)] {
                assert_eq!(
                    check_db_name(engine, accepted),
                    Ok(()),
                    "case {engine}/{accepted:?}: expected the name to be accepted"
                );
            }
            for refused in ["9db", "_db", "ap-pdb", ""] {
                assert_eq!(
                    check_db_name(engine, refused),
                    Err(INVALID_DB_NAME_MESSAGE.to_string()),
                    "case {engine}/{refused:?}: expected the character refusal"
                );
            }
            assert_eq!(
                check_db_name(engine, &"a".repeat(MAX_DB_NAME_LEN + 1)),
                Err(db_name_too_long_message(MAX_DB_NAME_LEN)),
                "case {engine}: expected one past the published bound to be refused"
            );
        }
        for engine in ["postgres", "aurora-postgresql"] {
            assert_eq!(
                check_db_name(engine, &"a".repeat(MAX_POSTGRES_DB_NAME_LEN)),
                Ok(()),
                "case {engine}: expected the published bound to be accepted"
            );
            assert_eq!(
                check_db_name(engine, &"a".repeat(MAX_POSTGRES_DB_NAME_LEN + 1)),
                Err(db_name_too_long_message(MAX_POSTGRES_DB_NAME_LEN)),
                "case {engine}: expected one past the published bound to be refused"
            );
        }
    }

    /// The Oracle lines: a System ID bounded at 8 characters, and the one word the member
    /// states as reserved.
    #[test]
    fn an_oracle_system_id_is_held_to_its_published_bound() {
        assert_eq!(
            check_db_name("oracle-se2", "ORCL"),
            Ok(()),
            "the documented default System ID must be accepted"
        );
        assert_eq!(
            check_db_name("oracle-ee", "ORCLTOOLONG"),
            Err(db_name_too_long_message(MAX_ORACLE_SYSTEM_ID_LEN)),
            "a System ID past the published bound must be refused"
        );
        let reserved = check_db_name("oracle-ee", "null");
        assert!(
            reserved.is_err(),
            "the reserved System ID must be refused, got {reserved:?}"
        );
        assert_eq!(
            check_db_name("custom-oracle-ee", "ORCL"),
            Ok(()),
            "an RDS Custom for Oracle System ID of alphanumerics must be accepted"
        );
        assert_eq!(
            check_db_name("custom-oracle-ee", "orcl_1"),
            Err(INVALID_DB_NAME_MESSAGE.to_string()),
            "an RDS Custom for Oracle System ID outside the alphanumerics must be refused"
        );
    }

    /// The SQL Server lines, whose published rule is that the parameter does not apply.
    #[test]
    fn a_sql_server_db_name_is_refused_as_not_applicable() {
        for engine in ["sqlserver-ex", "sqlserver-ee", "custom-sqlserver-se"] {
            let refused = check_db_name(engine, "appdb");
            assert_eq!(
                refused,
                Err(format!("DBName must be null for engine: {engine}")),
                "case {engine}: expected the not-applicable refusal, got {refused:?}"
            );
        }
    }

    /// An engine the member publishes no `DBName` line for is held to nothing here.
    #[test]
    fn an_engine_with_no_published_line_is_held_to_nothing() {
        for engine in ["docdb", "neptune"] {
            assert_eq!(
                check_db_name(engine, "any-name-at-all"),
                Ok(()),
                "case {engine}: an engine with no published line establishes no refusal"
            );
        }
    }
}
