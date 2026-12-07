// SPDX-License-Identifier: CC0-1.0

//! WHAT a meeting answers for ONE `CreateAttendeeRequestItem` — the per-item attendee
//! admission rule, stated here once for the three operations that create attendees.
//!
//! The rule is five steps, in this order:
//!
//! 1. the documented rules on `ExternalUserId` (its character pattern and the reserved
//!    prefix) refuse the item;
//! 2. a capability set the ITEM carries is judged against the MEETING — first against
//!    whether that meeting's attendees' capabilities are its to set at all
//!    ([`StoredMeeting::capability_write_refusal`]), then against its features — BEFORE
//!    this identity's stored attendee is resolved, because the refusal is a fact about the
//!    REQUEST and not about what the meeting already holds ("all API requests that
//!    include …"); an item carrying none asks for no capability write and takes the
//!    meeting's documented defaults;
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
//!
//! The two routes that carry a LIST of items report every outcome the same way, so the loop
//! around the per-item rule is stated once too ([`admit_attendees`]): it walks the items,
//! collects the attendees as stored, the ids it minted and the refusals as modelled `Errors`
//! entries ([`AdmittedAttendees`]), and leaves each handler only the store failure to lift
//! into its own error enum ([`MeetingAbsentForList`]).
//!
//! # Before any item is admitted: the REQUEST
//!
//! The five steps judge ONE item against a meeting. A route that carries a LIST of them
//! first judges the list itself ([`attendee_items_refusal`]): the documented
//! `ExternalUserId` rules over every item, and whether the list names one attendee twice.
//! Those are facts about the REQUEST — true before anything is resolved and whatever the
//! meeting holds — so each refuses the WHOLE call and creates nobody, which is what makes
//! a batch all-or-nothing. Only what the MEETING refuses about an item it could otherwise
//! admit (a capability set its features forbid) is reported per item in `Errors` while the
//! rest of the request is served.

use super::*;

/// How a request whose list of attendee items names the same attendee more than once is
/// refused.
///
/// `ExternalUserId` is the identity an item names and an idempotency token, so one item per
/// identity is all a list can ask for: a list that repeats one is malformed, and the whole
/// request is refused rather than answered as though the repeat had asked for a second
/// attendee. Entirely FIXED text: neither the repeated identity (the member is
/// `@sensitive`), nor how many times it was repeated, nor the meeting is in it, so the
/// sentence is the same whichever item was repeated.
pub const DUPLICATE_ATTENDEE_ITEMS_MESSAGE: &str =
    "Provided list of attendee items contains duplicates";

/// Why a request's LIST of attendee items cannot be admitted AT ALL — the verdict the two
/// batch creation routes reach before they resolve or mint anything.
///
/// These are facts about the REQUEST rather than about what a meeting holds, so each
/// refuses the WHOLE call: nothing is created for any item, not even the items beside the
/// offending one. What a MEETING refuses about one item it can admit the rest of the
/// request without ([`AttendeeAdmission::Refused`]) and reports in the modelled `Errors`
/// list; the two are different classes of answer and this is the first of them.
#[derive(Debug)]
pub enum AttendeeItemsRefusal {
    /// One item's `ExternalUserId` breaks a rule the model documents on that member — its
    /// character pattern or the reserved prefix — with the modelled `BadRequestException`
    /// already worded ([`external_identifier_refusal`]). The first offending item in list
    /// order is the one reported, so the answer does not depend on how many items break
    /// the rule.
    Invalid(BadRequestException),
    /// The list names the same attendee more than once
    /// ([`DUPLICATE_ATTENDEE_ITEMS_MESSAGE`]).
    Duplicates,
}

/// `None` when every item of `items` may be admitted as far as the REQUEST can say, or why
/// the whole request is refused.
///
/// The two rules in this order: the documented rules on each item's `ExternalUserId`, read
/// over every item in list order, and then whether the list names one attendee twice — the
/// same order the sibling Amazon Chime SDK batch writes read their input rules in (the
/// per-element rule, then the list's own), so the answer to a list that breaks both is the
/// one a client gets for the element.
///
/// Reads nothing of this store and writes nothing: a request refused here is refused
/// before anything is resolved, which is what makes the batch routes all-or-nothing.
pub fn attendee_items_refusal(items: &[CreateAttendeeRequestItem]) -> Option<AttendeeItemsRefusal> {
    if let Some(refusal) = items.iter().find_map(|item| {
        external_identifier_refusal(EXTERNAL_USER_ID_MEMBER, &item.external_user_id)
    }) {
        return Some(AttendeeItemsRefusal::Invalid(refusal));
    }
    let mut named: ::std::collections::HashSet<&str> = ::std::collections::HashSet::new();
    items
        .iter()
        .any(|item| !named.insert(item.external_user_id.as_str()))
        .then_some(AttendeeItemsRefusal::Duplicates)
}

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

/// The store no longer holds the meeting a list was being admitted to, as a CLASS of
/// failure: every caller resolved that meeting before it admitted anything, so each lifts
/// this into the failure its own model declares for a store that no longer holds what the
/// call resolved — the one thing [`admit_attendees`] leaves to the handler. Named apart
/// from the per-ITEM [`AttendeeAdmission::MeetingAbsent`] it is reached through, so a
/// handler's `Err` arm says which of the two it is reading.
#[derive(Debug)]
pub struct MeetingAbsentForList;

