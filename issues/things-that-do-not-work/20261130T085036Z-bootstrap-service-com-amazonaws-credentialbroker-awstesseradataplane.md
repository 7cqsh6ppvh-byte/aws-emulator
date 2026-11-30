Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: 888f3742867a11b5d988512339b6637db1c1384d

# Bootstrap the service-com-amazonaws-credentialbroker-awstesseradataplane emulator

_Filed: 2026-11-30T08:50:36Z_
_Operation: service-com-amazonaws-credentialbroker-awstesseradataplane | Class: missing_

> _Note: this issue was identified against the code base at commit `888f3742867a11b5d988512339b6637db1c1384d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All 4 operations of this `restJson1` service (SDK id `CredentialBroker`, service `AWSTesseraDataPlane`) are untouched scaffolds answering HTTP 501. Implement the service's core OAuth consent happy path end-to-end, statefully, in this order:

1. **StartOAuthSession** (`POST /StartOAuthSession`) — input `credentialProviderArn` (required), `sessionBindingUrl` (required), `scopes`, `resources`, `audiences`, `customParameters`, `customState`. Must mint and PERSIST a new session: generate a `sessionUri` matching the modeled pattern `^urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+$`, generate an `authorizationUrl` matching `^https://[^\s]+$` that embeds the stored session handle, and return `sessionStatus = IN_PROGRESS`. Per the model: "When a valid token is already available, this returns it directly and no consent is needed" — so when the token cache holds an unexpired token for that provider, return `accessToken` + `expiresAt` + `sessionStatus = COMPLETED` read FROM the cache instead of starting a session. Unknown `credentialProviderArn` → `ResourceNotFoundException` with `resourceId` echoed from the request.

2. **CompleteOAuthSessionBinding** (`POST /CompleteOAuthSessionBinding`) — input/output `sessionUri` (required). Must look the session up in state and transition it: on success mark it `COMPLETED`, materialize an access token with an expiry and store it on the session and in the provider token cache ("On a match the broker obtains the token and holds it for later retrieval"). An unknown `sessionUri` → `ResourceNotFoundException`; a session already completed/failed (a replay) → `ConflictException` with `reason = SESSION_STATE_CONFLICT` ("A replayed session is rejected by CompleteOAuthSessionBinding with SESSION_STATE_CONFLICT"). Echo back the same `sessionUri` that was stored.

3. **GetOAuthToken** (`POST /oauth2/token`) — input `credentialProviderArn` (required), `grantType` (required: AUTHORIZATION_CODE | CLIENT_CREDENTIALS | JWT_AUTHORIZATION_GRANT | TOKEN_EXCHANGE), `scopes`, `resources`, `audiences`, `customParameters`, `forceAuthentication`, `sessionUri`. Output `accessToken`, `expiresAt`, `sessionStatus`. Minimum first slice: for `AUTHORIZATION_CODE`, resolve `sessionUri` in state and return the token stored by step 2 with that session's `sessionStatus`; for a session still `IN_PROGRESS`, return no `accessToken` and `sessionStatus = IN_PROGRESS` (the signal the client uses to call StartOAuthSession). For `CLIENT_CREDENTIALS`, serve from the per-provider token cache and honour the modeled cache rule: "A call made while a cached token is still valid returns that token instead of requesting a new one; set forceAuthentication to bypass the cache and force a fresh request" — i.e. a second call with the same input must return the SAME `accessToken`/`expiresAt`, and `forceAuthentication = true` must replace the cache entry with a new token. Unknown provider / unknown `sessionUri` → `ResourceNotFoundException`.

4. **GetApiKey** (`POST /GetApiKey`, `@readonly`) — input `credentialProviderArn` (required), output `apiKey` (required, len 1..65536). Must return the API key held in state for that provider ("Retrieves the API key held by an API key credential provider"); unknown or non-API-key provider → `ResourceNotFoundException`. Being `@readonly`, it must not mutate state.

