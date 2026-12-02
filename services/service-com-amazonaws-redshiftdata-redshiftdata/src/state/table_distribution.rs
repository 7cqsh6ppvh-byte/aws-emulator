// SPDX-License-Identifier: CC0-1.0

//! What a warehouse's CATALOGUE reports about how a table is stored, from the
//! storage attributes that table's `CREATE TABLE` declared.
//!
//! `DISTSTYLE`, `DISTKEY` and `SORTKEY` say how a cluster spreads and orders a
//! table's rows and nothing about what the table holds, so the engine behind
//! this emulator is handed the table without them
//! ([`super::warehouse_statements::without_storage_attributes`] is where they
//! are stripped, and [`super::warehouse_statements::storage_attributes`] is the
//! one reading of what they said). What a client reads back is still a fact OF
//! THE TABLE, though — `PG_TABLE_DEF` reports every column's `distkey` and
//! `sortkey`, and `SVV_TABLE_INFO` reports each table's `diststyle`, `sortkey1`
//! and `sortkey_num` — so this module is the ONE statement of what each of
//! those columns reports for a given declaration.
//!
//! It is read by both catalogues this emulator serves that publish them: the
//! one a session on a cluster's own endpoint reads
//! (`service_com_amazonaws_redshift_redshiftserviceversion20121201::state::endpoint_plane::cluster_sql`)
//! and the one a statement submitted through the Amazon Redshift Data API reads
//! ([`super::system_tables`]). A table whose declaration neither of them holds
//! reads back as a table that declared nothing, which is what an undeclared
//! table reads back as anyway.
//!
//! It is the sibling of [`super::column_encodings`], which keeps the third
//! storage attribute (`ENCODE`) and states what `PG_TABLE_DEF.encoding` reports
//! for it, the same way and for the same reason.

use std::collections::{BTreeMap, BTreeSet};

use super::warehouse_statements::{DistributionStyle, SortStyle, StorageAttributes};

/// `PG_TABLE_DEF.sortkey` for a column that is in no sort key.
///
/// Source: the Amazon Redshift *PG_TABLE_DEF* reference — `sortkey` is the
/// "order of the column in the sort key", and a column in none has order zero.
pub const NOT_SORTED: i64 = 0;

/// What `SVV_TABLE_INFO.diststyle` reports for a table whose distribution a
/// cluster chooses, which is what a table that declared no style has.
///
/// Source: the Amazon Redshift *CREATE TABLE* reference on `DISTSTYLE AUTO` —
/// "Amazon Redshift assigns ALL distribution to a small table, then changes the
/// table to EVEN distribution when the table grows larger" — and
/// *SVV_TABLE_INFO*, which reports the style such a table currently holds
/// inside `AUTO(…)`. The engines behind this emulator spread a table over no
/// nodes at all, so what is reported is the style such a table is created with
/// rather than one a growth they do not model would have moved it to.
pub const AUTO_DISTRIBUTION: &str = "AUTO(ALL)";

/// How many tables one database keeps the declared storage of.
///
/// Each catalogue prunes its record to the relations its engine holds, so this
/// is the ceiling the record cannot pass between two prunings rather than the
/// size it settles at. Bounded like every other map a caller can grow by
/// writing statements: a table whose entry had to make room for another one
/// reads back as a table that declared nothing.
pub const MAX_DECLARED_TABLES: usize = 4_096;

/// Whether `PG_TABLE_DEF.distkey` is true of `column`: "whether the column is
/// the distribution key for the table", which the one column a `DISTKEY` named
/// is and no other.
#[must_use]
pub fn reported_distkey(declared: Option<&StorageAttributes>, column: &str) -> bool {
    declared.is_some_and(|attributes| {
        attributes
            .distribution_key
            .as_deref()
            .is_some_and(|named| named.eq_ignore_ascii_case(column))
    })
}

/// `PG_TABLE_DEF.sortkey`: where `column` sits in its table's sort key.
///
/// Source: the Amazon Redshift *PG_TABLE_DEF* reference — "Order of the column
/// in the sort key. If the table uses a compound sort key, then all columns
/// that are part of the sort key have a positive value that indicates the
/// position of the column in the sort key. If the table uses an interleaved
/// sort key, then each column that is part of the sort key has a value that is
/// alternately positive or negative, where the absolute value indicates the
/// position of the column in the sort key."
#[must_use]
pub fn reported_sortkey(declared: Option<&StorageAttributes>, column: &str) -> i64 {
    let Some(attributes) = declared else {
        return NOT_SORTED;
    };
    let Some(index) = attributes
        .sort_key
        .iter()
        .position(|named| named.eq_ignore_ascii_case(column))
    else {
        return NOT_SORTED;
    };
    let position = i64::try_from(index).unwrap_or(i64::MAX - 1) + 1;
    match attributes.sort_style {
        SortStyle::Interleaved if position % 2 == 0 => -position,
        _ => position,
    }
}

