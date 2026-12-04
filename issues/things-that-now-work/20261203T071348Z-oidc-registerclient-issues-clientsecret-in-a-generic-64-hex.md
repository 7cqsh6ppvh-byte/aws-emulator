Issue-Source: trace-sweep-divergence
Issue-Trace: sso-oidc-register-public-client-basic
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sso-oidc-register-public-client-basic
Issue-Shape-Id: com.amazonaws.ssooidc#AWSSSOOIDCService
Issue-Key: oidc|RegisterClient|2xx->2xx|$.clientSecret
Issue-Commit: 32a84f6563fb23d935f65003e0d1e6c575124928

# RegisterClient issues clientSecret in a generic 64-hex opaque form, not IAM Identity Center's credential form

> _Note: this issue was identified against the code base at commit `32a84f6563fb23d935f65003e0d1e6c575124928`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterClient

## Description
One cause.

Cause 1 of 1: `RegisterClient` answers 200 but the `clientSecret` it mints does not have the form IAM Identity Center OIDC issues; it is the emulator's generic opaque blob, indistinguishable from the `clientId` beside it and from every device code and token the same service hands out. Fixture `sso-oidc-register-public-client-basic`, step `task#1`.

AWS: POST /client/register -> 200 `RegisterClientResponse` with `clientId` (ClientId, plain string) and `clientSecret` (ClientSecret, `@sensitive` string). The Smithy model places NO `@length` or `@pattern` on either shape (`smithy_query shape=ClientSecret,ClientId` -> `{"type":"string","sensitive":true}` / `{"type":"string"}`), so the form is recorded behavior only, and the recording that pins it is the service model's OWN examples: the `CreateToken` examples in `com-amazonaws-ssooidc-awsssooidcservice.json` carry the credential pair exactly as `RegisterClient` vends it — `clientId` = `_yzkThXVzLWVhc3QtMQEXAMPLECLIENTID` (leading `_`, then a base64url-ish body that embeds the region: `VzLWVhc3QtMQ` decodes to `us-east-1`), `clientSecret` = `VERYLONGSECRETeyJraWQiOiJrZXktMTU2NDAyODA5OSIsImFsZyI6IkhTMzg0In0` (a long secret whose tail is a compact-JWS protected header, `eyJraWQiOiJrZXktMTU2NDAyODA5OSIsImFsZyI6IkhTMzg0In0` = `{"kid":"key-1564028099","alg":"HS384"}`). So AWS's two credentials are structurally DISTINCT from one another: the id is a short region-tagged `_`-prefixed token, the secret is a long base64url secret carrying a signed/keyed header. Neither is lowercase hex, and neither is the same shape as the other. Status 200 and the response member set are what the emulator already gets right; only the value form diverges.

Emulator: `services/service-com-amazonaws-ssooidc-awsssooidcservice/src/ops/register_client.rs` builds the registration with `client_id: st::mint_opaque_value()` and `client_secret: st::mint_opaque_value()` — the SAME helper for both. `st::mint_opaque_value` (`src/state.rs`) concatenates two hyphen-stripped UUIDs, so every value it returns is exactly 64 characters of lowercase hexadecimal. The replayed step therefore answered `$.clientSecret` with a 64-char lowercase-hex string where the fixture's recorded registration secret was expected, and the cluster was reported as `value_mismatch` on `$.clientSecret` with expected/actual status both 200. The identical helper also mints this service's device codes, access tokens and refresh tokens, so a caller cannot tell one kind of emulator-issued credential from another by inspection.

Why: a client that relies on AWS's credential form gets it wrong in two ways. (1) Discrimination: tooling that inspects a persisted SSO registration — the shared AWS SSO token cache, credential scrubbers/redactors, log sanitizers and test harnesses that recognise an Identity Center client id by its `_` prefix and region tag, or a client secret by its JWS-header tail — classifies the emulator's hex blob as neither, so the registration is not recognised as an SSO credential at all and the clientId/clientSecret pair is interchangeable to it. (2) Region binding: AWS's `clientId` embeds the region the client registered in, which is how a client detects a registration being replayed against the wrong regional `oidc.<region>.amazonaws.com` endpoint; the emulator's id carries no region, so that cross-region misuse goes undetected against the emulator and fails only against real AWS. The value is also recorded in the corpus, so the registration step of every replayed SSO device-authorization flow mismatches on this member.

Fix: the state helper that mints this service's credentials, and `RegisterClient`'s use of it — `src/state.rs`'s `mint_opaque_value` is a single generic minter shared by the client id, the client secret, the device code and the tokens, so `RegisterClient` cannot give its two credentials distinct forms. Give the client id and the client secret their own minters in the state layer (an `_`-prefixed, region-tagged id derived from `st::request_region(ctx.parts())`, and a long base64url secret carrying a compact-JWS protected header), and have the handler call those instead of minting both members from the one opaque helper. No change is needed to the status, the member set or the serializer.

