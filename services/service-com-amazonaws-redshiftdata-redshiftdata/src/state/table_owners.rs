// SPDX-License-Identifier: CC0-1.0

//! Who OWNS each relation of one database: the database user that created it.
//!
//! A data warehouse derived from PostgreSQL publishes an owner for every
//! relation of a database — "the owner of the new table is the issuer of the
//! CREATE TABLE command" (the Amazon Redshift *CREATE TABLE* reference) — and a
//! client reads it out of the system catalog (`PG_TABLES.tableowner`). The
//! engine behind a database has no notion of a role, so the owner is a fact this
//! service records, exactly as the schemas and the principals of a database are
//! ([`super::schema_catalogue`], [`super::database_principals`]).
//!
//! Recorded by the statement that CREATES a relation: a statement that changed
//! its database claims every relation the engine now holds that nothing owns yet
//! ([`attribute_created`]), which is the one it just made, whichever statement
//! made it — a `CREATE TABLE`, a `CREATE TABLE AS`, a `CREATE VIEW` or a
//! restore. The same pass forgets the relations the database no longer holds, so
//! the record is bounded by what the database holds and a name a `DROP` freed is
//! owned by whoever creates it next.
//!
//! A READ never writes here: the owner of a relation is decided when the
//! relation is made, so a statement that merely reads the catalog reports what
//! was recorded and records nothing of its own.

use std::collections::{BTreeMap, BTreeSet};

/// How many relations of ONE database an owner is recorded for.
///
/// A caller creates relations one statement at a time, so the record is bounded
/// like every other map this service grows on request; a relation past this is
/// reported with no recorded owner rather than growing the map without end.
const MAX_OWNED_RELATIONS: usize = 4_096;

/// The owner of each relation of one database, by the name the ENGINE's own
/// catalog holds that relation under.
///
/// The names are held FOLDED: an unquoted identifier is case-insensitive in this
/// dialect, so one relation has one entry whatever case a statement wrote it in.
#[derive(Debug, Default, Clone)]
pub struct TableOwners {
    owners: BTreeMap<String, String>,
}

impl TableOwners {
    /// The user that owns the relation the engine holds under `name`, and `None`
    /// for a relation nothing recorded a creator for.
    #[must_use]
    pub fn owner(&self, name: &str) -> Option<&str> {
        self.owners.get(&folded(name)).map(String::as_str)
    }

    /// Record `user` as the owner of every relation of `held` that nothing owns
    /// yet, and — where this view of the catalog is the COMMITTED one
    /// (`forgets`) — forget every relation `held` does not name.
    fn attribute(&mut self, held: &[String], user: &str, forgets: bool) {
        let held: BTreeSet<String> = held.iter().map(|name| folded(name)).collect();
        if forgets {
            self.owners.retain(|name, _| held.contains(name));
        }
        for name in held {
            if self.owners.contains_key(&name) {
                continue;
            }
            if self.owners.len() >= MAX_OWNED_RELATIONS {
                break;
            }
            self.owners.insert(name, user.to_string());
        }
    }
}

/// One relation name as it is matched and held: lower-cased.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Record the user a statement ran as as the owner of the relations that
/// statement created, and forget the ones it dropped.
///
/// Called after a statement that CHANGED its database, which is the only kind
/// that can have created a relation. A catalog that cannot be read names no
/// relation, and the record is then left exactly as it was rather than emptied
/// on the strength of a read that did not answer.
///
/// Inside an open TRANSACTION the catalog read here is that transaction's own
/// copy of the database, which does not hold what another connection committed
/// after it opened: the relations it names are claimed, and nothing is forgotten
/// on the strength of a view that is not the committed one.
pub fn attribute_created(
    connection: &rusqlite::Connection,
    owners: &mut TableOwners,
    user: &str,
) {
    let Some(held) = held_relations(connection) else {
        return;
    };
    owners.attribute(&held, user, connection.is_autocommit());
}

