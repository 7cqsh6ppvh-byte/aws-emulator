// SPDX-License-Identifier: CC0-1.0

//! What a SEARCH of an index sees, and the REFRESH that puts a write there.
//!
//! A write into an index does not reach the view a search reads it from: the engine holds
//! the write and a REFRESH publishes it, which is what "near real-time search" means — "the
//! document you just indexed is not searchable until the next refresh", while a read of that
//! document BY ID is realtime and answers it at once. So an index carries two things: the
//! documents it holds, and the view a search of it reads
//! ([`super::ingest::IndexedDocument::published`]).
//!
//! What publishes a write:
//!
//! * a request that asks for it — `?refresh=true` or `?refresh=wait_for` on the write
//!   itself, which refreshes the index the write landed in before it answers;
//! * `POST /{index}/_refresh`, which "makes recent operations performed on one or more
//!   indices available for search";
//! * the clock, at the pace the index's own `index.refresh_interval` asks for
//!   ([`refreshing`]) — and `-1` asks for NONE, so an index that disables refreshing
//!   publishes a write only when a client asks it to. This is what lets a bulk loader
//!   disable refreshing for throughput and publish once, at the end.
//!
//! The due instant is stored on the index and materialised by whichever later call reads it
//! ([`Index::settle_refresh`], reached through [`super::Domain::settle`]) — nothing sleeps
//! for a refresh.

use std::time::{Duration, SystemTime};

use super::{engine_duration, index_settings, setting_text, Index, DISABLED_TIME_VALUE};

/// The index setting that paces the automatic refresh, under the name an index's settings
/// hold it: "index.refresh_interval — how often the index should refresh, which publishes
/// its most recent changes and makes them available for searching".
pub const REFRESH_INTERVAL_SETTING: &str = "refresh_interval";

/// The value of that setting which DISABLES refreshing altogether: "setting it to -1
/// disables refreshing" — the value that turns off every setting the engine reads as a time
/// value ([`DISABLED_TIME_VALUE`]).
pub const REFRESH_DISABLED: &str = DISABLED_TIME_VALUE;

/// How the clock paces one index's refreshes, as that index's own settings ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refreshing {
    /// The clock owes this index a refresh the given span after it takes a write it is
    /// holding. A span of zero is owed AT ONCE, which is what an index that asks for no
    /// interval of its own is owed ([`UNPACED_REFRESH`]).
    Owed(Duration),
    /// The index asks for no automatic refresh at all, so a write it is holding is published
    /// only by a client that asks for one.
    Disabled,
}

/// What the clock owes an index that names no `index.refresh_interval` of its own: its
/// refresh AT ONCE, so the call a client takes next reads the write it just made.
///
/// The emulator's own cadence rather than a span it holds a write for, and the reason is
/// the engine's own two rules for such an index. Its periodic refresh runs on a span
/// (a second) shorter than the gap between two of a client's calls; and a shard nothing has
/// searched recently is SEARCH-IDLE, where the periodic refresh is skipped and a search
/// that arrives triggers the refresh it needs and waits for it — which is the rule that
/// makes a write into an index with the default settings searchable by the next search
/// whenever that search comes. Either way the write a client takes is published by the time
/// that client's next search reads the index, so the clock owes it at once.
///
/// An index whose settings DO ask for an interval is paced by the span THEY name — the value
/// the client wrote — and neither rule above applies to it: the engine's own search-idle
/// behaviour is for an index with no interval configured.
pub const UNPACED_REFRESH: Duration = Duration::ZERO;

impl Index {
    /// How the clock paces this index's refreshes: the span its own
    /// `index.refresh_interval` names, [`Refreshing::Disabled`] where that setting disables
    /// refreshing, and [`UNPACED_REFRESH`] where the index names no interval.
    ///
    /// The setting is read by the state layer's own readers — [`setting_text`] for the value
    /// the index holds, whichever spelling it was written in, and [`engine_duration`] for
    /// the span that value states — so an interval means the same thing here as a slow-log
    /// threshold written in the same format does. A NEGATIVE value states no duration, which
    /// is how the setting is turned off; a value that is no time value at all paces nothing,
    /// since the engine refuses such a value when it is written, so the index is paced as
    /// one naming no interval is.
    #[must_use]
    pub fn refreshing(&self) -> Refreshing {
        let settings = index_settings(&self.schema);
        let Some(written) = setting_text(&settings, REFRESH_INTERVAL_SETTING) else {
            return Refreshing::Owed(UNPACED_REFRESH);
        };
        let written = written.trim();
        if written.starts_with('-') {
            return Refreshing::Disabled;
        }
        match engine_duration(written) {
            Some(span) => Refreshing::Owed(span),
            None => Refreshing::Owed(UNPACED_REFRESH),
        }
    }

