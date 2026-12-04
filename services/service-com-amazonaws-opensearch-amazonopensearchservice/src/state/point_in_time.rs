// SPDX-License-Identifier: CC0-1.0

//! The POINT-IN-TIME readers a domain's cluster holds open: the view of its indexes a client
//! froze, and the searches taken against that view rather than against the indexes as they
//! stand.
//!
//! "A point in time (PIT) is a lightweight view of the state of the data as it existed when
//! initiated": a client opens one over the indexes it is about to walk, every search carrying
//! that reader's id is answered from the documents those indexes held WHEN IT WAS OPENED, and
//! the reader is closed when the client is finished with it or when its keep-alive runs out.
//!
//! So a walk paged with `search_after` over a reader is isolated from concurrent indexing: a
//! document written after the reader was opened is in no page of it, and one the cluster no
//! longer holds is simply not answered — which is what makes paging a changing index
//! consistent, and is the difference between a reader and re-running the query.
//!
//! What a reader holds is the IDENTITY of the documents it froze, per index
//! ([`PointInTime::holds`]), which is what a search of it is narrowed by. Each hit's source is
//! read from the index itself, so nothing here keeps a second copy of a document.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime};

use super::Domain;

/// How many point-in-time readers one domain may hold open before an open is refused.
///
/// The emulator's OWN bound on what the readers a client opens may cost this process: every
/// open reader holds the identity of every document it froze until it is closed, so their
/// number is a constant rather than how many readers a client opens.
pub const READER_QUOTA: usize = 20;

/// How many documents ONE reader may freeze the identity of — the documents one index of this
/// emulator may hold ([`super::ingest::INDEX_DOCUMENT_QUOTA`]), for the same reason.
pub const MAX_FROZEN_DOCUMENTS: usize = super::ingest::INDEX_DOCUMENT_QUOTA;

/// The longest keep-alive a reader is held for, whatever a request asks for: the same kind of
/// ceiling a scroll context is held to ([`super::scrolls::MAX_SCROLL_KEEP_ALIVE`]).
pub const MAX_READER_KEEP_ALIVE: Duration = super::scrolls::MAX_SCROLL_KEEP_ALIVE;

/// One point-in-time reader: the documents it froze, and when the clock closes it.
#[derive(Debug, Clone)]
pub struct PointInTime {
    /// The `pit_id` the cluster minted for it, which is how a search names it.
    pub pit_id: String,
    /// The documents it froze, keyed by the index holding them: the whole of what a search
    /// through this reader may see.
    pub frozen: BTreeMap<String, BTreeSet<String>>,
    /// When it was opened, which `creation_time` reports.
    pub created_at: SystemTime,
    /// The keep-alive the last request that touched it asked for, which a listing reports.
    pub keep_alive: Duration,
    /// When the clock closes it.
    pub expires_at: SystemTime,
}

impl PointInTime {
    /// Whether the document `id` of `index_name` is one this reader froze — the question a
    /// search through it asks of every document the scan reaches.
    #[must_use]
    pub fn holds(&self, index_name: &str, id: &str) -> bool {
        self.frozen
            .get(index_name)
            .is_some_and(|ids| ids.contains(id))
    }

    /// How many documents it froze in all.
    #[must_use]
    pub fn frozen_documents(&self) -> usize {
        self.frozen.values().map(BTreeSet::len).sum()
    }

    /// Hold this reader open for `keep_alive` from `now`, which is what a request naming it
    /// asks for.
    pub fn held_for(&mut self, now: SystemTime, keep_alive: Duration) {
        self.keep_alive = keep_alive.min(MAX_READER_KEEP_ALIVE);
        self.expires_at = now.checked_add(self.keep_alive).unwrap_or(now);
    }
}

impl Domain {
    /// Close the point-in-time readers whose keep-alive has run out by `now`.
    ///
    /// The only write a reporting call makes about this domain's readers, and it writes only
    /// what was already owed at the same instant had nobody called.
    pub(crate) fn settle_readers(&mut self, now: SystemTime) {
        self.readers.retain(|_, reader| now < reader.expires_at);
    }

    /// Freeze the documents the indexes `named` hold now, as the reader `pit_id`.
    ///
    /// The documents a SEARCH of those indexes sees are what is frozen — the view each
    /// index's last refresh published ([`super::index_refresh`]) — because that is the view a
    /// search through the reader is answered from.
    pub fn frozen_documents(&self, named: &[&str]) -> BTreeMap<String, BTreeSet<String>> {
        let mut frozen: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut taken = 0_usize;
        for index in named.iter().filter_map(|name| self.indexes.get(*name)) {
            let ids = frozen.entry(index.index_name.clone()).or_default();
            for searchable in index.searchable() {
                if taken >= MAX_FROZEN_DOCUMENTS {
                    return frozen;
                }
                taken = taken.saturating_add(1);
                ids.insert(searchable.id.to_string());
            }
        }
        frozen
    }
}
