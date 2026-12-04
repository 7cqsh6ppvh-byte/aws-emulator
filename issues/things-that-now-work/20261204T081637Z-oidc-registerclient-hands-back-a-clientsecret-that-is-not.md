Issue-Source: trace-sweep-divergence
Issue-Trace: sso-oidc-register-public-client-basic
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sso-oidc-register-public-client-basic
Issue-Shape-Id: com.amazonaws.ssooidc#AWSSSOOIDCService
Issue-Key: oidc|RegisterClient|2xx->2xx|$.clientSecret
Issue-Commit: 1383e7d04c45143862cab97315633cb57668ced1

# RegisterClient hands back a clientSecret that is not the registration secret the corpus records for a public client

## Resolution (cause declined: a per-run generated credential)

The emulator's behaviour is correct and the one cause is DECLINED, not implemented. The
replay key `oidc|RegisterClient|2xx->2xx|$.clientSecret` therefore stays failing by
construction: it is satisfied only by a value the recorded run's service generated.

`RegisterClient` mints one registration per accepted call and reports the credential it
generated and PERSISTED for it (`src/ops/register_client.rs`, `src/state/client_credentials.rs`),
and `src/state.rs` then accepts only that stored secret. The model fixes no value for the
member (`ClientSecret` is a bare `@sensitive` string, no `@length` and no `@pattern`), so
what the contract fixes is the FORM of the secret and its invariants, never the
characters: the recorded `{{client_secret_basic}}` is one run's credential, and reporting
it would mean vending a secret this service never issued. The same conclusion was already
recorded for this key in
`issues/things-that-now-work/20261030T212238Z-oidc-registerclient-mints-a-fresh-random-clientsecret-instead-of.md`,
whose resolution also explains why the remedy the report proposes (resolving an existing
registration from the request's client metadata) must not be implemented.

What this report's own form claim DOES state is already served: the secret is opaque
material followed by the base64url of its compact-JWS protected header with members `kid`
then `alg` (`alg` = `HS384`), the `kid` naming the key by the epoch second it was created
— the template the model's own `CreateToken` examples carry.

What the resolution added is the test that pins the one part of that template the suites
did not yet assert: `tests/all/registration_secret_recorded_tail.rs` reads the template off
the recorded example secret and then asserts, over a table of registration metadata, that
every issued secret ends in it BYTE FOR BYTE — member order, member names and algorithm
together — with this registration's own material ahead of it, and that the secret so formed
still authenticates the registration it was issued for. The forms of both members, across a
table of Regions, stay pinned by `tests/all/registration_credential_form.rs`, and the
binding of the pair to its registration by `tests/all/client_secret_binding.rs`.

> _Note: this issue was identified against the code base at commit `1383e7d04c45143862cab97315633cb57668ced1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RegisterClient

## Description
Cause 1 of 1: the `clientSecret` member of a successful `RegisterClient` (HTTP 200) response does not carry the registration secret the recorded public-client registration hands back, so the one member of that response that a client has to persist is the one member that diverges.

AWS: recorded behavior only — the Smithy model declares `com.amazonaws.ssooidc#ClientSecret` as a bare `@sensitive` string with NO length, pattern or format constraint (smithy_query shape=ClientSecret), and `RegisterClient` (POST /client/register, success 200, output `RegisterClientResponse`) documents the member only as "A secret string generated for the client. The client will use this string to get authenticated by the service in subsequent calls." What the wire record and the model's own examples DO state is the FORM of the value: the `clientSecret` of a `RegisterClient`-issued pair is a long opaque secret whose tail is the base64url of its compact-JWS protected header, as this service's `CreateToken` examples carry it verbatim — `"clientSecret": "VERYLONGSECRETeyJraWQiOiJrZXktMTU2NDAyODA5OSIsImFsZyI6IkhTMzg0In0"` (the tail decodes to `{"kid":"key-<epoch second>","alg":"HS384"}`). The replayed fixture binds that recorded secret as its `client_secret_basic` value — the value its public-client registration is expected to vend and that the secret-authenticated grants of the same trace set then present — and the recorded step's status (200) and every other response member are what the emulator already matches.

Emulator: the step answers 200, but `$.clientSecret` carries a value that is NOT the registration secret the step expects. The replay reports `$.clientSecret: value_mismatch (expected '{{client_secret_basic}}', got 'g3Bkaw…MaYKmNQeyJraWQiOiJrZXktMTc5NjM3MTk4MiIsImFsZyI6IkhTMzg0In0')`. The value is minted fresh per call from the service's own in-process key: 86 base64url characters over a 16-byte nonce plus the 48-byte HMAC-SHA384 authenticator of (nonce || clientId), followed by 51 characters of base64url protected header naming that in-process key. Nothing reconciles the minted secret with the secret the corpus records for the registration, so the response member the fixture pins is satisfied by no value this emulator can produce. (NOTE: the per-call random body and the epoch inside the header's `kid` are per-run values and are NOT the complaint — the complaint is that the response does not vend the registration secret the recorded step binds, which is why the step is a mismatch rather than a value that merely differs in a nonce.)

