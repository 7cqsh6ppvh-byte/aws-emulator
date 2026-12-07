Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 859a4b73be1c9f6de7dc18eb82718ba58c28f91d

# The per-item admission loop of the two batch creation routes is implemented twice

_Filed: 2026-12-06T04:56:22Z_
_Operation: BatchCreateAttendee | Class: maintainability_

> _Note: this issue was identified against the code base at commit `859a4b73be1c9f6de7dc18eb82718ba58c28f91d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`BatchCreateAttendee` and `CreateMeetingWithAttendees` carry two copies of the same computation: declare `created`/`minted`/`errors`, walk the request items calling `crate::state::admit_attendee`, and sort each outcome into those three vectors (`Admitted` -> push the stored attendee and extend `minted` with the id it minted, `Refused` -> push `refused.reported()`, `MeetingAbsent` -> fail with the store-unavailable `ServiceFailureException`). The two copies differ only in which operation's error enum the `MeetingAbsent` arm names. They can drift: a change to how an outcome is reported (for example reporting a refusal's `ExternalUserId`, or counting a minted id) has to be made twice, and nothing makes the second copy follow the first — which is precisely the failure the crate already removed for the per-ITEM rule by extracting `admit_attendee` (`src/state/attendee_admission.rs:27-32`: "`CreateAttendee`, `BatchCreateAttendee` and `CreateMeetingWithAttendees` each used to carry their own copy of these steps ... a promise nothing enforced"). The remaining duplication is the per-LIST loop around it. Collapsing it into one helper beside `admit_attendee` (answering the three collections, or a `MeetingAbsent` class each handler lifts into its own enum) leaves every response byte and every existing test unchanged.

## Evidence

Copy 1 — `src/ops/batch_create_attendee.rs:256-296`:
```
        let mut created: Vec<Attendee> = Vec::new();
        ...
        let mut minted: Vec<String> = Vec::new();
        let mut errors: Vec<CreateAttendeeError2> = Vec::new();
        for item in input.attendees {
            ...
            match crate::state::admit_attendee(
                &mut store,
                &input.meeting_id,
                features.as_ref(),
                ceiling,
                item,
            ) {
                crate::state::AttendeeAdmission::Admitted { attendee, minted: id } => {
                    created.push(attendee);
                    minted.extend(id);
                }
                crate::state::AttendeeAdmission::Refused(refused) => {
                    errors.push(refused.reported());
                }
                crate::state::AttendeeAdmission::MeetingAbsent => {
                    return Err(BatchCreateAttendeeErrorModeled::ServiceFailureException(
                        crate::state::store_unavailable(),
                    )
                    .into());
                }
            }
        }
```
Copy 2 — `src/ops/create_meeting_with_attendees.rs:357-400`, the same computation verbatim apart from the enum named in the last arm:
```
        let mut created: Vec<Attendee> = Vec::new();
        ...
        let mut minted: Vec<String> = Vec::new();
        let mut errors: Vec<CreateAttendeeError2> = Vec::new();
        for item in input.attendees {
            ...
            match crate::state::admit_attendee(
                &mut store,
                &meeting_id,
                features.as_ref(),
                ceiling,
                item,
            ) {
                crate::state::AttendeeAdmission::Admitted { attendee, minted: id } => {
                    created.push(attendee);
                    minted.extend(id);
                }
                crate::state::AttendeeAdmission::Refused(refused) => {
                    errors.push(refused.reported());
                }
                crate::state::AttendeeAdmission::MeetingAbsent => {
                    return Err(
                        CreateMeetingWithAttendeesErrorModeled::ServiceFailureException(
                            crate::state::store_unavailable(),
                        )
                        .into(),
                    );
                }
            }
        }
```
The crate's own statement that only what DIFFERS between the routes stays in the handler — `src/state/attendee_admission.rs:34-37`: "What stays with the handler is only what differs between the routes: whether a refusal is reported as an entry of the modelled `Errors` list or fails the whole call ([`RefusedAttendee`]) ..." — yet both of these routes report refusals the SAME way, through `Errors`.

Existing tests covering both copies, which must stay green and unchanged: `tests/all/batch_create_attendee.rs`, `tests/all/create_meeting_with_attendees.rs`, `tests/all/batch_attendee_request_validation.rs`, `tests/all/attendee_admission_one_rule.rs`, `tests/all/capability_resolution_catalog.rs`.

## Steps to Reproduce

1. Open services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/src/ops/batch_create_attendee.rs and read lines 256-296.
2. Open src/ops/create_meeting_with_attendees.rs and read lines 357-400: the same three collections, the same loop and the same three match arms, differing only in the error enum of the MeetingAbsent arm.
3. Change how one outcome is collected in either copy (for example also recording a refused item's position) and observe nothing forces the other route to follow, although src/state/attendee_admission.rs:27-37 states the per-item answer is to be one rule for all three creation routes.
