// SPDX-License-Identifier: CC0-1.0

//! The SCROLL contexts a domain's cluster holds open: what a search that asked to be paged
//! with `scroll=<keep_alive>` left behind, and what each page of `_search/scroll` advances.
//!
//! "The scroll operation allows you to request an unlimited number of results": a search
//! carrying `scroll` answers its first page and a `_scroll_id`, and each POST of that id
//! answers the NEXT page until one comes back empty — so a client walks a result set larger
//! than the window a single search may answer, and sees each document exactly ONCE.
//!
//! What the context holds is WHICH documents the search selected, in the order it ranked
//! them, and how far the walk has got: the membership is frozen when the search runs, so a
//! document written after it is in no page of that walk — which is what makes the walk a view
//! of the index as the search saw it rather than a repeated query. Each page's hits are read
//! out of the index itself, so a document the cluster no longer holds is simply not answered.
//!
//! A context lives for the keep-alive the page that touched it asked for, and the clock
//! closes it after that ([`Domain::settle_scrolls`]) — nothing sleeps for it. A client that
//! is finished with a walk closes it itself (`DELETE /_search/scroll`), which is what the
//! cluster asks of a client rather than waiting for the keep-alive.

use std::time::{Duration, SystemTime};

use super::Domain;

/// How many scroll contexts one domain may hold open before a search asking for another is
/// refused.
///
/// The engine's own bound of this kind is `search.max_open_scroll_context`, and this is the
/// value this cluster holds it at: every open context holds the identity of every document
/// its search selected in this process's heap until it is closed, so the number of them has
/// to be bounded by a constant rather than by how many searches a client starts.
pub const SCROLL_QUOTA: usize = 20;

/// How many documents ONE scroll context may hold the identity of.
///
/// The emulator's OWN bound on what a single walk may cost this process — the whole point of
/// a scroll is to walk past the result window a single search answers, so the bound is the
/// documents one index may hold ([`super::ingest::INDEX_DOCUMENT_QUOTA`]) rather than that
/// window; a search selecting more than this is paged over the first of them.
pub const MAX_SCROLL_DOCUMENTS: usize = super::ingest::INDEX_DOCUMENT_QUOTA;

/// The longest keep-alive a scroll context is held for, whatever a request asks for.
///
/// The engine's own `search.max_keep_alive` is the bound of this kind; this is the value this
/// cluster holds it at, because a context is heap until it is closed.
pub const MAX_SCROLL_KEEP_ALIVE: Duration = Duration::from_secs(60 * 60);

/// The keep-alive a request that names none asks for, which is the span the engine's own
/// scroll default is stated in.
pub const DEFAULT_SCROLL_KEEP_ALIVE: Duration = Duration::from_secs(60);

/// One scroll context: the documents the search selected, how far the walk has got, and when
/// the clock closes it.
#[derive(Debug, Clone)]
pub struct ScrollContext {
    /// The `_scroll_id` the cluster minted for this walk, which is how a client addresses it.
    pub scroll_id: String,
    /// The documents the search selected, in the order it ranked them — the walk's own
    /// sequence, frozen when the search ran.
    pub selected: Vec<ScrolledDocument>,
    /// How many of them the walk has already answered, which is where the next page starts.
    pub answered: usize,
    /// How many hits one page of this walk carries: the `size` the search asked for.
    pub size: usize,
    /// How many documents the query selected in all, which every page reports as the total.
    pub total: usize,
    /// The greatest score among the documents the search selected, which every page of the
    /// walk reports as its `max_score` — the walk answers one ranked result set.
    pub max_score: Option<f64>,
    /// When the clock closes this context: the instant the keep-alive the last page asked
    /// for runs out.
    pub expires_at: SystemTime,
}

/// One document of a scroll's frozen sequence: where it lives and what it scored.
#[derive(Debug, Clone)]
pub struct ScrolledDocument {
    /// The index holding it, which is what the hit reports as its `_index`.
    pub index_name: String,
    /// Its `_id`.
    pub id: String,
    /// The `_score` the search computed for it, which the hit carries unchanged: a page of a
    /// walk reports the ranking the search took, not a new one.
    pub score: f64,
}

impl ScrollContext {
    /// The documents the next page of this walk answers, moving the walk past them.
    ///
    /// A walk whose documents are all answered reports NO document, which is how a client
    /// knows it is finished — and asking again reports none again rather than starting over.
    pub fn next_page(&mut self, now: SystemTime, keep_alive: Duration) -> Vec<ScrolledDocument> {
        let from = self.answered.min(self.selected.len());
        let to = from.saturating_add(self.size).min(self.selected.len());
        self.answered = to;
        // The page a client took keeps the walk open for the keep-alive it asked for, which
        // is what lets a long walk outlive the span its first page named.
        self.expires_at = now
            .checked_add(keep_alive.min(MAX_SCROLL_KEEP_ALIVE))
            .unwrap_or(now);
        self.selected.get(from..to).unwrap_or_default().to_vec()
    }
}

impl Domain {
    /// Close the scroll contexts whose keep-alive has run out by `now`.
    ///
    /// The only write a reporting call makes about this domain's scrolls, and it writes only
    /// what was already owed at the same instant had nobody called: a context nobody paged
    /// within its keep-alive is closed, which is what the engine does with one.
    pub(crate) fn settle_scrolls(&mut self, now: SystemTime) {
        self.scrolls.retain(|_, context| now < context.expires_at);
    }
}