/// The relations the engine behind one database holds, under the names its own
/// catalog holds them by, and `None` for a catalog that could not be read.
///
/// The engine's OWN objects (`sqlite_`) are not relations of the database, so
/// they are none of this.
fn held_relations(connection: &rusqlite::Connection) -> Option<Vec<String>> {
    let mut listing = connection
        .prepare(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') \
             AND name NOT LIKE 'sqlite_%'",
        )
        .ok()?;
    let held = listing
        .query_map([], |row| row.get::<_, String>(0))
        .ok()?
        .collect::<rusqlite::Result<Vec<String>>>()
        .ok()?;
    Some(held)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A relation is owned by the user whose statement created it, whatever case
    /// the name is read back in; a relation the database no longer holds is
    /// owned by nobody, and the name is free for its next creator.
    #[test]
    fn a_relation_is_owned_by_its_creator() {
        let mut owners = TableOwners::default();
        owners.attribute(
            &["orders".to_string(), "sales.regions".to_string()],
            "maker",
            true,
        );
        assert_eq!(
            owners.owner("ORDERS"),
            Some("maker"),
            "case the creating user: expected the creator, got {:?}",
            owners.owner("ORDERS")
        );
        assert_eq!(
            owners.owner("sales.regions"),
            Some("maker"),
            "case a relation of a schema: expected the creator, got {:?}",
            owners.owner("sales.regions")
        );

        // Another statement, by another user, that leaves one of them and adds
        // one of its own.
        owners.attribute(&["orders".to_string(), "ledger".to_string()], "second", true);
        for (case, relation, expected) in [
            ("a relation that was already there", "orders", Some("maker")),
            ("a relation this statement made", "ledger", Some("second")),
            ("a relation that was dropped", "sales.regions", None),
        ] {
            assert_eq!(
                owners.owner(relation),
                expected,
                "case {case}: expected {expected:?} for {relation:?}, got {:?}",
                owners.owner(relation)
            );
        }

        // The name a drop freed is owned by whoever creates it next.
        owners.attribute(&["sales.regions".to_string()], "third", true);
        assert_eq!(
            owners.owner("sales.regions"),
            Some("third"),
            "case a name created again: expected the new creator, got {:?}",
            owners.owner("sales.regions")
        );
    }

    /// A pass that is NOT reading the committed catalog claims the relations it
    /// sees and forgets nothing: a relation another connection has committed is
    /// not in its view, and is not its to forget.
    #[test]
    fn a_pass_that_forgets_nothing_only_claims() {
        let mut owners = TableOwners::default();
        owners.attribute(&["orders".to_string()], "maker", true);
        owners.attribute(&["staged".to_string()], "inside", false);
        for (case, relation, expected) in [
            ("the relation it saw", "staged", Some("inside")),
            ("a relation outside its view", "orders", Some("maker")),
        ] {
            assert_eq!(
                owners.owner(relation),
                expected,
                "case {case}: expected {expected:?} for {relation:?}, got {:?}",
                owners.owner(relation)
            );
        }
    }

    /// The record is bounded: a relation past the bound is reported with no
    /// recorded owner rather than growing the map without end.
    #[test]
    fn the_record_is_bounded() {
        let mut owners = TableOwners::default();
        let held: Vec<String> = (0..=MAX_OWNED_RELATIONS)
            .map(|index| format!("t{index:05}"))
            .collect();
        owners.attribute(&held, "maker", true);
        assert_eq!(
            owners.owners.len(),
            MAX_OWNED_RELATIONS,
            "case the bound: expected at most {MAX_OWNED_RELATIONS} entries, got {}",
            owners.owners.len()
        );
        let past = held.last().expect("the table holds a last relation");
        assert_eq!(
            owners.owner(past),
            None,
            "case past the bound: expected no recorded owner for {past:?}, got {:?}",
            owners.owner(past)
        );
    }
}
