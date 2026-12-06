Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__lambda.post-authentication-error-rejected-without-admin-initiate-auth-client-metadata
Issue-Key: cognito-idp__lambda.post-authentication-error-rejected-without-admin-initiate-auth-client-metadata|run#20|AssertionError|assert error["Message"] == "PostAuthentication failed with error metadata keys: none.", (
Issue-Commit: 7e92ff616e3b3d3248cea4d4a62006ee9cb514f2

# cognito-idp: AdminInitiateAuth's ClientMetadata is passed to the PostAuthentication trigger, which AWS withholds from it

> _Note: this issue was identified against the code base at commit `7e92ff616e3b3d3248cea4d4a62006ee9cb514f2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AdminInitiateAuth

## Description
One net-new root cause in the Cognito user-pool Lambda-trigger contract, surviving on the one cognito-idp__lambda check the replay does not already attribute to an open issue.

Open issue 20261128T011751Z-cognito-idp-lambda-trigger-contract-diverges-clientmetadata-propagation.md lists this same check id, but only for two other symptoms: its Cause 9 (a raising PostAuthentication trigger did not fail the sign-in at all) and its Cause 2 (ClientMetadata reaching PreTokenGeneration). Both of those are now past: the sign-in IS refused with UserLambdaValidationException and the failure has moved to the trigger event's clientMetadata for the PostAuthentication trigger, a different trigger from the one Cause 2 names, with a different replay key. That issue therefore does not cover this cause.

Cause 1 of 1: the ClientMetadata of an AdminInitiateAuth request is delivered to the PostAuthentication trigger's event.

AWS: AdminInitiateAuth invokes the PostAuthentication trigger but does not pass ClientMetadata to it. Smithy: AdminInitiateAuthRequest.ClientMetadata documents that "The ClientMetadata value is passed as input to the functions for only the following triggers: Pre signup, Pre authentication, User migration" and that "This request also invokes the functions for the following triggers, but doesn't pass ClientMetadata: Post authentication, Custom message, Pre token generation, Create auth challenge, Define auth challenge, Custom email sender, Custom SMS sender". So on AWS a PostAuthentication handler that reads event["request"]["clientMetadata"] sees it absent (or empty) no matter what the caller sent. When that trigger raises, Cognito refuses the sign-in with HTTP 400 / error code UserLambdaValidationException and a message whose fixed text is "PostAuthentication failed with error " + the message the trigger raised + "." — the trailing part is the trigger's own text, a value from the function, not part of the template.

Emulator: forwards the request's ClientMetadata into the PostAuthentication event. The trigger, which raises "metadata keys: " followed by the sorted clientMetadata key names (or "none" when the map is empty), saw the keys the AdminInitiateAuth call sent, so the refusal message came back as 'PostAuthentication failed with error metadata keys: origin,shift.' where AWS answers 'PostAuthentication failed with error metadata keys: none.'. The status (400) and the error code (UserLambdaValidationException) match; only the trigger-visible clientMetadata, and therefore the message text the trigger produces, diverge. Generally: whatever key-value pairs the caller puts in AdminInitiateAuth.ClientMetadata become visible to the PostAuthentication function on the emulator and must not be.

Why: a PostAuthentication trigger is commonly used as a last authorization gate, and the documented contract lets it treat ClientMetadata as unavailable on this path — any value present must have come from a flow that does pass it. On the emulator a caller can inject arbitrary key-value pairs into that trigger's input simply by setting ClientMetadata on AdminInitiateAuth, so a handler that branches on those keys (or that logs/trusts them as internal context) takes a different branch than it would on AWS. It also leaks caller-supplied data into a trigger AWS keeps it out of.

Fix: the trigger-event construction in the AdminInitiateAuth handler (and the InitiateAuth path that shares it) must omit ClientMetadata when building the PostAuthentication event, mirroring the per-trigger allow-list the model documents (pass it only to Pre signup, Pre authentication and User migration for this operation).

Traces: cognito-idp__lambda.post-authentication-error-rejected-without-admin-initiate-auth-client-metadata.

## Evidence
Check cognito-idp__lambda.post-authentication-error-rejected-without-admin-initiate-auth-client-metadata [mismatch].

Setup: a user pool with LambdaConfig.PostAuthentication pointing at a python3.12 function whose handler raises Exception("metadata keys: " + ",".join(sorted(event["request"].get("clientMetadata") or {})) or "none") for usernames beginning "held-"; AdminInitiateAuth is then called with AuthFlow=ADMIN_USER_PASSWORD_AUTH and ClientMetadata={"origin": "kiosk", "shift": "night"}.

Expected (AWS): the call is refused with HTTP 400, Error.Code = "UserLambdaValidationException", Error.Message = "PostAuthentication failed with error metadata keys: none." — "none" because AdminInitiateAuth does not pass ClientMetadata to the Post authentication trigger.

Actual (emulator): refused with the right status and Error.Code = "UserLambdaValidationException", but Error.Message = "PostAuthentication failed with error metadata keys: origin,shift." — the two ClientMetadata keys sent on the AdminInitiateAuth request were present in the trigger event.

Replay assertion:
  assert error["Message"] == "PostAuthentication failed with error metadata keys: none."
  AssertionError: the trigger's message, which lists the ClientMetadata keys it saw, was 'PostAuthentication failed with error metadata keys: origin,shift.'

(The key names origin/shift and the user name prefix are this check's inputs; the requirement is that no caller-supplied ClientMetadata key reaches the PostAuthentication event.)

## Steps to Reproduce
1. Create a user pool and a user pool client with ExplicitAuthFlows=["ALLOW_ADMIN_USER_PASSWORD_AUTH", "ALLOW_REFRESH_TOKEN_AUTH"].
2. Create a Lambda function (python3.12) whose handler raises an exception naming the sorted keys of event["request"].get("clientMetadata") ("none" when empty), grant cognito-idp.amazonaws.com lambda:InvokeFunction on it with SourceArn = the pool ARN, and attach it with UpdateUserPool LambdaConfig={"PostAuthentication": <arn>}.
3. AdminCreateUser + AdminSetUserPassword (Permanent=true) for a user.
4. Call AdminInitiateAuth with AuthFlow=ADMIN_USER_PASSWORD_AUTH, the user's credentials, and ClientMetadata={"origin":"kiosk","shift":"night"}.
5. Inspect the refusal: AWS returns 400 UserLambdaValidationException with message "PostAuthentication failed with error metadata keys: none."; the emulator returns "...metadata keys: origin,shift.", showing the ClientMetadata reached the Post authentication trigger.

Replay key: cognito-idp__lambda.post-authentication-error-rejected-without-admin-initiate-auth-client-metadata
