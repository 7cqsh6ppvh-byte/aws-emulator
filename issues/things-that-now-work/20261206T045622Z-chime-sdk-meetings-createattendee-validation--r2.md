Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 859a4b73be1c9f6de7dc18eb82718ba58c28f91d

# Attendee creation skips the replica capability-write refusal the crate declares for every capability write

_Filed: 2026-12-06T04:56:22Z_
_Operation: CreateAttendee | Class: validation_

> _Note: this issue was identified against the code base at commit `859a4b73be1c9f6de7dc18eb82718ba58c28f91d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The crate states ONE rule for whether an attendee's capability set may be written at all: a meeting created with `PrimaryMeetingId` is a replica, and its attendees' capabilities are not the replica's to set. `UpdateAttendeeCapabilities` and `BatchUpdateAttendeeCapabilitiesExcept` both read that verdict (`StoredMeeting::capability_write_refusal`) and refuse with the modelled `BadRequestException`. The three attendee-CREATION routes — `CreateAttendee`, `BatchCreateAttendee` and `CreateMeetingWithAttendees` — all go through `crate::state::admit_attendee`, which takes the request item's `Capabilities` and writes them onto the stored attendee without ever reading that verdict.

The result is that the same capability set is accepted by one path and refused by another on the SAME replica meeting: `CreateAttendee(MeetingId=<replica>, ExternalUserId=u, Capabilities={Audio:Send,Video:Send,Content:None})` stores that set and answers 200, while `UpdateAttendeeCapabilities` with exactly that set on exactly that attendee answers 400 "Cannot set capabilities for replica meeting attendees". The state module's own documentation says the opposite holds ("every operation that writes an attendee's capability set reads this one verdict"), so one of the two paths is wrong by the crate's own statement, and the stored replica attendee ends up holding a set no update call could have installed.

## Evidence

The rule, and the claim that every capability write reads it — `src/state.rs:657-669`:
```
    /// The refusal a call that would set this meeting's attendees' capabilities earns, or
    /// `None` when the meeting is one whose capabilities may be set.
    ///
    /// A replica's attendees take their media from the primary ([`is_replica`]), so the
    /// capability set is not the replica's to write; every operation that writes an
    /// attendee's capability set reads this one verdict, so a batch cannot set what a
    /// single-attendee update may not.
    pub fn capability_write_refusal(&self) -> Option<BadRequestException> {
        self.is_replica()
            .then(|| bad_request(REPLICA_CAPABILITIES_MESSAGE))
    }
```
The two siblings that DO read it — `src/ops/update_attendee_capabilities.rs:257-261`:
```
        if let Some(refusal) = meeting.capability_write_refusal() {
            return Err(
                UpdateAttendeeCapabilitiesErrorModeled::BadRequestException(refusal).into(),
            );
        }
```
and `src/ops/batch_update_attendee_capabilities_except.rs:225-230`:
```
        if let Some(refusal) = meeting.capability_write_refusal() {
            return Err(
                BatchUpdateAttendeeCapabilitiesExceptErrorModeled::BadRequestException(refusal)
                    .into(),
            );
        }
```
The create path that skips it — `src/state/attendee_admission.rs:209-220` (the item's own set is judged only against the meeting's FEATURES) and `:245-252` (it is then stored):
```
    let capabilities = match item.capabilities {
        Some(requested) => match capability_problem(&requested, features) {
            ...
            None => requested,
        },
        None => default_capabilities(features),
    };
...
    let attendee = Attendee {
        attendee_id: Some(attendee_id.clone()),
        join_token: Some(join_token),
        external_user_id: Some(item.external_user_id),
        capabilities: Some(capabilities),
    };
```
and the handler that feeds the caller's set straight into it — `src/ops/create_attendee.rs:220-229`:
```
        let admitted = crate::state::admit_attendee(
            &mut store,
            &input.meeting_id,
            features.as_ref(),
            ceiling,
            CreateAttendeeRequestItem {
                external_user_id: input.external_user_id,
                capabilities: input.capabilities,
            },
        );
```
`grep -n 'capability_write_refusal'` over the crate matches only `src/state.rs:666`, `src/ops/update_attendee_capabilities.rs:257` and `src/ops/batch_update_attendee_capabilities_except.rs:225` — no creation route.

Test coverage: the replica rule is pinned for the two update routes only — `tests/all/batch_update_attendee_capabilities_except.rs:710` `a_replica_meeting_refuses_every_capability_write`, with `const REPLICA_REFUSAL: &str = "Cannot set capabilities for replica meeting attendees";` at `:634`. That test creates its replica's attendees through `new_attendees` (`tests/all/batch_update_attendee_capabilities_except.rs:162-194`), which sends `Some(&json!({ "ExternalUserId": user }))` and no `Capabilities`, so no existing test asserts that a create-time capability set on a replica is accepted.

## Steps to Reproduce

1. CreateMeeting(ClientRequestToken='tok-primary', MediaRegion='us-east-1', ExternalMeetingId='ext-primary') and note its MeetingId <primary>.
2. CreateMeeting(ClientRequestToken='tok-replica', MediaRegion='us-east-1', ExternalMeetingId='ext-replica', PrimaryMeetingId=<primary>) and note its MeetingId <replica>.
3. CreateAttendee(MeetingId=<replica>, ExternalUserId='user-0', Capabilities={Audio:'Send', Video:'Send', Content:'None'}) — observe 200 with the attendee stored carrying that set; GetAttendee reads it back.
4. UpdateAttendeeCapabilities(MeetingId=<replica>, AttendeeId=<the id from step 3>, Capabilities={Audio:'Send', Video:'Send', Content:'None'}) — observe 400 BadRequestException 'Cannot set capabilities for replica meeting attendees' for the very set step 3 installed.
5. Same for BatchCreateAttendee on <replica> and for CreateMeetingWithAttendees with PrimaryMeetingId set and items carrying Capabilities: all store the set that no update call may write.
