Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__stepfunctions.test-state-denied-without-permission iam__stepfunctions.test-state-reveal-secrets-requires-permission iam__stepfunctions.delete-activity-refused-by-resource-tag-deny
Issue-Key: iam__stepfunctions.test-state-denied-without-permission|run#14|AssertionError|assert refused == expected_denied, f"expected {expected_denied!r}, got {refused!r}"
Issue-Key: iam__stepfunctions.test-state-reveal-secrets-requires-permission|run#10|AssertionError|assert refused == expected, f"expected {expected!r}, got {refused!r}"
Issue-Key: iam__stepfunctions.delete-activity-refused-by-resource-tag-deny|run#15|AssertionError|assert refused == expected, f"deleting the {_GUARDED}-tagged activity gave {refused!r}, expected {expected!r}"
Issue-Commit: 538af8237c4f9cefb14aead3fff1877c7c8f1f36

# iam__stepfunctions: every states: AccessDeniedException appends the authorization-details console trailer AWS does not send

> _Note: this issue was identified against the code base at commit `538af8237c4f9cefb14aead3fff1877c7c8f1f36`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestState

## Description
One net-new root cause, reached by three checks (two implicit denies and one explicit deny).

Cause 1 of 1: the Step Functions denial message carries a second sentence AWS does not emit for this class.

AWS: recorded behaviour only — no Smithy member carries the message text; `AccessDeniedException` is the code and the status is 400. For a `states:` action refused by identity-based policy the message is EXACTLY one sentence, in two wordings:
  * implicit deny — `User: <caller ARN> is not authorized to perform: <states action> on resource: <resource ARN> because no identity-based policy allows the <states action> action`
  * explicit deny — `User: <caller ARN> is not authorized to perform: <states action> on resource: <resource ARN> with an explicit deny in an identity-based policy`
Everything outside the angle brackets is fixed text; the caller ARN, the action and the resource ARN are taken from the request and the emulator's state (the resource is `arn:aws:states:<region>:<account>:*:*` where the call names no single resource). Nothing is appended after the sentence.

Emulator: the sentence itself is right — code, status and wording all match — but a second sentence is appended to every one of them: `. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>`. Observed on all three refusals: the implicit deny of `states:TestState`, the implicit deny of `states:RevealSecrets` (TestState allowed, RevealSecrets not), and the explicit resource-tag deny of `states:DeleteActivity` on the production-tagged activity. The `<id>` is a per-run value; the defect is that the trailer is present at all.

Why: a client that compares the denial message — an SDK retry/annotation rule, a test, an operator reading the refusal — gets text AWS never returns for a Step Functions refusal, so any message match fails; and the trailer points a reader at a console URL and a `GetRequestAuthorizationDetails` authorization id that answer nothing in this environment.

Fix: the denial-message composition on the Step Functions authorization gate (the `states:` AccessDeniedException path in services/service-com-amazonaws-sfn-awsstepfunctions/src/state/, which builds the refusal for both the no-grant and the explicit-deny verdict) must withhold the authorization-details trailer for this class, the way the IAM crate already withholds it for one of its own classes (`DeniedRequest::points_at_its_detail`). Open issue `20261126T150000Z-iam-3-causes-still-open-access-key-id-class-denial-trailer-and-unpublished-policy-arn.md` (its cause 2) analyses the trailer for IAM's OWN denials and is blocked on which iam: classes carry it; it names no `states:` action and does not cover these three refusals, which are unambiguous — all three Step Functions legs want the trailer ABSENT, in both the implicit- and the explicit-deny wording.

Traces: iam__stepfunctions.test-state-denied-without-permission, iam__stepfunctions.test-state-reveal-secrets-requires-permission, iam__stepfunctions.delete-activity-refused-by-resource-tag-deny.

## Evidence
Three failing checks, one cause. In each the expected and actual differ only by the appended trailer.

[mismatch] iam__stepfunctions.test-state-denied-without-permission
  expected ('AccessDeniedException', 'User: arn:aws:iam::<account>:user/<user> is not authorized to
  perform: states:TestState on resource: arn:aws:states:<region>:<account>:*:* because no
  identity-based policy allows the states:TestState action')
  got      the same sentence + '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>
  #/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API
  with the following authorization id: <id>'

[mismatch] iam__stepfunctions.test-state-reveal-secrets-requires-permission
  expected ('AccessDeniedException', 'User: ... is not authorized to perform: states:RevealSecrets on
  resource: arn:aws:states:<region>:<account>:*:* because no identity-based policy allows the
  states:RevealSecrets action')
  got      the same sentence + the same '. Go to https://... authorization id: <id>' trailer
  (the caller's policy allows states:TestState and not states:RevealSecrets)

[mismatch] iam__stepfunctions.delete-activity-refused-by-resource-tag-deny
  expected ('AccessDeniedException', 'User: arn:aws:sts::<account>:assumed-role/<role>/<session> is
  not authorized to perform: states:DeleteActivity on resource:
  arn:aws:states:<region>:<account>:activity:<activity> with an explicit deny in an identity-based
  policy')
  got      the same sentence + the same '. Go to https://... authorization id: <id>' trailer

The account id, user/role/session names, activity name, region and the authorization id are per-run
values; the requirement is the sentence and the absence of anything after it.

## Steps to Reproduce
1. Cause 1, leg A: create an IAM user whose inline policy allows no states: action, give it an access
   key, and call states:TestState as that user. Expect HTTP 400 / AccessDeniedException with the one
   sentence 'User: <arn> is not authorized to perform: states:TestState on resource:
   arn:aws:states:<region>:<account>:*:* because no identity-based policy allows the states:TestState
   action' and NOTHING after it.
2. Leg B: give that user an inline policy allowing only states:TestState on '*', then call TestState
   with revealSecrets=true. Expect the same one-sentence refusal naming states:RevealSecrets.
3. Leg C: create two activities tagged env=production and env=staging, assume a role whose policy
   Denies states:DeleteActivity when aws:ResourceTag/env=production, and DeleteActivity the
   production-tagged one. Expect the one-sentence explicit-deny wording ('... with an explicit deny in
   an identity-based policy') and nothing after it.
4. In all three the emulator appends '. Go to https://<region>.console.aws.amazon.com/iam/home?region=
   <region>#/authorization-details/<id> for complete details, or call the
   GetRequestAuthorizationDetails API with the following authorization id: <id>'.
