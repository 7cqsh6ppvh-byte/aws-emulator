Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: b10bf7fe499e7585ae08645fb67770744205210e

# The whole-batch attendee-capacity gate counts items the meeting will refuse, so a batch that fits is rejected with LimitExceededException

_Filed: 2026-12-07T00:30:12Z_
_Operation: BatchCreateAttendee | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `b10bf7fe499e7585ae08645fb67770744205210e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`BatchCreateAttendee` judges its whole request against the meeting's attendee ceiling BEFORE anything is minted, and computes the number of places the request needs with `crate::state::attendees_to_admit` over EVERY item's `ExternalUserId`. That count includes items the meeting is going to refuse on capability grounds — an item whose `Capabilities` the meeting's `MeetingFeatures` forbid — even though `crate::state::admit_attendee` adds no attendee for such an item.

The consequence is that a batch whose admissible items fit comfortably under the ceiling is refused AS A WHOLE with the modelled `LimitExceededException` (HTTP 400), nothing is created for ANY item, and the per-item refusals the modelled `Errors` list exists for are never reported at all.

Concretely, on a meeting created with `MeetingFeatures: {Attendee: {MaxCount: 1}, Content: {MaxResolution: "None"}}` and holding no attendees, a two-item batch — item A with no `Capabilities` (which takes the documented defaults and is admissible) and item B with `Capabilities.Content = "SendReceive"` (which `capability_problem` refuses for exactly that meeting) — is counted as `incoming = 2 > ceiling = 1` and answered 400 `LimitExceededException`. By the crate's own stated division of answers, it should be 200 with `Attendees = [A]` and `Errors = [B]`: one place was needed and one was available.

This also inverts, for the batch route only, the ORDER the crate states the per-item rule in: the capability judgement is step 2 and the ceiling step 4, which is exactly how the single-item `CreateAttendee` route answers the same pair of facts (it returns `BadRequestException` for the capability set, never `LimitExceededException`).

`CreateMeetingWithAttendees` carries the identical precheck (`src/ops/create_meeting_with_attendees.rs:303-321`, `attendee_capacity_refusal(0, incoming, ceiling)` over every item), so the same root cause reaches that route too (reachable with `Attendee.MaxCount: 1` and two items, one of them capability-refused).

Note this does NOT ask for the whole-batch gate to be removed: a batch whose ADMISSIBLE items would carry the meeting past the ceiling must still be refused as a whole, as the fixed issue 20261128T191450Z established. Only items the meeting is about to refuse should stop occupying a place in the count.

## Evidence

The rule the code breaks — `src/state/attendee_admission.rs:44-48` (module doc, "# Before any item is admitted: the REQUEST"):
```
//! Those are facts about the REQUEST — true before anything is resolved and whatever the
//! meeting holds — so each refuses the WHOLE call and creates nobody, which is what makes
//! a batch all-or-nothing. Only what the MEETING refuses about an item it could otherwise
//! admit (a capability set its features forbid) is reported per item in `Errors` while the
//! rest of the request is served.
```
and the ORDER the same module states for one item — `src/state/attendee_admission.rs:10-21`:
```
//! 2. a capability set the ITEM carries is judged against the MEETING's features, BEFORE
//!    this identity's stored attendee is resolved, ...
//! 4. the meeting's attendee ceiling refuses the item that would take it past it, ...
```

The helper whose own doc says it counts only what would be ADDED — `src/state.rs:500-517`:
```
/// How many attendees a call naming `external_user_ids` would ADD to a meeting for which
/// `already_held` answers whether an identity already has an attendee.
...
pub fn attendees_to_admit<'a>(
    external_user_ids: impl IntoIterator<Item = &'a str>,
    already_held: impl Fn(&str) -> bool,
) -> usize {
    external_user_ids
        .into_iter()
        .filter(|external_user_id| !already_held(external_user_id))
        .collect::<std::collections::BTreeSet<&str>>()
        .len()
}
```
The only exclusion it offers is `already_held`; there is no way for it to drop an item the meeting is about to refuse.

The caller that feeds it EVERY item and then fails the whole call — `src/ops/batch_create_attendee.rs:232-249`:
```
        let incoming = crate::state::attendees_to_admit(
            input
                .attendees
                .iter()
                .map(|item| item.external_user_id.as_str()),
            |external_user_id| {
                meeting
                    .attendee_with_external_user_id(external_user_id)
                    .is_some()
            },
        );
        if let Some(refusal) =
            crate::state::attendee_capacity_refusal(meeting.attendees.len(), incoming, ceiling)
        {
            return Err(
                BatchCreateAttendeeErrorModeled::LimitExceededException(refusal).into(),
            );
        }
