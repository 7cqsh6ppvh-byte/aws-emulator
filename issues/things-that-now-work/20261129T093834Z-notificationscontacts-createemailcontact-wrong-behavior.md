Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: f5c1e73006ec5e598e8ad2065ef08f64fd4623c8

# Only DeleteEmailContact attributes its state change on the emulator::audit target; the crate's five other mutating handlers ignore the request identity entirely

_Filed: 2026-11-29T09:38:34Z_
_Operation: CreateEmailContact | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f5c1e73006ec5e598e8ad2065ef08f64fd4623c8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate decided that a state-changing call of this service is recorded for attribution: `DeleteEmailContact` reads the caller's access key id out of the request parts with the existing `::emulator_server::extract_akid` helper and emits exactly one structured record on the `emulator::audit` target on EVERY exit (store unavailable, refused, deleted), with a doc that frames the record as being about the class of call rather than about this one operation ("Record this state-changing call for attribution").

Five sibling handlers in the same crate are state-changing calls by the same definition and skip that helper completely — each of them opens its `handle` body by discarding the request metadata with `let _ = ctx;`, so the identity that made the change is not reachable, let alone recorded:

* `CreateEmailContact` — mints a contact record (src/ops/create_email_contact.rs:170, 204-218)
* `ActivateEmailContact` — flips `status` to `active` and moves `updateTime` (src/ops/activate_email_contact.rs:162, 236-244)
* `SendActivationCode` — persists a new activation token on the record (src/ops/send_activation_code.rs:150, 193)
* `TagResource` — writes the contact's tag set (src/ops/tag_resource.rs:167, 205-207)
* `UntagResource` — removes keys from the contact's tag set (src/ops/untag_resource.rs:165, 185-187)

So one of this service's six mutating operations is attributable and the other five are not, which is the inconsistency: either the audit record belongs to every state-changing call of this crate (and the five handlers above skip a helper the crate already has), or it belongs to none and `DeleteEmailContact`'s lone record and its doc are the stale side. Nothing about any response changes either way — the record is a tracing event only, and no test in this crate's `tests/all/` captures the `emulator::audit` target at all, so every existing assertion stays exactly as it is.

## Evidence

The audited path — services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/ops/delete_email_contact.rs:110-124:
```
/// Record this state-changing call for attribution: the access key id the caller
/// presented (a public identifier, never a secret), how the call ended, and how many
/// channel associations the deletion removed from the sibling store. No contact ARN and
/// no email address: a log sink needs neither to attribute the change, and the address
/// is the contact's own data.
fn audit(akid: &str, outcome: &str, associations_removed: usize) {
    ::tracing::info!(
        target: "emulator::audit",
        operation = "DeleteEmailContact",
        akid = %akid,
        outcome = %outcome,
        associations_removed = associations_removed,
        "state-changing operation"
    );
}
```
and the helper it reaches the identity through — src/ops/delete_email_contact.rs:164-167:
```
        // The credential scope's access key id is read only to ATTRIBUTE the change
        // ([`audit`]); nothing about it reaches the answer or the store.
        let akid = ::emulator_server::extract_akid(&ctx.parts().headers);
```
with records on all three exits: `audit(&akid, "unavailable", 0);` (:170), `audit(&akid, "refused", 0);` (:180), `audit(&akid, "deleted", associations_removed);` (:197).

The five mutating siblings that discard the request metadata instead:

- src/ops/create_email_contact.rs:170 — `        let _ = ctx;` (the body then persists a new record at :204 `store.insert_contact(crate::state::EmailContactRecord {`)
- src/ops/activate_email_contact.rs:162 — `        let _ = ctx;` (writes at :241-242 `contact.status = crate::state::STATUS_ACTIVE.to_string(); contact.update_time_millis = activated_at;`)
- src/ops/send_activation_code.rs:150 — `        let _ = ctx;` (writes at :193 `contact.activation_token = Some(crate::state::ActivationToken::issued(code, issued_at));`)
- src/ops/tag_resource.rs:167 — `        let _ = ctx;` (writes at :205-207 `for (key, value) in input.tags { contact.tags.insert(key, value); }`)
- src/ops/untag_resource.rs:165 — `        let _ = ctx;` (writes at :185-187 `for key in &input.tag_keys { contact.tags.remove(key); }`)

That these five ARE state-changing calls of this crate is stated by the crate itself — src/ops/untag_resource.rs:5-9: "Detaches the named tag keys from the email contact the `arn` label names. This is a MUTATING operation" — and tests/all/recorded_instants_are_monotonic.rs:15-18: "Three operations of this service record an instant: `CreateEmailContact` ..., `SendActivationCode` ... and `ActivateEmailContact` ...".

Test coverage: no suite in services/service-com-amazonaws-notificationscontacts-notificationscontacts/tests/all/ mentions the `emulator::audit` target (the repo's audit-capturing suites, e.g. services/service-com-amazonaws-artifact-artifact/tests/all/audit_capture.rs:26 `pub const AUDIT_TARGET: &str = "emulator::audit";`, have no counterpart here), so the lone record is unpinned and the responses this crate's suites assert are untouched by either resolution.

## Steps to Reproduce

1. Read src/ops/delete_email_contact.rs:110-124 and :164-197: the handler reads the caller's access key id with `::emulator_server::extract_akid(&ctx.parts().headers)` and emits one `emulator::audit` record on each of its three exits, under a doc that calls it "Record this state-changing call for attribution".
2. Read the first statement of each sibling mutating handler's `handle` body: src/ops/create_email_contact.rs:170, src/ops/activate_email_contact.rs:162, src/ops/send_activation_code.rs:150, src/ops/tag_resource.rs:167, src/ops/untag_resource.rs:165 — every one is `let _ = ctx;`, so none of them can reach the request identity.
3. Observe that each of those five bodies then writes persisted state (create_email_contact.rs:204 `store.insert_contact(..)`, activate_email_contact.rs:241-242 status/updateTime, send_activation_code.rs:193 `contact.activation_token = ..`, tag_resource.rs:205-207 `contact.tags.insert(..)`, untag_resource.rs:185-187 `contact.tags.remove(..)`), so they are state-changing calls by the same definition delete's doc uses.
4. Grep this crate's tests for the audit target (`rg "emulator::audit" services/service-com-amazonaws-notificationscontacts-notificationscontacts/tests`): no matches, so the one record that is emitted is pinned by nothing and the fix cannot alter any asserted response.
5. Conclude the crate attributes one of its six mutating operations and not the other five; make the rule uniform in one direction (audit every state-changing call of this crate, or drop the lone record and the doc that generalises it).
