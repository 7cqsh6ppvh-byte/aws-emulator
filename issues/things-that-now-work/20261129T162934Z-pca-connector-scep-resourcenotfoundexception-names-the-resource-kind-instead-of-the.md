Issue-Source: trace-sweep-divergence
Issue-Trace: pca-connector-scep-error-create-connector-bad-ca
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: pca-connector-scep-error-create-connector-bad-ca pca-connector-scep-error-not-found-resources
Issue-Shape-Id: com.amazonaws.pcaconnectorscep#PcaConnectorScep
Issue-Key: pca-connector-scep|CreateConnector|4xx->4xx|$.Message
Issue-Key: pca-connector-scep|CreateConnector|4xx->4xx|$.ResourceType
Issue-Key: pca-connector-scep|CreateChallenge|4xx->4xx|$.Message
Issue-Key: pca-connector-scep|CreateChallenge|4xx->4xx|$.ResourceType
Issue-Commit: 73b34dd91022a6c0026cbe5529efd8c217a9b029

# ResourceNotFoundException names the resource kind instead of the unresolved input member

> _Note: this issue was identified against the code base at commit `73b34dd91022a6c0026cbe5529efd8c217a9b029`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateConnector, CreateChallenge

## Description
This issue bundles 2 causes, both in pca-connector-scep, both the same fault: when a request carries a well-formed ARN that resolves to nothing, the emulator builds ResourceNotFoundException's required ResourceType member — and the Message sentence derived from it — from the resource KIND word ("Connector"), where AWS names the INPUT MEMBER of the request that carried the unresolvable reference ("CertificateAuthorityArn", "ConnectorArn"). Both causes must be closed.

The single shared builder is the root: services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/state.rs resource_not_found(resource_type, resource_id) sets message = format!("{resource_type} was not found: {resource_id}.") and resource_type = resource_type, so one word drives both the member and the sentence; src/state.rs:868-874 resource_type_of() reduces any ARN to Connector/Challenge, and the doc comment at src/state.rs:885-892 asserts as an invariant that ResourceType is never "an input member's name". The recorded wire corpus contradicts that invariant on the create paths, so the invariant — not just the call sites — is what has to change.

--- Cause 1 of 2: CreateConnector, unresolvable CertificateAuthorityArn ---

AWS: CreateConnector takes a required CertificateAuthorityArn (Smithy: CreateConnector.CertificateAuthorityArn, @required, @length 5..200, pattern ^arn:aws(-[a-z]+)*:acm-pca:<region>:<account>:certificate-authority/<uuid>$) and models ResourceNotFoundException (Smithy: error ResourceNotFoundException, errorKind client, httpError 404; members Message, ResourceId, ResourceType all @required). The model does not state the Message wording and its ResourceType doc says only "The resource type, which can be either Connector or Challenge" — so for the VALUES this is recorded behavior only. The recording shows: when Private CA holds no certificate authority under the ARN the request named, CreateConnector answers HTTP 404, code ResourceNotFoundException, ResourceType "CertificateAuthorityArn", Message "CertificateAuthorityArn was not found: <arn>." Fixed text of that message: "CertificateAuthorityArn was not found: " and the terminating "."; the variable part is the CertificateAuthorityArn value taken verbatim from the request. ResourceType is the fixed input-member name "CertificateAuthorityArn". Hypothesis: AWS discriminates the failed resolution on which input member it could not resolve, which is why a create reports a member name rather than one of the two kind words; the model's prose doc lags the wire.

Emulator: answers HTTP 404 with code ResourceNotFoundException — status and code are right — but ResourceType "Connector" and Message "Connector was not found: <arn>.", i.e. the kind word in place of the member name in both the field and the sentence.

Why: a client that branches on ResourceType to decide WHICH input it must correct cannot tell the unresolvable certificate-authority reference from any other connector-kind miss, and sees a value AWS does not emit here. A client that matches, logs or asserts on the refusal sentence reads a different sentence than AWS emits, so message assertions and log scrapes written against AWS fail against the emulator.

Fix: CreateConnector's error construction (src/ops/create_connector.rs certificate_authority_not_found / the reference_not_found path) plus the shared builder in src/state.rs, which currently cannot express a member-named ResourceType at all. The builder needs to take the discriminator AWS reports for a create — the unresolved input member's name — and let the reads and deletes keep the kind word they already match.

Traces: pca-connector-scep-error-create-connector-bad-ca#task#1 ($.ResourceType and $.Message both value_mismatch).

--- Cause 2 of 2: CreateChallenge, unresolvable ConnectorArn ---

AWS: CreateChallenge takes a required ConnectorArn (Smithy: CreateChallenge.ConnectorArn, @required, @length 5..200, pattern ^arn:aws(-[a-z]+)*:pca-connector-scep:<region>:<account>:connector/<uuid>$) and models the same ResourceNotFoundException (httpError 404; Message/ResourceId/ResourceType @required). Values are recorded behavior only: for a well-formed connector ARN that was never created, the recording shows HTTP 404, code ResourceNotFoundException, ResourceType "ConnectorArn", Message "ConnectorArn was not found: <arn>." Fixed text: "ConnectorArn was not found: " plus the trailing "."; variable part: the ConnectorArn value from the request. ResourceType is the fixed input-member name "ConnectorArn".

Emulator: HTTP 404, code ResourceNotFoundException, but ResourceType "Connector" and Message "Connector was not found: <arn>." (src/ops/create_challenge.rs not_found passes crate::state::resource_type_of(connector_arn)).

Why: same client impact as cause 1 — and because the emulator words CreateChallenge's refusal exactly as it words the sibling read ListChallengeMetadata's, a client cannot distinguish the two refusals where AWS does.

