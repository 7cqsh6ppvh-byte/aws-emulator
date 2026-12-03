Issue-Source: trace-sweep-divergence
Issue-Trace: securityagent-target-domain-tagging-and-errors
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: securityagent-target-domain-tagging-and-errors
Issue-Shape-Id: com.amazonaws.securityagent#SecurityAgent
Issue-Key: securityagent|CreateTargetDomain|2xx->2xx|$.verificationDetails.httpRoute.token
Issue-Commit: 478637101aada2b661ef78f14ea896baaa2e5505

# CreateTargetDomain HTTP_ROUTE verification token breaks the recorded per-domain token correlation

> _Note: this issue was identified against the code base at commit `478637101aada2b661ef78f14ea896baaa2e5505`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTargetDomain

## Description
Cause 1 of 1: the `verificationDetails.httpRoute.token` CreateTargetDomain answers with does not satisfy the ownership-challenge correlation the corpus records for this step, so the HTTP_ROUTE challenge a client is told to publish is not the one the recording binds to that domain registration.

AWS: recorded behavior only. The Smithy model pins nothing about the token's value — `HttpVerification$token` targets a bare `String` ("The verification token to serve at the specified route path.") with no @length, @pattern or other constraint, and `CreateTargetDomain` declares `verificationDetails` (VerificationDetails -> HttpVerification) with no idempotency token and no errors of its own (Smithy: CreateTargetDomain input targetDomainName/verificationMethod/tags, output verificationDetails; shapes VerificationDetails, HttpVerification). What the recording DOES pin is the token's identity relationship, not its bytes: the recorded response at this step carries the challenge value the fixture holds as the bound variable `http_route_token_2`, i.e. a token whose value must equal the one already established for that registration elsewhere in the same fixture. The literal 64 characters of any one recording are a per-run secret and are NOT the requirement; the requirement is that the token this step answers with is the SAME challenge value the fixture's other observations of that domain's HTTP_ROUTE challenge carry, and a DIFFERENT value from the challenge of any other domain. Status (200) and `verificationDetails.httpRoute.routePath` match, so only the token's identity diverges.

Emulator: replay of this step reports `$.verificationDetails.httpRoute.token: value_mismatch (expected '{{http_route_token_2}}', got '4cd6543880c5d27333b2efceed6b83a17dffe6f4544deddbefdc91ca42195d9b')` — the emulator answered a token that is not the value the fixture has bound for this registration's challenge, so the corpus's correlation does not hold. The value it serves comes from a challenge registry keyed by the DOMAIN NAME rather than by the registration: `CreateTargetDomain::handle` calls `state::mint_target_domain_identity(&input.target_domain_name)`, which fills `TargetDomainIdentity::verification_token` from `ComAmazonawsSecurityagentSecurityagentState::domain_verification_token`, which looks the name up in `domain_verification_tokens` under `normalized_domain_name` (trailing dot stripped, ASCII-lowercased) and only draws a fresh `IdentifierMint::next_secret(VERIFICATION_TOKEN_CONTEXT)` (64 lowercase hex, SHA-256 over a constant context, the mint namespace, a sequence number and the draw instant) when that key is absent. Two consequences follow from that keying, and the divergence is one of them: two registrations whose domain names normalize to one key are handed ONE token (the second create reports the first's challenge), while two spellings that normalize differently are handed two DIFFERENT tokens even when the recording shows one challenge in use. Hypothesis: the recorded service scopes the HTTP_ROUTE challenge to the registration (or to a domain identity resolved differently from this normalization), which is why the fixture's bound token and the emulator's registry draw disagree here.

Why: a client reading this response wires its web server to serve exactly the token it was handed at `routePath` and then calls VerifyTargetDomain. If the token served at create time is not the challenge the service will actually look for against that registration, the published document can never satisfy the check: verification stays PENDING/UNREACHABLE forever even though the owner did exactly what the response told them to do. The same keying also makes one published document silently satisfy a second, unrelated registration of the same name, so a test that asserts each registration gets its own challenge passes against AWS and fails here (or the reverse).

Fix: the target-domain challenge resolution in this service's state — `ComAmazonawsSecurityagentSecurityagentState::domain_verification_token` / `mint_target_domain_identity` and the `TargetDomainRecord::verification_token` field they fill, read back by `TargetDomainRecord::verification_details` for both the `httpRoute` and `dnsTxt` challenge. The scope the token is keyed to (registration vs normalized domain name) is the thing to correct; `CreateTargetDomain`'s handler only projects what that helper returns.

Traces: securityagent-target-domain-tagging-and-errors#setup#1 (CreateTargetDomain, verdict mismatch, expected 200 / actual 200, diverging key `$.verificationDetails.httpRoute.token`).

## Evidence
Fixture securityagent-target-domain-tagging-and-errors, step setup#1, operation CreateTargetDomain, verdict mismatch, expected_status 200, actual_status 200.

Expected (recorded): $.verificationDetails.httpRoute.token == the fixture's bound challenge variable `{{http_route_token_2}}` — the same challenge value the fixture carries for this registration's HTTP_ROUTE challenge. The variable form is the recording's own: the token's bytes are a per-run secret, its IDENTITY with the fixture's other observation of that challenge is the requirement.

Actual (emulator): $.verificationDetails.httpRoute.token == '4cd6543880c5d27333b2efceed6b83a17dffe6f4544deddbefdc91ca42195d9b' (64 lowercase hex), a value drawn from the domain-name-keyed challenge registry, which does not satisfy the recorded correlation.

Everything else in the step matched: HTTP 200, verificationStatus/status PENDING, verificationDetails.httpRoute.routePath '.well-known/aws/securityagent-domain-verification.json'.

Code path: services/service-com-amazonaws-securityagent-securityagent/src/ops/create_target_domain.rs (handle -> state::mint_target_domain_identity) and services/service-com-amazonaws-securityagent-securityagent/src/state.rs (domain_verification_token, domain_verification_tokens keyed by normalized_domain_name; IdentifierMint::next_secret; TargetDomainRecord::verification_details).

Model checked with smithy_query on services/service-com-amazonaws-securityagent-securityagent/smithy-model/com-amazonaws-securityagent-securityagent.json: CreateTargetDomain (POST /CreateTargetDomain, 200, no modelled errors), VerificationDetails{method,dnsTxt,httpRoute}, HttpVerification{token: String, routePath: String} — no constraint on token, hence "recorded behavior only".

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture `securityagent-target-domain-tagging-and-errors` from its first step, so the fixture's challenge variable is bound as recorded.
3. At step `setup#1` the fixture issues CreateTargetDomain with verificationMethod HTTP_ROUTE and compares the 200 body against the recording.
4. Observe $.verificationDetails.httpRoute.token: the emulator answers a 64-hex challenge drawn from its domain-name-keyed registry instead of the challenge value the fixture has bound for that registration (`{{http_route_token_2}}`), so the step is reported as a mismatch while status and routePath agree.
5. Equivalently, by hand: CreateTargetDomain twice with HTTP_ROUTE for two spellings of one domain name that differ only in case or in a trailing dot, and once more for a plainly distinct name; the two spellings are handed one shared token (second create echoes the first's challenge), which is the registry keying behind this divergence.
