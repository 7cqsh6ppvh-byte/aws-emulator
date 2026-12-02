Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__cognito-idp__lambda.cognito-trigger-wrong-lambda-arn-negative
Issue-Key: apigateway__cognito-idp__lambda.cognito-trigger-wrong-lambda-arn-negative|run#15|AssertionError|assert message_before == expected_message, (
Issue-Commit: 8c7126de35c6057a8c566d650641745576d9f67b

# apigateway__cognito-idp__lambda: a user-pool trigger pointing at a nonexistent function is refused with an emulator-authored "failed with error Function not found: <arn>:$LATEST" message instead of AWS's "<Trigger> invocation failed due to error AccessDeniedException."

> _Note: this issue was identified against the code base at commit `8c7126de35c6057a8c566d650641745576d9f67b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminInitiateAuth

## Description
One net-new root cause.

Cause 1 of 1: the UnexpectedLambdaException raised when a user-pool LambdaConfig trigger names a function ARN that does not exist carries the wrong message text.
AWS: recorded behavior only for the wording; the model only states the error class. Smithy (cognito-idp): UnexpectedLambdaException — "This exception is thrown when Amazon Cognito encounters an unexpected exception with Lambda"; it is a client error served with HTTP 400, and it is one of the trigger-failure errors modelled on AdminInitiateAuth. When the pool's LambdaConfig names a never-created function, Cognito's invoke of that ARN is denied (the resource does not exist, so the invoke is an authorization failure, not a resolution failure) and the refusal message is `<TriggerName> invocation failed due to error <LambdaErrorCode>.` — recorded here as `PostAuthentication invocation failed due to error AccessDeniedException.` The FIXED text of that template is ` invocation failed due to error ` plus the trailing `.`; the VARIABLE parts are the LambdaConfig trigger name taken from the pool (`PostAuthentication`, `PreSignUp`, `PreTokenGeneration`, …) and the Lambda-side error class (`AccessDeniedException`). The function ARN is NOT part of the message AWS serves.
Emulator: the error code is right (`UnexpectedLambdaException`) but the message is `PostAuthentication failed with error Function not found: arn:aws:lambda:<region>:<account>:function:<name>:$LATEST.` — a different template (`<Trigger> failed with error <...>.`), carrying the Lambda SDK's own "Function not found" prose and the resolved ARN with a `$LATEST` qualifier that the pool's LambdaConfig never contained.
Why: a client that branches on, logs or asserts the refusal text cannot tell a misconfigured/absent trigger function from any other trigger failure, because the emulator uses one `failed with error <lambda prose>` shape for every cause while AWS distinguishes them by the Lambda error class in a fixed `invocation failed due to error <Code>.` sentence. It also leaks an internal `:$LATEST`-qualified ARN into a user-visible message.
Related-but-not-covering: open issue 20261128T011751Z-cognito-idp-lambda-trigger-contract-diverges-clientmetadata-propagation.md (Cause 1) reports the same `<Trigger> failed with error …` shape for trigger TIMEOUT and THROTTLE conditions under the cognito-idp__lambda heading, but it carries neither this check's replay key nor the absent-function condition and its AccessDeniedException wording, so it does not cover this failure.
Fix: the Cognito trigger dispatcher's failure-classification/message builder shared by the AdminInitiateAuth / InitiateAuth / SignUp handlers — map an invoke that cannot reach the configured function to the Lambda error class and render AWS's `<TriggerName> invocation failed due to error <Code>.` sentence without the function ARN.
Traces: apigateway__cognito-idp__lambda.cognito-trigger-wrong-lambda-arn-negative

## Evidence
Check apigateway__cognito-idp__lambda.cognito-trigger-wrong-lambda-arn-negative, assertion at check line 70:

AssertionError: expected message 'PostAuthentication invocation failed due to error AccessDeniedException.', got 'PostAuthentication failed with error Function not found: arn:aws:lambda:us-west-2:000000000000:function:sim2real-never-created-08843a463d2a:$LATEST.'

The error CODE matched (`UnexpectedLambdaException`, asserted immediately before and passing); only the message diverged. The concrete function name/account/region in the recorded string are per-run values, not part of the requirement — the requirement is that AWS's message contains no ARN at all and uses the `<Trigger> invocation failed due to error <LambdaErrorCode>.` template.

## Steps to Reproduce
1. CreateUserPool with LambdaConfig={"PostAuthentication": "arn:aws:lambda:<region>:<account>:function:<a-name-that-was-never-created>"}.
2. CreateUserPoolClient with ExplicitAuthFlows=["ALLOW_ADMIN_USER_PASSWORD_AUTH"]; AdminCreateUser (MessageAction=SUPPRESS) and AdminSetUserPassword (Permanent=true).
3. Call AdminInitiateAuth with AuthFlow=ADMIN_USER_PASSWORD_AUTH for that user.
4. Observe the ClientError: code is UnexpectedLambdaException (correct) and the message must be exactly 'PostAuthentication invocation failed due to error AccessDeniedException.'; the emulator serves 'PostAuthentication failed with error Function not found: <arn>:$LATEST.'