Every one of these must compute its response from persisted state in the shared engine store (`crate::state::service_state(&*self.engine)`), never from canned constants or echoed inputs: a `sessionUri` that StartOAuthSession returns must be the one CompleteOAuthSessionBinding accepts, and the `accessToken` GetOAuthToken returns must be the token Complete stored. A randomly generated id or token that is not written to the store is a failure of this issue, as is a hollow 200. Since the model has no provider-registration operation in the data plane, seed the provider registry in `src/state.rs` (test-seedable) so that provider lookup and `GetApiKey` are real lookups and not unconditional successes.

## State Model

In `ComAmazonawsCredentialbrokerAwstesseradataplaneState` (src/state.rs):

- `providers: HashMap<String /* credentialProviderArn */, Provider>` where `Provider { arn: String, kind: ProviderKind /* OAuth | ApiKey */, allowed_grant_types: HashSet<GrantType>, api_key: Option<String>, token_lifetime: Duration }` — the registry every op's `credentialProviderArn` is resolved against (test-seedable; unresolved ARN ⇒ `ResourceNotFoundException`).
- `sessions: HashMap<String /* sessionUri */, OAuthSession>` where `OAuthSession { session_uri: String, credential_provider_arn: String, session_binding_url: String, authorization_url: String, scopes: Vec<String>, resources: Vec<String>, audiences: Vec<String>, custom_parameters: HashMap<String,String>, custom_state: Option<String>, status: SessionStatus /* IN_PROGRESS | COMPLETED | FAILED */, access_token: Option<String>, expires_at: Option<SystemTime>, created_at: SystemTime }` — written by StartOAuthSession, transitioned by CompleteOAuthSessionBinding, read by GetOAuthToken.
- `token_cache: HashMap<TokenCacheKey, CachedToken>` where `TokenCacheKey { credential_provider_arn: String, grant_type: GrantType, scopes: Vec<String> /* sorted */ }` and `CachedToken { access_token: String, expires_at: SystemTime }` — backs the modeled caching/`forceAuthentication` behaviour and the StartOAuthSession "valid token already available" shortcut.
- `next_id: u64` (or equivalent counter) used to mint distinct `sessionUri` / token values so two sessions are never confusable.

All three maps live behind the single shared engine handle so every handler in the crate observes the same store across calls.

The remaining modeled behaviours (SESSION_BINDING_IDENTITY_MISMATCH identity binding, TOKEN_EXCHANGE and JWT_AUTHORIZATION_GRANT semantics, `ServiceQuotaExceededException`, throttling) stay out of this first slice and will be filed as individual gap issues.

## Evidence

All four handlers are unmodified scaffolds:
- services/.../src/ops/start_o_auth_session.rs:4 `//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and`
- services/.../src/ops/complete_o_auth_session_binding.rs:4 (same marker)
- services/.../src/ops/get_o_auth_token.rs:4 (same marker)
- services/.../src/ops/get_api_key.rs:4 (same marker)

Contracts, from OPERATIONS.md:
- OPERATIONS.md:28-31 — "## CompleteOAuthSessionBinding ... **Route:** `POST /CompleteOAuthSessionBinding -> 200` ... **Input:** `sessionUri` (string, len 1..1024, pattern ^urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+$, required) ... **Output:** `sessionUri` (... required) ... **Errors:** `ConflictException (HTTP 409)`, `ResourceNotFoundException (HTTP 404)`"
- OPERATIONS.md:35-39 — "## GetApiKey ... **Traits:** @readonly ... **Output:** `apiKey` (string, len 1..65536, required)"
- OPERATIONS.md:43-46 — "## GetOAuthToken ... **Route:** `POST /oauth2/token -> 200` ... `grantType` (GrantType, one of: AUTHORIZATION_CODE | CLIENT_CREDENTIALS | JWT_AUTHORIZATION_GRANT | TOKEN_EXCHANGE, required) ... `forceAuthentication` (boolean), `sessionUri` ... **Output:** `accessToken`, `expiresAt` (timestamp), `sessionStatus` (SessionStatus, one of: COMPLETED | FAILED | IN_PROGRESS)"
- OPERATIONS.md:50-52 — "## StartOAuthSession ... `sessionBindingUrl` (... required) ... **Output:** `authorizationUrl` (string, len 1..8192, pattern ^https://[^\s]+$), `sessionUri` ..., `sessionStatus` ..., `accessToken` ..., `expiresAt`"

