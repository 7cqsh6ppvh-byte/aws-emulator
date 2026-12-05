Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 24963265d9fa41232d6f07cd14d95922ae196b54

# Cross-account channel ARN answers unmodeled 403 AccessDeniedException instead of the modeled ChannelInsufficientPermission

_Filed: 2026-12-03T02:33:05Z_
_Operation: PutAuditEvents | Class: error-response_

> _Note: this issue was identified against the code base at commit `24963265d9fa41232d6f07cd14d95922ae196b54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model declares `ChannelInsufficientPermission` (client error, HTTP 400) on `PutAuditEvents` for exactly one documented fault: "The caller's account ID must be the same as the channel owner's account ID." In this crate that fault is never answered under that shape over the wire.

The only request spelling that can carry a channel of another account is a full ARN whose account segment differs from the emulator account, and that request is taken by the authorization gate in front of the operation (`foreign_account_denial`), which answers HTTP 403 with `AccessDeniedException` — a shape this crate itself documents as NOT being part of this service's model (`src/scaffolded.rs:201-206`), so a generated client has no handler for it and the documented 400 shape never arrives.

The handler's own ownership check (`src/ops/put_audit_events.rs:706`), which is the one place that builds `ChannelInsufficientPermission` for this fault, is reachable only by the bare-channel-id spelling — and the crate's own test suite states that spelling "cannot be driven over the wire at all, because `channelArn`'s modelled `@pattern ^arn:.*$` refuses a bare id at the boundary". So the modeled error for the documented account-ownership fault is dead on every wire path: the caller sees an unmodeled 403 instead of the modeled 400 shape.

## Evidence

Smithy model, `smithy_query(query="shape", shape="ChannelInsufficientPermission")`:
  {"shape_id": "com.amazonaws.cloudtraildata#ChannelInsufficientPermission", "errorKind": "client", "httpError": 400, "doc": "<p>The caller's account ID must be the same as the channel owner's account ID.</p>"} — and OPERATIONS.md:30 lists it among `PutAuditEvents`' errors: "`ChannelInsufficientPermission (HTTP 400)`".

What the service answers instead — services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/service/authorization.rs:390-396:
  "fn foreign_account_denial(principal: &str, action: &str, resource: &str) -> Option<String> {
       let crate::state::ChannelRef::Arn(arn) = crate::state::parse_channel_ref(resource)? else { return None; };
       (arn.account_id != ::engine::emulator_account_id())
           .then(|| iam::not_authorized_by_resource_policy(principal, action, resource))"
which is rendered as `AccessDeniedException` at `ACCESS_DENIED_STATUS` (src/scaffolded.rs:228 "pub const ACCESS_DENIED_STATUS: u16 = 403;"), a shape the same file says is not modeled here (src/scaffolded.rs:201-206: "authorization is decided ahead of the service, so `AccessDeniedException` is NOT a shape this service's model declares ... and must not collide with a modeled one").

The handler acknowledges it never decides this fault for an ARN — src/ops/put_audit_events.rs:669-677:
  "// A channel ARN whose account segment is another account's is refused by the
   // authorization gate in FRONT of this operation ... So nothing of that fault is decided below, and the
   // modelled `ChannelInsufficientPermission` keeps the fault the model documents it
   // for — a channel this service RESOLVED whose registered owner is another account,
   // which is what a bare-id reference reaches."
and the surviving branch is src/ops/put_audit_events.rs:706 "if channel.owner_account_id != ::engine::emulator_account_id() {" → `return Err(channel_not_owned());`.

The crate's tests pin the 403 and admit the modeled shape is unreachable — tests/all/channel_arn_refusals.rs:300-304 and :349:
  "/// A channel ARN naming ANOTHER ACCOUNT is refused by the authorization layer in front of
   /// this service — HTTP 403 `AccessDeniedException` ..."
  "(403, \"AccessDeniedException\"),"
and tests/all/channel_arn_refusals.rs:702-710:
  "A channel ARN naming another ACCOUNT is NOT one of these rows ... The one spelling that
   WOULD reach the handler's ownership check — a bare channel id resolving to a
   registration another account owns — cannot be driven over the wire at all, because
   `channelArn`'s modelled `@pattern ^arn:.*$` refuses a bare id at the boundary".

## Steps to Reproduce

1. Start the emulator and register a CloudTrail Lake channel owned by another account, e.g. arn:aws:cloudtrail:us-east-1:111122223333:channel/22222222-3333-4444-5555-666666666666 (the emulator account is a different id).
2. Call POST /PutAuditEvents?channelArn=<that ARN> with one valid audit event, signed with a credential whose identity policies allow cloudtrail-data:PutAuditEvents.
3. Observe HTTP 403 with body `{"Message": ...}` and error code `AccessDeniedException` — a shape this service's model does not declare.
4. Expected per the model: HTTP 400 `ChannelInsufficientPermission` with message "The caller's account ID must be the same as the channel owner's account ID.", the shape the model declares for this documented fault.
5. Confirm no wire request can reach the modeled branch: send channelArn=<bare channel id of a channel another account owns> and observe the boundary answers `InvalidChannelARN` (the `@pattern ^arn:.*$` refusal), so src/ops/put_audit_events.rs:706 is never reached from HTTP.
