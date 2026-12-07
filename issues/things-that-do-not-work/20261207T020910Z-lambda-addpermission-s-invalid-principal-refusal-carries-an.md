Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.add-permission-naming-a-role-arn-or-a-session-arn
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.add-permission-naming-a-role-arn-or-a-session-arn|run#39|AssertionError|assert not wrong, "; ".join(wrong)
Issue-Commit: 3d90268d0049b87ab90e11a45a5baa798cc5ca02

# lambda AddPermission's invalid-Principal refusal carries an emulator-authored message instead of AWS's "The provided input'<principal>'was invalid. Member must satisfy expression: [\w+=,.@-]*" text

> _Note: this issue was identified against the code base at commit `3d90268d0049b87ab90e11a45a5baa798cc5ca02`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddPermission

## Description
One net-new root cause.

Cause 1 of 1: AddPermission refuses a Principal that is an assumed-role session ARN with the right error code but the wrong message text.

AWS: Smithy (lambda) models AddPermission (POST /2015-03-31/functions/{FunctionName}/policy, success 201) with Principal @required, @length(min 0, max 2048), @pattern "^[^\\s]+$", and the modeled client error InvalidParameterValueException (HTTP 400). A session ARN of the form arn:aws:sts::<account>:assumed-role/<role-name>/<session-name> satisfies the modeled member pattern, so the refusal comes from the service-side principal validation, which AWS words — as the recording shows — as HTTP 400 / InvalidParameterValueException with the message "The provided input'<principal>'was invalid. Member must satisfy expression: [\\w+=,.@-]* Please check your input and try again." The fixed text is "The provided input'", "'was invalid. Member must satisfy expression: [\\w+=,.@-]* Please check your input and try again." — note AWS emits no space on either side of the quoted value. The only variable part is the Principal value taken verbatim from the request; nothing else in the message varies. The refusal must also store no statement, so a subsequent GetPolicy answers 404 ResourceNotFoundException.

Emulator: the same call is refused with the right code and status but an emulator-authored sentence — InvalidParameterValueException / "The provided principal was invalid. Please check the principal and try again." The request's Principal value is not echoed and the "Member must satisfy expression" clause (with the [\\w+=,.@-]* expression AWS quotes) is absent. The check's other four legs (invoke denied before a grant, allowed under a role-ARN grant, denied after the grant is removed, and denied under the never-stored session grant) all matched, so only the message text diverges.

Why: clients and tooling branch on this message. Because the code InvalidParameterValueException is shared by dozens of AddPermission rejections (bad Action, bad SourceArn, un-assumable role, ...), the message is the only thing that identifies WHICH member was rejected; an operator or test asserting on AWS's "Member must satisfy expression" clause, or parsing the echoed principal out of the message to report it, gets nothing to match. A validation-message test that passes against this emulator fails against AWS.

Fix: AddPermission's principal validation in the lambda handler (the refusal it emits when the Principal is not an account id, a service principal or a role ARN) — it must emit AWS's input-validation text, quoting the rejected Principal from the request and the [\\w+=,.@-]* expression, instead of its own sentence. The code (InvalidParameterValueException), the 400 status and the "no statement stored" behaviour are already right and must stay.

Note: this is distinct from the already-fixed issue 20261130T011247Z-lambda-accepts-permission-event-source-and-event (which covers AddPermission guards that were not applied at all) and from 20261130T011247Z-lambda-refusal-messages-order-multiple-errors-and-quote.md (multi-violation clause ordering); here a single guard fires correctly and only its wording is wrong.

Traces: lambda.add-permission-naming-a-role-arn-or-a-session-arn.

## Evidence
Failing check: lambda.add-permission-naming-a-role-arn-or-a-session-arn (verdict: mismatch).

AssertionError: add-permission-session-arn: got ('InvalidParameterValueException', 'The provided principal was invalid. Please check the principal and try again.')

Expected (AWS, as the check's recorded expectation states): ('InvalidParameterValueException', "The provided input'<session-arn>'was invalid. Member must satisfy expression: [\\w+=,.@-]* Please check your input and try again."), HTTP 400, where <session-arn> is the request's Principal (arn:aws:sts::<account>:assumed-role/<caller-role>/<session-name>).

Actual (emulator): HTTP 400 / InvalidParameterValueException with the message 'The provided principal was invalid. Please check the principal and try again.' — correct code and status, wrong text: the rejected value is not echoed and the "Member must satisfy expression: [\\w+=,.@-]*" clause is missing.

All other legs of the check agreed with AWS: the untagged invoke is denied, a statement naming the caller role's ARN admits its session, removing it denies the session again, and the session-ARN statement is never stored.

## Steps to Reproduce
1. git_clone, then run the behavioral suite and replay check lambda.add-permission-naming-a-role-arn-or-a-session-arn.
2. Create an IAM role R (trusted by the account root) and a python3.12 function F with its own execution role.
3. Call sts:AssumeRole on R with RoleSessionName S, giving the session ARN arn:aws:sts::<account>:assumed-role/<R>/<S>.
4. Call lambda:AddPermission(FunctionName=F, StatementId='session-arn', Action='lambda:InvokeFunction', Principal='arn:aws:sts::<account>:assumed-role/<R>/<S>').
5. AWS answers 400 InvalidParameterValueException "The provided input'arn:aws:sts::<account>:assumed-role/<R>/<S>'was invalid. Member must satisfy expression: [\\w+=,.@-]* Please check your input and try again." The emulator answers 400 InvalidParameterValueException 'The provided principal was invalid. Please check the principal and try again.'
6. GetPolicy on F must then answer 404 ResourceNotFoundException (no statement stored).
