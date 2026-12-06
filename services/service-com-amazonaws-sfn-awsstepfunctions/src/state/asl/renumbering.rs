// SPDX-License-Identifier: CC0-1.0

//! How a walk MOVES the ids of the history events it has already recorded, and what that
//! does to a diagnosis that names one of them.
//!
//! One concern of the interpreter, held in one file. A walk does not record its events in
//! the order — nor always in the number — the history reports them: the branches of a
//! `Parallel` state "run concurrently", so what each recorded is merged into one
//! clock-ordered run of the list ([`Interpreter::interleave_branch_events`]), and a state
//! whose concurrent work failed cuts back what its stopped units had already recorded
//! ([`Interpreter::abort_units`]). A diagnosis is worded WHILE that span is being recorded,
//! so the id it names has to move with the event it points at.

use std::collections::BTreeSet;

use super::*;

/// Where one span of a walk's own history events ENDED UP, as the ids they carry: for each
/// event the span held, in the order the walk recorded it in, the id the history now holds
/// it under.
///
/// A diagnosis names the event it was worded for by the id that event carried when the
/// sentence was worded ([`DiagnosedState`]), and it has to go on naming the failing state's
/// own `StateEntered` event — that id is the only pointer from a failure back into
/// `GetExecutionHistory`. Every such sentence is therefore worded again from the id its
/// event carries NOW ([`Renumbered::reword`]).
#[derive(Debug, Clone)]
pub(super) struct Renumbered {
    /// The id the FIRST event of the span carried before it moved: an id of the span is a
    /// position in `now`, counted from here.
    first: i64,
    /// The id each event of the span carries now, in the order the walk recorded them in.
    now: Vec<i64>,
}

impl Renumbered {
    /// The ids `now`, for a span whose first event carried `first`.
    pub(super) fn of(first: i64, now: Vec<i64>) -> Self {
        Self { first, now }
    }

    /// The id the event that carried `was` carries now: `was` itself for an id outside
    /// this span, which nothing here moved.
    fn now_at(&self, was: i64) -> i64 {
        usize::try_from(was.saturating_sub(self.first))
            .ok()
            .and_then(|position| self.now.get(position).copied())
            .unwrap_or(was)
    }

    /// Word `cause` again from the id the event its diagnosis names carries now.
    ///
    /// The frame is used only where it really is what that sentence says
    /// ([`DiagnosedState::words`]), so a cause some other sentence was worded around is
    /// left exactly as it stands — and the sentence is WORDED again rather than edited as
    /// text, so nothing here reads an id back out of a rendered sentence.
    pub(super) fn reword(&self, cause: &mut Option<String>, diagnosed: Option<&mut DiagnosedState>) {
        let Some(diagnosed) = diagnosed else {
            return;
        };
        if !diagnosed.words(cause.as_deref()) {
            return;
        }
        let now = self.now_at(diagnosed.entered_event_id);
        if now == diagnosed.entered_event_id {
            return;
        }
        diagnosed.entered_event_id = now;
        *cause = Some(diagnosed.worded());
    }
}

impl Interpreter<'_> {
    /// Word every diagnosis this walk is carrying again from the ids its events carry
    /// AFTER a span of them moved ([`Renumbered`]): the diagnoses its own history events
    /// hold, and the one the failure in flight carries.
    ///
    /// Both, because the two are the same sentence: the event a failure of a state's own
    /// expression was recorded by carries the bytes the execution reports as its cause
    /// ([`Interpreter::push_evaluation_failure`]), so a reader of the history and a reader
    /// of the execution are told the same thing about the same event — and go on being
    /// told it once the ids have moved.
    pub(super) fn reword_diagnoses(
        &mut self,
        moved: &Renumbered,
        failure: Option<&mut Failure>,
    ) {
        for step in &mut self.steps {
            moved.reword(
                &mut step.details.cause,
                step.details.diagnosed_state.as_deref_mut(),
            );
        }
        if let Some(failure) = failure {
            moved.reword(&mut failure.cause, failure.diagnosed.as_deref_mut());
        }
    }

    /// The id the event this walk recorded at `index` in its own list carries.
    ///
    /// The walk's events are numbered in list order from [`Interpreter::first_event_id`],
    /// and a walk that CONTINUES an execution reports only the steps that follow the point
    /// the reply was applied at ([`Resumed::index`]) — the ones before it were numbered by
    /// the call that suspended the execution — so the numbering starts there.
    pub(super) fn event_id_at(&self, index: usize) -> i64 {
        let reported = index.saturating_sub(self.resumed.map_or(0, |resumed| resumed.index));
        self.first_event_id
            .saturating_add(i64::try_from(reported).unwrap_or(i64::MAX))
    }

    /// Where a cut that DROPS the events at `dropped` leaves the ids of the ones it keeps.
    ///
    /// The events are numbered in list order, so an event the cut keeps moves up into the
    /// ids the dropped ones freed. A dropped event is itself numbered by the id the next
    /// kept event now carries: the cut takes that event's record away with it, so the
    /// history holds nothing under the id it had.
    pub(super) fn cut_renumbering(&self, dropped: &BTreeSet<usize>) -> Renumbered {
        let from = self.resumed.map_or(0, |resumed| resumed.index);
        let mut now: Vec<i64> = Vec::with_capacity(self.steps.len().saturating_sub(from));
        let mut kept = from;
        for index in from..self.steps.len() {
            now.push(self.event_id_at(kept));
            if !dropped.contains(&index) {
                kept += 1;
            }
        }
        Renumbered::of(self.event_id_at(from), now)
    }
}
