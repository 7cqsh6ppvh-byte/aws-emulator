Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__events__lambda.lambda-target-in-another-account-without-role-arn-rejected
Issue-Key: cloudwatch__events__lambda.lambda-target-in-another-account-without-role-arn-rejected|run#26|AssertionError|assert got == want, f"PutTargets naming another account's function answered {got!r}, expected {want!r}"
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# events PutTargets: a cross-account Lambda target with no RoleArn is refused 403 AccessDeniedException instead of 400 ValidationException "RoleArn is required for target <arn>."

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
Cause 1 of 1: PutTargets validates cross-account targeting as an authorization failure instead of as the missing-RoleArn input validation AWS performs.

AWS: Smithy (eventbridge/events): PutTargets.Targets is a required TargetList; its modeled errors are ConcurrentModificationException, InternalException, LimitExceededException, ManagedRuleException and ResourceNotFoundException — neither ValidationException nor AccessDeniedException is modeled on this operation, so the refusal shape is recorded behavior only. The recording shows PutTargets naming a Lambda function ARN in another account, with no RoleArn on the target entry, refused with HTTP 400, code `ValidationException` and message `RoleArn is required for target <target arn>.` The fixed text is `RoleArn is required for target ` and the trailing `.`; the variable part is the target's `Arn` exactly as it appeared in the request. The rule AWS states is a request-shape rule: a target outside the rule's own account must carry a RoleArn, so the refusal is reached before any permission is consulted.

Emulator: the call is refused with code `AccessDeniedException` and message `Access to the resource <target arn> is denied. Reason: Adding cross-account target is not permitted.` — a different error class (and, for AccessDeniedException, a different HTTP status class) and a message that states a prohibition rather than the missing member.

Why: a client that handles this by supplying a RoleArn and retrying cannot tell from the emulator's answer that a RoleArn is what is missing — AccessDeniedException reads as "this caller may not do this" and is normally not retried with a corrected request. Error-class-based routing (validation errors surfaced to the user, access-denied errors escalated to an operator) routes this refusal to the wrong place, and SDK retry/classification logic treats the two codes differently.

Fix: PutTargets' input validation in the events handler — the cross-account check on each target entry must emit ValidationException with AWS's message for a target that names another account and carries no RoleArn, ahead of any authorization decision.

Traces: cloudwatch__events__lambda.lambda-target-in-another-account-without-role-arn-rejected.

## Evidence
Expected: `('ValidationException', 'RoleArn is required for target arn:aws:lambda:<region>:<other-account>:function:<name>.')` at HTTP 400.
Actual: `('AccessDeniedException', 'Access to the resource arn:aws:lambda:<region>:<other-account>:function:<name> is denied. Reason: Adding cross-account target is not permitted.')`.
Replay output: `AssertionError: PutTargets naming another account's function answered ('AccessDeniedException', 'Access to the resource arn:aws:lambda:us-west-2:111122223333:function:sim2real-xsvc-xacct-ceecebf6f463 is denied. Reason: Adding cross-account target is not permitted.'), expected ('ValidationException', 'RoleArn is required for target arn:aws:lambda:us-west-2:111122223333:function:sim2real-xsvc-xacct-ceecebf6f463.')` (check line 139). The account id and function name in the message are values of the request, not part of the template.

## Steps to Reproduce
1. PutRule to create an EventBridge rule on the default bus.
2. PutTargets on that rule with a single target whose Arn is a Lambda function ARN in a different account id and with no RoleArn member set.
3. Observe the refusal: code AccessDeniedException with the "Adding cross-account target is not permitted" message, instead of HTTP 400 ValidationException `RoleArn is required for target <arn>.`
