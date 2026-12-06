// SPDX-License-Identifier: CC0-1.0

//! The SELECTION over the automation-EVENT store one request names, and what
//! makes such a selection refusable.
//!
//! The two operations that report over the event store — `ListAutomationEvents`,
//! which reports the selected events one by one, and
//! `ListAutomationEventSummaries`, which groups the very same set by
//! `eventStatus` — select by the same four things: the retrieval scope the
//! caller's standing gives it
//! ([`ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState::retrievable_events`]),
//! the half-open time window, the `filters` and the `organizationalUnitIds`
//! restriction. So the selection lives here once, exactly as the preview
//! selection both preview operations read lives in [`super::previewed_actions`],
//! and what makes a selection refusable is judged here once as well
//! ([`EventSelection::resolve`], this store's
//! [`super::preview_selection_violation`]): a request one event operation cannot
//! evaluate is one the other cannot evaluate either, and the two cannot drift
//! apart over which events they report, which requests they refuse or how they
//! word the refusal.
//!
//! The window bounds reach the two operations under different member names and
//! different modelled types — `startTimeInclusive`/`endTimeExclusive` as
//! `timestamp`, `startDateInclusive`/`endDateExclusive` as `String`
//! (`smithy_query(query="operation",operation="ListAutomationEvents,ListAutomationEventSummaries")`)
//! — so a bound is handed over as the request spells it ([`WindowBound`]) and
//! the reading, like every other clause, happens here: both operations judge one
//! window alike however their members are typed.

use std::time::SystemTime;

use super::{
    canonical_filters, canonical_membership, constraint_report, effective_window_start,
    event_matches_filters, filters_violation, instant_key, page_fingerprint, parse_date_member,
    row_is_in_organizational_units, time_range_is_valid, within_window,
    ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
    OrganizationHierarchy, StoredEvent, DATE_MEMBER_REQUIREMENT, INVALID_TIME_RANGE_MESSAGE,
};
use crate::ops::types::AutomationEventFilter;

/// One bound of an automation-event query's window, as the request that carries
/// it spells it.
///
/// The two event operations take their bounds under different modelled types, so
/// what they have in common is the INSTANT a bound names: a bound the model types
/// as `timestamp` arrives already read, and one typed as `String` arrives as the
/// text a caller sent and is read here.
#[derive(Debug, Clone, Copy)]
pub enum WindowBound<'req> {
    /// A bound the model types as `timestamp`: the generated request walk has
    /// already read it into the instant it names, and refused text that names
    /// none before the handler ran.
    Instant(Option<::aws_smithy_types::DateTime>),
    /// A bound the model types as a plain `String`: the framework hands it over
    /// unparsed, so it is read here ([`parse_date_member`]) and text that names
    /// no instant is refused on `member` rather than ignored, which would report
    /// over a window the caller did not ask for.
    Text {
        /// The input member the bound arrived in, which its refusal names.
        member: &'req str,
        /// The text the request carried, or `None` when it named no bound.
        value: Option<&'req str>,
    },
}

impl WindowBound<'_> {
    /// The instant this bound names, or the service's validation report for text
    /// that names none ([`constraint_report`], which echoes no request value).
    fn read(self) -> Result<Option<::aws_smithy_types::DateTime>, String> {
        match self {
            Self::Instant(at) => Ok(at),
            Self::Text {
                member,
                value: Some(text),
            } => parse_date_member(text)
                .map(Some)
                .ok_or_else(|| constraint_report(member, DATE_MEMBER_REQUIREMENT)),
            Self::Text { value: None, .. } => Ok(None),
        }
    }
}

/// What ONE automation-event query selects by: the request's `filters`, its
/// `organizationalUnitIds` restriction and the bounds of its time window, read
/// as instants.
///
/// Borrowed from the request the handler was handed, so building one copies
/// nothing and a handler keeps naming its own input members; the selection is
/// what reads them.
#[derive(Debug, Clone, Copy)]
pub struct EventSelection<'req> {
    /// The filters every selected event must satisfy
    /// ([`event_matches_filters`]).
    filters: &'req [AutomationEventFilter],
    /// The OUs and organization roots the request restricts the selection to, or
    /// `None` when it restricts nothing.
    organizational_unit_ids: Option<&'req [String]>,
    /// The inclusive start of the window the request asked for, before the
    /// retrieval floor is applied to it ([`Self::window_start`]).
    start: Option<::aws_smithy_types::DateTime>,
    /// The exclusive end of the window the request asked for.
    end: Option<::aws_smithy_types::DateTime>,
}