/// Everything a meeting answers a LIST of request items with: the per-item rule
/// ([`admit_attendee`]) read over the list, with each outcome collected the one way the
/// routes that carry a list report it.
///
/// The two batch creation routes declare the same three members over the same modelled
/// shapes, so the collection is stated here once rather than in each handler.
#[derive(Debug, Default)]
pub struct AdmittedAttendees {
    /// Each admitted attendee AS STORED, in the order the items were asked for — the only
    /// order a caller can line its request up against (the store keys attendees by
    /// `AttendeeId`, so a later `ListAttendees` pages them in id order instead).
    pub attendees: Vec<Attendee>,
    /// The `AttendeeId`s this call MINTED, which is what the meeting's notification targets
    /// are owed an attendee event for: an item that resolved to an attendee the meeting
    /// already held added nobody, so it contributes none.
    pub minted: Vec<String>,
    /// One entry per item the MEETING refused ([`RefusedAttendee::reported`]), which is the
    /// modelled `Errors` list both routes report such an item in while the rest of the
    /// request is served.
    pub errors: Vec<CreateAttendeeError2>,
}

/// Admit every item of `items` into the meeting `meeting_id` names, under the per-item rule
/// [`admit_attendee`] states, and collect the outcomes as [`AdmittedAttendees`].
///
/// The per-LIST loop of the two routes that carry a list of items, stated once for the same
/// reason the per-ITEM rule is: a change to how an outcome is collected then reaches both,
/// rather than being a promise one copy makes about the other. `features` and `ceiling` are
/// the MEETING's, exactly as [`admit_attendee`] takes them, and the caller has already
/// judged the list itself ([`attendee_items_refusal`]) and the whole request against the
/// ceiling ([`attendee_capacity_refusal`]).
///
/// An item the MEETING refuses does not stop the walk: it is collected into
/// [`AdmittedAttendees::errors`] and the remaining items are admitted regardless. The one
/// outcome that ends it is a store that no longer holds the meeting
/// ([`MeetingAbsentForList`]), which each handler lifts into its own operation's error
/// enum.
pub fn admit_attendees(
    store: &mut ComAmazonawsChimesdkmeetingsChimemeetingssdkserviceState,
    meeting_id: &str,
    features: Option<&MeetingFeaturesConfiguration>,
    ceiling: usize,
    items: impl IntoIterator<Item = CreateAttendeeRequestItem>,
) -> Result<AdmittedAttendees, MeetingAbsentForList> {
    let mut admitted = AdmittedAttendees::default();
    for item in items {
        match admit_attendee(store, meeting_id, features, ceiling, item) {
            AttendeeAdmission::Admitted { attendee, minted } => {
                admitted.attendees.push(attendee);
                // An item that resolved to an attendee the meeting already held minted
                // nothing, so it owes no attendee event.
                admitted.minted.extend(minted);
            }
            AttendeeAdmission::Refused(refused) => {
                admitted.errors.push(refused.reported());
            }
            AttendeeAdmission::MeetingAbsent => return Err(MeetingAbsentForList),
        }
    }
    Ok(admitted)
}

/// Admit `item` into the meeting `meeting_id` names, whose features are `features` and
/// whose attendee ceiling is `ceiling` ([`attendee_ceiling`]).
///
/// The five steps of the module documentation, in that order. The features and the
/// ceiling are the MEETING's, so the caller reads them from the stored meeting (or, for
/// the meeting it is creating in the same call, from the request that creates it) — never
/// from the item.
///
/// Whether the meeting's attendees' capability set is the meeting's to write at all is read
/// HERE, from the stored meeting ([`StoredMeeting::capability_write_refusal`]), rather than
/// handed in by the caller: that way no creation route can admit a capability set an update
/// of the same attendee would refuse.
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

    // The MEETING the item is to be admitted to, resolved before the item's capability set
    // is judged: BOTH halves of that judgement are facts about the meeting — whether its
    // attendees' capability set is this meeting's to write at all, and which sets its
    // features admit — and an item cannot be judged against a meeting the store does not
    // hold.
    let Some(stored) = store.meetings.get(meeting_id) else {
        return AttendeeAdmission::MeetingAbsent;
    };

    // (2) A capability set the item CARRIES, judged against the meeting before anything
    // about the identity it names is resolved. Whether the set may be written at all comes
    // first — the one verdict every operation that writes an attendee's capability set
    // reads ([`StoredMeeting::capability_write_refusal`]), so a create cannot install a set
    // an update may not — and only then is the value judged against the meeting's features.
    // An item carrying NO set asks for no capability write: it takes the meeting's
    // documented defaults, which are the meeting's own and not the caller's, so every
    // meeting admits it.
    let capabilities = match item.capabilities {
        Some(requested) => {
            if let Some(refusal) = stored.capability_write_refusal() {
                return AttendeeAdmission::Refused(RefusedAttendee {
                    external_user_id: item.external_user_id,
                    refusal: AttendeeRefusal::BadRequest(refusal),
                });
            }
            match capability_problem(&requested, features) {
                Some(problem) => {
                    return AttendeeAdmission::Refused(RefusedAttendee {
                        external_user_id: item.external_user_id,
                        refusal: AttendeeRefusal::BadRequest(bad_request(problem)),
                    });
                }
                None => requested,
            }
        }
        None => default_capabilities(features),
    };

    // (3) The identity's stored attendee, when the meeting already holds one.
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
