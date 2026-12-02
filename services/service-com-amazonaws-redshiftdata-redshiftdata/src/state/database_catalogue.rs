// SPDX-License-Identifier: CC0-1.0

//! The WAREHOUSE's catalogue of DATABASES, as this service holds it.
//!
//! A database belongs to a data warehouse this service does not own, so the
//! catalogue the Data API answers from has three parts, and all three live here:
//!
//! * the databases this emulator has OPENED an engine for, because a statement
//!   ran against them;
//! * the databases the warehouse's own control plane reports it was PROVISIONED
//!   with, recorded as they are read ([`ComAmazonawsRedshiftdataRedshiftdataState::hold_databases`])
//!   so that one list names every database of the warehouse;
//! * the databases a statement has DROPPED, which are none of the warehouse's
//!   any more — recorded, rather than only removed, because the control plane
//!   that provisioned one of them goes on reporting it: the drop happened on the
//!   warehouse, and this service's catalogue is where the Data API answers from
//!   ([`ComAmazonawsRedshiftdataRedshiftdataState::dropped_databases`], which is
//!   what [`super::warehouse::TargetFacts::without_dropped`] takes out of the
//!   owner's answer).
//!
//! `CREATE DATABASE` and `DROP DATABASE` are carried out here
//! ([`ComAmazonawsRedshiftdataRedshiftdataState::apply_effect`]) rather than on
//! the engine a statement runs on: that engine IS one database and has no notion
//! of the warehouse's others.

use super::*;

impl ComAmazonawsRedshiftdataRedshiftdataState {
    /// The names of the databases of `target` this emulator HOLDS, in name
    /// order.
    ///
    /// One part of the warehouse's catalogue: a database is held here because a
    /// statement ran against it (see [`Self::reserve_database`]), while the
    /// database the warehouse was PROVISIONED with belongs to the control plane
    /// that owns the warehouse — [`warehouse::catalogue_databases`] is where the
    /// two become the one list `ListDatabases` enumerates.
    ///
    /// A reporting enumeration, so it opens nothing: a read that opened a
    /// database would add one to the warehouse every later caller then found
    /// there.
    pub fn database_names(&self, target: &ConnectionTarget) -> Vec<String> {
        let mut names: Vec<String> = self
            .warehouse_handles(target)
            .into_iter()
            .map(|(database, _handle)| database)
            .collect();
        names.extend(
            self.catalogue
                .get(&target.key())
                .into_iter()
                .flatten()
                .cloned(),
        );
        names.retain(|name| !self.was_dropped(target, name));
        names.sort();
        names.dedup();
        names
    }

