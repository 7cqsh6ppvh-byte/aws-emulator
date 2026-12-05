Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors cloudfront-field-level-encryption-lifecycle cloudfront-query-arg-profile-config-lifecycle cloudfront-fle-config-not-found-and-invalid-ifmatch-errors
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|CreateFieldLevelEncryptionConfig|2xx->2xx|$.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
Issue-Key: cloudfront|GetFieldLevelEncryptionConfig|2xx->2xx|$.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
Issue-Key: cloudfront|ListFieldLevelEncryptionConfigs|2xx->2xx|$.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[Id="CVBB9JKPE6KWE0"].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
Issue-Key: cloudfront|DeleteFieldLevelEncryptionProfile|2xx->4xx|status
Issue-Commit: 49755e83a15ebae08431fd41b003cc35b4bfa47f

# CloudFront field-level encryption answers the wrong forwarding flag and refuses a current-version profile delete

> _Note: this issue was identified against the code base at commit `49755e83a15ebae08431fd41b003cc35b4bfa47f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFieldLevelEncryptionConfig

## Description
FOUR net-new wire causes on CloudFront's field-level-encryption (FLE) resource family. All four clusters are reported by the replay with stub_path empty and owned_by empty, so no open issue carries their replay keys. They REOPEN two issues that are in the RESOLVED folder and therefore cover nothing: 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md and 20261203T052744Z-cloudfront-reopens-field-level-encryption-forwarding-flag-and.md (the latter was resolved by DECLINING all four causes; see the note at the end of this description, which a fixer should read BEFORE re-deriving it). The sibling OPEN issue 20261202T020006Z-cloudfront-reopens-deletepublickey-refuses-a-current-etag-delete.md carries the identical status fault for DeletePublicKey at teardown#8 of the same fixture and explicitly excludes the DeleteFieldLevelEncryptionProfile step filed here as cause 4, so it does not cover it. Causes 1-3 are one stored/serialized value observed on three distinct projections (create echo, single read, list summary); cause 4 is the If-Match/version bookkeeping of the sibling profile resource. FOUR causes must be closed before submitting.

Cause 1 of 4: CreateFieldLevelEncryptionConfig's 201 echo reports QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown as true where the recording reports false.
AWS: Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json) - CreateFieldLevelEncryptionConfig is http POST /2020-05-31/field-level-encryption, success code 201; input member FieldLevelEncryptionConfig is the @required @httpPayload, output member FieldLevelEncryption is the @httpPayload. Shape QueryArgProfileConfig member ForwardWhenQueryArgProfileIsUnknown is a @required boolean with NO @default and no service-supplied value, documented "Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown." It is therefore wholly caller-supplied: the value stored is the value submitted, and the 201 payload reports it verbatim at $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown. The recorded response for this step carries false.
Emulator: answers 201 (the status does not diverge) with that member serialized as 'true'.
Why: this member is the fail-open/fail-closed switch for a viewer request whose fle-profile query argument names an unknown profile. A client that reads back true where it asked for false believes requests are forwarded to the origin unencrypted in exactly the case it disabled, and a read-modify-write client re-submits a posture it never chose.
Fix: the CreateFieldLevelEncryptionConfig handler's state write and the FieldLevelEncryption XML serializer that projects the stored record onto the 201 payload - the boolean reported must be the boolean the request's QueryArgProfileConfig stated, with no defaulting or inversion anywhere on that path.
Traces: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4 (cluster also affects cloudfront-field-level-encryption-lifecycle#task#7 and cloudfront-query-arg-profile-config-lifecycle#task#4).

Cause 2 of 4: GetFieldLevelEncryptionConfig reads the same flag back as true.
AWS: Smithy - GetFieldLevelEncryptionConfig is GET /2020-05-31/field-level-encryption/{Id}/config, code 200, output member FieldLevelEncryptionConfig is the @httpPayload; ForwardWhenQueryArgProfileIsUnknown is @required so it is always serialized. A read of a config whose stored QueryArgProfileConfig states false reports false at $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown; the recording reports false.
Emulator: 200 with that member 'true'.
Why: the independent read cannot recover the submitted posture either, so a client that verifies its own write, or re-reads before an update, sees and then re-writes the wrong flag. Same stored value as cause 1, but a different serializer path, so it must be re-replayed on its own.
Fix: the FLE-config read projection over the stored record (shares the stored boolean with cause 1).
Traces: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#6 (cluster also affects cloudfront-field-level-encryption-lifecycle#task#8 and cloudfront-query-arg-profile-config-lifecycle#task#5).

Cause 3 of 4: ListFieldLevelEncryptionConfigs reports the same flag as true in the summary of that config.
AWS: Smithy - ListFieldLevelEncryptionConfigs is GET /2020-05-31/field-level-encryption, code 200, output member FieldLevelEncryptionList is the @httpPayload, and FieldLevelEncryptionSummary carries QueryArgProfileConfig. The summary of a config whose stored flag is false reports false at $.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[<that Id>].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown. The config Id in the recorded path is a per-run value and is not part of the requirement.
Emulator: 200 with the summary's flag 'true'.
Why: inventory and audit tooling that lists FLE configs to find fail-open ones is told every config is fail-open, so the sweep meant to catch the posture cannot see it.
Fix: the list projection of FieldLevelEncryptionSummary.QueryArgProfileConfig over the stored record.
Traces: cloudfront-field-level-encryption-lifecycle#task#9 (cluster also affects cloudfront-query-arg-profile-config-lifecycle#task#6).

Cause 4 of 4: DeleteFieldLevelEncryptionProfile answers 412 PreconditionFailed where the recording shows a 204, so the profile is never torn down.
AWS: Smithy - DeleteFieldLevelEncryptionProfile is DELETE /2020-05-31/field-level-encryption-profile/{Id}, success code 204 with output Unit and an empty body; Id is @required @httpLabel and IfMatch is bound to the If-Match header. Modeled errors: AccessDenied (403), FieldLevelEncryptionProfileInUse (409), InvalidIfMatchVersion (400), NoSuchFieldLevelEncryptionProfile (404), PreconditionFailed (412). 412 is reachable only when the If-Match supplied differs from the profile's current version; a delete carrying that profile's current version, for a profile nothing references, is answered 204 with an empty body - which is what the recording shows for this step.
Emulator: answers 412 with a PreconditionFailed ErrorResponse and the profile survives. The requirement here is the status and the error class, not message text: the recorded success has no body at all. Where a 412 IS correct (a genuinely stale version) PreconditionFailed's message is wholly fixed text, "The precondition in one or more of the request fields evaluated to false", with no request- or state-derived parts, and InvalidIfMatchVersion's is likewise fixed, "The If-Match version is missing or not valid"; neither may stand in for a 204.
Why: an FLE profile can never be deleted in a scripted lifecycle, the public keys it references stay undeletable with it (FieldLevelEncryptionProfileInUse), resources accumulate for the life of the emulator, and a client's retry logic misreads an unconditional refusal as a concurrent-modification conflict and loops.
Hypothesis: either the version token the emulator compares is not the one it issued for THAT profile (the prior resolution reports the replayed If-Match as the FLE CONFIGURATION's token rather than the profile's), or the profile's ETag is recomputed from mutable content instead of being a stored per-resource version. Whichever it is, the teardown step the corpus records as a 204 must be answered 204.
Fix: the FLE-profile state record's version field and the If-Match comparison in DeleteFieldLevelEncryptionProfile's handler, together with whatever mints and hands back the token a caller is expected to echo - a delete carrying the version the service last issued for that profile must yield 204 and remove it, keeping 412 for a genuine mismatch, 400 for a missing or unreadable If-Match, 404 for an id no profile holds and 409 while a configuration names it.
Traces: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#teardown#7.

Note on the prior DECLINE (read this first): the resolution of 20261203T052744Z declined all four causes on instrumented measurements - that the request the replay delivers to the create steps carries <ForwardWhenQueryArgProfileIsUnknown>true</...> while the recorded response states false, and that the If-Match delivered to teardown#7 is the FLE configuration's version token rather than the profile's. Those measurements are not something this pass can take, and nothing in the emulator changed since: the replay still reports all four clusters as diverging and unowned, which is what gates any fix. So this filing is the same four clusters re-reported, not a new observation of them. A fixer should start by re-taking those two measurements against the CURRENT checkout; if they hold, the resolution must say which component makes the emulator's answer differ from the recorded one (request deserialization of the payload boolean, the version token handed back to the caller, or the fixture binding), because the clusters cannot be closed while they still diverge. The concrete FLE ids, ETag strings, CallerReferences and profile ids in these fixtures are per-run values and are not requirements.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (branch issues/finder-wi-cb7c64cec7194b318fb2c3a9d4e54089-1796496254359): emulator_up=true (/__admin/health answered 200 and the data listener accepts), 205 fixtures replayed, 1442 steps total, 1386 passed, 56 mismatched, 42 diverged steps, 21 divergence clusters (all cloudfront), 14 not-implemented, score 96.1%. The four clusters below are reported with stub_path empty and owned_by empty.

Cause 1 - fixture cloudfront-field-level-encryption-duplicate-and-ifmatch-errors, step task#4, CreateFieldLevelEncryptionConfig, 201 -> 201, affected_count 3:
  detail: $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown: value_mismatch (expected 'false', got 'true')
  divergence_key: service=cloudfront|CreateFieldLevelEncryptionConfig|status=201->201|keys=$.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
  affected: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4, cloudfront-field-level-encryption-lifecycle#task#7, cloudfront-query-arg-profile-config-lifecycle#task#4

Cause 2 - fixture cloudfront-field-level-encryption-duplicate-and-ifmatch-errors, step task#6, GetFieldLevelEncryptionConfig, 200 -> 200, affected_count 3:
  detail: $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown: value_mismatch (expected 'false', got 'true')
  divergence_key: service=cloudfront|GetFieldLevelEncryptionConfig|status=200->200|keys=$.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
  affected: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#6, cloudfront-field-level-encryption-lifecycle#task#8, cloudfront-query-arg-profile-config-lifecycle#task#5

Cause 3 - fixture cloudfront-field-level-encryption-lifecycle, step task#9, ListFieldLevelEncryptionConfigs, 200 -> 200, affected_count 2:
  detail: $.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[Id="CVBB9JKPE6KWE0"].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown: value_mismatch (expected 'false', got 'true')  (the Id in that path is a per-run value)
  divergence_key: service=cloudfront|ListFieldLevelEncryptionConfigs|status=200->200|keys=$.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[Id="CVBB9JKPE6KWE0"].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
  affected: cloudfront-field-level-encryption-lifecycle#task#9, cloudfront-query-arg-profile-config-lifecycle#task#6

Cause 4 - fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors, step teardown#7, DeleteFieldLevelEncryptionProfile, affected_count 1:
  detail: status: expected 204, got 412
  divergence_key: service=cloudfront|DeleteFieldLevelEncryptionProfile|status=204->412|keys=status
  expected_status 204 (empty body), actual_status 412

Model evidence (smithy_query on services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown - @required boolean, no @default, doc "Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown."
  CreateFieldLevelEncryptionConfig - POST /2020-05-31/field-level-encryption, code 201; input FieldLevelEncryptionConfig @httpPayload @required; output FieldLevelEncryption @httpPayload.
  GetFieldLevelEncryptionConfig - GET /2020-05-31/field-level-encryption/{Id}/config, code 200; output FieldLevelEncryptionConfig @httpPayload.
  ListFieldLevelEncryptionConfigs - GET /2020-05-31/field-level-encryption, code 200; output FieldLevelEncryptionList @httpPayload.
  DeleteFieldLevelEncryptionProfile - DELETE /2020-05-31/field-level-encryption-profile/{Id}, code 204, output Unit; errors AccessDenied(403), FieldLevelEncryptionProfileInUse(409), InvalidIfMatchVersion(400), NoSuchFieldLevelEncryptionProfile(404), PreconditionFailed(412).

Prior art: 20261109T120741Z-cloudfront-field-level-encryption-configs-lose-contenttypeprofileconfig-and.md, 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md and 20261203T052744Z-cloudfront-reopens-field-level-encryption-forwarding-flag-and.md are all in the RESOLVED folder (the last one resolved by declining), yet all four steps still diverge, so these are regressions or incomplete resolutions rather than duplicate filings. The open 20261202T020006Z-cloudfront-reopens-deletepublickey-refuses-a-current-etag-delete.md owns only the DeletePublicKey step (teardown#8) of the same fixture.

## Steps to Reproduce
1. git clone the project repo and boot the emulator built from that checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus) and look for the four clusters keyed service=cloudfront|CreateFieldLevelEncryptionConfig|...|ForwardWhenQueryArgProfileIsUnknown, service=cloudfront|GetFieldLevelEncryptionConfig|...|ForwardWhenQueryArgProfileIsUnknown, service=cloudfront|ListFieldLevelEncryptionConfigs|...|ForwardWhenQueryArgProfileIsUnknown and service=cloudfront|DeleteFieldLevelEncryptionProfile|status=204->412|keys=status.
3. Cause 1: replay fixture cloudfront-field-level-encryption-duplicate-and-ifmatch-errors to task#6 (the create is task#4): POST /2020-05-31/field-level-encryption with a FieldLevelEncryptionConfig whose QueryArgProfileConfig states ForwardWhenQueryArgProfileIsUnknown and one QueryArgProfile naming an existing profile id. The 201 payload must report the submitted boolean at $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown; the recorded value for this step is false.
4. Cause 2: same fixture, step task#6 - GET /2020-05-31/field-level-encryption/{Id}/config for that config; the flag must read back the same value the create stored (recorded: false).
5. Cause 3: fixture cloudfront-field-level-encryption-lifecycle, step task#9 - GET /2020-05-31/field-level-encryption; the summary for that Id must report the same value (recorded: false).
6. Cause 4: fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors to teardown#7 - DELETE /2020-05-31/field-level-encryption-profile/{Id} with the If-Match the fixture sends. Expected HTTP 204 with an empty body and a following read answering 404 NoSuchFieldLevelEncryptionProfile; observed HTTP 412 PreconditionFailed with the profile still present.
7. Before changing anything, re-take the two measurements the previous resolution declined on: instrument the seam that sees the raw request body for the create steps and print the submitted ForwardWhenQueryArgProfileIsUnknown, and instrument the version mint plus the If-Match the replay delivers to teardown#7 to see which resource's token it is. Report both in the resolution.
8. Confirm the modeled contract with smithy_query(query='operation', operation='CreateFieldLevelEncryptionConfig,GetFieldLevelEncryptionConfig,ListFieldLevelEncryptionConfigs,DeleteFieldLevelEncryptionProfile', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='QueryArgProfileConfig,FieldLevelEncryptionSummary').
9. Negative controls for cause 4: a genuinely stale version must still answer 412 PreconditionFailed ("The precondition in one or more of the request fields evaluated to false"), a missing or malformed If-Match 400 InvalidIfMatchVersion ("The If-Match version is missing or not valid"), an unknown id 404 NoSuchFieldLevelEncryptionProfile, and a profile a configuration references 409 FieldLevelEncryptionProfileInUse.
10. Re-replay all four representatives - cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4 and #task#6, cloudfront-field-level-encryption-lifecycle#task#9, cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#teardown#7 - plus the other affected steps listed in the evidence; all four clusters must be gone from the replay before submitting.