Fix: src/ops/create_challenge.rs not_found, over the same reworked src/state.rs builder. ListChallengeMetadata and the other read/delete paths already match AWS with the kind word and must not change.

Traces: pca-connector-scep-error-not-found-resources#task#3 ($.ResourceType and $.Message both value_mismatch).

--- Relation to open issues (neither carries a wire replay key; replay reported owned_by: [] for both steps) ---

20261123T212057Z-pca-connector-scep-createconnector-error-response--r2.md covers cause 1's operation but argues the OPPOSITE direction: it treats emitting "CertificateAuthorityArn" as the defect because the model's ResourceType prose doc does not admit it. The recorded wire corpus shows AWS emitting exactly "CertificateAuthorityArn", so the member's prose doc is narrower than the wire and must not be used to override it; closing that issue as written re-introduces this divergence.

20261125T223402Z-pca-connector-scep-createchallenge-s-resourcenotfoundexception-message-names-the-resource-kind.md covers cause 2's MESSAGE only and explicitly rules out changing ResourceType ("keeping the ResourceType member within the model's documented domain (Connector)"). The recording diverges on $.ResourceType as well, so that issue cannot close this step even for CreateChallenge.

## Evidence
Replay of trace set simparity-wire-aws-v1 (14/16 steps passed, 2 mismatched, score 87.5%); both divergences are mismatches, not errors or blocked steps, and both carry empty stub_path and empty owned_by.

Cause 1 — fixture pca-connector-scep-error-create-connector-bad-ca, step task#1, CreateConnector, expected_status 404 / actual_status 404:
  $.Message: expected 'CertificateAuthorityArn was not found: arn:aws:acm-pca:us-west-2:000000000000:certificate-authority/82254a48-10be-483a-ac6e-d68a1eae9a47.'
                  got 'Connector was not found: arn:aws:acm-pca:us-west-2:000000000000:certificate-authority/82254a48-10be-483a-ac6e-d68a1eae9a47.'
  $.ResourceType: expected 'CertificateAuthorityArn', got 'Connector'

Cause 2 — fixture pca-connector-scep-error-not-found-resources, step task#3, CreateChallenge, expected_status 404 / actual_status 404:
  $.Message: expected 'ConnectorArn was not found: arn:aws:pca-connector-scep:us-west-2:000000000000:connector/fa9ce23c-aedb-47ef-94d6-505cf953adba.'
                  got 'Connector was not found: arn:aws:pca-connector-scep:us-west-2:000000000000:connector/fa9ce23c-aedb-47ef-94d6-505cf953adba.'
  $.ResourceType: expected 'ConnectorArn', got 'Connector'

The region, account id and resource UUIDs above are this corpus's values and are NOT part of the requirement. The requirement per cause is: HTTP 404, error code ResourceNotFoundException, ResourceType equal to the fixed name of the request's unresolved input member ("CertificateAuthorityArn" for CreateConnector, "ConnectorArn" for CreateChallenge), and Message equal to that same fixed member name followed by the fixed text " was not found: ", the ARN value supplied by the request, and a terminating ".".

Model, verbatim from smithy_query on services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/smithy-model/com-amazonaws-pcaconnectorscep-pcaconnectorscep.json:
  ResourceNotFoundException: structure, errorKind client, httpError 404, members Message/ResourceId/ResourceType each {"target": "String", "required": true}; ResourceType doc "<p>The resource type, which can be either <code>Connector</code> or <code>Challenge</code>.</p>"
  CreateConnector: POST /connectors, success code 202, errors include ResourceNotFoundException (404); input CertificateAuthorityArn @required.
  CreateChallenge: POST /challenges, success code 202, errors include ResourceNotFoundException (404); input ConnectorArn @required.

Code that produces the single wrong word (read from the checkout):
  src/state.rs:868-874 — resource_type_of() returns only RESOURCE_TYPE_CHALLENGE or RESOURCE_TYPE_CONNECTOR for any ARN.
  src/state.rs:876-892 — the builder's doc asserts "No operation reports anything else there, an input member's name included", the exact invariant the corpus contradicts for creates.
  src/state.rs:893+ — resource_not_found() sets message from format!("{resource_type} was not found: {resource_id}."), coupling sentence to member.

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from it.
2. Replay trace set simparity-wire-aws-v1 (replay_wire_corpus).
3. Cause 1: replay fixture pca-connector-scep-error-create-connector-bad-ca, step task#1 — POST /connectors with a well-formed CertificateAuthorityArn (arn:aws:acm-pca:<region>:<account>:certificate-authority/<uuid>) that Private CA does not hold. Observe HTTP 404 ResourceNotFoundException with ResourceType "Connector" and Message "Connector was not found: <arn>."; AWS answers ResourceType "CertificateAuthorityArn" and Message "CertificateAuthorityArn was not found: <arn>."
4. Cause 2: replay fixture pca-connector-scep-error-not-found-resources, step task#3 — POST /challenges with a well-formed connector ARN (arn:aws:pca-connector-scep:<region>:<account>:connector/<uuid>) that was never created. Observe HTTP 404 ResourceNotFoundException with ResourceType "Connector" and Message "Connector was not found: <arn>."; AWS answers ResourceType "ConnectorArn" and Message "ConnectorArn was not found: <arn>."
5. Regression guard: GET /challengeMetadata?ConnectorArn=<the same nonexistent connector arn> must keep answering 404 ResourceNotFoundException with ResourceType "Connector" and Message "Connector was not found: <arn>." — the read/delete paths already match AWS and must not change.
6. Re-replay both fixture steps above to confirm the fix; both must pass before this issue is closed.
