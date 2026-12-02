Issue-Source: trace-sweep-divergence
Issue-Trace: iam-add-client-id-to-openid-connect-provider
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iam-add-client-id-to-openid-connect-provider iam-identity-providers-saml-and-oidc-batch6
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam|GetOpenIDConnectProvider|2xx->2xx|$.GetOpenIDConnectProviderResponse.GetOpenIDConnectProviderResult.Url
Issue-Key: iam|GetSAMLProvider|2xx->2xx|$.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLProviderUUID
Issue-Commit: ca82a4b0a421af6fa4822ddba069aca197eb4ac6

# iam: identity-provider read paths answer with values AWS would not serve

> _Note: this issue was identified against the code base at commit `ca82a4b0a421af6fa4822ddba069aca197eb4ac6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetOpenIDConnectProvider

## Description
Two net-new causes in the IAM identity-provider (OIDC / SAML) read path. Both are 200 responses whose body carries a member value that AWS would not serve: one announces an authority the emulator does not answer on, the other serves a provider identifier that does not satisfy the recorded shape for that member. Neither is carried by any open issue — the nearest open IAM issues are 20261130T192305Z-iam-bundled-aws-managed-policy-and-service-namespace.md (AWS-managed-policy / service-namespace catalog metadata) and 20261128T135955Z-iam-role-trust-policy-documents-are-re-serialized.md (role trust-policy re-serialization); neither touches CreateOpenIDConnectProvider/GetOpenIDConnectProvider or CreateSAMLProvider/GetSAMLProvider.

=== Cause 1 of 2: GetOpenIDConnectProvider.Url announces an OIDC issuer authority the emulator does not serve ===
AWS: Smithy (com.amazonaws.iam#AWSIdentityManagementV20100508) GetOpenIDConnectProvider output member Url -> OpenIDConnectProviderUrlType, @length min 1 max 255; modeled errors InvalidInput (400), NoSuchEntity (404), ServiceFailure (500). AWS echoes back, scheme-stripped, the issuer URL that CreateOpenIDConnectProvider registered — for a Cognito user pool that is the pool's OIDC issuer host plus the pool-id path. Recorded behavior only for the rest: the recorded response's Url is a cognito-idp regional host followed by the user-pool id path component, i.e. an authority that, in the recorded environment, actually answers the OIDC discovery document.
Emulator: answers 200 and returns a Url string that is character-identical to the recorded one, but the replay's address-ownership check reports verdict host_not_own on $.GetOpenIDConnectProviderResponse.GetOpenIDConnectProviderResult.Url — the announced authority is not an address this emulator is reached on. Note for the fixer: expected and actual print the SAME text in the replay detail; the divergence is the ownership class of the announced authority, not a character difference, so diffing the two strings will show nothing.
Why: the provider Url is the only thing a relying party has to resolve the IdP — it is fetched as <Url>/.well-known/openid-configuration and then for the JWKS. Because the emulator announces an authority it does not serve, every federation flow built on an OIDC provider created against the emulator dead-ends at discovery: a client either fails name resolution or leaves the emulated environment entirely. AWS's contract is that the announced issuer is reachable and serves that provider's metadata.
Fix: the OpenID-Connect-provider state and its serializer — the issuer authority must be normalized to the authority the emulator is reached on at CreateOpenIDConnectProvider (stored Url) and serialized that way by GetOpenIDConnectProvider / ListOpenIDConnectProviderTags / AddClientIDToOpenIDConnectProvider, the same way every other announced endpoint in the emulator is rewritten. The path component (the user-pool id) and the scheme-stripped form must be preserved so the value still round-trips as an identifier.
Traces: iam-add-client-id-to-openid-connect-provider#task#4 (cluster of 1 affected step).

=== Cause 2 of 2: GetSAMLProvider.SAMLProviderUUID does not satisfy the recorded shape for that member ===
AWS: Smithy GetSAMLProvider output member SAMLProviderUUID -> privateKeyIdType, @length min 22 max 64, @pattern ^[A-Z0-9]+$; modeled errors InvalidInput (400), NoSuchEntity (404), ServiceFailure (500). The recording deliberately does not assert the literal value — it carries the shape sentinel '<shaped-not-asserted>' in that slot — so the requirement is the value's FORM and its stability for a given provider, never one run's characters. Beyond the model's length/pattern constraints this is recorded behavior only: AWS mints the provider's UUID once, at CreateSAMLProvider, and every later read of that provider returns that same identifier.
Emulator: answers GetSAMLProvider 200 with SAMLProviderUUID = '7XIKBXLQ2N2ILRIT6ZQA3VGTXAE627ZI', and the replay reports value_mismatch on $.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLProviderUUID against the recorded shape — the served value does not satisfy the shape class the recording asserts for that member.
Why: SAMLProviderUUID is the handle a client keys the SAML provider by, and the value a client compares a later read against the one CreateSAMLProvider returned. A value outside AWS's form, or one that does not stay put across reads of the same provider, makes that comparison fail and makes the identifier useless for correlating a provider across calls.
Hypothesis: the UUID is derived or re-minted per response rather than stored on the provider record, so a read does not return the identifier the create minted. (Labelled a hypothesis: neither the model nor the recording states the mechanism.)
Fix: GetSAMLProvider's handler and the SAML-provider state — mint the UUID exactly once in CreateSAMLProvider, store it on the provider record alongside the metadata document, and have GetSAMLProvider (and ListSAMLProviders, where it is exposed) serialize the stored value unchanged. The minted form must satisfy privateKeyIdType: @length 22..64 and @pattern ^[A-Z0-9]+$.
Traces: iam-identity-providers-saml-and-oidc-batch6#task#3 (cluster of 1 affected step).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, bootstrap_signal=false, 1836 steps, 1768 passed, score 96.3%). Both clusters report owned_by=[] and stub_path="", i.e. no open issue carries their replay key and no unimplemented operation blocks them.

Cause 1 — fixture iam-add-client-id-to-openid-connect-provider, step task#4, operation GetOpenIDConnectProvider, service iam, verdict mismatch, expected_status 200, actual_status 200, affected_count 1:
  $.GetOpenIDConnectProviderResponse.GetOpenIDConnectProviderResult.Url: host_not_own (expected 'cognito-idp.us-west-2.amazonaws.com/us-west-2_9db80eef7', got 'cognito-idp.us-west-2.amazonaws.com/us-west-2_9db80eef7')
  Expected: a scheme-stripped issuer authority plus user-pool path that the serving environment actually answers OIDC discovery on.
  Actual: the same text, announcing an authority the emulator does not serve (verdict class host_not_own). The regional host and the pool id shown above are this recording's values, not the requirement.

Cause 2 — fixture iam-identity-providers-saml-and-oidc-batch6, step task#3, operation GetSAMLProvider, service iam, verdict mismatch, expected_status 200, actual_status 200, affected_count 1:
  $.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLProviderUUID: value_mismatch (expected '<shaped-not-asserted>', got '7XIKBXLQ2N2ILRIT6ZQA3VGTXAE627ZI')
  Expected: a value satisfying the recorded shape for SAMLProviderUUID — privateKeyIdType, @length 22..64, @pattern ^[A-Z0-9]+$ — minted once per provider and returned unchanged by every read.
  Actual: a value the shape assertion rejects. The literal above is one run's value and is not itself the requirement.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the wire fixture corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. Cause 1: replay fixture iam-add-client-id-to-openid-connect-provider up to step task#4. The scenario creates an OIDC provider from a Cognito user-pool issuer URL, adds a client id to it, then calls GetOpenIDConnectProvider. Inspect $.GetOpenIDConnectProviderResponse.GetOpenIDConnectProviderResult.Url in the 200 response and compare the announced authority with the authority the emulator is reached on (the data listener the replay connects to): they differ, so the step is reported host_not_own. Equivalently, try to fetch <Url>/.well-known/openid-configuration from inside the emulated environment — nothing serves it.
4. Cause 2: replay fixture iam-identity-providers-saml-and-oidc-batch6 up to step task#3. The scenario creates a SAML provider from a metadata document and then reads it back with GetSAMLProvider. Inspect $.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLProviderUUID in the 200 response: the value does not satisfy the recorded shape for that member. Also call CreateSAMLProvider and then GetSAMLProvider for the same provider ARN and compare the UUIDs across the two responses, and across two successive GetSAMLProvider calls, to see whether the identifier is stored or re-derived.
5. Both steps pass once GetOpenIDConnectProvider announces the emulator's own serving authority for the provider issuer and GetSAMLProvider returns a stored, AWS-shaped SAMLProviderUUID.
