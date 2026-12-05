// SPDX-License-Identifier: CC0-1.0

//! Whether the session running a statement MAY read or write the relations it names, and the
//! refusal a session that may not is answered with.
//!
//! Both engines hold privileges per object and per verb, and both refuse a statement whose
//! table the session holds no privilege on — in their own words, which is what a client
//! branches on:
//!
//! * MySQL answers `ER_TABLEACCESS_DENIED_ERROR` (1142, `42000`), `<VERB> command denied to
//!   user '<user>'@'<host>' for table '<table>'` (Reference Manual, "Server Error Message
//!   Reference"), with the privileges granted to the account read from the grant tables
//!   ([`super::mysql_accounts`]);
//! * PostgreSQL answers SQLSTATE `42501` (`insufficient_privilege`), `permission denied for
//!   table <table>`, with the privileges read from the object's own access control list
//!   ([`super::pg_grants`]).
//!
//! The MASTER user of an Amazon RDS resource holds every privilege on the databases it owns —
//! "the user account you create … is the owner of the database" — so its statements are not
//! held to a granted privilege at all; a user the master created holds exactly what it was
//! granted, which is what makes a least-privileged application user usable against this
//! endpoint.
//!
//! What is checked are the relations the statement NAMES that the database really holds as
//! tables: a name the database has no table for is the engine's own condition to report, and a
//! statement over a system catalog is not held to a granted privilege — on both engines the
//! catalogs are readable by every session.

use super::sql_engine::{Cell, EngineError, EngineErrorKind, InstanceDatabase};
use super::wire_session::SessionFacts;
use super::EngineWire;

/// The statement verbs a granted privilege is required for, each with the privilege it
/// requires: the four privileges both families name the same way.
const VERB_PRIVILEGES: [(&str, &str); 4] = [
    ("SELECT", "SELECT"),
    ("INSERT", "INSERT"),
    ("UPDATE", "UPDATE"),
    ("DELETE", "DELETE"),
];

/// How many relations one statement's privileges are decided over.
///
/// The emulator's own bound on the lookups one statement drives: past it the statement is
/// served as the engine would serve it, because a privilege decision is not a bound on what a
/// client may ask. Far above the tables one statement names.
const MAX_CHECKED_RELATIONS: usize = 32;

/// The refusal the session's own privileges earn the statement, or `None` where it may run.
///
/// `verb` is the statement's leading keyword as the wire reports it, `target` the database it
/// runs in and `relations` the relations it names.
#[must_use]
pub fn refused_statement(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    verb: &str,
    target: &str,
    relations: &[String],
) -> Option<EngineError> {
    let privilege = VERB_PRIVILEGES
        .iter()
        .find(|(statement, _)| statement.eq_ignore_ascii_case(verb))
        .map(|(_, privilege)| *privilege)?;
    if relations.is_empty() || holds_every_privilege(facts) {
        return None;
    }
    // A statement over one of the SERVER's own schemas is not held to a granted privilege:
    // those catalogs are readable by every session on both engines.
    if is_a_system_schema(facts.wire, target) {
        return None;
    }
    for relation in relations.iter().take(MAX_CHECKED_RELATIONS) {
        if !holds_a_table(database, facts, target, relation) {
            continue;
        }
        if privilege_held(database, facts, privilege, target, relation) {
            continue;
        }
        return Some(refusal(facts, privilege, relation));
    }
    None
}

/// Whether the session holds every privilege on the databases it is on, so its statements are
/// not held to a granted one: the resource's MASTER user, which owns them.
fn holds_every_privilege(facts: &SessionFacts) -> bool {
    facts
        .runtime
        .master_username
        .as_deref()
        .is_some_and(|master| master == facts.user)
}

/// Whether `database_name` is one of the SERVER's own schemas, whose catalogs every session
/// reads.
fn is_a_system_schema(wire: EngineWire, database_name: &str) -> bool {
    match wire {
        EngineWire::MySql => super::wire_session::MYSQL_SYSTEM_DATABASES
            .iter()
            .any(|system| database_name.eq_ignore_ascii_case(system)),
        // A PostgreSQL session's catalogs are relations of the database it is on rather than a
        // database of their own, and the relations this server rebuilds for them are left out
        // of the list a statement is checked over by the caller.
        EngineWire::Postgres => false,
    }
}

/// Whether the database `target` really holds `relation` as a table, which is what makes a
/// privilege decision about it the server's rather than the engine's.
fn holds_a_table(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    target: &str,
    relation: &str,
) -> bool {
    database
        .execute_in(
            facts.connection_id,
            target,
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND lower(name) = lower(?1)",
            &[Some(relation.to_string())],
        )
        .is_ok_and(|found| {
            matches!(found.rows.first().and_then(|row| row.first()), Some(Cell::Integer(_)))
        })
}

/// Whether the session holds `privilege` on `relation`, as the engine's own catalog of
/// privileges records it.
fn privilege_held(
    database: &InstanceDatabase,
    facts: &SessionFacts,
    privilege: &str,
    target: &str,
    relation: &str,
) -> bool {
    match facts.wire {
        EngineWire::MySql => {
            super::mysql_accounts::privilege_held(database, facts, privilege, target, relation)
        }
        EngineWire::Postgres => {
            super::pg_grants::relation_privilege_held(database, facts, privilege, relation)
        }
    }
}

/// The refusal itself, in the words of the engine the session is talking to.
fn refusal(facts: &SessionFacts, privilege: &str, relation: &str) -> EngineError {
    match facts.wire {
        // `ER_TABLEACCESS_DENIED_ERROR`, which names the command, the account the session is
        // for and the table it reached for.
        EngineWire::MySql => EngineError::new(
            EngineErrorKind::InsufficientPrivilege,
            format!(
                "{privilege} command denied to user '{}'@'{}' for table '{relation}'",
                facts.user, facts.endpoint_host
            ),
        )
        .with_mysql_error(1142, "42000"),
        EngineWire::Postgres => EngineError::new(
            EngineErrorKind::InsufficientPrivilege,
            format!("permission denied for table {relation}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a granted privilege is required for the statements that read or write a
    /// relation's rows, and for no other statement.
    #[test]
    fn a_privilege_is_required_for_the_statements_that_read_or_write_rows() {
        for (case, verb, expected) in [
            ("a read", "SELECT", Some("SELECT")),
            ("a write", "INSERT", Some("INSERT")),
            ("a change", "UPDATE", Some("UPDATE")),
            ("a removal", "DELETE", Some("DELETE")),
            ("the same verb in another case", "select", Some("SELECT")),
            ("a create", "CREATE TABLE", None),
            ("a transaction control statement", "BEGIN", None),
            ("a statement with no verb at all", "", None),
        ] {
            let actual = VERB_PRIVILEGES
                .iter()
                .find(|(statement, _)| statement.eq_ignore_ascii_case(verb))
                .map(|(_, privilege)| *privilege);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: a MySQL session's own schemas are not held to a granted privilege, and a database
    /// of the instance's own is.
    #[test]
    fn the_servers_own_schemas_are_not_held_to_a_granted_privilege() {
        for (case, wire, database_name, expected) in [
            ("a MySQL system schema", EngineWire::MySql, "information_schema", true),
            ("the MySQL grant schema", EngineWire::MySql, "mysql", true),
            ("the same name in another case", EngineWire::MySql, "MySQL", true),
            ("an instance's own database", EngineWire::MySql, "appdb", false),
            ("a PostgreSQL database", EngineWire::Postgres, "postgres", false),
        ] {
            let actual = is_a_system_schema(wire, database_name);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }
}