Traces: `sso-oidc-register-public-client-basic#task#1` — RegisterClient, expected 200 / actual 200, `$.clientSecret: value_mismatch (expected '{{client_secret_basic}}', got '8d3564bfe72b4141add814e3408e9a31ec10d4c4646c4a48a98f8be6eb570aec')`; divergence key `service=oidc|RegisterClient|status=200->200|keys=$.clientSecret`. Code citations: `services/service-com-amazonaws-ssooidc-awsssooidcservice/src/ops/register_client.rs:335-346` (both members minted from one helper) and `services/service-com-amazonaws-ssooidc-awsssooidcservice/src/state.rs:1158-1167` (`mint_opaque_value`). No open issue covers this; the only other OIDC-named open issues concern EKS/Cognito issuer URLs and STS OIDC providers, not SSO OIDC client registration.

## Evidence
Expected vs actual for fixture `sso-oidc-register-public-client-basic`, step `task#1` (operation RegisterClient, service oidc):

- HTTP status: expected 200, actual 200 — status agrees.
- Body member `$.clientSecret`: verdict `mismatch`, `value_mismatch`. Expected the registration secret recorded in the fixture (`{{client_secret_basic}}`); actual `8d3564bfe72b4141add814e3408e9a31ec10d4c4646c4a48a98f8be6eb570aec` — 64 characters, lowercase hex only.
- Divergence key: `service=oidc|RegisterClient|status=200->200|keys=$.clientSecret`. affected_count 1, no stub_path, no owned_by.

Form AWS vends, from the service's own Smithy examples (`services/service-com-amazonaws-ssooidc-awsssooidcservice/smithy-model/com-amazonaws-ssooidc-awsssooidcservice.json`, `CreateToken` `smithy.api#examples`, which carry a RegisterClient-issued pair verbatim):
  clientId    = `_yzkThXVzLWVhc3QtMQEXAMPLECLIENTID`  (leading `_`; body embeds the region — `VzLWVhc3QtMQ` is base64 of `us-east-1`)
  clientSecret = `VERYLONGSECRETeyJraWQiOiJrZXktMTU2NDAyODA5OSIsImFsZyI6IkhTMzg0In0`  (long base64url secret; tail is the compact-JWS protected header `{"kid":"key-1564028099","alg":"HS384"}`)
The two credentials are structurally distinct from each other, and neither is lowercase hex. In the above, `_`, the region tag and the base64url JWS header are the FIXED, form-bearing parts; `yzkTh…EXAMPLECLIENTID`, `VERYLONGSECRET`, the `kid` value and the region itself are per-registration values taken from the request (its region) and from service state (its signing key) — they are template slots, not literals to copy.

Form the emulator vends:
  `src/ops/register_client.rs:335-346` — `client_id: st::mint_opaque_value(), client_secret: st::mint_opaque_value()` (one helper for both members).
  `src/state.rs:1158-1167` — `pub fn mint_opaque_value() -> String` concatenates two hyphen-stripped `random_uuid()` values, i.e. always exactly 64 lowercase hex characters; its own doc comment says it is used for "a client secret, a device code, an access or refresh token" alike.
So clientId, clientSecret, device codes and tokens are all the same 64-hex shape, carry no region tag, no `_` prefix and no JWS header.

Model constraints checked (so the claim is attributed correctly): `ClientSecret` = `com.amazonaws.ssooidc#ClientSecret`, `{"type":"string","sensitive":true}`; `ClientId` = `com.amazonaws.ssooidc#ClientId`, `{"type":"string"}` — no `@length`, no `@pattern`. The form is therefore recorded behavior (the model's examples plus the wire fixture), not a modeled constraint.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it (the oidc/SSO-OIDC service is bootstrapped and serving: `/__admin/health` answers 200).
2. Replay the wire corpus: `replay_wire_corpus()` over trace set `simparity-wire-aws-v1`.
3. Fixture `sso-oidc-register-public-client-basic`, step `task#1` replays `POST /client/register` (RegisterClient) for a public client.
4. Observe the step is reported `mismatch`: status 200 vs expected 200, but `$.clientSecret` is `value_mismatch` — the emulator answers a 64-character lowercase-hex string.
5. Equivalently by hand: `POST <emulator>/client/register` with `{"clientName":"<any name>","clientType":"public"}` and read the 200 body. Both `clientId` and `clientSecret` come back as 64 lowercase hex characters and are indistinguishable from each other; against AWS the id comes back `_`-prefixed with the region encoded in it and the secret comes back as a long base64url secret whose tail is a compact-JWS protected header.
6. Re-register in a second region and compare the `clientId` values: against AWS they differ in their embedded region tag, against the emulator nothing in either value names a region.
