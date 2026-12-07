Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 09ee92d01ac08c27a5adb1a20d183298bd0c94b1

# Cross-account channel ARN answers unmodelled 403 AccessDeniedException instead of the modelled ChannelInsufficientPermission

_Filed: 2026-12-07T03:46:56Z_
_Operation: PutAuditEvents | Class: error-response_

> _Note: this issue was identified against the code base at commit `09ee92d01ac08c27a5adb1a20d183298bd0c94b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model declares `ChannelInsufficientPermission` (HTTP 400) as an error of `PutAuditEvents` and documents its trigger as the caller's account differing from the channel owner's account. The crate implements that comparison in the handler, but the only request that can reach the comparison is one whose `channelArn` already names the emulator's own account — so the branch is dead and the documented condition is answered by a shape this service's model does not declare at all.

The authorization gate placed in FRONT of the handler refuses every `channelArn` whose ARN account segment is not the emulator's account with `AccessDeniedException` at HTTP 403 (`crate::scaffolded::ACCESS_DENIED_*`, a `smithy.framework#AccessDeniedException` synthetic shape that `scaffolded.rs` itself documents as "NOT a shape this service's model declares"). A granted caller is refused there too — `refusal()` returns `foreign_account_denial(..)` even when identity, session scope and boundary all say Allowed. Once the gate has passed a request, the registry entry the handler resolves had its `owner_account_id` read off that same ARN (`Channel::from_arn`), so `channel.owner_account_id != ::engine::emulator_account_id()` can never be true. The other reference form that could carry no account (a bare channel id) is refused at the boundary by `channelArn`'s `@pattern ^arn:.*$`.

Consequence: a generated SDK client, which has deserializers for this operation's six modelled error shapes and for nothing else, cannot read the answer to the one fault the model words as "The caller's account ID must be the same as the channel owner's account ID." — it receives `__type: AccessDeniedException` at 403, whose prose member is even spelled `Message` rather than the `message` every modelled shape of this service uses.

## Evidence

Smithy model (`smithy_query(query="shape", shape="ChannelInsufficientPermission")`, declared as an error of `PutAuditEvents`, httpError 400) documents the shape as:
  "The caller's account ID must be the same as the channel owner's account ID."

The handler's branch for exactly that condition, services/.../src/ops/put_audit_events.rs:699-707:
```
        if channel.owner_account_id != ::engine::emulator_account_id() {
            record_access(..., CHANNEL_INSUFFICIENT_PERMISSION_CODE, "the registered channel is owned by another account");
            return Err(channel_not_owned());
        }
```
but the gate in front of it already answered that request, services/.../src/service/authorization.rs:345-349:
```
    if granted && scoped == Decision::Allowed && capped == Decision::Allowed {
        // A caller its own account allows is still outside a resource ANOTHER account
        // owns: ...
        return foreign_account_denial(&caller.arn, &action, resource);
```
and authorization.rs:396-402:
```
fn foreign_account_denial(principal: &str, action: &str, resource: &str) -> Option<String> {
    let crate::state::ChannelRef::Arn(arn) = crate::state::parse_channel_ref(resource)? else { return None; };
    (arn.account_id != ::engine::emulator_account_id())
        .then(|| iam::not_authorized_by_resource_policy(principal, action, resource))
}
```
which is rendered as 403 `AccessDeniedException` (authorization.rs:222-232 -> `denied_response`, scaffolded.rs:220/228 `ACCESS_DENIED_CODE = "AccessDeniedException"`, `ACCESS_DENIED_STATUS = 403`), a shape scaffolded.rs:201-206 states is "NOT a shape this service's model declares".

The crate's own tests record that the modelled shape is consequently unreachable — services/.../tests/all/channel_arn_refusals.rs:761-765:
```
/// ownership fault the model documents `ChannelInsufficientPermission` for — a channel this
/// service RESOLVED whose registration another account holds — cannot be driven over the
/// wire, because the only reference that carries no account of its own is a bare channel id
/// and `channelArn`'s modelled `@pattern ^arn:.*$` refuses one at the boundary
```
and channel_arn_refusals.rs:314-318 / 328-329 pin the 403 answer:
```
/// A channel ARN naming an account that is not the caller's is refused by the authorization
/// layer in front of this service — HTTP 403 `AccessDeniedException` ... and never by the service under one of its own modelled shapes
async fn a_channel_arn_of_another_account_is_not_one_of_the_services_modelled_refusals()
```
The handler's own module doc asserts the same unreachability (put_audit_events.rs:242-248: "The ONE place that fault is answered ... the only way a reference that names no account of its own (a bare channel id) can carry it") while state.rs:168-171 states a bare channel id "cannot reach the bare-id branch" from a request.

## Steps to Reproduce

1. Register a channel owned by account 111122223333: `arn:aws:cloudtrail:us-east-1:111122223333:channel/11111111-2222-3333-4444-555555555555` (the emulator account is a different account).
2. Call `POST /PutAuditEvents?channelArn=arn:aws:cloudtrail:us-east-1:111122223333:channel/11111111-2222-3333-4444-555555555555` with one valid audit event, signed by a principal granted `cloudtrail-data:PutAuditEvents` on `*`.
3. Observe HTTP 403 with `__type: AccessDeniedException` and a `Message` member, instead of the modelled HTTP 400 `ChannelInsufficientPermission` with `message: "The caller's account ID must be the same as the channel owner's account ID."`.
4. Confirm no input can reach put_audit_events.rs:699: a bare channel id is refused by `@pattern ^arn:.*$`, and a full ARN that passes the gate always carries the emulator's account, which is what `Channel::from_arn` stored as `owner_account_id`.
