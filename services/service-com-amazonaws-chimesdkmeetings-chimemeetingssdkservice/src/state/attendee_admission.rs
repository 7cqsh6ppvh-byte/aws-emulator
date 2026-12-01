// SPDX-License-Identifier: CC0-1.0

//! WHAT a meeting answers for ONE `CreateAttendeeRequestItem` — the per-item attendee
//! admission rule, stated here once for the three operations that create attendees.
//!
//! The rule is five steps, in this order:
//!
//! 1. the documented rules on `ExternalUserId` (its character pattern and the reserved
//!    prefix) refuse the item;
//! 2. a capability set the ITEM carries is judged against the MEETING's features, BEFORE
//!    this identity's stored attendee is resolved, because the refusal is a fact about the
//!    REQUEST and not about what the meeting already holds ("all API requests that
//!    include …"); an item carrying none takes the meeting's documented defaults;
//! 3. `ExternalUserId` is an idempotency token, so an identity the meeting already holds
//!    an attendee for is answered with THAT attendee and nothing is minted — and a set
//!    this item carried does not replace the one the attendee holds, since changing those
//!    is `UpdateAttendeeCapabilities`;
//! 4. the meeting's attendee ceiling refuses the item that would take it past it, so no
//!    path mints an attendee a meeting's quota does not admit. The ceiling limits the
//!    MEETING rather than an item, so a batch judges its WHOLE request against it before
//!    anything is minted ([`attendee_capacity_refusal`]) and refuses the batch as a whole;
//!    that verdict leaves this step with nothing to refuse, so it is what keeps the
//!    guarantee true for the single-item route and for any later caller of this rule;
//! 5. the `AttendeeId` and the `JoinToken` are minted, the record is inserted, and what
//!    the STORE holds is what is answered.
//!
//! One function for the three routes is the point: `CreateAttendee`,
//! `BatchCreateAttendee` and `CreateMeetingWithAttendees` each used to carry their own
//! copy of these steps, and the ORDER of steps 2 and 3 is exactly what each copy's
//! comment promised the other two also followed — a promise nothing enforced. One item
//! now gets one answer whichever of the three it was sent through, and a change to the
//! rule reaches all three.
//!
//! What stays with the handler is only what differs between the routes: whether a refusal
//! is reported as an entry of the modelled `Errors` list or fails the whole call
//! ([`RefusedAttendee`]), whether the whole request was judged against the ceiling before
//! anything was minted, and which operation's error enum a store failure is lifted into.

use super::*;

/// What a meeting answers for one request item, as a CLASS of answer rather than one
/// operation's output shape: the three creation routes declare three output and three
/// error enums over the same modelled shapes, so each lifts this into its own.
#[derive(Debug)]
pub enum AttendeeAdmission {
    /// The meeting admits the item: `attendee` is the record the STORE holds for the
    /// identity it named, and `minted` carries the `AttendeeId` when this call minted
    /// one — the attendee it ADDED, which is what the meeting's notification targets are
    /// owed an attendee event for. An item that resolved to an attendee the meeting
    /// already held added nobody, so it mints nothing and carries `None`.
    Admitted {
        /// The attendee as stored.
        attendee: Attendee,
        /// The `AttendeeId` this call minted, or `None` when it minted none.
        minted: Option<String>,
    },
    /// The meeting cannot admit the item, with the refusal already worded.
    Refused(RefusedAttendee),
    /// The store holds no meeting under the id the item was to be admitted to, so the
    /// item cannot be judged at all. Every caller resolves the meeting before it admits
    /// anything, so each lifts this into the failure its own model declares for a store
    /// that no longer holds what the call resolved.
    MeetingAbsent,
}

/// One refused item: the `ExternalUserId` it named and why the meeting refused it.
#[derive(Debug)]
pub struct RefusedAttendee {
    /// The `ExternalUserId` the item carried, which the modelled `Errors` entry names the
    /// refused item by.
    external_user_id: String,
    /// The refusal itself.
    refusal: AttendeeRefusal,
}

/// Why a meeting refused one item, as the CLASS of modelled exception the refusal is,
/// carrying the payload already worded in the one place this service words it.
#[derive(Debug)]
pub enum AttendeeRefusal {
    /// `BadRequestException` (HTTP 400): the item's own members break a documented rule.
    BadRequest(BadRequestException),
    /// `LimitExceededException` (HTTP 400): the meeting is at its attendee ceiling.
    LimitExceeded(LimitExceededException),
}

