Issue-Source: trace-sweep-divergence
Issue-Trace: sso-oidc-register-public-client-basic
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sso-oidc-register-public-client-basic
Issue-Shape-Id: com.amazonaws.ssooidc#AWSSSOOIDCService
Issue-Key: oidc|RegisterClient|2xx->2xx|$.clientSecret
Issue-Commit: 3eb28c53e20f71475357edd413e20cc3ec7639de

# RegisterClient returns a clientSecret with the emulator's JOSE signing header appended instead of an opaque secret

> _Note: this issue was identified against the code base at commit `3eb28c53e20f71475357edd413e20cc3ec7639de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterClient

## Description
Cause 1 of 1: the clientSecret minted by RegisterClient is not an opaque secret — it is a random blob with a base64url-encoded JWS/JOSE header concatenated onto the end.

AWS: Smithy (services/service-com-amazonaws-ssooidc-awsssooidcservice, SSO OIDC): RegisterClient POST /client/register, output RegisterClientResponse.clientSecret -> ClientSecret (string, @sensitive), documented as "A secret string generated for the client. The client will use this string to get authenticated by the service in subsequent calls." The model places no structure on the value and no modeled member exposes signing-key material, so the real service returns a single opaque credential string: one token the client stores and presents (e.g. as the password half of client_secret_basic) on later CreateToken calls. Nothing describing the service's internal token-signing key — its key id or its signing algorithm — is part of the registration response. Recorded behavior only for the concrete encoding: the corpus asserts the member against its opaque-client-secret placeholder {{client_secret_basic}} (the fixed part of that assertion is "one opaque secret string"; the secret's own characters are a per-run generated value and are not a requirement).

Emulator: the step returns HTTP 200 with the modeled shape (status is correct, this is a value defect), but $.clientSecret fails the opaque-secret assertion: the replay reports "$.clientSecret: value_mismatch (expected '{{client_secret_basic}}', got '...Qa91T4TxYpglIS738UYj-cKIJpLVV5HkzKjuGhQeyJraWQiOiJrZXktMTc5NjQ2NDI0NCIsImFsZyI6IkhTMzg0In0')". The trailing segment eyJraWQiOiJrZXktMTc5NjQ2NDI0NCIsImFsZyI6IkhTMzg0In0 is base64url and decodes to the JOSE header {"kid":"key-<id>","alg":"HS384"} — i.e. the response carries the id and the signing algorithm of the emulator's internal token-signing key glued onto the end of the secret. The composite is also not a valid JWT (no '.' separators), so it is neither an opaque secret nor a signed token. Hypothesis: the secret is being built by the same helper that stamps a JWS header for CreateToken, so the header lands in the secret's buffer; only the leading random part is intended to be the secret.

Why: a client that keeps the secret from registration and authenticates with it gets a credential whose bytes are partly a structural artifact rather than opaque entropy — any client or test that round-trips, truncates to the secret's documented form, or re-derives the credential will present a different string than the one the emulator stored, and authentication breaks in a way it would not against AWS. It also publishes internal signing-key metadata (key id and algorithm) to every registering client, which AWS never returns from /client/register, so an emulator-based test can come to depend on key material that does not exist in the real service.

Fix: the RegisterClient handler's clientSecret generation in the sso-oidc service (the client-registration state that mints and stores the secret). The secret must be generated as opaque random material independent of the token-signing key, and the JOSE/JWS header must not be appended to or encoded into it; the signing key's kid/alg belong only inside tokens issued by CreateToken, never in the registration response.

Traces: sso-oidc-register-public-client-basic#task#1 (RegisterClient, verdict mismatch, expected 200 / actual 200, key $.clientSecret). No open issue covers sso-oidc RegisterClient; the open OIDC-named issues (cloudformation__eks OIDC discovery document, sts deleted-OIDC-provider refusal, the cognito-idp token issuer) are different services and different operations.

## Evidence
Fixture sso-oidc-register-public-client-basic, step task#1, operation RegisterClient (service oidc), verdict mismatch.
Expected status 200; actual status 200 — the divergence is in the body.
Replay detail: "$.clientSecret: value_mismatch (expected '{{client_secret_basic}}', got 'jpVqeSlpFaSrrBQeKcG5dUbAe5S7JkSAkXanXeOOTMuVr0KQa91T4TxYpglIS738UYj-cKIJpLVV5HkzKjuGhQeyJraWQiOiJrZXktMTc5NjQ2NDI0NCIsImFsZyI6IkhTMzg0In0')".
Expected: clientSecret is one opaque secret string (its characters are per-run and not asserted).
Actual: an opaque-looking prefix followed by the base64url JOSE header eyJraWQiOiJrZXktMTc5NjQ2NDI0NCIsImFsZyI6IkhTMzg0In0 = {"kid":"key-1796464244","alg":"HS384"}. The kid digits are a per-run value; the defect is the presence of the encoded header and the key's alg, not those digits.
Smithy cited: RegisterClient output member clientSecret -> ClientSecret (string, @sensitive); no modeled member carries signing-key kid/alg.
Replay summary: emulator_up true, 6 steps, 5 passed, 1 mismatched, score 83.3%, divergence_count 1, bootstrap_signal false.

## Steps to Reproduce
1. Boot the emulator from this checkout (health at /__admin/health answers 200).
2. Replay the wire fixture sso-oidc-register-public-client-basic and look at step task#1: POST /client/register (SSO OIDC RegisterClient) for a public client registered for client_secret_basic use.
3. Read $.clientSecret in the 200 response and base64url-decode its trailing segment: it decodes to a JOSE header {"kid":"key-<id>","alg":"HS384"} appended to the random prefix, so the value is not a single opaque secret and the step is reported as a value_mismatch against the corpus's opaque-secret assertion.
