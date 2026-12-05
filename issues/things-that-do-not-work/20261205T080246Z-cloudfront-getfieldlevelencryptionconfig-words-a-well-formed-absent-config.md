Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|GetFieldLevelEncryptionConfig|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: 75b6afd9934763439d039c4767dc476965e7ea50

# CloudFront GetFieldLevelEncryptionConfig words a well-formed absent config id as 'Id format is invalid'

> _Note: this issue was identified against the code base at commit `75b6afd9934763439d039c4767dc476965e7ea50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFieldLevelEncryptionConfig

## Description
ONE net-new wire cause. It is the ONLY divergence cluster in this replay that is reported unowned (owned_by empty, stub_path empty); the other 21 clusters are all owned by open CloudFront issues and were skipped.

Cause 1 of 1: the field-level-encryption CONFIG read route runs an identifier-FORM predicate ahead of its state lookup, so a request whose id simply names no config is refused as a malformed argument instead of being reported absent.
AWS: HTTP 404 with error code NoSuchFieldLevelEncryptionConfig and Error.Message 'The specified field level encryption config does not exist.' Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json), via smithy_query(query='operation'): GetFieldLevelEncryptionConfig is http GET /2020-05-31/field-level-encryption/{Id}/config, success code 200; input Id is @required @httpLabel on a PLAIN string with NO @pattern and NO @length; the only modeled errors are AccessDenied (403) and NoSuchFieldLevelEncryptionConfig (404, shape doc "The specified configuration for field-level encryption doesn't exist."). Because the model constrains the id's form in no way and models no malformed-identifier error on this route, there is no modeled basis for a form refusal here: the id is carried through to the lookup and the resource is reported absent. The exact Message sentence is recorded behavior only - the recording this fixture replays reads back an id that names no config and AWS answers the 404 with the not-found sentence above. Message anatomy: 'The specified field level encryption config does not exist.' is FIXED text in full for this error class - no id, name, value, limit or member name from the request or from state is interpolated into it, so it is reproducible verbatim and the fixture's particular id is NOT part of the requirement.
Emulator: answers the same status (404) and the same error code - only $.ErrorResponse.Error.Message diverged in the cluster - with Error.Message 'Id format is invalid', the fixed text of a malformed-argument class AWS does not select on this route, emitted by a pre-lookup id-shape predicate.
Why: 'Id format is invalid' tells the caller its own id handling is broken and the request can never succeed as written, where AWS says the config is absent. A client's create-if-absent provisioning never creates the missing config, idempotent teardown that swallows not-found by MESSAGE re-raises, and any script or test that branches on the not-found wording takes the wrong branch. Worse, a pre-lookup form predicate NARROWER than AWS's (which has none on this route) means ids AWS would resolve are never looked up against state at all.
Fix: GetFieldLevelEncryptionConfig's request validation in the cloudfront field-level-encryption component (GET /2020-05-31/field-level-encryption/{Id}/config) - drop the pre-lookup malformed-id refusal for a form the model does not constrain and emit NoSuchFieldLevelEncryptionConfig with its fixed not-found sentence whenever the id names no config. Note this is a LIVE REGRESSION of the now-resolved issue 20261201T064113Z-cloudfront-selects-the-id-format-refusal-and-the.md, whose cause 2 described this same inversion on this same route from a DIFFERENT fixture step (cloudfront-field-level-encryption-errors#task#2) and is in the resolved folder, so it covers nothing. Two OPEN issues describe this inversion in the OPPOSITE direction and must not be regressed by the fix: 20261203T052744Z-cloudfront-originaccesscontrol-and-fle-profile-config-reads-word-a.md (GetOriginAccessControl and GetFieldLevelEncryptionProfileConfig must answer 'Id format is invalid' for a cross-type id) and 20261203T133321Z-cloudfront-2-net-new-causes-getfieldlevelencryptionconfig-reports-the.md (GetFieldLevelEncryptionProfile must answer 'Id format is invalid' for a PublicKey id). Neither names this route's step, so neither covers it. The two branches must stay separately decidable: a cross-type / non-conforming identifier keeps the form refusal, a WELL-FORMED id that names nothing gets the resource's own not-found sentence.
Traces: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#task#4.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health answered 200 and the data listener accepts), 205 fixtures replayed, 1442 steps, 1380 passed, 62 mismatched, 0 errored, 0 blocked, 48 diverged steps, 22 divergence clusters (all cloudfront), score 95.7%. 21 of the 22 clusters carry a non-empty owned_by and were skipped; the cluster below is the only one with owned_by empty and stub_path empty.

Cause 1 - fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors, step task#4, GetFieldLevelEncryptionConfig (expected 404, got 404; affected_count 1, the representative being its only member):
  expected: $.ErrorResponse.Error.Message 'The specified field level encryption config does not exist.'
  actual:   $.ErrorResponse.Error.Message 'Id format is invalid'
  status and $.ErrorResponse.Error.Code did NOT diverge.
  detail: "$.ErrorResponse.Error.Message: value_mismatch (expected 'The specified field level encryption config does not exist.', got 'Id format is invalid')"
  divergence_key: service=cloudfront|GetFieldLevelEncryptionConfig|status=404->404|keys=$.ErrorResponse.Error.Message

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json), via smithy_query(query='operation', operation='GetFieldLevelEncryptionConfig'):
  GetFieldLevelEncryptionConfig - GET /2020-05-31/field-level-encryption/{Id}/config, success code 200; input {Id: string, httpLabel, required} with no @pattern and no @length; output {FieldLevelEncryptionConfig @httpPayload, ETag httpHeader 'ETag'}; errors AccessDenied (client, 403) and NoSuchFieldLevelEncryptionConfig (client, 404).
No malformed-identifier error and no form constraint on Id is modeled for this route, so 'Id format is invalid' cannot be AWS's refusal here; the recorded response is the 404 not-found sentence.

Message anatomy: both sentences quoted above are FIXED text in full for their error class. Nothing is templated from the request or from emulator state - not the offending id - so the requirement is the status (404), the error code (NoSuchFieldLevelEncryptionConfig) and the exact sentence, and the fixture's generated config/profile/public-key ids, CallerReferences and ETags are per-run values that are not requirements.

Bootstrap gate: get_bootstrap_status() reports an EMPTY `pending` list, so no service is awaiting bootstrap; the bootstrapped list is reported in crate-style tokens (it contains 'service-com-amazonaws-cloudfront-cloudfront2020-05-31') rather than the replay's 'cloudfront' token, so no exact-equality join was possible. CloudFront is demonstrably serving this corpus (1380/1442 steps pass and this very step reached a real 404 with the correct code), so the finding is filed.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Replay fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors and observe step task#4: GET /2020-05-31/field-level-encryption/{Id}/config for a well-formed field-level-encryption config id that names no config. Expected 404 NoSuchFieldLevelEncryptionConfig with Error.Message 'The specified field level encryption config does not exist.'; observed 404 with the same error code but Error.Message 'Id format is invalid'.
3. Compare only Error.Message - status (404) and Error.Code already agree, so the fix is in which refusal SENTENCE/branch the route selects, not in the status mapping.
4. Negative control: a cross-type or non-conforming identifier on a route that IS pinned to the form refusal must keep answering 'Id format is invalid' - re-replay the steps named in the open issues 20261203T052744Z-cloudfront-originaccesscontrol-and-fle-profile-config-reads-word-a.md (cloudfront-cfoac-oac-and-distribution-id-crossover#task#3, cloudfront-field-level-encryption-profile-config-get-and-not-found#task#4) and the behavioral check cloudfront.get-field-level-encryption-profile-type-confusion-rejected from 20261203T133321Z, so the two branches are fixed as a decision rather than swapped wholesale.
5. Positive control: create an FLE config, delete it with its current ETag, then GET /2020-05-31/field-level-encryption/{Id}/config for that same id - it must answer 404 NoSuchFieldLevelEncryptionConfig with 'The specified field level encryption config does not exist.'
6. Confirm the modeled contract with smithy_query(query='operation', operation='GetFieldLevelEncryptionConfig', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='NoSuchFieldLevelEncryptionConfig', same model_path).
7. Re-replay cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#task#4; the one cause must close before submitting, and the rest of that fixture's steps (its If-Match error paths) must not regress.