impl<'req> EventSelection<'req> {
    /// The selection a request names, or the service's report of why it cannot
    /// be evaluated — the ONE judgement both operations that report over the
    /// event store make about a request, so neither can refuse what the other
    /// serves or word one refusal differently.
    ///
    /// The clauses are ordered from the narrowing members outwards: the filters
    /// that select the events, then the bounds of the window they are selected
    /// inside, each as the request spells it, then the window those bounds
    /// describe.
    ///
    /// * a filter carrying no value states a condition nothing satisfies, and so
    ///   does a filter carrying a value its member documents as not valid for
    ///   the dimension it selects on; the protocol boundary admits both
    ///   ([`filters_violation`]);
    /// * a bound naming no instant is refused on its own member
    ///   ([`WindowBound::read`]);
    /// * a window whose exclusive end does not come after its start can hold no
    ///   event at all, so it is refused rather than reported over as an empty
    ///   window the caller cannot have meant ([`time_range_is_valid`], worded by
    ///   the service's constant [`INVALID_TIME_RANGE_MESSAGE`], which names
    ///   neither bound's value).
    ///
    /// A request naming no filter narrows nothing and one naming no OU restricts
    /// nothing, so neither is refusable.
    pub fn resolve(
        filters: &'req [AutomationEventFilter],
        organizational_unit_ids: Option<&'req [String]>,
        start: WindowBound<'req>,
        end: WindowBound<'req>,
    ) -> Result<Self, String> {
        if let Some(report) = filters_violation(filters) {
            return Err(report);
        }
        let start = start.read()?;
        let end = end.read()?;
        if !time_range_is_valid(start, end) {
            return Err(INVALID_TIME_RANGE_MESSAGE.to_string());
        }
        Ok(Self {
            filters,
            organizational_unit_ids,
            start,
            end,
        })
    }

    /// The exclusive end of the window this selection reports over, or `None`
    /// when the request named none — which is the OPEN end a summary of the
    /// window reports as the instant it was computed at.
    pub fn end(&self) -> Option<::aws_smithy_types::DateTime> {
        self.end
    }

    /// The fingerprint a page token of `operation` carries over this selection:
    /// the operation that issued the token and the whole query the walk was
    /// taken for — the filters, the OU restriction AND both window bounds, since
    /// all of them define the sequence a page is a window onto.
    ///
    /// What it digests is the selection as [`Self::events`] PERFORMS it: the
    /// filters as the selection they perform ([`canonical_filters`]) and the OU
    /// restriction as the membership set it is read by
    /// ([`canonical_membership`]), so another spelling of one selection
    /// continues ONE walk, while a selection that really is different digests
    /// differently. Both event operations select over the same events by the
    /// same members, so the operation name is what keeps their walks apart
    /// ([`page_fingerprint`]).
    pub fn page_fingerprint(&self, operation: &str) -> String {
        page_fingerprint(
            operation,
            &(
                canonical_filters(self.filters),
                self.organizational_unit_ids.map(canonical_membership),
                self.start.map(instant_key),
                self.end.map(instant_key),
            ),
        )
    }

    /// The start of the window this selection reports over at `now`: the LATER
    /// of the requested start and the retrieval floor
    /// ([`effective_window_start`]), so an event created outside the retrieval
    /// window is never reported however far back the caller asks.
    pub fn window_start(&self, now: SystemTime) -> ::aws_smithy_types::DateTime {
        effective_window_start(self.start, now)
    }

    /// The events this selection holds at `now`, in the order the store holds
    /// them: out of the events the caller may RETRIEVE, those created inside the
    /// window, matching every filter, and belonging to an account the OU
    /// restriction covers.
    ///
    /// Before selecting, the status transitions the clock has already made due
    /// are materialised ([`super::EventStore::settle_due`]), so every reader of
    /// the store agrees about each event's status and a status filter selects on
    /// the current one. That is the only write a selection performs, and it was
    /// owed at `now` whether or not anybody read.
    pub fn events<'store>(
        &'store self,
        state: &'store mut ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
        hierarchy: &'store OrganizationHierarchy,
        now: SystemTime,
    ) -> impl Iterator<Item = &'store StoredEvent> + 'store {
        self.events_positioned(state, hierarchy, now)
            .map(|(_, event)| event)
    }

    /// As [`Self::events`], each event with the position the store gave it, for
    /// the listing that PAGES this selection: an event that leaves the selection
    /// between two pages of one walk — evicted, out of the window, in an account
    /// the caller no longer reaches, or dropped by a filter — leaves the events
    /// after it where the walk's token already names them
    /// ([`super::resume_positioned_page`]).
    pub fn events_positioned<'store>(
        &'store self,
        state: &'store mut ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState,
        hierarchy: &'store OrganizationHierarchy,
        now: SystemTime,
    ) -> impl Iterator<Item = (usize, &'store StoredEvent)> + 'store {
        state.events.settle_due(now);
        // The selection itself is a READ of the settled store: the mutable
        // borrow is spent on the settling above, and the walk below holds a
        // shared one for as long as its caller pages it.
        let state: &'store ComAmazonawsComputeoptimizerautomationComputeoptimizerautomationserviceState =
            state;
        let window_start = self.window_start(now);
        let end = self.end;
        state
            .retrievable_events_positioned(hierarchy)
            .filter(move |(_, event)| {
                within_window(event.created_timestamp, Some(window_start), end)
            })
            .filter(move |(_, event)| event_matches_filters(event, self.filters))
            // "The response includes events for accounts in the specified OUs
            // and their child OUs": the restriction is resolved through the
            // organization, the one place this service resolves an OU to the
            // accounts beneath it.
            .filter(move |(_, event)| {
                row_is_in_organizational_units(
                    hierarchy,
                    Some(event.account_id.as_str()),
                    self.organizational_unit_ids,
                )
            })
    }
}
