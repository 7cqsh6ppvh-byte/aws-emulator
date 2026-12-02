// SPDX-License-Identifier: CC0-1.0

//! WHICH refusal a call that addresses ONE attendee by `AttendeeId` inside the meeting its
//! path names earns, and in which ORDER the two facts behind it are read — stated here
//! once for the three operations that address an attendee that way (`GetAttendee`,
//! `DeleteAttendee`, `UpdateAttendeeCapabilities`).
//!
//! An `AttendeeId` is minted by this service and belongs to exactly ONE meeting, so a
//! request carrying a pair of ids states a membership claim this store can settle on its
//! own. The order it is settled in is the rule:
//!
//! 1. the store holds that attendee under a meeting OTHER than the one named: the PAIRING
//!    is what is refused — the modelled `ForbiddenException` (HTTP 403, "The client is
//!    permanently forbidden from making the request") worded by
//!    [`attendee_not_in_meeting`] — and it is refused whether or not the named
//!    `MeetingId` resolves, since a meeting this store does not hold cannot turn a pairing
//!    the service refuses permanently into a resource the caller should go looking for;
//!    that is why the ATTENDEE is resolved before the meeting;
//! 2. no meeting here holds that attendee and the named meeting is not held either: the
//!    only fact the request established is a `MeetingId` this store cannot resolve, which
//!    is the modelled `NotFoundException` (HTTP 404) the store words for an absent meeting
//!    ([`ComAmazonawsChimesdkmeetingsChimemeetingssdkserviceState::meeting_absent`]) —
//!    and that sentence still tells an id that never named a meeting from one that ended;
//! 3. the named meeting IS held and holds no attendee under that id — never created there,
//!    or removed by `DeleteAttendee`: the pairing again, so an attendee that is gone for
//!    good reads the same whichever way it came to be outside the meeting.
//!
//! Reading only: nothing here writes, so the three operations' refusals cost the caller
//! after them nothing.

use super::*;

/// Why a call naming one `AttendeeId` inside one `MeetingId` cannot be served, as the
/// CLASS of modelled exception the refusal is, carrying the payload already worded in the
/// one place this service words it.
///
/// The three operations declare three error enums over the same two modelled shapes, so
/// each lifts this into its own; both shapes are declared by all three
/// (`smithy_query(query="operation",operation="GetAttendee,DeleteAttendee,UpdateAttendeeCapabilities")`).
#[derive(Debug)]
pub enum AddressedAttendeeRefusal {
    /// `ForbiddenException` (HTTP 403): the attendee the request named is not in the
    /// meeting it named.
    NotInMeeting(ForbiddenException),
    /// `NotFoundException` (HTTP 404): the request named a meeting this store does not
    /// hold, and no meeting here holds the attendee either.
    MeetingAbsent(NotFoundException),
}

impl ComAmazonawsChimesdkmeetingsChimemeetingssdkserviceState {
    /// The attendee `attendee_id` names INSIDE the meeting `meeting_id` names, or the
    /// refusal that pair earns — the module's rule, in its order.
    ///
    /// The attendee is reached through its meeting, so one meeting's `AttendeeId` never
    /// resolves through another's.
    pub fn addressed_attendee(
        &self,
        meeting_id: &str,
        attendee_id: &str,
    ) -> Result<&Attendee, AddressedAttendeeRefusal> {
        if let Some(attendee) = self
            .meetings
            .get(meeting_id)
            .and_then(|meeting| meeting.attendees.get(attendee_id))
        {
            return Ok(attendee);
        }
        // Steps (1) and (3): the attendee belongs to another meeting, or the named meeting
        // is one this store holds and holds no attendee under that id. Either way what the
        // request got wrong is the PAIRING, and the two read alike to a caller: the
        // attendee it named is not reachable through the meeting it named, for good.
        if self.holds_attendee_outside(attendee_id, meeting_id)
            || self.meetings.contains_key(meeting_id)
        {
            return Err(AddressedAttendeeRefusal::NotInMeeting(
                attendee_not_in_meeting(attendee_id, meeting_id),
            ));
        }
        // Step (2): nothing about the attendee is known here, so the absent meeting is the
        // only fact there is to report.
        Err(AddressedAttendeeRefusal::MeetingAbsent(
            self.meeting_absent(meeting_id),
        ))
    }

    /// The refusal the pair earns, or `None` when the meeting holds that attendee — the
    /// form the two operations that go on to WRITE read the rule through, since they
    /// re-reach the record through the guard mutably once it is settled.
    pub fn addressed_attendee_refusal(
        &self,
        meeting_id: &str,
        attendee_id: &str,
    ) -> Option<AddressedAttendeeRefusal> {
        self.addressed_attendee(meeting_id, attendee_id).err()
    }

    /// Whether this store holds `attendee_id` in a meeting that is not `meeting_id`.
    ///
    /// The scan is over the meetings themselves rather than a second index, so it cannot
    /// disagree with the attendee each meeting holds; both stores it walks are bounded
    /// ([`MAX_MEETINGS`] meetings, [`attendee_ceiling`] attendees each).
    fn holds_attendee_outside(&self, attendee_id: &str, meeting_id: &str) -> bool {
        self.meetings.iter().any(|(id, meeting)| {
            id != meeting_id && meeting.attendees.contains_key(attendee_id)
        })
    }
}
