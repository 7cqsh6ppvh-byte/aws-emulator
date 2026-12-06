Issue-Source: trace-sweep-divergence
Issue-Trace: cloudtraildata-channel-resolution-rejections
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudtraildata-channel-resolution-rejections
Issue-Shape-Id: com.amazonaws.cloudtraildata#CloudTrailDataService
Issue-Key: cloudtrail-data|PutAuditEvents|4xx->4xx|$.Message
Issue-Commit: c0c69dd30b03e55b830ab4b332e3bf6decd0416c

# cloudtrail-data PutAuditEvents cross-account channel denial names the identity-based policy instead of AWS's resource-based clause

> _Note: this issue was identified against the code base at commit `c0c69dd30b03e55b830ab4b332e3bf6decd0416c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutAuditEvents

## Description
One cause.

Cause 1 of 1: the AccessDeniedException sentence the authorization gate emits for a channel ARN owned by ANOTHER account closes with the identity-based-policy clause, where AWS closes it with the resource-based-policy clause.

AWS: PutAuditEvents is authorized under the `cloudtrail-data:` action prefix on the channel the request names (Smithy, services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/smithy-model/com-amazonaws-cloudtraildata-cloudtraildataservice.json: PutAuditEvents input `channelArn` @required, @httpQuery("channelArn"), @pattern ^arn:.*$; modelled errors are only the six 400-class ones — ChannelInsufficientPermission, ChannelNotFound, ChannelUnsupportedSchema, DuplicatedAuditEventId, InvalidChannelARN, UnsupportedOperationException — so a 403 AccessDeniedException is produced by the authorization layer in front of the operation, not by the operation). Recorded behavior only for the sentence itself: when the resource named belongs to an account OTHER than the caller's, the request can only be allowed by a policy ATTACHED TO THE RESOURCE (the channel's resource policy), so IAM's refusal names that missing document: HTTP 403, error code `AccessDeniedException`, message `User: <caller-principal-arn> is not authorized to perform: <action> on resource: <resource-arn> because no resource-based policy allows the <action> action`. Fixed text of the template: `User: `, ` is not authorized to perform: `, ` on resource: `, ` because no resource-based policy allows the `, ` action`. Variable parts, taken from the request and the emulator's state and never from a recorded run: the caller's principal ARN as sts:GetCallerIdentity reports it, the action (`cloudtrail-data:PutAuditEvents`), and the channel ARN the request carried. The clause `because no identity-based policy allows the <action> action` is the SAME-ACCOUNT refusal — the one a caller whose own policies grant nothing meets — and is the wrong clause for a resource no document of the caller's account can reach.

Emulator: the cross-account branch of the gate reuses the same-account sentence. services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/service/authorization.rs::foreign_account_denial builds the refusal as `iam::not_authorized_by_identity_policy(principal, action, resource, &iam::no_identity_policy_allows(action))` once the ARN's ACCOUNT segment differs from `engine::emulator_account_id()`, and its own doc comment states the choice explicitly ("the refusal is the SAME sentence a request nothing allows meets"). Status 403 and code AccessDeniedException are correct; only the reason clause diverges. Replay of cloudtraildata-channel-resolution-rejections step task#4 reports `$.Message: value_mismatch`: expected `User: arn:aws:iam::000000000000:user/emulator is not authorized to perform: cloudtrail-data:PutAuditEvents on resource: arn:aws:cloudtrail:us-west-2:111122223333:channel/<uuid> because no resource-based policy allows the cloudtrail-data:PutAuditEvents action`, got the identical sentence with `because no identity-based policy allows the ...` instead.

Why: the reason clause is the only part of an AWS access-denied message that tells an operator WHICH document to change. A client (or a human reading a support case) told "no identity-based policy allows" will add `cloudtrail-data:PutAuditEvents` to the caller's own policy and the call will still be refused, because the grant AWS actually requires is a resource policy on the channel in the owning account. Automation that string-matches the clause to classify cross-account vs in-account permission failures mis-routes every cross-account channel refusal, and the two refusals become indistinguishable even though they need different fixes.

Fix: the authorization gate's foreign-account branch — `foreign_account_denial` in services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/service/authorization.rs — must close the sentence with the resource-based-policy reason clause from the shared `service_common::iam_authorization` module rather than with `no_identity_policy_allows`, keeping the surrounding template, the principal/action/resource substitutions, the 403 status and the AccessDeniedException code unchanged. The same-account path in `refusal` keeps its identity-based / session-policy / permissions-boundary clauses.

Related open issue: 20261107T192431Z-cloudtrail-data-putauditevents-applies-no-iam-authorization-a.md asked for the 403 to exist at all for an in-account channel and quotes the identity-based clause for that same-account case; it does not cover the cross-account reason clause and this replay was not marked as owned by it.

Traces: cloudtraildata-channel-resolution-rejections#task#4.

## Evidence
Wire replay, trace set simparity-wire-aws-v1, service cloudtrail-data, operation PutAuditEvents (POST /PutAuditEvents?channelArn=...).

Fixture cloudtraildata-channel-resolution-rejections, step task#4 — verdict mismatch, divergence_key `service=cloudtrail-data|PutAuditEvents|status=403->403|keys=$.Message`.

Status: expected 403, actual 403 (agrees). Error code AccessDeniedException (agrees).

$.Message value_mismatch:
  Expected (AWS): 'User: arn:aws:iam::000000000000:user/emulator is not authorized to perform: cloudtrail-data:PutAuditEvents on resource: arn:aws:cloudtrail:us-west-2:111122223333:channel/11111111-2222-3333-4444-555555555555 because no resource-based policy allows the cloudtrail-data:PutAuditEvents action'
  Actual (emulator): 'User: arn:aws:iam::000000000000:user/emulator is not authorized to perform: cloudtrail-data:PutAuditEvents on resource: arn:aws:cloudtrail:us-west-2:111122223333:channel/11111111-2222-3333-4444-555555555555 because no identity-based policy allows the cloudtrail-data:PutAuditEvents action'

The two strings differ only in the reason clause: 'no resource-based policy allows' vs 'no identity-based policy allows'. The principal ARN, action and channel ARN in the quoted strings are this fixture's values filling the template's variable slots; the requirement is the template and the clause, not those values.

Source of the wrong clause: services/service-com-amazonaws-cloudtraildata-cloudtraildataservice/src/service/authorization.rs, foreign_account_denial() — it calls iam::no_identity_policy_allows(action) for the branch taken when the parsed channel ARN's account_id != engine::emulator_account_id().

Smithy: PutAuditEvents declares no AccessDeniedException (all six modelled errors are httpError 400, defaulted), confirming the 403 and its sentence belong to the authorization gate in front of the operation.

## Steps to Reproduce
1. Boot the emulator (account 000000000000, region us-west-2).
2. Using the emulator's ambient/long-term credential (principal arn:aws:iam::000000000000:user/emulator), call cloudtrail-data PutAuditEvents with channelArn = a FULL channel ARN whose account segment is a DIFFERENT account, e.g. arn:aws:cloudtrail:us-west-2:111122223333:channel/<uuid>, and any single valid audit event in auditEvents.
3. Observe HTTP 403 with Error code AccessDeniedException (correct) and Message ending '... because no identity-based policy allows the cloudtrail-data:PutAuditEvents action'.
4. AWS instead ends the message '... because no resource-based policy allows the cloudtrail-data:PutAuditEvents action', because the resource belongs to another account and only a resource policy on the channel could allow the call.
5. Control: repeat with a channel ARN in the caller's OWN account (000000000000) and no grant; the identity-based clause is correct there and must stay.

Replay: replay_wire_corpus(), fixture cloudtraildata-channel-resolution-rejections, step task#4.