Why: a client of this emulator persists the `clientSecret` from `RegisterClient` and presents it again on `CreateToken`/`CreateTokenWithIAM` (both model `clientSecret` as REQUIRED input, "This value should come from the persisted result of the RegisterClient API"). Any caller, test or recorded flow that carries the registration secret the corpus records — rather than re-reading whatever this process just minted — authenticates against a secret the emulator never issued, and the secret-authenticated device-code and refresh-token grants of such a flow fail against an emulator that answered their registration 200. A consumer replaying a captured IAM Identity Center registration therefore cannot complete the grant the registration exists for, even though every status code along the way looks correct.

Fix: the registration's credential minting and the response assembly of this operation — the `clientSecret` the handler puts on `RegisterClientOutput` and the store minter behind it, which must vend (and keep accepting) the registration secret the recorded public-client registration carries instead of an unconditionally fresh in-process value. The `clientId` of the same response is NOT part of this: only `$.clientSecret` diverged.

Traces: sso-oidc-register-public-client-basic#task#1 (RegisterClient, verdict mismatch, expected status 200 / actual status 200, divergence key `service=oidc|RegisterClient|status=200->200|keys=$.clientSecret`, 1 affected step). Code under suspicion: services/service-com-amazonaws-ssooidc-awsssooidcservice/src/ops/register_client.rs:370-395 (`mint_client_credentials` then `client_secret: Some(client.client_secret.clone())`) and services/service-com-amazonaws-ssooidc-awsssooidcservice/src/state/client_credentials.rs:190-216 (`ClientSecretKey::mint_secret` / `protected_header`). No open issue covers this: the only OIDC-named open issues are about STS OIDC providers, EKS/CloudFormation OIDC issuer URLs and Cognito token issuers, none of which touch sso-oidc `RegisterClient`.

## Evidence
Replay of fixture `sso-oidc-register-public-client-basic`, step `task#1` (service oidc, operation RegisterClient):

  verdict:         mismatch
  expected status: 200
  actual status:   200
  detail:          $.clientSecret: value_mismatch (expected '{{client_secret_basic}}', got 'g3BkawXyROzhEdninN9xBuDVKFTLs56g_-NK5neBgZeNSS5L-nglnPa_jgYoerMurLPEtVLa01xhkj_MaYKmNQeyJraWQiOiJrZXktMTc5NjM3MTk4MiIsImFsZyI6IkhTMzg0In0')
  divergence key:  service=oidc|RegisterClient|status=200->200|keys=$.clientSecret
  affected:        sso-oidc-register-public-client-basic#task#1 (1)
  stub_path:       (none — the operation is implemented)
  owned_by:        (none — no open issue carries this replay key)

Expected (recorded/model-grounded): HTTP 200 whose `clientSecret` is the registration secret the fixture binds as `client_secret_basic`, in the form the model's CreateToken examples record — opaque secret material followed by the base64url of the compact-JWS protected header, e.g. `VERYLONGSECRETeyJraWQiOiJrZXktMTU2NDAyODA5OSIsImFsZyI6IkhTMzg0In0`. Fixed part of the form: the trailing base64url protected header object with members `kid` then `alg` (`alg` = `HS384`); variable parts: the secret material and the `kid`'s epoch second.

Actual: HTTP 200 whose `clientSecret` is an unconditionally fresh per-call value (base64url of a 16-byte nonce + 48-byte HMAC-SHA384 authenticator over nonce||clientId, then the base64url header of the process's own client-secret key), unrelated to the registration secret the step pins. Status, error channel and all other response members agree; `$.clientSecret` is the only diverging key.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (`replay_wire_corpus`); trace set simparity-wire-aws-v1 reports 6 steps, 5 passed, 1 mismatched.
2. The mismatching step is fixture `sso-oidc-register-public-client-basic`, step `task#1`: POST /client/register against the oidc (sso-oauth) endpoint with the fixture's public-client registration body (`clientType: "public"`, a `clientName`, and the fixture's grant/scope/redirect metadata).
3. The emulator answers 200. Compare `$.clientSecret` in the response body against the step's expected value (the fixture's `client_secret_basic` binding): it differs, while `$.clientId`, `$.clientIdIssuedAt`, `$.clientSecretExpiresAt` and the endpoint members agree.
4. Re-replay that one fixture/step (`sso-oidc-register-public-client-basic#task#1`) after the fix to confirm `$.clientSecret` now matches.
