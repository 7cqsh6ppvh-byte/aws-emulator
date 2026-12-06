// SPDX-License-Identifier: CC0-1.0

//! The workgroups this account holds, in the Region each one was created in.
//!
//! A workgroup is a REGIONAL resource: Athena's endpoint carries the Region, the model has no
//! member that names one, and a workgroup created through one Region's endpoint exists in that
//! Region alone — a read of it from another Region resolves nothing
//! ([`super::WORK_GROUP_NOT_FOUND`]) and a listing in another Region does not report it. So the
//! registry is partitioned by Region ([`WorkGroupRegistry`]) rather than keyed by name alone,
//! and every operation that resolves a `WorkGroup` resolves it in the Region of the request.
//!
//! A NAME, though, is held for the whole account here: what a workgroup OWNS — its prepared
//! statements, its saved queries, its notebooks, its sessions and their calculations, its query
//! history — is addressed together with the workgroup and is held in this emulator under the
//! workgroup's name ([`super::PreparedStatementRegistry`] and the registries beside it), so one
//! name stands for one workgroup's contents. A create under a name another Region already holds
//! is therefore refused ([`super::WORK_GROUP_ALREADY_CREATED`]) rather than registering a
//! second workgroup whose contents could not be told from the first one's. This is the
//! EMULATOR's own bound on the name space, not Athena's, and it is the conservative side of it:
//! a name this account holds nowhere is free in every Region.
//!
//! The account's default workgroup is the one workgroup no request created: Athena gives every
//! account that workgroup in every Region it serves, so the registry answers for it in every
//! Region out of the one record it holds for it ([`super::default_work_group_record`]) until
//! something WRITES to it, which materialises that record in the Region the write was made in.
//!
//! WHAT KEEPS THIS STORE BOUNDED: the Region a call is signed for is the caller's own text, so
//! neither the number of partitions nor the number of records is bounded by anything AWS
//! publishes. Every write therefore goes through [`WorkGroupRegistry::create`], the one place a
//! record is added, which stores nothing once the registry holds [`super::MAX_WORK_GROUPS`] of
//! them — the create path, the update path and a tag write alike — and a removal drops the
//! partition it empties, so the registry holds at most that many records in at most that many
//! partitions.

use std::collections::BTreeMap;
use std::time::SystemTime;

use super::*;

/// Every workgroup this account holds, by the Region it was created in and then by its name.
///
/// `BTreeMap` at both levels so a listing walks one Region's partition in one stable order,
/// which is the order `ListWorkGroups` reports its summaries in.
#[derive(Debug)]
pub struct WorkGroupRegistry {
    /// The workgroups of each Region, keyed by the Region of the request that created them
    /// (`crate::state::authorization::region_from_request`). A partition is dropped when the
    /// last workgroup of that Region is removed, so an empty one is never kept.
    by_region: BTreeMap<String, BTreeMap<String, WorkGroupRecord>>,
    /// The account's default workgroup, which exists in every Region without any create call
    /// and which no request wrote: the record every Region's read of it answers out of until a
    /// write materialises one of that Region's own.
    default_work_group: WorkGroupRecord,
}

impl WorkGroupRegistry {
    /// A registry holding nothing a request created, whose default workgroup dates from
    /// `opened_at` — the instant this account's registries were opened.
    pub fn opened_at(opened_at: SystemTime) -> Self {
        Self {
            by_region: BTreeMap::new(),
            default_work_group: default_work_group_record(opened_at),
        }
    }

    /// The record of the workgroup `name` in `region`, or `None` when that Region holds none.
    ///
    /// The account's default workgroup is answered for in every Region: nothing created it, so
    /// no Region has a record of its own for it until a write materialises one
    /// ([`Self::get_mut`]).
    pub fn get(&self, region: &str, name: &str) -> Option<&WorkGroupRecord> {
        match self.stored(region, name) {
            Some(record) => Some(record),
            None if name == DEFAULT_WORK_GROUP => Some(&self.default_work_group),
            None => None,
        }
    }