/// `SVV_TABLE_INFO.diststyle`: "the distribution style or distribution key
/// column, if key distribution is defined", as the reference words the values.
///
/// A table no declaration is held for has the style a declaration that names
/// none has ([`AUTO_DISTRIBUTION`]).
#[must_use]
pub fn reported_diststyle(declared: Option<&StorageAttributes>) -> String {
    let Some(attributes) = declared else {
        return AUTO_DISTRIBUTION.to_string();
    };
    match attributes.style() {
        DistributionStyle::Even => "EVEN".to_string(),
        DistributionStyle::All => "ALL".to_string(),
        DistributionStyle::Key => match &attributes.distribution_key {
            Some(column) => format!("KEY({column})"),
            None => "KEY".to_string(),
        },
        DistributionStyle::Auto => AUTO_DISTRIBUTION.to_string(),
    }
}

/// `SVV_TABLE_INFO.sortkey1`: "the first column in the sort key, if a sort key
/// is defined", and `None` for a table that defined none.
#[must_use]
pub fn reported_sortkey1(declared: Option<&StorageAttributes>) -> Option<&str> {
    declared.and_then(|attributes| attributes.sort_key.first().map(String::as_str))
}

/// `SVV_TABLE_INFO.sortkey_num`: "the number of columns defined as sort keys".
#[must_use]
pub fn reported_sortkey_num(declared: Option<&StorageAttributes>) -> i64 {
    declared
        .map(|attributes| i64::try_from(attributes.sort_key.len()).unwrap_or(i64::MAX))
        .unwrap_or(NOT_SORTED)
}

/// The declared storage of the tables of ONE database, by the key its schema and
/// its name make.
///
/// Held by the service that runs the statements, beside the catalogue the
/// declarations are reported through.
#[derive(Debug, Default, Clone)]
pub struct DeclaredStorage {
    tables: BTreeMap<String, StorageAttributes>,
}

impl DeclaredStorage {
    /// Record what a `CREATE TABLE` declared for the table its own name parts
    /// make, replacing whatever was held under that key — a table created again
    /// declares its storage again.
    pub fn record(&mut self, declared: StorageAttributes) {
        let Some(key) = declaration_key(&declared) else {
            return;
        };
        if !self.tables.contains_key(&key) && self.tables.len() >= MAX_DECLARED_TABLES {
            if let Some(evicted) = self.tables.keys().next().cloned() {
                self.tables.remove(&evicted);
            }
        }
        self.tables.insert(key, declared);
    }

    /// What the table `schema`.`table` declared, or `None` when nothing is held
    /// for it.
    #[must_use]
    pub fn declared(&self, schema: &str, table: &str) -> Option<&StorageAttributes> {
        self.tables.get(&relation_key(schema, table))
    }

    /// Keep only the records of the relations `held` — the ones the ENGINE's own
    /// catalog holds now, each keyed by [`relation_key`] — and drop every other.
    ///
    /// What this record describes is a table of the database, so it lives
    /// exactly as long as that table does: a `DROP TABLE`, a `DROP SCHEMA
    /// CASCADE` and a `CREATE TABLE` the engine refused each leave a record
    /// naming a relation the database does not hold, and this is what takes it
    /// away. So the engine's own ceiling on the pages one database may hold is
    /// what bounds this record.
    pub fn retain_relations(&mut self, held: &BTreeSet<String>) {
        self.tables.retain(|key, _| held.contains(key));
    }
}

/// The key one table's record is held under: its schema and its name, folded to
/// one case, because an engine resolves a relation's name without regard to it.
#[must_use]
pub fn relation_key(schema: &str, table: &str) -> String {
    format!(
        "{}.{}",
        schema.to_ascii_lowercase(),
        table.to_ascii_lowercase()
    )
}

/// The key the table a declaration names is held under: the name's last part is
/// the table, and the part before it the schema — the default schema for a name
/// that carries none.
///
/// `None` for a declaration that names no table at all, which no `CREATE TABLE`
/// this reading accepts leaves behind.
#[must_use]
pub fn declaration_key(declared: &StorageAttributes) -> Option<String> {
    let (table, qualifier) = declared.table.split_last()?;
    Some(relation_key(
        qualifier.last().map_or(DEFAULT_SCHEMA, String::as_str),
        table,
    ))
}

