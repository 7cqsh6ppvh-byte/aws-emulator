Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__lambda.get-user-rejected-once-v2-reply-suppresses-admin-scope-and-allowed-on-v1
Issue-Key: cognito-idp__lambda.get-user-rejected-once-v2-reply-suppresses-admin-scope-and-allowed-on-v1|run#16|AssertionError|assert message == "Invalid Access Token", (
Issue-Commit: 4db851374eeba2bfd66eb4ebf34f349f77921dd0

# cognito-idp__lambda: GetUser with an access token whose aws.cognito.signin.user.admin scope a V2_0 pre-token-generation reply suppressed is refused with 'Access Token does not have required scopes' instead of AWS's 'Invalid Access Token'

> _Note: this issue was identified against the code base at commit `4db851374eeba2bfd66eb4ebf34f349f77921dd0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetUser

## Description
Cause 1 of 1: the NotAuthorizedException message GetUser returns for an access token that does not carry the `aws.cognito.signin.user.admin` scope is emulator-authored wording rather than AWS's sentence for that refusal class.

AWS: Smithy GetUser{AccessToken @pattern ^[A-Za-z0-9-_=.]+$} -> GetUserResponse models NotAuthorizedException (client, HTTP 403). A V2_0 pre token generation trigger reply whose claimsAndScopeOverrideDetails.accessTokenGeneration.scopesToSuppress lists `aws.cognito.signin.user.admin` removes that scope from the minted access token, and GetUser presented with that token is refused 400/NotAuthorizedException with the message `Invalid Access Token` — fixed text with no variable parts; Cognito does not disclose which scope was missing. (The scope-suppression behaviour of the V2_0 event is documented in the pre-token-generation trigger reference; the refusal message is recorded behavior only.)

Emulator: the suppression itself works (the V2_0 access token no longer carries the scope, and the V1_0 leg still allows GetUser) and the error code is right — `NotAuthorizedException` — but the message is `Access Token does not have required scopes`: `AssertionError: GetUser without the admin scope said 'Access Token does not have required scopes'`.

Why: the message is part of the refusal contract. A client (or test) matching on AWS's `Invalid Access Token` text sees an unknown error, and the emulator additionally leaks why the token was rejected — information AWS deliberately withholds for a token refusal, so error-handling and security-relevant log assertions written against AWS do not reproduce.

Fix: the refusal message in the access-token scope check of the GetUser handler (the self-service user-read path) in the cognito-idp crate — emit NotAuthorizedException with the message `Invalid Access Token` for a token missing the required scope, matching the generic token-refusal wording.

Traces: cognito-idp__lambda.get-user-rejected-once-v2-reply-suppresses-admin-scope-and-allowed-on-v1 (the earlier legs — V1_0 scope retained, GetUser on the V1_0 token returning the user's sub, the V2_0 token's sub and suppressed scope — all pass; the assertion fails on the message only). Open issue 20261128T011751Z-cognito-idp-lambda-trigger-contract-diverges-clientmetadata-propagation.md carries other pre-token-generation causes but not this check's key.

## Evidence
cognito-idp__lambda.get-user-rejected-once-v2-reply-suppresses-admin-scope-and-allowed-on-v1 [mismatch]:
```
File "check_cognito_idp__lambda_get_user_rejected_once_v2_reply_suppresses_admin_scope_and_allowed_on_v1.py", line 158, in run
  assert message == "Invalid Access Token", (
AssertionError: GetUser without the admin scope said 'Access Token does not have required scopes'
```
Expected: NotAuthorizedException with message exactly `Invalid Access Token` (fixed text, no request- or state-derived parts).
Actual: NotAuthorizedException with message `Access Token does not have required scopes`.
The preceding assertion on the error code (`code == "NotAuthorizedException"`) passes, so only the message diverges.

## Steps to Reproduce
1. lambda: create a function whose reply is {"claimsAndScopeOverrideDetails": {"accessTokenGeneration": {"scopesToSuppress": ["aws.cognito.signin.user.admin"]}}} and allow cognito-idp to invoke it.
2. cognito-idp: CreateUserPool with LambdaConfig.PreTokenGenerationConfig pointing at that function with LambdaVersion=V2_0; CreateUserPoolClient(ALLOW_ADMIN_USER_PASSWORD_AUTH); AdminCreateUser + AdminSetUserPassword(Permanent=True).
3. AdminInitiateAuth(ADMIN_USER_PASSWORD_AUTH) and take AuthenticationResult.AccessToken (its `scope` claim no longer lists aws.cognito.signin.user.admin).
4. GetUser(AccessToken=<that token>).
   Expected: NotAuthorizedException, message 'Invalid Access Token'.
   Actual: NotAuthorizedException, message 'Access Token does not have required scopes'.
5. Repeat steps 2-4 with LambdaVersion=V1_0: the scope survives and GetUser succeeds (this leg already passes).
