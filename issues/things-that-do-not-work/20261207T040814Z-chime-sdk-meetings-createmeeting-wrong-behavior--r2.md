Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 6a3ed61c7dacf6440d87b2be7d4b32e7833e646a

# Meeting projection emits TenantIds as an empty array, which TenantIdList's modelled @length(min: 1) forbids

_Filed: 2026-12-07T04:08:14Z_
_Operation: CreateMeeting | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `6a3ed61c7dacf6440d87b2be7d4b32e7833e646a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every meeting this service projects carries `TenantIds` as a list, and a meeting created without the member carries the EMPTY list. `Meeting$TenantIds` targets `TenantIdList`, and that list shape is modelled `@length(min: 1, max: 5)` — the constraint lives on the SHAPE, so it governs every occurrence of that list, the one in the `Meeting` output structure included. A zero-element array is therefore not a legal value of the member this service puts on the wire for `CreateMeeting`, `CreateMeetingWithAttendees` and `GetMeeting`.

The crate justifies the empty list with a claim about the model that the model does not support: the doc comment on `crate::state::tenant_ids` asserts the bound "bounds what a REQUEST may supply; it says nothing about whether the projection carries the member". The trait is not on a request member — it is on `TenantIdList`, which `Meeting$TenantIds` targets with exactly the same `length {min: 1, max: 5}`. A client (or an SDK with response-shape validation) that enforces the modelled bound on a response rejects a body this emulator always sends for a create that named no tenant ids. The defect is the emitted value, not the choice to report state.

## Evidence

Smithy model (`smithy_query(query="shape",shape="TenantIdList,Meeting")`):
- `"TenantIdList": {"type": "list", "length": {"min": 1, "max": 5}, "member": {"target": "TenantId", ...}}`
- `"Meeting"` member: `"TenantIds": {"target": "TenantIdList", "length": {"min": 1, "max": 5}, "type": "list", "doc": "<p>Array of strings.</p>"}`

Handler/state side:
- `services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/src/state.rs:1133` — the stated reason, which misplaces the trait: "The modelled `@length(1..5)` on `TenantIdList` bounds what a REQUEST may supply; it says nothing about whether the projection carries the member."
- `services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/src/state.rs:1136-1138` — `pub fn tenant_ids(requested: Option<Vec<String>>) -> Vec<String> { requested.unwrap_or_default() }`
- `services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/src/state/meeting_creation.rs:97` — `tenant_ids: Some(tenant_ids(request.tenant_ids)),` (the stored record every projection clones; `StoredMeeting::announced_meeting` only replaces `MediaPlacement`, `src/state/media_endpoints.rs:91-96`)

Test coverage that pins the current wire value, with a reason that does not engage the modelled bound:
- `services/service-com-amazonaws-chimesdkmeetings-chimemeetingssdkservice/tests/all/meeting_projection.rs:355-357` — "`TenantIds` is serialized as a list on the WIRE — the body a client parses carries `[]`, not a null and not a missing member"
- `.../tests/all/meeting_projection.rs:379` — `rendered.contains("\"TenantIds\":[]")` asserted for both `CreateMeeting` and `GetMeeting`.

## Steps to Reproduce

1. POST /meetings with body {"ClientRequestToken":"tok-1","MediaRegion":"us-east-1","ExternalMeetingId":"ext-1"} (no TenantIds member).
2. Read the response body: it carries "TenantIds":[] inside Meeting.
3. GET /meetings/{MeetingId}: the same empty array is reported again.
4. Compare against the model: Meeting$TenantIds targets TenantIdList, which is @length(min: 1, max: 5), so a zero-element list is not a valid value of that member — a response validator enforcing the modelled bound rejects both bodies.