    /// The databases of `target` a statement has DROPPED, in name order.
    ///
    /// What the owner of the warehouse reports it provisioned is filtered
    /// through this before any surface of this service answers from it
    /// ([`warehouse::TargetFacts::without_dropped`]), so a dropped database is
    /// gone from every one of them: it is not listed, it cannot be connected to,
    /// and no catalogue read serves it.
    pub fn dropped_databases(&self, target: &ConnectionTarget) -> Vec<String> {
        self.dropped
            .get(&target.key())
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// Whether a statement has dropped the database `database` of `target`.
    fn was_dropped(&self, target: &ConnectionTarget, database: &str) -> bool {
        self.dropped
            .get(&target.key())
            .is_some_and(|names| names.contains(database))
    }

    /// Record the databases the warehouse's own control plane reports it was
    /// provisioned with, so this service's catalogue of that warehouse names
    /// every database of it: the ones it was created with and the ones callers
    /// have created since.
    ///
    /// A database a statement has DROPPED is not recorded again: the owner that
    /// provisioned it still reports it, and this is where the drop is held.
    ///
    /// Best effort by design: a catalogue already at
    /// [`MAX_CATALOGUE_DATABASES`] records nothing more, and a provisioned
    /// database is a database of the warehouse whether or not it was recorded —
    /// its owner is what says so.
    pub fn hold_databases(&mut self, target: &ConnectionTarget, provisioned: &[String]) {
        for database in provisioned {
            if self.was_dropped(target, database)
                || self.holds_database(target, database)
                || self.catalogued() >= MAX_CATALOGUE_DATABASES
            {
                continue;
            }
            self.catalogue
                .entry(target.key())
                .or_default()
                .insert(database.clone());
        }
    }

    /// Whether this service's catalogue of `target` names a database of this
    /// name: one it holds an engine for, or one its catalogue records — and that
    /// no statement has dropped.
    pub fn holds_database(&self, target: &ConnectionTarget, database: &str) -> bool {
        if self.was_dropped(target, database) {
            return false;
        }
        self.databases
            .contains_key(&target.database_key(database))
            || self
                .catalogue
                .get(&target.key())
                .is_some_and(|names| names.contains(database))
    }

    /// How many databases the catalogue names across every warehouse — what
    /// [`MAX_CATALOGUE_DATABASES`] bounds.
    pub(super) fn catalogued(&self) -> usize {
        self.catalogue.values().map(BTreeSet::len).sum()
    }

    /// How many DROPPED databases it records across every warehouse, which the
    /// same bound holds: a caller that repeats `CREATE DATABASE` and `DROP
    /// DATABASE` must not be able to make this emulator hold names without
    /// limit.
    fn dropped_count(&self) -> usize {
        self.dropped.values().map(BTreeSet::len).sum()
    }

    /// Carry out what each of a submission's statements asked of the
    /// WAREHOUSE's catalogue of databases, and report each statement as the
    /// catalogue answered it.
    ///
    /// Applied HERE, under the state lock that holds the catalogue, because the
    /// engine a statement runs on is one database and has no notion of the
    /// warehouse's others — and applied before the statement's outcome is
    /// materialised, so no caller reads a `CREATE DATABASE` as FINISHED before
    /// the database it creates is in the catalogue.
    pub(super) fn apply_catalogue(
        &mut self,
        target: &ConnectionTarget,
        connected: &str,
        executions: Vec<Execution>,
    ) -> Vec<Execution> {
        executions
            .into_iter()
            .map(|mut execution| {
                let effects = std::mem::take(&mut execution.catalogue);
                if execution.status != StatementStatus::Finished {
                    return execution;
                }
                for effect in &effects {
                    if let Err(message) = self.apply_effect(target, connected, effect) {
                        let mut refused = Execution::failed(message);
                        // The statement ran for as long as it ran, whatever the
                        // catalogue then answered.
                        refused.duration_nanos = execution.duration_nanos;
                        return refused;
                    }
                }
                execution
            })
            .collect()
    }

    /// Carry out ONE catalogue effect, or report the message the data warehouse
    /// refuses it with. `connected` is the database the statement's own
    /// connection is open on, which is the one database a drop cannot take.
    pub(super) fn apply_effect(
        &mut self,
        target: &ConnectionTarget,
        connected: &str,
        effect: &CatalogueEffect,
    ) -> Result<(), String> {
        match effect {
            CatalogueEffect::CreateDatabase(name) => {
                if self.holds_database(target, name) {
                    return Err(format!("ERROR: database \"{name}\" already exists"));
                }
                if self.catalogued() >= MAX_CATALOGUE_DATABASES {
                    return Err(format!(
                        "ERROR: database limit exceeded: this emulator's warehouses hold at most \
                         {MAX_CATALOGUE_DATABASES} databases between them"
                    ));
                }
                // A database created under a name a statement had dropped is a
                // database of the warehouse again, so the drop no longer stands.
                if let Some(names) = self.dropped.get_mut(&target.key()) {
                    names.remove(name);
                }
                self.catalogue
                    .entry(target.key())
                    .or_default()
                    .insert(name.clone());
                Ok(())
            }
            CatalogueEffect::DropDatabase { name, if_exists } => {
                // "You can't drop the current database": the connection the
                // statement runs on is open ON that database, so a statement of
                // it cannot be the one that takes it away.
                if name == connected {
                    return Err(CURRENT_DATABASE_DROP_MESSAGE.to_string());
                }
                if !self.holds_database(target, name) {
                    if *if_exists {
                        return Ok(());
                    }
                    return Err(format!("ERROR: database \"{name}\" does not exist"));
                }
                if self.dropped_count() >= MAX_CATALOGUE_DATABASES {
                    return Err(format!(
                        "ERROR: database limit exceeded: this emulator records at most \
                         {MAX_CATALOGUE_DATABASES} dropped databases between its warehouses"
                    ));
                }
                // The database goes with everything it held: its name leaves
                // the catalogue, the engine this emulator opened for it is
                // closed, and the drop is RECORDED — so the name is gone from
                // every surface of this service, including the list the
                // warehouse's own control plane goes on reporting it in.
                if let Some(names) = self.catalogue.get_mut(&target.key()) {
                    names.remove(name);
                }
                self.databases.remove(&target.database_key(name));
                self.dropped
                    .entry(target.key())
                    .or_default()
                    .insert(name.clone());
                Ok(())
            }
        }
    }
}