    /// Publish every write this index is holding to the view a search reads — what a REFRESH
    /// does, for the shards of this one index.
    ///
    /// Nothing else about a document changes: a refresh "makes recent operations available
    /// for search", so what it moves is the document into the searchable view, under the
    /// revision it was written with.
    ///
    /// A document whose published REVISION is the one it holds is already there, which is the
    /// one comparison this takes: every write of a document takes the next version of it, so
    /// the version settles whether the view is behind without reading the document itself.
    pub fn publish_writes(&mut self) {
        for document in self.documents.values_mut() {
            if document
                .published
                .as_ref()
                .is_some_and(|published| published.version == document.version)
            {
                continue;
            }
            document.published = Some(super::ingest::Published {
                source: document.source.clone(),
                version: document.version,
            });
        }
        self.refresh_due = None;
    }

    /// Record that this index is holding a write taken at `now`, so the clock owes it the
    /// refresh that publishes it — at the pace the index's own settings ask for.
    ///
    /// The EARLIEST due instant stands: a second write does not postpone the refresh the
    /// first one is already owed, which is what a periodic refresh of a shard does.
    pub(crate) fn holds_unpublished_write(&mut self, now: SystemTime) {
        let Refreshing::Owed(span) = self.refreshing() else {
            // The index disables refreshing, so nothing is owed: a client publishes the
            // write by asking for it.
            return;
        };
        let due = now.checked_add(span).unwrap_or(now);
        self.refresh_due = Some(match self.refresh_due {
            Some(owed) => owed.min(due),
            None => due,
        });
    }

    /// Materialise the refresh the clock owes this index by `now`.
    ///
    /// The only write a reporting call makes about an index's searchable view, and it writes
    /// only what was already owed at the same instant had nobody called.
    pub(crate) fn settle_refresh(&mut self, now: SystemTime) {
        if self.refresh_due.is_some_and(|due| now >= due) {
            self.publish_writes();
        }
    }

    /// The documents a SEARCH of this index reads, each as the id it is held under and the
    /// revision the searchable view holds for it — in the id order the store holds them in.
    ///
    /// A document no refresh has published yet is not among them: it is in the index, and a
    /// read of it by id answers it, but no search of the index sees it until a refresh
    /// publishes it.
    pub fn searchable(&self) -> impl Iterator<Item = Searchable<'_>> {
        self.documents.values().filter_map(|document| {
            document.published.as_ref().map(|published| Searchable {
                id: document.id.as_str(),
                source: &published.source,
                version: published.version,
                routing: document.routing.as_deref(),
            })
        })
    }

    /// The SHARD of this index a read addressed to `routing` reaches, where `routing` is the
    /// `_routing` the request named and the document's id where it named none.
    ///
    /// The engine's own routing function over this index's own shard count
    /// ([`super::cluster_health::routed_shard`]), so which shard a document sits on and
    /// which shard a read is sent to are one arithmetic — which is what makes a read that
    /// names the wrong routing reach a shard the document is not on.
    #[must_use]
    pub fn routed_shard(&self, routing: &str) -> i64 {
        let shards = super::cluster_health::setting_number(
            &self.schema,
            super::cluster_health::NUMBER_OF_SHARDS,
        )
        .unwrap_or(1)
        .clamp(1, super::cluster_health::MAX_SHARDS_PER_INDEX);
        super::cluster_health::routed_shard(routing, shards)
    }
}

/// One document as a SEARCH of its index sees it: the id it is addressed by, the source the
/// last refresh published, and the `_version` that source was written under.
#[derive(Debug, Clone, Copy)]
pub struct Searchable<'d> {
    /// The document's `_id`.
    pub id: &'d str,
    /// The `_source` the searchable view holds.
    pub source: &'d ::serde_json::Value,
    /// The `_version` that source was written under, which is what a hit reports.
    pub version: u64,
    /// The `_routing` the write that stored the document named, which is what decides the
    /// shard it sits on ([`super::ingest::IndexedDocument::routing`]); `None` for a document
    /// routed by its id.
    pub routing: Option<&'d str>,
}
