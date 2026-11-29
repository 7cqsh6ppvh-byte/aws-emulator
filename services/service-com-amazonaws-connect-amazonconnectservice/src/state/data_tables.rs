// SPDX-License-Identifier: CC0-1.0

//! The data tables of an instance: the records the data-table plane keeps, and how an operation
//! resolves the one a request addresses.
//!
//! One concern, so one file. The store hangs off the instance the tables belong to, the same way
//! every other resource inside an instance is kept, so an instance's delete drops its tables with
//! it. `CreateDataTable` — and every other writer of a table, its attributes or its values, each
//! still a scaffold of its own — is what writes a record here; until one does, an instance holds
//! no table and [`InstanceRecord::data_table`] resolves none, which is what makes an operation
//! that addresses one report it missing.

use super::InstanceRecord;

/// One data table of an instance, as this service records it.
///
/// It carries what identifies the table; the attributes and values a table holds are the
/// data-table plane's own, and the operations that record them are scaffolds of their own.
#[derive(Debug, Clone)]
pub struct DataTableRecord {
    /// `DataTableId`: this table's identifier, and this record's key in the instance.
    pub id: String,
    /// `Name`: the name the table was created with.
    pub name: String,
}

impl InstanceRecord {
    /// The table `data_table_id` names in this instance, or `None` when this instance holds no
    /// table under that identifier.
    ///
    /// A pure read of the store, so an operation that addresses a table reports it missing
    /// exactly while the store holds none under the identifier the request carried.
    #[must_use]
    pub fn data_table(&self, data_table_id: &str) -> Option<&DataTableRecord> {
        self.data_tables.get(data_table_id)
    }
}