```
while the loop below it states the behaviour that never runs for those items — `src/ops/batch_create_attendee.rs:267-271`:
```
            // identity's stored attendee, then the ceiling, then the mint. An item the
            // MEETING refuses does NOT fail the call: the modelled `Errors` list is what
            // reports it, naming the `ExternalUserId` the caller sent, the error code of
            // the modelled exception that refusal corresponds to, and why — while the rest
            // of the batch is served.
```

The item that adds nobody — `src/state/attendee_admission.rs:209-220` (a refused capability set returns before any mint):
```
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
```

The same precheck in the sibling create route — `src/ops/create_meeting_with_attendees.rs:310-321`:
```
        let incoming = crate::state::attendees_to_admit(
            input
                .attendees
                .iter()
                .map(|item| item.external_user_id.as_str()),
            |_| false,
        );
        if let Some(refusal) = crate::state::attendee_capacity_refusal(0, incoming, ceiling) {
            return Err(
                CreateMeetingWithAttendeesErrorModeled::LimitExceededException(refusal).into(),
            );
        }
```

Test coverage: the ceiling rule is pinned by `tests/all/batch_create_attendee.rs:1013-1024` `a_batch_past_the_attendee_ceiling_is_refused_as_a_whole`, whose rows vary only "where the ceiling comes from … how many places are left … how many items the batch carries … whether the batch fits exactly, overshoots by one or overshoots by many" (`:1018-1023`) — every row's items are admissible, so no row mixes a capability-refused item with a near-ceiling meeting. The per-item capability refusal is pinned separately (`tests/all/capability_refusal_message.rs`, `tests/all/batch_create_attendee.rs`) on meetings whose ceiling is not in play. The combination is untested, so nothing pins the current answer.

## Steps to Reproduce

1. CreateMeeting(ClientRequestToken='tok-mix', MediaRegion='us-east-1', ExternalMeetingId='ext-mix', MeetingFeatures={'Attendee': {'MaxCount': 1}, 'Content': {'MaxResolution': 'None'}}) and note the MeetingId.
2. BatchCreateAttendee(MeetingId=<the id>, Attendees=[{'ExternalUserId': 'user-ok'}, {'ExternalUserId': 'user-bad', 'Capabilities': {'Audio': 'SendReceive', 'Video': 'SendReceive', 'Content': 'SendReceive'}}]).
3. Observe HTTP 400 LimitExceededException 'Exceeded maximum number of attendees (1) in a meeting' and ListAttendees(MeetingId=<the id>) returning an empty list — nothing was created and no Errors entry was reported for 'user-bad'.
4. Contrast with the single-item route on the same meeting: CreateAttendee(MeetingId=<the id>, ExternalUserId='user-bad', Capabilities={'Audio':'SendReceive','Video':'SendReceive','Content':'SendReceive'}) answers 400 BadRequestException about the content capability (the capability check is applied before the ceiling), and CreateAttendee(MeetingId=<the id>, ExternalUserId='user-ok') then succeeds, filling the one place the batch claimed it could not find.
5. Same shape for CreateMeetingWithAttendees: ClientRequestToken='tok-mix-2', MeetingFeatures={'Attendee': {'MaxCount': 1}, 'Content': {'MaxResolution': 'None'}}, Attendees=[{'ExternalUserId':'user-ok'}, {'ExternalUserId':'user-bad','Capabilities':{'Audio':'SendReceive','Video':'SendReceive','Content':'SendReceive'}}] — observe 400 LimitExceededException and no meeting created at all.