    /// The record of `name` in `region` for a caller that is going to CHANGE it.
    ///
    /// A change to the account's default workgroup materialises that Region's own record for
    /// it, dated from the instant this account's registries were opened — so the workgroup a
    /// listing already reports is the one the change is held on and no second copy of it
    /// appears. That materialisation is a record added to this registry, so it is made through
    /// [`Self::create`] and is subject to the same bound a create is: `None` once the registry
    /// is full, which the caller answers as a workgroup it cannot resolve.
    pub fn get_mut(&mut self, region: &str, name: &str) -> Option<&mut WorkGroupRecord> {
        if name == DEFAULT_WORK_GROUP && self.stored(region, name).is_none() {
            let record = self.default_work_group.clone();
            if !self.create(region, record) {
                return None;
            }
        }
        self.by_region
            .get_mut(region)
            .and_then(|held| held.get_mut(name))
    }

    /// Whether `region` holds the workgroup `name`: one a create registered there, or the
    /// account's default workgroup, which every Region has.
    pub fn holds(&self, region: &str, name: &str) -> bool {
        name == DEFAULT_WORK_GROUP || self.stored(region, name).is_some()
    }

    /// Whether this account holds a workgroup under `name` in ANY Region, which is what a
    /// create asks: a name stands for one workgroup's contents account-wide (see the module
    /// docs), so a name already held somewhere is not free here.
    pub fn holds_name(&self, name: &str) -> bool {
        name == DEFAULT_WORK_GROUP
            || self
                .by_region
                .values()
                .any(|held| held.contains_key(name))
    }

    /// Register `record` in `region`, and answer whether it was stored.
    ///
    /// The ONE place a record is added to this registry, and therefore the one place its bound
    /// is applied: `false` — nothing stored — once the registry already holds
    /// [`super::MAX_WORK_GROUPS`] records across every Region, whatever path asked. The caller
    /// answers that as the refusal its own operation states.
    pub fn create(&mut self, region: &str, record: WorkGroupRecord) -> bool {
        if self.count_held() >= MAX_WORK_GROUPS {
            return false;
        }
        self.by_region
            .entry(region.to_string())
            .or_default()
            .insert(record.name.clone(), record);
        true
    }

    /// Remove the workgroup `name` from `region` and answer with the record that Region no
    /// longer holds. The Region's partition goes with its last workgroup, so the registry keeps
    /// no entry for a Region holding nothing.
    pub fn remove(&mut self, region: &str, name: &str) -> Option<WorkGroupRecord> {
        let held = self.by_region.get_mut(region)?;
        let removed = held.remove(name);
        if held.is_empty() {
            self.by_region.remove(region);
        }
        removed
    }

    /// How many workgroups this account holds ACROSS every Region it has created one in, which
    /// is what [`super::MAX_WORK_GROUPS`] bounds (see the module docs).
    pub fn count_held(&self) -> usize {
        self.by_region.values().map(BTreeMap::len).sum()
    }

    /// Every workgroup `region` holds, in name order, as the records a listing projects its
    /// summaries from. The account's default workgroup is NOT among them unless a write
    /// materialised that Region's record for it; a listing reports it from
    /// [`Self::default_record`] instead, so no workgroup is reported twice.
    pub fn in_region(&self, region: &str) -> impl Iterator<Item = &WorkGroupRecord> {
        self.by_region.get(region).into_iter().flat_map(BTreeMap::values)
    }

    /// The account's default workgroup as every Region reads it before any write to it.
    pub fn default_record(&self) -> &WorkGroupRecord {
        &self.default_work_group
    }

    /// The record `region` itself holds under `name`, with no fallback for the workgroup no
    /// request created — what a create, a delete and a quota count ask about.
    fn stored(&self, region: &str, name: &str) -> Option<&WorkGroupRecord> {
        self.by_region.get(region).and_then(|held| held.get(name))
    }
}
