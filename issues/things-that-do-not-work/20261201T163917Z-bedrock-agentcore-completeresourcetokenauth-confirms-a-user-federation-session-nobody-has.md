Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore.complete-resource-token-auth-unconsented-session-rejected
Issue-Shape-Id: com.amazonaws.bedrockagentcore#AmazonBedrockAgentCore
Issue-Key: bedrock-agentcore.complete-resource-token-auth-unconsented-session-rejected|_refusal#21|AssertionError|raise AssertionError(f"expected a refusal, but the call returned {answer!r}")
Issue-Commit: 83c0bd7d20f30d8a6720821dcb3f5cd7022f2dc5

# CompleteResourceTokenAuth confirms a USER_FEDERATION session nobody has authorized: answers 200 with an empty body instead of 403 AccessDeniedException "Invalid or expired session"

> _Note: this issue was identified against the code base at commit `83c0bd7d20f30d8a6720821dcb3f5cd7022f2dc5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteResourceTokenAuth

## Description
One net-new root cause in the bedrock-agentcore identity (OAuth2 resource-token) data plane.

Cause 1 of 1: the confirmation half of the OAuth2 resource-token flow has no user-consent gate, so a session that is still merely PENDING can be confirmed by anyone who holds its sessionUri.

AWS: Smithy: CompleteResourceTokenAuth (POST /identities/CompleteResourceTokenAuth) takes required sessionUri (RequestUri, @length 1..1024, @pattern ^urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+$) and required userIdentifier, has an EMPTY output shape, and models AccessDeniedException (403), ResourceNotFoundException (404), UnauthorizedException (401), ValidationException (400), ThrottlingException (429), InternalServerException (500); its documentation is "Confirms the user authentication session for obtaining OAuth2.0 tokens for a resource." The model does not state when a session is confirmable, so for that the recording is the authority: recorded behavior shows that a USER_FEDERATION session GetResourceOauth2Token really issued — one whose authorizationUrl the user has NOT yet visited and consented at — cannot be confirmed. The call is refused 403 AccessDeniedException with the message "Invalid or expired session". That message is entirely FIXED text for this refusal class: it has no variable part — the presented sessionUri, the user, the credential provider and the account are deliberately not quoted back, so one sentence covers a URI never issued, a URI whose window has closed, a URI issued for another user, and a URI not yet consented to. The refusal binds nothing: re-calling GetResourceOauth2Token with the same sessionUri still reports sessionStatus IN_PROGRESS and still returns no accessToken.

Emulator: the call SUCCEEDS. The replay records HTTP 200 with a 2-byte body ({}) for complete_resource_token_auth(sessionUri=<the session just issued>, userIdentifier={"userId": <the user it was issued for>}) — 'expected a refusal, but the call returned {...HTTPStatusCode: 200...}'. The earlier half of the flow is correct (the issued authorizationUrl is https .../identities/oauth2/authorize?request_uri=<sessionUri> and no accessToken is handed out), so the divergence is only in the confirmation gate. The emulator's session record already carries confirmed_at: Option<SystemTime> and the right fixed sentence is already held as INVALID_OR_EXPIRED_SESSION_MESSAGE = "Invalid or expired session"; the gate that is missing is the one asking whether the USER has authorized at all. As written, the state transition treats "issued, unexpired, same user" as sufficient and then WRITES confirmed_at itself, so the first caller to replay the URI manufactures the consent it was supposed to be proving.

Why: a client relying on AWS's behavior loses the consent step of the OAuth2 user-federation flow. Code that completes a session and branches on the 403 to keep polling/waiting for the user instead sees a 200 and concludes the user authorized; any flow gated on CompleteResourceTokenAuth succeeding (issuing or reading the resource access token the flow was started for) proceeds for a user who never consented, and a test that asserts the refusal cannot observe it. It also makes the session handle alone sufficient to "complete" an authorization, which is the boundary this refusal class exists to hold.

Fix: the session gate of this operation — crate::state::ResourceTokenAuthSessions::confirm in services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/state/resource_token_auth_sessions.rs, which is the only place the pending/consented distinction can be made, plus the refusal arm already present in the CompleteResourceTokenAuth handler (services/.../src/ops/complete_resource_token_auth.rs, invalid_or_expired_session()). An unconsented session must resolve to None there, so the handler answers the existing 403 AccessDeniedException "Invalid or expired session" and writes no confirmation; the confirmation must only become available once the user authorization the flow handed out an authorizationUrl for has actually happened. Note: open issue 20261127T140224Z-bedrock-agentcore-10-net-new-memory-identity-runtime.md covers other identity-plane causes (workload access tokens minted for identities that do not exist) but does NOT carry this check or this operation.

Traces: bedrock-agentcore.complete-resource-token-auth-unconsented-session-rejected.

## Evidence
Cause 1 — CompleteResourceTokenAuth on an unconsented, freshly issued USER_FEDERATION session.
Expected (AWS, recorded): HTTP 403, Error.Code = "AccessDeniedException", Error.Message = "Invalid or expired session" (fixed text, no request- or state-derived part), and the session stays IN_PROGRESS with no accessToken.
Actual (emulator): HTTP 200 with an empty JSON body — 'AssertionError: expected a refusal, but the call returned {\'ResponseMetadata\': {\'HTTPStatusCode\': 200, \'HTTPHeaders\': {\'content-type\': \'application/json\', \'content-length\': \'2\', ...}, \'RetryAttempts\': 0}}'. No error code and no message are produced at all, and the emulator records confirmed_at on the session as a side effect of the call.
The same check's second expectation (the identical refusal when another user's userIdentifier is presented) is never reached because the first call already succeeded.
Code path: ResourceTokenAuthSessions::confirm (services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/state/resource_token_auth_sessions.rs) returns Some for any held, unexpired session whose user_id matches, checking only existence, window and user — never whether the user authorized — and sets held.confirmed_at itself; the handler's invalid_or_expired_session() arm (services/.../src/ops/complete_resource_token_auth.rs) is therefore unreachable for a pending session.

## Steps to Reproduce
1. Create a Cognito user pool with a prefix domain and a confidential app client (code flow, scope openid) to act as the OAuth2 authorization server.
2. bedrock-agentcore-control CreateOauth2CredentialProvider with credentialProviderVendor=CustomOauth2 and that server's authorizationServerMetadata, clientId and clientSecret.
3. bedrock-agentcore-control CreateWorkloadIdentity with allowedResourceOauth2ReturnUrls=["https://example.com/oauth2/return"].
4. bedrock-agentcore GetWorkloadAccessTokenForUserId(workloadName, userId) to obtain a workloadIdentityToken.
5. bedrock-agentcore GetResourceOauth2Token(workloadIdentityToken, resourceCredentialProviderName=<the provider>, scopes=["openid"], oauth2Flow="USER_FEDERATION", resourceOauth2ReturnUrl=<the return URL>). It answers a sessionUri and an authorizationUrl and no accessToken — the user has NOT consented.
6. Without visiting that authorizationUrl, call bedrock-agentcore CompleteResourceTokenAuth(sessionUri=<that sessionUri>, userIdentifier={"userId": <the same user>}).
Observed: HTTP 200 with body {}. Expected: HTTP 403 AccessDeniedException with message "Invalid or expired session".
7. Repeat step 6 with userIdentifier={"userId": <some other user>}: AWS refuses it with the same 403/message.
8. Re-call GetResourceOauth2Token with sessionUri=<that sessionUri>: it must still report sessionStatus IN_PROGRESS and carry no accessToken, i.e. the refusals bound nothing.
