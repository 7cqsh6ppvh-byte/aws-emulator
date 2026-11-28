Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-identity-get-openid-token-error-lifecycle
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-identity-get-openid-token-error-lifecycle cogid-creds-developer-authenticated-credentials-envelope
Issue-Shape-Id: com.amazonaws.cognitoidentity#AWSCognitoIdentityService
Issue-Key: cognito-identity|GetOpenIdToken|4xx->2xx|$.__type
Issue-Key: cognito-identity|GetOpenIdToken|4xx->2xx|$.message
Issue-Key: cognito-identity|GetOpenIdToken|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: cognito-identity|GetOpenIdToken|4xx->2xx|status
Issue-Key: cognito-identity|GetCredentialsForIdentity|4xx->4xx|$.__type
Issue-Key: cognito-identity|GetCredentialsForIdentity|4xx->4xx|$.message
Issue-Key: cognito-identity|GetCredentialsForIdentity|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: f00d16e8e471e07ac6d35ff544ac03f5d21434a7

# cognito-identity: 2 net-new login-token refusal root causes — GetOpenIdToken accepts a logins mismatch, and GetCredentialsForIdentity reports CustomRoleArn ineligibility before validating the login token

> _Note: this issue was identified against the code base at commit `f00d16e8e471e07ac6d35ff544ac03f5d21434a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetOpenIdToken

## Description
Wire-corpus replay of simparity-wire-aws-v1 against the emulator built from this checkout (490/498 steps passed, 8 mismatched) leaves two net-new root causes on cognito-identity's login-token validation path. They share one fault: the stage that decides whether the Logins map presented to a token/credential-vending operation actually authorizes the named identity either does not run at all, or runs too late to own the response. In both causes the emulator's answer is not the refusal AWS gives.

=== Cause 1 of 2: GetOpenIdToken answers 200 for a Logins map that does not match the identity, instead of refusing it ===

AWS: GetOpenIdToken takes IdentityId (required, @length 1..55, @pattern ^[\w-]+:[0-9a-f-]+$) and Logins (LoginsMap, @length 0..10) and returns {IdentityId, Token}. Smithy (com.amazonaws.cognitoidentity#AWSCognitoIdentityService, awsJson1_1): GetOpenIdToken's modeled errors are ExternalServiceException(400), InternalErrorException(500), InvalidParameterException(400), NotAuthorizedException(client, @httpError 403), ResourceConflictException(409), ResourceNotFoundException(404), TooManyRequestsException(429). The model does not state which Logins values authorize a given identity, so the rule is recorded behavior: when the Logins map presented does not correspond to a login already linked to that identity (or to the pool), AWS refuses the call rather than minting a token. The recorded response is HTTP 400 with __type NotAuthorizedException and message "Logins don't match. Please include at least one valid login for this identity or identity pool." and an x-amzn-errortype header naming the same error. That message is entirely fixed text — it interpolates no identity id, pool id, provider name or member name, so no part of it is a per-run value. Note the recorded status for this refusal is 400, not the model's defaulted 403 for NotAuthorizedException.

Emulator: the call is answered HTTP 200 with a minted OpenID token. No __type, no message and no x-amzn-errortype are emitted at all — the refusal is absent rather than mis-worded, and a token is handed out for an identity the presented logins do not authorize.

Why: NotAuthorizedException is the client's "this login is stale, forged, or belongs to a different identity — re-authenticate" signal. A client relying on AWS's behavior treats a 200 from GetOpenIdToken as proof that the login it holds is bound to that identity, and carries the returned Token straight into GetCredentialsForIdentity or sts:AssumeRoleWithWebIdentity. Against the emulator any caller that can name an identity id obtains a valid pool token for it with an unrelated or absent login, so the identity-to-login binding that the whole federation path rests on is not enforced; negative tests written to prove a mismatched login is rejected pass vacuously, and the exception-handling branch for NotAuthorizedException is never exercised.

Fix: the Logins validation stage of the GetOpenIdToken handler — before minting, resolve each Logins entry against the linked logins recorded in identity-pool state for the given IdentityId and refuse with NotAuthorizedException carrying the fixed message above (HTTP 400, __type and x-amzn-errortype set) when none of them matches; only then proceed to the token serializer.

Traces: fixture cognito-identity-get-openid-token-error-lifecycle step task#6 (expected 400 NotAuthorizedException, got 200).

=== Cause 2 of 2: GetCredentialsForIdentity applies the CustomRoleArn eligibility rule before validating the Logins token, so an invalid login token is reported as InvalidParameterException ===

AWS: GetCredentialsForIdentity takes IdentityId (required), Logins (LoginsMap, @length 0..10) and CustomRoleArn (ARNString, @length 20..2048) and returns {IdentityId, Credentials}; modeled errors are ExternalServiceException(400), InternalErrorException(500), InvalidIdentityPoolConfigurationException(400), InvalidParameterException(400), NotAuthorizedException(client, @httpError 403), ResourceConflictException(409), ResourceNotFoundException(404), TooManyRequestsException(429). The ordering is recorded behavior: AWS authenticates the Logins entries FIRST, so when a Logins value is not a Cognito-issued OpenID token the call is refused with NotAuthorizedException and the message "Invalid login token. Not a Cognito token." — wholly fixed text, no interpolated values — even when the same request also carries a CustomRoleArn the identity is not eligible for. The CustomRoleArn eligibility refusal ("Only SAML providers and providers with RoleMappings support custom role ARN.", also fixed text) is only reached once the login token itself authenticates. Recorded status for the refusal is 400.

Emulator: the request is refused HTTP 400 but with __type InvalidParameterException and message "Only SAML providers and providers with RoleMappings support custom role ARN.", and header x-amzn-errortype "InvalidParameterException:" — the CustomRoleArn eligibility check wins over the token check. The expected response is __type NotAuthorizedException with message "Invalid login token. Not a Cognito token." and a matching x-amzn-errortype. So both the error code and the message class are wrong: the emulator reports a request-shape problem where AWS reports an authentication failure.

Why: the two errors mean opposite things to a client. NotAuthorizedException is retryable after re-authentication; InvalidParameterException is permanent and tells the caller to change its request. A client relying on AWS's behavior drops the CustomRoleArn and retries, gets the same refusal because the real problem was the token, and concludes the role-mapping configuration is broken. Error-classification branches keyed on NotAuthorizedException never fire, and the diagnostic points at the wrong input member.

Fix: the GetCredentialsForIdentity handler's validation ordering — authenticate every Logins entry (recognising tokens this service's own GetOpenIdToken / GetOpenIdTokenForDeveloperIdentity issued for this pool as valid Cognito tokens) BEFORE evaluating CustomRoleArn eligibility, and emit NotAuthorizedException with the fixed "Invalid login token. Not a Cognito token." message, __type and x-amzn-errortype when a Logins value is not a pool-issued OpenID token. Keep the existing CustomRoleArn message for requests whose logins do authenticate.

Traces: fixture cogid-creds-developer-authenticated-credentials-envelope step task#7 (expected NotAuthorizedException, got InvalidParameterException).

=== Open issues that do NOT cover these ===
The replay report records no owner for either cause. 20261125T230334Z-cognito-identity-kms-s3-reopens-getcredentialsforidentity-refuses-a-just-minted-developer-identity.md is the MIRROR of Cause 2 — it covers "Invalid login token. Not a Cognito token." being raised for a token that IS pool-issued and must be accepted; Cause 2 here is that same message being MISSING where it belongs, behind the CustomRoleArn check, so fixing one without the other restores the defect in the opposite direction. 20261029T173827Z-cognito-identity-10-net-new-token-credential-refusal.md and 20261128T145220Z-cognito-identity-7-net-new-identity-linking-root.md concern token signing, forged-login acceptance and GetId/link conflicts, not GetOpenIdToken's logins-mismatch refusal. 20261029T230931Z-cognito-identity-identity-merge-and-login-list-state.md and 20261125T014344Z-cognito-identity-getcredentialsforidentity-vends-a-credentials-accesskeyid-that.md own other steps of these same fixtures (DescribeIdentity Logins state and the vended AccessKeyId class) and presuppose a call that succeeds.

## Evidence
Wire-corpus replay, trace set simparity-wire-aws-v1, emulator up (/__admin/health 200): 57 fixtures replayed, 498 steps, 490 passed, 8 mismatched, score 98.4%.

Cause 1 — fixture cognito-identity-get-openid-token-error-lifecycle, step task#6, operation GetOpenIdToken:
  verdict mismatch, expected_status 400, actual_status 200
  status: expected 400, got 200
  $.__type: missing (expected 'NotAuthorizedException', got None)
  $.message: missing (expected "Logins don't match. Please include at least one valid login for this identity or identity pool.", got None)
  $headers.x-amzn-errortype: missing (expected <set>, got None)
Message classification: the expected message is 100% fixed text; it has no variable parts, so the divergence is the total absence of the refusal, not any per-run value.

Cause 2 — fixture cogid-creds-developer-authenticated-credentials-envelope, step task#7, operation GetCredentialsForIdentity:
  verdict mismatch, expected_status 400, actual_status 400
  $.__type: value_mismatch (expected 'NotAuthorizedException', got 'InvalidParameterException')
  $.message: value_mismatch (expected 'Invalid login token. Not a Cognito token.', got 'Only SAML providers and providers with RoleMappings support custom role ARN.')
  $headers.x-amzn-errortype: shape_mismatch (got 'InvalidParameterException:')
Message classification: both the expected and the actual message are wholly fixed text for their respective error classes — neither interpolates a request or state value — so the divergence is the error class selected, i.e. the order in which the handler's checks run.

Smithy consulted (services/service-com-amazonaws-cognitoidentity-awscognitoidentityservice/smithy-model/com-amazonaws-cognitoidentity-awscognitoidentityservice.json): GetOpenIdToken input {IdentityId required @length 1..55 @pattern ^[\w-]+:[0-9a-f-]+$, Logins LoginsMap @length 0..10}, output {IdentityId, Token OIDCToken @sensitive}, errors include NotAuthorizedException (client, @httpError 403) and InvalidParameterException (400). GetCredentialsForIdentity input {IdentityId required, Logins @length 0..10, CustomRoleArn @length 20..2048}, output {IdentityId, Credentials}, same two errors modeled. The model does not rank the checks or give the messages; the ordering, the 400 status for these refusals and the two message texts are recorded behavior.

## Steps to Reproduce
Cause 1 (fixture cognito-identity-get-openid-token-error-lifecycle, step task#6):
1. CreateIdentityPool(IdentityPoolName=<name>, AllowUnauthenticatedIdentities=true) and GetId against it to obtain an IdentityId.
2. Walk the fixture's OpenID-token error lifecycle to the point where GetOpenIdToken is called with a Logins map that does not match any login linked to that IdentityId or pool.
3. AWS answers HTTP 400 with __type NotAuthorizedException, message "Logins don't match. Please include at least one valid login for this identity or identity pool." and an x-amzn-errortype header naming NotAuthorizedException. The emulator answers HTTP 200 and mints a Token.

Cause 2 (fixture cogid-creds-developer-authenticated-credentials-envelope, step task#7):
1. Create an identity pool with a DeveloperProviderName and bind pool roles; run the fixture's developer-authenticated vend to the step that calls GetCredentialsForIdentity with a Logins value that is NOT a pool-issued Cognito OpenID token AND a CustomRoleArn the identity is not eligible for.
2. AWS refuses the login first: HTTP 400, __type NotAuthorizedException, message "Invalid login token. Not a Cognito token." The emulator refuses the CustomRoleArn instead: __type InvalidParameterException, message "Only SAML providers and providers with RoleMappings support custom role ARN.", x-amzn-errortype "InvalidParameterException:".

Re-replay to confirm both: replay_wire_corpus and check cognito-identity-get-openid-token-error-lifecycle#task#6 and cogid-creds-developer-authenticated-credentials-envelope#task#7.