/// The schema a relation of no schema of its own is in, which both catalogues
/// report for it.
const DEFAULT_SCHEMA: &str = "public";

#[cfg(test)]
mod tests {
    use super::super::warehouse_statements;
    use super::*;

    /// One `CREATE TABLE`, and what the catalogue must then report for it.
    struct Row {
        case: &'static str,
        sql: &'static str,
        /// The column `distkey` is true for, and `None` for a table that named
        /// none.
        distkey: Option<&'static str>,
        /// Each sort column and the position `sortkey` must report for it.
        sortkey: &'static [(&'static str, i64)],
        diststyle: &'static str,
        sortkey1: Option<&'static str>,
    }

    /// The rows span what the rule generalises over: the table-level and the
    /// column-level form of each clause, each published `DISTSTYLE` word, a
    /// compound and an interleaved sort key of several columns, a table that
    /// declares nothing, and `SORTKEY AUTO`.
    ///
    /// Source for the forms: the Amazon Redshift *CREATE TABLE* reference —
    /// "DISTSTYLE { AUTO | EVEN | KEY | ALL }", "DISTKEY ( column_name )",
    /// "[ COMPOUND | INTERLEAVED ] SORTKEY ( column_name [, … ] )" and
    /// "SORTKEY AUTO", plus the column-level "DISTKEY" and "SORTKEY".
    const ROWS: &[Row] = &[
        Row {
            case: "a table-level keyed distribution and one sort column",
            sql: "CREATE TABLE f (fid INT NOT NULL, dkey INT NOT NULL, amt DECIMAL(9,2)) \
                  DISTSTYLE KEY DISTKEY(dkey) SORTKEY(fid)",
            distkey: Some("dkey"),
            sortkey: &[("fid", 1), ("dkey", 0), ("amt", 0)],
            diststyle: "KEY(dkey)",
            sortkey1: Some("fid"),
        },
        Row {
            case: "a DISTKEY with no DISTSTYLE, which defaults to KEY",
            sql: "CREATE TABLE f (fid INT, dkey INT) DISTKEY(dkey)",
            distkey: Some("dkey"),
            sortkey: &[("fid", 0), ("dkey", 0)],
            diststyle: "KEY(dkey)",
            sortkey1: None,
        },
        Row {
            case: "an even distribution",
            sql: "CREATE TABLE d (id INT NOT NULL, label VARCHAR(64)) DISTSTYLE EVEN",
            distkey: None,
            sortkey: &[("id", 0)],
            diststyle: "EVEN",
            sortkey1: None,
        },
        Row {
            case: "a table replicated to every node",
            sql: "CREATE TABLE d (id INT) DISTSTYLE ALL",
            distkey: None,
            sortkey: &[("id", 0)],
            diststyle: "ALL",
            sortkey1: None,
        },
        Row {
            case: "the automatic style, named explicitly, with an automatic sort key",
            sql: "CREATE TABLE d (id INT) DISTSTYLE AUTO SORTKEY AUTO",
            distkey: None,
            sortkey: &[("id", 0)],
            diststyle: AUTO_DISTRIBUTION,
            sortkey1: None,
        },
        Row {
            case: "the column-level form of both clauses",
            sql: "CREATE TABLE c (id INT NOT NULL DISTKEY SORTKEY, label VARCHAR(16))",
            distkey: Some("id"),
            sortkey: &[("id", 1), ("label", 0)],
            diststyle: "KEY(id)",
            sortkey1: Some("id"),
        },
        Row {
            case: "a compound sort key of three columns",
            sql: "CREATE TABLE s (a INT, b INT, c INT) COMPOUND SORTKEY (a, b, c)",
            distkey: None,
            sortkey: &[("a", 1), ("b", 2), ("c", 3)],
            diststyle: AUTO_DISTRIBUTION,
            sortkey1: Some("a"),
        },
        Row {
            case: "an interleaved sort key, whose positions alternate in sign",
            sql: "CREATE TABLE s (a INT, b INT, c INT) INTERLEAVED SORTKEY (a, b, c)",
            distkey: None,
            sortkey: &[("a", 1), ("b", -2), ("c", 3)],
            diststyle: AUTO_DISTRIBUTION,
            sortkey1: Some("a"),
        },
        Row {
            case: "a table that declares no storage at all",
            sql: "CREATE TABLE p (id INT NOT NULL, label VARCHAR(64))",
            distkey: None,
            sortkey: &[("id", 0), ("label", 0)],
            diststyle: AUTO_DISTRIBUTION,
            sortkey1: None,
        },
    ];

    /// RULE: what the catalogue reports for a table — `distkey` and `sortkey`
    /// per column, `diststyle`, `sortkey1` and `sortkey_num` per table — is what
    /// that table's own `CREATE TABLE` declared.
    #[test]
    fn the_catalogue_reports_what_the_declaration_said() {
        for row in ROWS {
            let declared = warehouse_statements::storage_attributes(row.sql)
                .unwrap_or_else(|| panic!("case {:?}: the CREATE TABLE must be read", row.case));
            let held = Some(&declared);
            assert_eq!(
                reported_diststyle(held),
                row.diststyle,
                "case {:?}: expected the style {:?}, got {:?}",
                row.case,
                row.diststyle,
                reported_diststyle(held)
            );
            assert_eq!(
                reported_sortkey1(held),
                row.sortkey1,
                "case {:?}: expected the first sort column {:?}, got {:?}",
                row.case,
                row.sortkey1,
                reported_sortkey1(held)
            );
            let sorted = i64::try_from(
                row.sortkey
                    .iter()
                    .filter(|(_column, position)| *position != NOT_SORTED)
                    .count(),
            )
            .expect("the count fits");
            assert_eq!(
                reported_sortkey_num(held),
                sorted,
                "case {:?}: expected {sorted} sort columns, got {}",
                row.case,
                reported_sortkey_num(held)
            );
            for (column, position) in row.sortkey {
                assert_eq!(
                    reported_sortkey(held, column),
                    *position,
                    "case {:?}: expected {column:?} at sort position {position}, got {}",
                    row.case,
                    reported_sortkey(held, column)
                );
                assert_eq!(
                    reported_distkey(held, column),
                    row.distkey == Some(*column),
                    "case {:?}: expected {column:?} to be the distribution key only when the \
                     declaration named it",
                    row.case
                );
            }
        }
    }

    /// A table nothing is held for reads back as a table that declared nothing,
    /// which is what an entry a prune or the ceiling dropped reads back as.
    #[test]
    fn a_table_nothing_is_held_for_reads_back_undeclared() {
        let mut held = DeclaredStorage::default();
        let declared = warehouse_statements::storage_attributes(
            "CREATE TABLE reporting.totals (id INT, amt DECIMAL(9,2)) DISTKEY(id) SORTKEY(id)",
        )
        .expect("the CREATE TABLE is read");
        held.record(declared);
        // The schema and the name are matched without regard to case, as the
        // engine resolves them.
        assert!(
            reported_distkey(held.declared("REPORTING", "Totals"), "id"),
            "case the recorded table: the key it declared is reported"
        );
        assert_eq!(
            reported_sortkey(held.declared("reporting", "totals"), "id"),
            1,
            "case the recorded table: the sort column reports its position"
        );
        // A table of no schema of its own is held under the default schema.
        let plain = warehouse_statements::storage_attributes("CREATE TABLE plain (id INT) DISTKEY(id)")
            .expect("the CREATE TABLE is read");
        held.record(plain);
        assert!(
            reported_distkey(held.declared("public", "plain"), "id"),
            "case a table of no schema: it is held under the default schema"
        );
        // And what nothing is held for reports what an undeclared table does.
        for (case, schema, table) in [
            ("a table of another schema", "staging", "totals"),
            ("a table nothing declared", "public", "absent"),
        ] {
            let nothing = held.declared(schema, table);
            assert_eq!(
                reported_diststyle(nothing),
                AUTO_DISTRIBUTION,
                "case {case}: expected the automatic style"
            );
            assert_eq!(
                reported_sortkey1(nothing),
                None,
                "case {case}: expected no sort column"
            );
            assert_eq!(
                reported_sortkey_num(nothing),
                NOT_SORTED,
                "case {case}: expected no sort columns"
            );
            assert!(
                !reported_distkey(nothing, "id"),
                "case {case}: expected no distribution key"
            );
        }

        // A record whose relation the engine no longer holds goes when the
        // record is pruned to the catalog.
        let catalog: BTreeSet<String> = [relation_key("public", "plain")].into_iter().collect();
        held.retain_relations(&catalog);
        assert!(
            reported_distkey(held.declared("public", "plain"), "id"),
            "case after the prune: the relation the catalog holds keeps its record"
        );
        assert_eq!(
            reported_diststyle(held.declared("reporting", "totals")),
            AUTO_DISTRIBUTION,
            "case after the prune: the relation the catalog no longer holds has none"
        );
    }
}