impl RefusedAttendee {
    /// This refusal as an entry of the modelled `Errors` list, which is how the two batch
    /// creation paths report it: the `ExternalUserId` the caller sent, the `Code` of the
    /// modelled exception the refusal corresponds to, and why.
    #[must_use]
    pub fn reported(self) -> CreateAttendeeError2 {
        let (error_code, error_message) = match self.refusal {
            AttendeeRefusal::BadRequest(payload) => (payload.code, payload.message),
            AttendeeRefusal::LimitExceeded(payload) => (payload.code, payload.message),
        };
        CreateAttendeeError2 {
            external_user_id: Some(self.external_user_id),
            error_code,
            error_message,
        }
    }

    /// This refusal as the modelled exception a single-item create FAILS with, for the
    /// route that carries one item and so has no `Errors` list to report it in.
    #[must_use]
    pub fn refusal(self) -> AttendeeRefusal {
        self.refusal
    }
}

/// Admit `item` into the meeting `meeting_id` names, whose features are `features` and
/// whose attendee ceiling is `ceiling` ([`attendee_ceiling`]).
///
/// The five steps of the module documentation, in that order. The features and the
/// ceiling are the MEETING's, so the caller reads them from the stored meeting (or, for
/// the meeting it is creating in the same call, from the request that creates it) — never
/// from the item.
///
/// Writes nothing when it refuses: a refused item leaves the meeting exactly as it was.
pub fn admit_attendee(
    store: &mut ComAmazonawsChimesdkmeetingsChimemeetingssdkserviceState,
    meeting_id: &str,
    features: Option<&MeetingFeaturesConfiguration>,
    ceiling: usize,
    item: CreateAttendeeRequestItem,
) -> AttendeeAdmission {
    // (1) The documented rules on `ExternalUserId` — its character pattern and the
    // reserved prefix.
    if let Some(refusal) =
        external_identifier_refusal(EXTERNAL_USER_ID_MEMBER, &item.external_user_id)
    {
        return AttendeeAdmission::Refused(RefusedAttendee {
            external_user_id: item.external_user_id,
            refusal: AttendeeRefusal::BadRequest(refusal),
        });
    }

    // (2) A capability set the item carries, judged against the meeting's features before
    // anything about the identity it names is resolved. An item carrying none takes the
    // documented defaults, which are a fact about the meeting too.
    let capabilities = match item.capabilities {
        Some(requested) => match capability_problem(&requested, features) {
            Some(problem) => {
                return AttendeeAdmission::Refused(RefusedAttendee {
                    external_user_id: item.external_user_id,
                    refusal: AttendeeRefusal::BadRequest(bad_request(problem)),
                });
            }
            None => requested,
        },
        None => default_capabilities(features),
    };

    // (3) The identity's stored attendee, when the meeting already holds one.
    let Some(stored) = store.meetings.get(meeting_id) else {
        return AttendeeAdmission::MeetingAbsent;
    };
    if let Some(existing) = stored.attendee_with_external_user_id(&item.external_user_id) {
        return AttendeeAdmission::Admitted {
            attendee: existing.clone(),
            minted: None,
        };
    }

    // (4) This item would add ONE attendee, and the ceiling counts the attendees the
    // meeting already holds.
    if let Some(refusal) = attendee_capacity_refusal(stored.attendees.len(), 1, ceiling) {
        return AttendeeAdmission::Refused(RefusedAttendee {
            external_user_id: item.external_user_id,
            refusal: AttendeeRefusal::LimitExceeded(refusal),
        });
    }

    // (5) Mint, insert, and answer with the record the store holds.
    let attendee_id = store.mint_attendee_id(meeting_id);
    let join_token = store.mint_join_token(meeting_id, &attendee_id);
    let attendee = Attendee {
        // Server-owned: the id and the join token are minted here.
        attendee_id: Some(attendee_id.clone()),
        join_token: Some(join_token),
        // Caller-owned, or the documented default.
        external_user_id: Some(item.external_user_id),
        capabilities: Some(capabilities),
    };
    let Some(stored) = store.meetings.get_mut(meeting_id) else {
        return AttendeeAdmission::MeetingAbsent;
    };
    // The record the MAP holds, read back through the entry the insert went into, so this
    // answer cannot report an attendee the store does not hold. The id was minted unused,
    // so the entry is the one just inserted.
    let stored_attendee = stored
        .attendees
        .entry(attendee_id.clone())
        .or_insert(attendee)
        .clone();
    AttendeeAdmission::Admitted {
        attendee: stored_attendee,
        minted: Some(attendee_id),
    }
}
