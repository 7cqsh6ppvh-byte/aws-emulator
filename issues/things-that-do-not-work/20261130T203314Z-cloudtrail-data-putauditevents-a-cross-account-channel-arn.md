Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail-data.put-audit-events-rejects-a-cross-account-channel-as-unauthorized cloudtrail-data.channel-cross-account-access-denied-vs-same-account-not-found
Issue-Shape-Id: com.amazonaws.cloudtraildata#CloudTrailDataService
Issue-Key: cloudtrail-data.put-audit-events-rejects-a-cross-account-channel-as-unauthorized|run#6|AssertionError|assert code == "AccessDeniedException", (
Issue-Key: cloudtrail-data.channel-cross-account-access-denied-vs-same-account-not-found|run#7|AssertionError|assert cross_code == "AccessDeniedException", (
Issue-Commit: bf730ecfbaed185d61babc8ef8ce1a14da01528f

# cloudtrail-data PutAuditEvents: a cross-account channel ARN is refused with the modelled ChannelInsufficientPermission/400 where AWS denies at the authorization layer with AccessDeniedException/403

> _Note: this issue was identified against the code base at commit `bf730ecfbaed185d61babc8ef8ce1a14da01528f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutAuditEvents

## Description
REOPENS 20261125T210135Z-cloudtrail-data-putauditevents-error-response--r4.md: its fix left the call refused. That (fixed) issue reasoned from the model alone that the cross-account channel-ARN refusal must travel as the modelled ChannelInsufficientPermission (HTTP 400) and changed the ARN path in the handler to do so; the behavioral replay shows the cross-account call is still refused, now with the wrong error class and the wrong status, so the fix traded one divergence for another. The earlier fixed issue 20261022T215433Z-cloudtrail-data-putauditevents-rejection-fidelity-channel-arn-syntax.md (Cause: "cross-account ARNs leak existence") had established the behavior this regression removed. Related but distinct open issue: 20261107T192431Z-cloudtrail-data-putauditevents-applies-no-iam-authorization-a.md covers the SAME-account ARN with an unentitled inline policy; this cause holds the caller's policy fixed (fully entitled runner principal) and varies only the ARN's ACCOUNT segment.

Cause 1 of 1: PutAuditEvents answers a channel ARN whose account segment is not the caller's account with the operation-level, request-class error ChannelInsufficientPermission / HTTP 400 instead of the authorization-layer denial AccessDeniedException / HTTP 403.

AWS: PutAuditEvents is authorized under the `cloudtrail-data:` IAM action prefix on the channel resource the request names. A channel ARN in a DIFFERENT account is a resource no statement in the caller's account can allow, so the call is refused by the authorization layer in front of the service, before the service resolves the channel: HTTP 403, Error.Code `AccessDeniedException`, with a message that names the refused action and the refused resource and states no resolution verdict — `User: <caller principal ARN> is not authorized to perform: cloudtrail-data:PutAuditEvents on resource: <channel ARN from the request> because no identity-based policy allows the cloudtrail-data:PutAuditEvents action`. Its fixed text is `User: `, ` is not authorized to perform: `, ` on resource: `, ` because no identity-based policy allows the `, ` action`; the variable parts are the caller's own principal ARN (from the signing credentials), the action name `cloudtrail-data:PutAuditEvents`, and the channelArn taken verbatim from the request — never a value from one recorded run. The denial must not contain `could not be found`, because an existence verdict about another account's channel is not observable to this caller. Smithy (services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/smithy-model/com-amazonaws-cloudtraildata-cloudtraildataservice.json): PutAuditEvents declares exactly ChannelInsufficientPermission, ChannelNotFound, ChannelUnsupportedSchema, DuplicatedAuditEventId, InvalidChannelARN, UnsupportedOperationException, all httpError 400 (defaulted), and NO AccessDeniedException — which is consistent with the 403 being produced by the authorization layer AHEAD of the operation rather than by the operation; the absence of the shape from the model is therefore not evidence that AWS does not send it. ChannelInsufficientPermission's documented sentence ("The caller's account ID must be the same as the channel owner's account ID.") is the answer for a channel the service DOES resolve and whose registered owner differs — i.e. the bare-channel-id form, which names no account of its own — not for an ARN the caller is not authorized on at all. The 403/AccessDeniedException pairing and the message template above are recorded behavior only, as replayed by the two checks below and as previously pinned by the two fixed issues named above.

Control inside both checks (so the finding is attributable to the account segment alone): the IDENTICAL channel id under the CALLER's own account passes authorization, reaches resolution, and is refused ChannelNotFound / HTTP 400 with `The channel <channelArn> could not be found.` That leg still passes, so the ARN syntax, the batch and the caller's credentials are all acceptable, and only the account segment changed between the two calls.

Emulator: for `arn:aws:cloudtrail:<region>:111122223333:channel/<uuid>` (and `444455556666`), with a fully entitled caller, the emulator answers Error.Code `ChannelInsufficientPermission`, HTTP 400, Error.Message `The caller's account ID must be the same as the channel owner's account ID.` — the wrong error class, the wrong status class, and a message that names neither the refused action `cloudtrail-data:PutAuditEvents` nor the refused resource ARN.

Why: a client cannot tell an authorization refusal from a request-class refusal. It receives a 400 (do not retry, fix the request) where AWS returns a 403 (fix the credential/policy), so credential-vs-request triage, error-handling branches and retry classification are all wrong; SDK/CLI users see a channel-ownership complaint instead of the IAM denial they must act on. The denial also no longer names the action and resource it refused, so least-privilege and cross-account access diagnostics built on parsing that message find nothing, and the two rejection layers (authorization vs channel resolution) are no longer distinguishable at all for a cross-account ARN.

Fix: the operation's authorization path, not its handler body. The cross-account verdict belongs in the authorization gate in front of PutAuditEvents (services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/service.rs authorization) so that a channel ARN naming an account other than the caller's is denied there — AccessDeniedException, HTTP 403, message rendered from the caller's principal ARN, the action `cloudtrail-data:PutAuditEvents` and the request's channelArn, and no `successful`/`failed` member — ahead of channel resolution. The handler's ARN-path owner check (services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/ops/put_audit_events.rs:678-688, returning channel_not_owned()) should then no longer be the thing that answers a foreign-account ARN; the modelled ChannelInsufficientPermission stays for the fault it documents — a RESOLVED channel whose registered owner_account_id differs, i.e. the bare-id reference path at put_audit_events.rs:714-722 — and for the externalId mismatch. Any crate test pinning 403/AccessDeniedException versus 400/ChannelInsufficientPermission for the ARN form must be reconciled with the replayed behavior, not the other way round.

Traces: cloudtrail-data.put-audit-events-rejects-a-cross-account-channel-as-unauthorized, cloudtrail-data.channel-cross-account-access-denied-vs-same-account-not-found.

## Evidence
Behavioral replay against the emulator, service cloudtrail-data, operation PutAuditEvents (POST /PutAuditEvents?channelArn=...). 17/19 checks passed; both failures are this one cause.

[mismatch] cloudtrail-data.put-audit-events-rejects-a-cross-account-channel-as-unauthorized:
  AssertionError: a channel ARN in account '111122223333' raised 'ChannelInsufficientPermission' ("The caller's account ID must be the same as the channel owner's account ID."), expected AccessDeniedException

[mismatch] cloudtrail-data.channel-cross-account-access-denied-vs-same-account-not-found:
  AssertionError: expected AccessDeniedException (IAM authorization layer) for a cross-account channel ARN, got 'ChannelInsufficientPermission' ("The caller's account ID must be the same as the channel owner's account ID.")

Expected (AWS): HTTP 403, Error.Code = AccessDeniedException, Error.Message containing the refused action 'cloudtrail-data:PutAuditEvents' and the refused resource (the channelArn from the request), and NOT containing 'could not be found'; no `successful`/`failed` member.
Actual (emulator): HTTP 400, Error.Code = ChannelInsufficientPermission, Error.Message = "The caller's account ID must be the same as the channel owner's account ID." (no action named, no resource named).

Same-account control in both checks (passes): the identical channel id under the caller's own account -> ChannelNotFound, HTTP 400, message 'The channel <channelArn> could not be found.' So only the ARN's account segment differs between the refused-403 case and the refused-400 case.

Code: services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/ops/put_audit_events.rs:669-688 compares `arn.account_id != ::engine::emulator_account_id()` and returns `channel_not_owned()` (CHANNEL_INSUFFICIENT_PERMISSION_CODE) before channel lookup; the same modelled error is used for the resolved-channel owner mismatch at put_audit_events.rs:714-722 and for the externalId mismatch at put_audit_events.rs:727-746, so three different faults now share one code and one status.

Smithy (query=operation PutAuditEvents): errors = ChannelInsufficientPermission, ChannelNotFound, ChannelUnsupportedSchema, DuplicatedAuditEventId, InvalidChannelARN, UnsupportedOperationException — all httpError 400, defaulted; input channelArn @required httpQuery 'channelArn' @pattern ^arn:.*$; auditEvents @required @length(1,100); output successful/failed @required on success.

## Steps to Reproduce
Boot the emulator. Using the emulator's own account/region and fully entitled credentials:
1. account = sts.get_caller_identity()['Account']; pick foreign = '111122223333' (or '444455556666' if the emulator account collides).
2. channel_id = <random uuid>; do NOT create any channel.
3. batch = [{'id': <uuid>, 'eventData': '{"version":"1.0","userIdentity":{"type":"CustomIdentity","principalId":"probe"},"eventSource":"sim2real.behavioral","eventName":"Sim2RealProbeEvent","eventTime":"2026-01-01T00:00:00Z","UID":"<uuid>"}'}].
4. cloudtrail-data.put_audit_events(channelArn=f'arn:aws:cloudtrail:<region>:{foreign}:channel/{channel_id}', auditEvents=batch).
   Expect: ClientError with HTTP 403, Error.Code 'AccessDeniedException', Error.Message naming 'cloudtrail-data:PutAuditEvents' and the full channel ARN, and not containing 'could not be found'.
   Observe: HTTP 400, Error.Code 'ChannelInsufficientPermission', Error.Message "The caller's account ID must be the same as the channel owner's account ID."
5. Repeat step 4 with the other reserved documentation account id — same divergence.
6. Control: put_audit_events(channelArn=f'arn:aws:cloudtrail:<region>:{account}:channel/{channel_id}', auditEvents=batch) -> HTTP 400, 'ChannelNotFound', 'The channel <that ARN> could not be found.' (this already holds), confirming only the account segment distinguishes the two answers.
