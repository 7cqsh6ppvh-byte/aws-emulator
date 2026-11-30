Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp.device-srp-auth-completes-with-a-locally-computed-device-verifier cognito-idp.e2e-remembered-device-skips-mfa-on-next-login cognito-idp.invalid-lambda-response-error
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-identity-provider|RespondToAuthChallenge|InvalidParameterException
Issue-Key: cognito-idp.invalid-lambda-response-error|run#22|AssertionError|assert code1 == "InvalidLambdaResponseException", (
Issue-Commit: d7cb387e87bf4c6063b5978e32f9c0454b811cfd

# cognito-idp: 2 net-new causes — the DEVICE_SRP_AUTH → DEVICE_PASSWORD_VERIFIER leg demands a Session the service never issues, and a malformed trigger reply is classed UnexpectedLambdaException instead of InvalidLambdaResponseException

> _Note: this issue was identified against the code base at commit `d7cb387e87bf4c6063b5978e32f9c0454b811cfd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RespondToAuthChallenge

## Description
Two net-new root causes in cognito-idp. Both are grounded in failing behavioral checks that the replay report does not mark ALREADY FILED or OWNED.

Cause 1 of 2: RespondToAuthChallenge refuses the DEVICE_PASSWORD_VERIFIER answer because it has no Session, while the DEVICE_SRP_AUTH reply that precedes it carries none.
AWS: Smithy — RespondToAuthChallenge input requires only ClientId and ChallengeName; Session (SessionType, @length min 20 max 4096, @sensitive) is OPTIONAL, and ChallengeNameType includes both DEVICE_SRP_AUTH and DEVICE_PASSWORD_VERIFIER. In the device-tracking handshake the DEVICE_SRP_AUTH reply returns ChallengeName=DEVICE_PASSWORD_VERIFIER with ChallengeParameters {SRP_B, SALT, SECRET_BLOCK} and NO Session member: the server's continuation state travels in SECRET_BLOCK, which the device password claim signs, so the client answers DEVICE_PASSWORD_VERIFIER with ClientId + ChallengeName + ChallengeResponses alone. Recorded behavior only for the absence of Session on that one leg; the recordings show the answer accepted with no Session and the leg completing into an AuthenticationResult (or, for a claim derived from the wrong device password, refused NotAuthorizedException "Incorrect username or password.").
Emulator: the DEVICE_SRP_AUTH leg is served correctly — it answers DEVICE_PASSWORD_VERIFIER with SRP_B, SALT and SECRET_BLOCK present — but it emits no Session on that reply, and the following RespondToAuthChallenge(ChallengeName=DEVICE_PASSWORD_VERIFIER) is then refused HTTP 400 InvalidParameterException with the message "Missing required parameter Session". In that message "Missing required parameter " is emulator-authored fixed text and "Session" is the member name; AWS has no such refusal for this call at all, because Session is not required. The emulator therefore both withholds the continuation token and insists on it, so the leg can never be answered: the client has nothing it could send.
Why: the whole remembered-device sign-in path is unreachable. A client that signs in with a remembered DEVICE_KEY is routed to DEVICE_SRP_AUTH, computes the SRP claim, and is then refused with an InvalidParameterException naming a member the SDK was right not to send — so devices can never skip MFA, device-bound access tokens (carrying device_key) are never issued, and the wrong-device-password refusal (NotAuthorizedException "Incorrect username or password.") is never reachable either.
Fix: the challenge-continuation handling in the RespondToAuthChallenge handler — the DEVICE_SRP_AUTH→DEVICE_PASSWORD_VERIFIER leg must either carry its state in the SECRET_BLOCK it already returns and accept the answer with no Session, or issue a Session on the DEVICE_SRP_AUTH reply; the unconditional "Session is required" precondition in that handler's input validation is what refuses the call today. Note the open issue 20261128T150754Z-cognito-idp-auth-flow-gating-device-tracking-and.md records as its Cause 6 that DEVICE_SRP_AUTH was never offered at all; it is now offered, and this is the next leg of the same flow — that issue carries neither of the check ids below.
Traces: cognito-idp.device-srp-auth-completes-with-a-locally-computed-device-verifier, cognito-idp.e2e-remembered-device-skips-mfa-on-next-login.

Cause 2 of 2: a user-pool trigger that returns a structurally invalid response is reported as an invocation failure instead of an invalid response.
AWS: Smithy — AdminCreateUser (and RespondToAuthChallenge, SignUp, AdminConfirmSignUp and the token-generation paths) model BOTH InvalidLambdaResponseException ("This exception is thrown when Amazon Cognito encounters an invalid Lambda response", httpError 400) and UnexpectedLambdaException ("This exception is thrown when Amazon Cognito encounters an unexpected exception with Lambda", httpError 400) as distinct client errors. They classify two different conditions: the trigger ran and returned, but what it returned does not match the event contract → InvalidLambdaResponseException; the trigger could not be invoked or raised → UnexpectedLambdaException. For a PreSignUp trigger that returns the event with response.autoConfirmUser set to a non-boolean, the recorded answer is HTTP 400 InvalidLambdaResponseException with message "Unrecognizable lambda output" — entirely fixed text, with no variable part — and the user is NOT created (AdminGetUser then answers UserNotFoundException "User does not exist.").
Emulator: answers UnexpectedLambdaException for the same call, so a malformed trigger reply is indistinguishable from a trigger that could not be invoked or timed out.
Why: a client branches on the error class to decide what to do — UnexpectedLambdaException is an invocation-side fault worth retrying, InvalidLambdaResponseException is a defect in the client's own trigger code that retrying will never clear. Collapsing the two makes a broken handler look like a transient Lambda problem, and makes the documented class for "my trigger returned the wrong shape" unreachable on every trigger-bearing operation.
Fix: trigger-reply validation and error classification in the Cognito trigger dispatcher shared by the AdminCreateUser/SignUp, AdminConfirmSignUp, PreAuthentication, CustomMessage and PreTokenGeneration paths — the reply must be validated against the event contract for the invoking triggerSource and a contract violation raised as InvalidLambdaResponseException, separately from the invocation-failure path. Open issue 20261128T011751Z-cognito-idp-lambda-trigger-contract-diverges-clientmetadata-propagation.md covers (Cause 1) the INVOCATION-failure wording for timeouts and throttles; it does not cover the malformed-reply classification and does not carry the check id below.
Traces: cognito-idp.invalid-lambda-response-error.

## Evidence
Cause 1 — both checks fail at the same call, the DEVICE_PASSWORD_VERIFIER answer that follows an accepted DEVICE_SRP_AUTH leg:
```
File "client.py", line 1094, in _make_api_call
  raise error_class(parsed_response, operation_name)