Smithy docs grounding the stateful rules:
- StartOAuthSession doc: "Starts a consent session so an end user can authorize the broker to obtain tokens on their behalf. Returns a URL to send the user's browser to, and a handle identifying the session." ... "When a valid token is already available, this returns it directly and no consent is needed." ... "A replayed session is rejected by `CompleteOAuthSessionBinding` with `SESSION_STATE_CONFLICT`."
- CompleteOAuthSessionBinding doc: "Completes a consent session. ... On a match the broker obtains the token and holds it for later retrieval."
- GetOAuthToken doc: "The broker caches the access token it obtains until that token expires ... A call made while a cached token is still valid returns that token instead of requesting a new one; set `forceAuthentication` to bypass the cache and force a fresh request to the authorization server." and "AUTHORIZATION_CODE returns a token representing an end user who granted consent, and requires a consent session that user has already completed, named in `sessionUri`"
- GetApiKey doc: "Retrieves the API key held by an API key credential provider."
- ConflictException shape: members `message` (required), `resourceId`, `resourceType`, `reason` (ConflictExceptionReason, required), httpError 409.
- README.md:38-42 — "Every generated stub starts out **scaffolded, not implemented**: it is fully typed and registered, and it answers **HTTP 501 `NotImplemented`** until you write it."

## Steps to Reproduce

1. Seed one OAuth credential provider and one API-key credential provider in the crate's state (e.g. arn:aws:credentialbroker:us-east-1:123456789012:credential-provider/oauth-1 and .../apikey-1).
2. POST /StartOAuthSession with {"credentialProviderArn": "<oauth arn>", "sessionBindingUrl": "https://example.com/cb", "scopes": ["openid"]} — expect 200 with a sessionUri matching ^urn:ietf:params:oauth:request_uri:[a-zA-Z0-9-._~]+$, an authorizationUrl matching ^https://, and sessionStatus = IN_PROGRESS (today: 501).
3. POST /oauth2/token with {"credentialProviderArn": "<oauth arn>", "grantType": "AUTHORIZATION_CODE", "sessionUri": "<sessionUri from step 2>"} — expect 200 with sessionStatus = IN_PROGRESS and no accessToken.
4. POST /CompleteOAuthSessionBinding with {"sessionUri": "<sessionUri>"} — expect 200 echoing that exact sessionUri.
5. POST /oauth2/token again with the same AUTHORIZATION_CODE body — expect 200 with sessionStatus = COMPLETED, a non-empty accessToken and an expiresAt in the future.
6. POST /CompleteOAuthSessionBinding with the same sessionUri a second time — expect ConflictException (HTTP 409) with reason SESSION_STATE_CONFLICT, and the session's stored token unchanged.
7. POST /oauth2/token with {"credentialProviderArn": "<oauth arn>", "grantType": "CLIENT_CREDENTIALS"} twice — expect the SAME accessToken/expiresAt both times; repeat with "forceAuthentication": true and expect a DIFFERENT accessToken.
8. POST /GetApiKey with {"credentialProviderArn": "<apikey arn>"} — expect 200 with the seeded apiKey; with an unseeded ARN expect ResourceNotFoundException (HTTP 404) with resourceId echoed.
9. POST /CompleteOAuthSessionBinding with urn:ietf:params:oauth:request_uri:does-not-exist — expect ResourceNotFoundException (HTTP 404), not 501 and not 200.
