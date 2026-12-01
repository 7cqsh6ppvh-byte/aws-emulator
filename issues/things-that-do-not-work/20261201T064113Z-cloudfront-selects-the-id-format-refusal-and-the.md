Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-anycast-ip-list-error-paths
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-anycast-ip-list-error-paths cloudfront-field-level-encryption-errors cloudfront-fle-profile-lifecycle
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|GetAnycastIpList|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: cloudfront|GetAnycastIpList|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: cloudfront|GetAnycastIpList|4xx->4xx|status
Issue-Key: cloudfront|GetFieldLevelEncryptionConfig|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: cloudfront|GetFieldLevelEncryptionProfile|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: cloudfront|DeleteFieldLevelEncryptionConfig|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: cloudfront|DeleteFieldLevelEncryptionProfile|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: a76ea4c1f90c165fc9e823db1b2a580dc9bcf16e

# CloudFront selects the id-format refusal and the not-found refusal on the wrong routes

> _Note: this issue was identified against the code base at commit `a76ea4c1f90c165fc9e823db1b2a580dc9bcf16e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAnycastIpList

## Description
Five net-new causes, one shared fault: the CloudFront emulator's pre-lookup identifier-FORM predicate and its resource NOT-FOUND refusal are wired to the wrong routes. On the anycast-ip-list read route the form predicate is absent where AWS refuses the argument, so a malformed id is reported as an absent entity (wrong status AND wrong error code AND wrong message); on all four field-level-encryption single-resource routes the form predicate fires ahead of the state lookup for ids AWS carries through, so the resource's own not-found sentence is replaced by the malformed-id sentence (status and error code already correct, Message wrong). The two halves are each other's mirror image, which places the fault in the shared id-dispatch/validation layer these routes call rather than in any one handler: whichever way it is fixed, both branches must stay separately decidable.

Related open/resolved issues that do NOT carry these replay keys (the replay reports all five clusters unowned, stub_path empty, owned_by empty): 20261127T142511Z-cloudfront-reopens-getoriginaccesscontrolconfig-still-words-a-well-formed.md records the identical inversion on GetOriginAccessControlConfig only (and from the behavioral corpus, not this one); 20261126T214412Z-cloudfront-single-resource-error-paths-mis-word-an.md records the opposite direction on GetOriginAccessControl; the resolved 20261031T221122Z-cloudfront-refuses-well-formed-but-absent-distribution-tenant.md and 20261125T213329Z-cloudfront-reopens-updateanycastiplist-still-refuses-a-well-formed-but.md removed the form refusal from the distribution-tenant/anycast WRITE routes, and a resolved issue never covers a live failure; none of them names GetAnycastIpList or any field-level-encryption route.

Cause 1 of 5: GetAnycastIpList reports a MALFORMED Anycast-IP-list id as an absent entity.
AWS:      HTTP 400 with error code InvalidArgument and Error.Message 'Id format is invalid'. Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): GetAnycastIpList - GET /2020-05-31/anycast-ip-list/{Id}, success code 200, input Id @required @httpLabel; modeled errors AccessDenied(403), EntityNotFound(404, 'The entity was not found.'), InvalidArgument(400, 'An argument is invalid.'), UnsupportedOperation(400). Recorded behavior: for an id that is not in CloudFront's anycast-ip-list id form, AWS refuses the ARGUMENT before any lookup and never reports the resource absent. Message anatomy: 'Id format is invalid' is fixed text in full for this class - no id, name, limit or member name is interpolated, so reproducing the sentence verbatim is the whole requirement.
Emulator: answers HTTP 404 with code EntityNotFound and Error.Message 'The specified Anycast IP list does not exist' - it skipped the form check and went straight to the state lookup, so a request AWS rejects as the caller's own malformed argument is reported as a missing resource.
Why:      the two classes drive opposite client behavior. 400 InvalidArgument is a non-retryable programming error the caller must fix in its own id handling; 404 EntityNotFound tells a caller the list is gone, so create-if-absent logic creates a duplicate list for an id it can never address, and idempotent teardown silently swallows a request it never performed. The status class also changes retry/alarm behavior in every SDK.
Fix:      GetAnycastIpList's request validation in the cloudfront anycast-ip-list component (GET /2020-05-31/anycast-ip-list/{Id}) - apply the id-form predicate ahead of the state lookup on this read route and emit InvalidArgument 400 with its fixed sentence, keeping EntityNotFound 404 for a WELL-FORMED id that names no list (the resolved anycast issues above pin that second branch, so do not regress it).
Traces:   cloudfront-anycast-ip-list-error-paths#task#2.

Cause 2 of 5: GetFieldLevelEncryptionConfig words an absent FLE config as a malformed id.
AWS:      HTTP 404 with code NoSuchFieldLevelEncryptionConfig and Error.Message 'The specified field level encryption config does not exist.' Smithy: GetFieldLevelEncryptionConfig - GET /2020-05-31/field-level-encryption/{Id}/config, code 200; input Id @required @httpLabel on a plain string with NO @pattern and NO @length; modeled errors are only AccessDenied(403) and NoSuchFieldLevelEncryptionConfig(404, 'The specified configuration for field-level encryption doesn't exist.'). Because the model constrains the id's form in no way, there is no modeled basis for a malformed-identifier refusal on this route: the id is carried through to the lookup and the resource is reported absent. Message anatomy: the sentence is fixed text in full - nothing is templated from the request or from state.
Emulator: answers the same 404 and the same code (only the Message key diverged in the cluster), but Error.Message reads 'Id format is invalid' - the fixed text of a malformed-argument class AWS does not select here, emitted by a pre-lookup id-shape predicate.
Why:      'Id format is invalid' tells the caller its own id handling is broken rather than that the config is absent, so create-if-absent, idempotent teardown and tests that branch on the not-found wording all take the wrong branch; worse, a pre-lookup form predicate narrower than AWS's (which has none) means ids AWS would resolve are never looked up against state at all.
Fix:      GetFieldLevelEncryptionConfig's request validation/handler in the cloudfront field-level-encryption component - drop the pre-lookup malformed-id refusal for a form the model does not constrain and emit the NoSuchFieldLevelEncryptionConfig sentence whenever the id names no config.
Traces:   cloudfront-field-level-encryption-errors#task#2.

Cause 3 of 5: GetFieldLevelEncryptionProfile - same inversion on the profile read route.
AWS:      HTTP 404, code NoSuchFieldLevelEncryptionProfile, Error.Message 'The specified field level encryption profile does not exist.' Smithy: GetFieldLevelEncryptionProfile - GET /2020-05-31/field-level-encryption-profile/{Id}, code 200; Id @required @httpLabel, no @pattern/@length; errors AccessDenied(403) and NoSuchFieldLevelEncryptionProfile(404, 'The specified profile for field-level encryption doesn't exist.'). Fixed text in full.
Emulator: 404 with the right code but Error.Message 'Id format is invalid'.
Why/Fix:  as cause 2, on the profile read route's validation. This cluster has 2 affected steps in 2 fixtures, which shows the predicate is on the route rather than on one fixture's id.
Traces:   cloudfront-field-level-encryption-errors#task#4 (also cloudfront-fle-profile-lifecycle#task#3).

Cause 4 of 5: DeleteFieldLevelEncryptionConfig - same inversion on the config delete route.
AWS:      HTTP 404, code NoSuchFieldLevelEncryptionConfig, Error.Message 'The specified field level encryption config does not exist.' Smithy: DeleteFieldLevelEncryptionConfig - DELETE /2020-05-31/field-level-encryption/{Id}, success code 204; input Id @required @httpLabel (no form constraint) plus IfMatch httpHeader; errors AccessDenied(403), FieldLevelEncryptionConfigInUse(409), InvalidIfMatchVersion(400), NoSuchFieldLevelEncryptionConfig(404), PreconditionFailed(412) - no malformed-id error at all. Fixed text in full.
Emulator: 404 with the right code but Error.Message 'Id format is invalid'.
Why/Fix:  as cause 2, on the delete route - idempotent teardown that swallows not-found by MESSAGE re-raises here and leaves tear-down scripts failing on an already-deleted config.
Traces:   cloudfront-field-level-encryption-errors#task#5.

Cause 5 of 5: DeleteFieldLevelEncryptionProfile - same inversion on the profile delete route.
AWS:      HTTP 404, code NoSuchFieldLevelEncryptionProfile, Error.Message 'The specified field level encryption profile does not exist.' Smithy: DeleteFieldLevelEncryptionProfile - DELETE /2020-05-31/field-level-encryption-profile/{Id}, success code 204; Id @required @httpLabel with no form constraint; errors AccessDenied(403), FieldLevelEncryptionProfileInUse(409), InvalidIfMatchVersion(400), NoSuchFieldLevelEncryptionProfile(404), PreconditionFailed(412). Fixed text in full.
Emulator: 404 with the right code but Error.Message 'Id format is invalid'.
Why/Fix:  as cause 2, on the profile delete route. Fixing the shared predicate once should close causes 2-5, but re-replay all four steps: they reach it from four different URI templates (two GET, two DELETE, two resource kinds).
Traces:   cloudfront-field-level-encryption-errors#task#6.

The concrete ids the fixtures use are per-run values and are not requirements; the requirements are the status, the error code and the fixed sentence of each error class, and - for cause 1 - that the form refusal is chosen before the lookup on that route.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health 200, data listener accepts on :34811), 205 fixtures replayed, 1442 steps, 1365 passed, score 94.7%, 32 divergence clusters. All five clusters below are reported with stub_path empty and owned_by empty (unowned, not blocked by any stub).

Cause 1 - fixture cloudfront-anycast-ip-list-error-paths, step task#2, GetAnycastIpList (expected 400, got 404; 1 affected step):
  expected: status 400, $.ErrorResponse.Error.Code 'InvalidArgument', $.ErrorResponse.Error.Message 'Id format is invalid'
  actual:   status 404, Code 'EntityNotFound', Message 'The specified Anycast IP list does not exist'
  divergence_key: service=cloudfront|GetAnycastIpList|status=400->404|keys=$.ErrorResponse.Error.Code,$.ErrorResponse.Error.Message,status

Cause 2 - fixture cloudfront-field-level-encryption-errors, step task#2, GetFieldLevelEncryptionConfig (404 -> 404; 1 affected step):
  expected: $.ErrorResponse.Error.Message 'The specified field level encryption config does not exist.'
  actual:   'Id format is invalid'  (status and Error.Code did not diverge)
  divergence_key: service=cloudfront|GetFieldLevelEncryptionConfig|status=404->404|keys=$.ErrorResponse.Error.Message

Cause 3 - fixture cloudfront-field-level-encryption-errors, step task#4, GetFieldLevelEncryptionProfile (404 -> 404; 2 affected steps: cloudfront-field-level-encryption-errors#task#4, cloudfront-fle-profile-lifecycle#task#3):
  expected: 'The specified field level encryption profile does not exist.'
  actual:   'Id format is invalid'
  divergence_key: service=cloudfront|GetFieldLevelEncryptionProfile|status=404->404|keys=$.ErrorResponse.Error.Message

Cause 4 - fixture cloudfront-field-level-encryption-errors, step task#5, DeleteFieldLevelEncryptionConfig (404 -> 404; 1 affected step):
  expected: 'The specified field level encryption config does not exist.'
  actual:   'Id format is invalid'
  divergence_key: service=cloudfront|DeleteFieldLevelEncryptionConfig|status=404->404|keys=$.ErrorResponse.Error.Message

Cause 5 - fixture cloudfront-field-level-encryption-errors, step task#6, DeleteFieldLevelEncryptionProfile (404 -> 404; 1 affected step):
  expected: 'The specified field level encryption profile does not exist.'
  actual:   'Id format is invalid'
  divergence_key: service=cloudfront|DeleteFieldLevelEncryptionProfile|status=404->404|keys=$.ErrorResponse.Error.Message

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  GetAnycastIpList - GET /2020-05-31/anycast-ip-list/{Id}, code 200; errors AccessDenied(403), EntityNotFound(404), InvalidArgument(400), UnsupportedOperation(400). InvalidArgument doc 'An argument is invalid.'; EntityNotFound doc 'The entity was not found.'
  GetFieldLevelEncryptionConfig - GET /2020-05-31/field-level-encryption/{Id}/config, code 200; Id @required @httpLabel, plain string, no @pattern/@length; errors AccessDenied(403), NoSuchFieldLevelEncryptionConfig(404, 'The specified configuration for field-level encryption doesn't exist.').
  GetFieldLevelEncryptionProfile - GET /2020-05-31/field-level-encryption-profile/{Id}, code 200; errors AccessDenied(403), NoSuchFieldLevelEncryptionProfile(404, 'The specified profile for field-level encryption doesn't exist.').
  DeleteFieldLevelEncryptionConfig - DELETE /2020-05-31/field-level-encryption/{Id}, code 204; errors AccessDenied(403), FieldLevelEncryptionConfigInUse(409), InvalidIfMatchVersion(400), NoSuchFieldLevelEncryptionConfig(404), PreconditionFailed(412).
  DeleteFieldLevelEncryptionProfile - DELETE /2020-05-31/field-level-encryption-profile/{Id}, code 204; errors AccessDenied(403), FieldLevelEncryptionProfileInUse(409), InvalidIfMatchVersion(400), NoSuchFieldLevelEncryptionProfile(404), PreconditionFailed(412).
None of the four field-level-encryption routes models a malformed-identifier error or any form constraint on Id, so 'Id format is invalid' cannot be AWS's refusal there; GetAnycastIpList models BOTH classes and the recording selects InvalidArgument for the id the fixture sends.

Message anatomy for every cause: each sentence quoted above is FIXED text in full for its error class - no id, name, value, limit or member name from the request or from emulator state is interpolated into any of them, so the sentences are reproducible verbatim and no recorded id is part of the requirement.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture cloudfront-anycast-ip-list-error-paths and observe step task#2 - GET /2020-05-31/anycast-ip-list/{Id} with the fixture's malformed anycast-ip-list id. The emulator answers 404 EntityNotFound 'The specified Anycast IP list does not exist'; AWS answers 400 InvalidArgument 'Id format is invalid'. Compare status, Error.Code and Error.Message.
3. Positive control for cause 1: GET the same route with a WELL-FORMED id that names no list - that must keep answering 404 EntityNotFound (pinned by the resolved anycast/distribution-tenant id-format issues), so the fix must distinguish malformed from absent rather than swap the two sentences.
4. Cause 2: replay fixture cloudfront-field-level-encryption-errors, step task#2 - GET /2020-05-31/field-level-encryption/{Id}/config for an id that names no config. Status 404 and Error.Code already match; only Error.Message diverges ('Id format is invalid' instead of 'The specified field level encryption config does not exist.').
5. Cause 3: same fixture, step task#4 - GET /2020-05-31/field-level-encryption-profile/{Id}; expect 'The specified field level encryption profile does not exist.' Reproduced again by cloudfront-fle-profile-lifecycle#task#3.
6. Cause 4: same fixture, step task#5 - DELETE /2020-05-31/field-level-encryption/{Id} for an absent config; expect the config not-found sentence.
7. Cause 5: same fixture, step task#6 - DELETE /2020-05-31/field-level-encryption-profile/{Id} for an absent profile; expect the profile not-found sentence.
8. Confirm the modeled contract with smithy_query(query='operation', operation='GetAnycastIpList,GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,DeleteFieldLevelEncryptionConfig,DeleteFieldLevelEncryptionProfile', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json').
9. Re-replay all five steps (cloudfront-anycast-ip-list-error-paths#task#2 and cloudfront-field-level-encryption-errors#task#2,#task#4,#task#5,#task#6, plus cloudfront-fle-profile-lifecycle#task#3) to confirm the fix; all five causes must close before submitting.
