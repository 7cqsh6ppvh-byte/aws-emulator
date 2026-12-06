Issue-Source: trace-sweep-divergence
Issue-Trace: iam-err-service-linked-role-unmodifiable
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iam-err-service-linked-role-unmodifiable iam-err-malformed-policy-trust-policy iam-malformed-principal-syntax-create-role iam-saml-provider-lifecycle iam-saml-provider-update iam-identity-providers-saml-and-oidc-batch6
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam|GetRole|2xx->2xx|$.GetRoleResponse.GetRoleResult.Role.AssumeRolePolicyDocument
Issue-Key: iam|UpdateRoleDescription|2xx->2xx|$.UpdateRoleDescriptionResponse.UpdateRoleDescriptionResult.Role.AssumeRolePolicyDocument
Issue-Key: iam|GetSAMLProvider|2xx->2xx|$.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLKeyHash
Issue-Related: 20261128T135955Z-iam-getrole-read-path-a-nonexistent-role-answers.md
Issue-Related: 20261202T141841Z-iam-identity-provider-read-paths-answer-with-values.md
Issue-Commit: 7739fecc7d7daf2f6bc6a6a679d540e774ba745f

# iam: role and SAML-provider read paths drop stored members and synthesize documents

> _Note: this issue was identified against the code base at commit `7739fecc7d7daf2f6bc6a6a679d540e774ba745f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRole

## Description
This issue bundles 5 net-new causes in IAM's role and SAML-provider read paths. Every step answers 200; what diverges is a member the emulator synthesizes from a single template (causes 1-2), or a member it omits from the projection entirely (causes 3-5). A fixer must close all five before submitting.

Related open issues, none of which carries these clusters' replay keys: 20261128T135955Z-iam-getrole-read-path-a-nonexistent-role-answers.md (GetRole's NoSuchEntity gate and the dropped Role.Description — it names fixture iam-err-malformed-policy-trust-policy in its trace ids but its key is the Description key alone, and the step below still fails); 20261029T184359Z-iam-malformed-iam-policy-documents-are-accepted-instead-of.md (malformed policy documents accepted); 20261202T141841Z-iam-identity-provider-read-paths-answer-with-values.md (GetOpenIDConnectProvider.Url and GetSAMLProvider.SAMLProviderUUID). The resolved issue 20261128T135955Z-iam-role-trust-policy-documents-are-re-serialized.md covered trust documents being re-serialized in submitted-vs-alphabetical member order; causes 1-2 below are NOT that defect and a resolved issue covers nothing - the document is now emitted in a canned array/spaced template that is wrong for this service's role.

=== Cause 1 of 5: a service-linked role's trust document is served from one generic template instead of that service's published document ===
AWS: Smithy (com.amazonaws.iam#AWSIdentityManagementV20100508) GetRole output Role (required) -> Role.AssumeRolePolicyDocument -> policyDocumentType (string, @length 1..131072, @pattern ^[\u0009\u000A\u000D\u0020-\u00FF]+$), percent-encoded on the awsQuery wire. The model constrains characters only, so: recorded behavior only - the document is opaque stored TEXT, and for a service-linked role it is the text the service publishes for its own SLR. That text is NOT uniform across services: the recording for the autoscaling SLR decodes to the compact, scalar form {"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"autoscaling.amazonaws.com"},"Action":"sts:AssumeRole"}]} - no whitespace, Action a scalar, Principal.Service a scalar.
Emulator: answers 200 with a document built from one canned template for every AWSServiceName, decoding to {"Version": "2012-10-17", "Statement": [{"Action": ["sts:AssumeRole"], "Effect": "Allow", "Principal": {"Service": ["autoscaling.amazonaws.com"]}}]} - a space after every colon and comma, Action and Principal.Service as single-element ARRAYS, and the statement members re-ordered. Only the service principal is substituted into the template; the text itself is the emulator's, not the service's.
Why: the trust document is opaque text a client round-trips. A policy linter or access-analyzer-style consumer that reads Action/Principal.Service reads a list where AWS serves a scalar (and vice versa for services whose published text does use arrays), and any read-compare-write loop - Terraform/CloudFormation drift detection, a CDK diff, a hash of the document - sees a difference it can never converge and re-issues the update on every pass.
Fix: the service-linked-role state in the IAM crate - store, per AWSServiceName, that service's published trust-policy document TEXT at CreateServiceLinkedRole and project the stored bytes percent-encoded, instead of rendering one hand-built template with the principal interpolated. The shared Role projection (GetRole/UpdateRoleDescription/GetInstanceProfile/ListInstanceProfilesForRole) must then echo the stored text unchanged.
Traces: iam-err-service-linked-role-unmodifiable#task#2 (cluster of 1 affected step).

=== Cause 2 of 5: UpdateRoleDescription's own response body carries the same synthesized document ===
AWS: Smithy UpdateRoleDescription(RoleName required, Description required) output Role -> the same Role shape, so AssumeRolePolicyDocument is the same stored document; errors NoSuchEntity (404), UnmodifiableEntity (400), ServiceFailure (500). Recorded behavior only: the mutating call echoes the role's stored trust document, here the autoscaling SLR's compact scalar text.
Emulator: 200, and the response body carries the same generic array/spaced template as cause 1 on $.UpdateRoleDescriptionResponse.UpdateRoleDescriptionResult.Role.AssumeRolePolicyDocument.
Why: the mutating call's own response is what a client caches as the new role state, so the wrong document text is carried into the client's model even when it never issues a GetRole.
Fix: the same stored-text rule applied at the shared Role projection used by UpdateRoleDescription's handler - fixing the GetRole path alone leaves this one diverging.
Traces: iam-err-service-linked-role-unmodifiable#task#10 (cluster of 1 affected step).

=== Cause 3 of 5: GetRole omits Role.Description for a role that was created with one ===
AWS: Smithy Role.Description -> roleDescriptionType (@length 0..1000, @pattern ^[\u0009\u000A\u000D\u0020-\u007E\u00A1-\u00FF]*$), "A description of the role that you provide." The member is optional on the wire, but AWS emits it whenever the role carries one (set at CreateRole or by UpdateRoleDescription); the recording for this step returns GetRoleResult.Role.Description with the description the fixture gave the role.
Emulator: answers 200 with the member absent from the projection entirely (replay: Description missing, got None), although the role was given a description earlier in the same fixture.
Why: a client that reads back the description it set - drift detection, a console-style inventory, an UpdateRoleDescription read-after-write - concludes the role has no description and either reports drift forever or re-issues the update on every pass.
Fix: the GetRole Role projection/serializer - emit Description from role state when the role carries one, and only then.
Deliberately excluded from this cause: the same cluster's Role.RoleId difference (the recorded value is an unresolved fixture template '{{role_id}}' against an emulator-minted unique id - a per-run value, not a requirement), and the cluster's AssumeRolePolicyDocument difference, which is downstream of the open issue 20261029T184359Z (the malformed trust policy was accepted instead of refused with MalformedPolicyDocument, so the stored document is the one AWS rejected). The filed defect here is the dropped Description.
Traces: iam-err-malformed-policy-trust-policy#task#8 (cluster of 2: also iam-malformed-principal-syntax-create-role#task#5).

=== Cause 4 of 5: GetSAMLProvider never serves the provider's key hashes ===
AWS: Smithy GetSAMLProvider output member SAMLKeyHashes -> SAMLKeyHashListType, a list of SAMLKeyHashEntry, documented "The key hashes associated with the SAML provider, grouped by identity provider issuer" - each entry pairs an identity-provider issuer with its key hashes. On the awsQuery wire the recorded response carries it under GetSAMLProviderResult as SAMLKeyHash, whose member holds IssuerURL (the issuer taken from the registered metadata document) and KeyHashes.member (one hex digest per signing certificate in that document). Recorded behavior only for the derivation: the hashes are computed from the certificates in the SAMLMetadataDocument the provider was created/updated with, so they follow the stored metadata.
Emulator: answers GetSAMLProvider 200 with the member absent entirely (replay: SAMLKeyHash missing, got None), for a provider created from a metadata document that does carry a signing certificate.
Why: the key hashes are how a relying party pins and rotates the IdP's signing material - a client compares the hash it expects against the one the provider reports before trusting an assertion, and an UpdateSAMLProvider rotation is verified by the hash changing. With the member absent, every such check either fails closed or silently skips verification, and a certificate rotation is unobservable.
Fix: the SAML-provider state and GetSAMLProvider's serializer - on CreateSAMLProvider/UpdateSAMLProvider parse the metadata document, record the issuer and a digest per embedded signing certificate, and project them as SAMLKeyHashes (wire element SAMLKeyHash) grouped by issuer, derived from the stored document rather than omitted.
Traces: iam-saml-provider-lifecycle#task#2 (cluster of 2: also iam-saml-provider-update#task#3, the read after an UpdateSAMLProvider).

=== Cause 5 of 5: the same omission on the identity-provider batch read path ===
AWS: as cause 4; the recorded response for this provider carries SAMLKeyHash with the issuer https://www.example.com/saml/idp and one KeyHashes.member digest.
Emulator: 200 with SAMLKeyHash missing (got None). This is a separate fixture and a separate cluster, so it is replayed independently of cause 4 and must be confirmed separately.
Why: as cause 4.
Fix: as cause 4 - one seam, but confirm it on both providers, since this one is created from a different metadata document.
Note: the same cluster's SAMLProviderUUID difference is already carried by the open issue 20261202T141841Z-iam-identity-provider-read-paths-answer-with-values.md and is NOT re-filed here; the filed defect is the absent key-hash list.
Traces: iam-identity-providers-saml-and-oidc-batch6#task#3 (cluster of 1 affected step).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true, bootstrap_signal=false, 1836 steps, 1782 passed, 42 mismatched, score 97.1%, 22 divergence clusters. All five clusters below report owned_by=[] and stub_path="".

Cause 1 - GetRole, fixture iam-err-service-linked-role-unmodifiable, step task#2, service iam, verdict mismatch, 200 vs 200, affected_count 1:
  $.GetRoleResponse.GetRoleResult.Role.AssumeRolePolicyDocument: value_mismatch
  expected (percent-decoded): {"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"autoscaling.amazonaws.com"},"Action":"sts:AssumeRole"}]}
  actual   (percent-decoded): {"Version": "2012-10-17", "Statement": [{"Action": ["sts:AssumeRole"], "Effect": "Allow", "Principal": {"Service": ["autoscaling.amazonaws.com"]}}]}
  The service principal shown is this fixture's; the requirement is that the stored text be the one that service publishes for its SLR, whatever its spacing and scalar/array spelling.

Cause 2 - UpdateRoleDescription, fixture iam-err-service-linked-role-unmodifiable, step task#10, 200 vs 200, affected_count 1:
  $.UpdateRoleDescriptionResponse.UpdateRoleDescriptionResult.Role.AssumeRolePolicyDocument: value_mismatch, the identical expected/actual pair as cause 1 in the mutating call's own response body.

Cause 3 - GetRole, fixture iam-err-malformed-policy-trust-policy, step task#8, 200 vs 200, affected_count 2 (also iam-malformed-principal-syntax-create-role#task#5):
  $.GetRoleResponse.GetRoleResult.Role.Description: missing (expected the description the role was given earlier in the fixture - 'sim2real probe' in this recording - got None)
  Same cluster, NOT filed: .RoleId (expected '{{role_id}}', an unresolved fixture template, got 'AROABGXEQES5NRCCJJWAN' - a per-run minted id) and .AssumeRolePolicyDocument (the document still carries the "Resource":"*" statement AWS refused at CreateRole, which is the open 20261029T184359Z issue).

Cause 4 - GetSAMLProvider, fixture iam-saml-provider-lifecycle, step task#2, 200 vs 200, affected_count 2 (also iam-saml-provider-update#task#3):
  $.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLKeyHash: missing
  expected: {'member': {'IssuerURL': '<issuer from the registered metadata document>', 'KeyHashes': {'member': '<hex digest per signing certificate>'}}} (this recording: issuer https://sim2real-probe.example.com/saml/metadata, digest ab074c1a...4433d1ba330558584394ff4f953f0ffb5e623 - the digest and issuer are the document's, not the requirement)
  actual: None (member absent)

Cause 5 - GetSAMLProvider, fixture iam-identity-providers-saml-and-oidc-batch6, step task#3, 200 vs 200, affected_count 1:
  $.GetSAMLProviderResponse.GetSAMLProviderResult.SAMLKeyHash: missing
  expected: {'member': {'IssuerURL': 'https://www.example.com/saml/idp', 'KeyHashes': {'member': '3cba5db9...8ca0464d31d13459b0863fbcfb21fafbee7c'}}}
  actual: None (member absent). The cluster's SAMLProviderUUID line is excluded - it is owned by open issue 20261202T141841Z.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the wire fixture corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. Cause 1: replay fixture iam-err-service-linked-role-unmodifiable up to step task#2 - the scenario stands up the autoscaling service-linked role and reads it with GetRole. Percent-decode Role.AssumeRolePolicyDocument: it is the emulator's canned template (spaces after colons/commas, Action and Principal.Service as arrays) rather than the compact scalar text the service publishes for that SLR. Repeat for a second AWSServiceName to confirm only the principal is substituted.
4. Cause 2: same fixture, step task#10 - UpdateRoleDescription on that role and decode Role.AssumeRolePolicyDocument in the response body; the same synthesized text appears there.
5. Cause 3: replay fixture iam-err-malformed-policy-trust-policy up to step task#8 - the role is created with a description, then GetRole is called. GetRoleResult.Role.Description is absent from the 200 body.
6. Cause 4: replay fixture iam-saml-provider-lifecycle up to step task#2 - CreateSAMLProvider with a metadata document containing a signing certificate, then GetSAMLProvider. GetSAMLProviderResult carries no SAMLKeyHash element at all; AWS returns one entry per issuer with a digest per certificate. Then replay iam-saml-provider-update#task#3 to see the same omission after an UpdateSAMLProvider rotation.
7. Cause 5: replay fixture iam-identity-providers-saml-and-oidc-batch6 up to step task#3 and inspect the same element for that provider.
8. All five steps pass once service-linked roles store and echo their service's published trust-policy text, GetRole emits a stored Description, and GetSAMLProvider derives and serves SAMLKeyHashes from the stored metadata document.