botocore.errorfactory.InvalidParameterException: An error occurred (InvalidParameterException) when calling the RespondToAuthChallenge operation: Missing required parameter Session
```
The preceding assertions passed, so the emulator did answer ChallengeName='DEVICE_PASSWORD_VERIFIER' with {SRP_B, SALT, SECRET_BLOCK} present, and the reply carried no Session (the checks forward Session only when the service supplies one: `if challenge.get("Session"): kwargs["Session"] = challenge["Session"]`).
Expected (AWS): the DEVICE_PASSWORD_VERIFIER answer sent with ClientId + ChallengeName + ChallengeResponses and no Session is accepted — ChallengeName absent from the reply and an AuthenticationResult whose access token verifies against the pool JWKS and carries device_key = the confirmed DeviceKey; the same claim derived from a different device password is refused HTTP 403 NotAuthorizedException, message 'Incorrect username or password.' (fixed text), with no AuthenticationResult.
Actual (emulator): HTTP 400 InvalidParameterException, message 'Missing required parameter Session' — a refusal AWS does not have for this input, naming a member the model marks optional.

Cause 2 —
```
File "check_cognito_idp_invalid_lambda_response_error.py", line 294, in run
  assert code1 == "InvalidLambdaResponseException", (
AssertionError: AdminCreateUser (PreSignUp): expected InvalidLambdaResponseException, got UnexpectedLambdaException
```
The PreSignUp trigger under test returns the event with `response['autoConfirmUser'] = 'not-a-boolean'`.
Expected (AWS): HTTP 400, Error.Code 'InvalidLambdaResponseException', Error.Message 'Unrecognizable lambda output' (fixed text, no variable part), and the user absent afterwards (AdminGetUser → 404 UserNotFoundException 'User does not exist.').
Actual (emulator): Error.Code 'UnexpectedLambdaException'. Pool ids, client ids, user names, device keys, function ARNs and SRP material in these runs are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Replay the three check ids in trace_ids.
2. Cause 1 (minimal repro): CreateUserPool with DeviceConfiguration={ChallengeRequiredOnNewDevice:true, DeviceOnlyRememberedOnUserPrompt:true}; SetUserPoolMfaConfig MfaConfiguration='OPTIONAL' with SoftwareTokenMfaConfiguration Enabled; CreateUserPoolClient with ExplicitAuthFlows=['ALLOW_USER_PASSWORD_AUTH','ALLOW_REFRESH_TOKEN_AUTH']; create a user with a permanent password and enrol TOTP (AssociateSoftwareToken / VerifySoftwareToken / SetUserMFAPreference). Sign in with USER_PASSWORD_AUTH, complete SOFTWARE_TOKEN_MFA, take NewDeviceMetadata{DeviceKey, DeviceGroupKey}. ConfirmDevice with an SRP salt/verifier derived over the RFC 5054 3072-bit group from deviceGroupKey+deviceKey, then UpdateDeviceStatus 'remembered'. Sign in again with DEVICE_KEY in AuthParameters to reach ChallengeName='DEVICE_SRP_AUTH'; answer it with SRP_A to reach ChallengeName='DEVICE_PASSWORD_VERIFIER'; observe the reply carries no Session. Now call RespondToAuthChallenge(ClientId, ChallengeName='DEVICE_PASSWORD_VERIFIER', ChallengeResponses=<the signed device password claim>) with NO Session. Expected: accepted, tokens issued. Observed: 400 InvalidParameterException 'Missing required parameter Session'.
3. Cause 2 (minimal repro): create a Lambda whose handler returns the event with response['autoConfirmUser'] = 'not-a-boolean'; UpdateUserPool LambdaConfig={'PreSignUp': <fn arn>}; call AdminCreateUser. Expected: 400 InvalidLambdaResponseException 'Unrecognizable lambda output' and the user absent. Observed: UnexpectedLambdaException. Clearing LambdaConfig must let the identical AdminCreateUser succeed (that positive control already passes).
