Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 09ee92d01ac08c27a5adb1a20d183298bd0c94b1

# The `version` requirement is encoded twice in `verdict`, leaving the AUDIT_EVENT_SCHEMA entry for it dead

_Filed: 2026-12-07T03:46:56Z_
_Operation: PutAuditEvents | Class: maintainability_

> _Note: this issue was identified against the code base at commit `09ee92d01ac08c27a5adb1a20d183298bd0c94b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`verdict()` decides "the payload carries a `version` that is a non-empty string" twice: once as the pre-loop gate that yields the whole-call `ChannelUnsupportedSchema`, and once again as the first entry of `AUDIT_EVENT_SCHEMA` (`path: SCHEMA_VERSION_MEMBER, member_type: Text, required: true`), which the member loop then re-checks.

The schema-table copy can never fire: the pre-loop gate returns `Verdict::UnsupportedSchema` unless `member_at(payload, "version")` is present AND `as_str()` is `Some` AND non-empty, so by the time the loop reaches that entry the member is guaranteed present and a string — neither the `required` branch (`FieldNotFound`) nor the `admits` branch (`InvalidData`) is reachable for it. The two copies can therefore drift silently: flipping `required` on the table entry, or changing its `member_type`, changes nothing, while a change to the pre-loop gate silently hands the rule to a copy that words the refusal differently (`FieldNotFound`/`InvalidData` per event instead of `ChannelUnsupportedSchema` for the whole call).

Removing the dead `version` entry from `AUDIT_EVENT_SCHEMA` leaves every response and every existing test unchanged, since the pre-loop gate already decides every payload the entry could have decided.

## Evidence

Copy 1 — the pre-loop gate, services/.../src/ops/put_audit_events.rs:526-533:
```
    // The schema the content is written in, before the content itself: a payload whose
    // `version` is absent or is not a schema version at all declares no schema, and
    // nothing can be said about which members such a payload is required to carry.
    if !member_at(&payload, SCHEMA_VERSION_MEMBER)
        .is_some_and(|version| version.as_str().is_some_and(|value| !value.is_empty()))
    {
        return Verdict::UnsupportedSchema;
    }
```
Copy 2 — the same member declared again in the table the loop below walks, put_audit_events.rs:323-328:
```
const AUDIT_EVENT_SCHEMA: &[SchemaMember] = &[
    SchemaMember {
        path: SCHEMA_VERSION_MEMBER,
        member_type: MemberType::Text,
        required: true,
    },
```
walked at put_audit_events.rs:535-554, whose `None => if member.required { FieldNotFound }` and `Some(value) => if !member.member_type.admits(value) { InvalidData }` arms are both unreachable for this member because of the gate above it.

Test coverage that must stay unchanged: services/.../tests/all/put_audit_events.rs:1505 `a_payload_declaring_no_schema_fails_the_whole_request` (rows span "no `version` member at all, one that is not a schema version, an object carrying nothing of an audit event", put_audit_events.rs:1501-1503) and services/.../tests/all/put_audit_events.rs:1328 `audit_event_content_decides_each_event` (the `FieldNotFound`/`InvalidData` table over the other schema members).

## Steps to Reproduce

1. Read `verdict` in services/.../src/ops/put_audit_events.rs:495-556.
2. Note the gate at lines 529-533 returns `Verdict::UnsupportedSchema` unless `version` is present and a non-empty JSON string.
3. Note `AUDIT_EVENT_SCHEMA`'s first entry (lines 324-328) declares the same member `required: true` / `MemberType::Text`, re-checked by the loop at lines 535-554.
4. Delete that first entry and run `cargo test -p service-com-amazonaws-cloudtraildata-cloudtraildataservice`: every test still passes, proving the entry decides nothing.
