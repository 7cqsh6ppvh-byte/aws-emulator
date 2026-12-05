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
Issue-Commit: c8d8a2c644c78aaf475a145037951b89bf0d95b6

# CloudFront REOPENS: field-level-encryption forwarding flag and profile delete regress

> _Note: this issue was identified against the code base at commit `c8d8a2c644c78aaf475a145037951b89bf0d95b6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFieldLevelEncryptionConfig

## Description
FOUR net-new wire causes on CloudFront's field-level-encryption (FLE) resources, all four of which REOPEN the RESOLVED issue 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md ("CloudFront field-level encryption config loses its declared forwarding flag and profile deletes are refused 412"). That issue is in the resolved folder and therefore covers nothing: the replay reports all four clusters with owned_by empty and stub_path empty, and the faults it described are still present. The open behavioral issue 20261202T122816Z-cloudfront-createfieldlevelencryptionconfig-echoes-queryargprofileconfig-forwardwhenqueryargprofileisunknown-as-true-when-the.md records the same flag inversion from the BEHAVIORAL corpus and carries only a behavioral check id, so it carries none of these wire replay keys; the open 20261202T020006Z-cloudfront-reopens-deletepublickey-refuses-a-current-etag-delete.md carries the identical 412 fault for DeletePublicKey (teardown#8 of the same fixture) and explicitly excludes the DeleteFieldLevelEncryptionProfile step filed here as cause 4. Causes 1-3 are one stored-state defect observed on three projections (create echo, read, list); cause 4 is the If-Match/version bookkeeping of the same resource family. FOUR causes must be closed before submitting.

Cause 1 of 4: CreateFieldLevelEncryptionConfig does not persist the caller's QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown=false; the 201 echo reports true.
AWS: Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json) - CreateFieldLevelEncryptionConfig is http POST /2020-05-31/field-level-encryption, success code 201; input FieldLevelEncryptionConfig is the @httpPayload (@required), output FieldLevelEncryption is the @httpPayload. Shape QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown is a @required boolean documented "Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown." It is wholly caller-supplied with no service-side default, so AWS stores the submitted boolean and returns it verbatim at $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown. The recordings submit false and AWS answers 201 with false.
Emulator: answers 201 with that member serialized as 'true' for a request that declared false (status and the rest of the payload do not diverge).
Why: the flag is the fail-open/fail-closed switch for viewer requests carrying an unknown fle-profile query argument. Flipping a declared false to true forwards requests to the origin unencrypted in exactly the case the caller disabled, and a read-modify-write client re-submits the posture it never chose with no way to observe the value it asked for.
Fix: the CreateFieldLevelEncryptionConfig handler's state write - store the submitted boolean instead of a hardcoded/defaulted true - and the FieldLevelEncryption XML serializer that projects it onto the 201 payload.
Traces: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4 (also cloudfront-field-level-encryption-lifecycle#task#7, cloudfront-query-arg-profile-config-lifecycle#task#4).

Cause 2 of 4: GetFieldLevelEncryptionConfig reads the same flag back as true.
AWS: Smithy - GetFieldLevelEncryptionConfig is GET /2020-05-31/field-level-encryption/{Id}/config, code 200, output FieldLevelEncryptionConfig as @httpPayload. A read of a config created with ForwardWhenQueryArgProfileIsUnknown=false returns false at $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown; the member is @required so it is always serialized.
Emulator: 200 with that member 'true'.
Why: the independent read cannot recover the submitted posture either, so a client that verifies its own write (or re-reads before updating) sees and then re-writes the wrong flag. This is the same stored record as cause 1, but it must be re-replayed separately: the read projection is a different serializer path.
Fix: the FLE config read projection over the stored record (same stored boolean as cause 1).
Traces: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#6 (also cloudfront-field-level-encryption-lifecycle#task#8, cloudfront-query-arg-profile-config-lifecycle#task#5).

Cause 3 of 4: ListFieldLevelEncryptionConfigs reports the same flag as true in each summary.
AWS: Smithy - ListFieldLevelEncryptionConfigs is GET /2020-05-31/field-level-encryption, code 200, output FieldLevelEncryptionList as @httpPayload; FieldLevelEncryptionSummary carries QueryArgProfileConfig, so the summary of a config created with false reports false at $.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[<that Id>].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown.
Emulator: 200 with the summary's flag 'true'.
Why: inventory/audit tooling that lists FLE configs to find fail-open ones reports every config as fail-open, so the divergence is invisible to exactly the sweep meant to catch it.
Fix: the list projection of FieldLevelEncryptionSummary.QueryArgProfileConfig over the stored record.
Traces: cloudfront-field-level-encryption-lifecycle#task#9 (also cloudfront-query-arg-profile-config-lifecycle#task#6).

Cause 4 of 4: DeleteFieldLevelEncryptionProfile answers 412 PreconditionFailed for a delete whose If-Match is the profile's current ETag, so the profile can never be torn down.
AWS: Smithy - DeleteFieldLevelEncryptionProfile is DELETE /2020-05-31/field-level-encryption-profile/{Id}, success code 204 with an empty body (output Unit); Id is @required @httpLabel and IfMatch is bound to the If-Match header; modeled errors are AccessDenied (403), FieldLevelEncryptionProfileInUse (409), InvalidIfMatchVersion (400), NoSuchFieldLevelEncryptionProfile (404) and PreconditionFailed (412). PreconditionFailed is reachable ONLY when the supplied If-Match differs from the resource's current version, so when the caller supplies the ETag the service itself issued for that profile and nothing references it, AWS deletes it and answers 204. The recording shows 204 for this step.
Emulator: answers 412 and the profile survives. The requirement here is the status and error class, not message text; where a 412 IS correct (a genuinely stale If-Match) PreconditionFailed's sentence "The precondition in one or more of the request fields evaluated to false" is fixed text with no request- or state-derived parts, and InvalidIfMatchVersion's "The If-Match version is missing or not valid" likewise - neither may stand in for a successful 204.
Hypothesis: the emulator does not keep a stored per-resource version for FLE profiles and recomputes the ETag from mutable response content (or compares against another resource's version), so the value a client has just read is already stale when sent back.
Why: FLE profiles accumulate forever, every create/use/delete lifecycle fails at teardown, the public keys the profile references become undeletable too (PublicKeyInUse), and a client's retry logic misreads an unconditional refusal as a concurrent-modification conflict and loops.
Fix: the FLE-profile state record's version field and the If-Match comparison in DeleteFieldLevelEncryptionProfile's handler - the ETag must be a stored version that changes only on a write to that profile, and an If-Match equal to it must produce 204 with an empty body, keeping 412/400/404/409 for a genuine mismatch, a missing/malformed If-Match, an absent id and a referenced profile.
Traces: cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#teardown#7.

The concrete FLE ids, ETag strings, CallerReferences and profile ids in the fixtures are per-run values and are not requirements: the requirements are that the submitted boolean is the boolean stored and returned by all three projections, and that a delete carrying the current version succeeds with 204.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health 200, data listener accepts), 205 fixtures replayed, 1442 steps, 1369 passed, 73 mismatched, 59 diverged steps, 31 divergence clusters (all cloudfront), score 94.9%. The four clusters below are reported with stub_path empty and owned_by empty (unowned, not blocked by any stub).

Cause 1 - fixture cloudfront-field-level-encryption-duplicate-and-ifmatch-errors, step task#4, CreateFieldLevelEncryptionConfig (201 -> 201; 3 affected steps):
  detail: $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown: value_mismatch (expected 'false', got 'true')
  divergence_key: service=cloudfront|CreateFieldLevelEncryptionConfig|status=201->201|keys=$.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
  affected: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4, cloudfront-field-level-encryption-lifecycle#task#7, cloudfront-query-arg-profile-config-lifecycle#task#4

Cause 2 - fixture cloudfront-field-level-encryption-duplicate-and-ifmatch-errors, step task#6, GetFieldLevelEncryptionConfig (200 -> 200; 3 affected steps):
  detail: $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown: value_mismatch (expected 'false', got 'true')
  divergence_key: service=cloudfront|GetFieldLevelEncryptionConfig|status=200->200|keys=$.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
  affected: cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#6, cloudfront-field-level-encryption-lifecycle#task#8, cloudfront-query-arg-profile-config-lifecycle#task#5

Cause 3 - fixture cloudfront-field-level-encryption-lifecycle, step task#9, ListFieldLevelEncryptionConfigs (200 -> 200; 2 affected steps):
  detail: $.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[Id="..."].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown: value_mismatch (expected 'false', got 'true')
  divergence_key: service=cloudfront|ListFieldLevelEncryptionConfigs|status=200->200|keys=$.FieldLevelEncryptionList.Items.FieldLevelEncryptionSummary[...].QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown
  affected: cloudfront-field-level-encryption-lifecycle#task#9, cloudfront-query-arg-profile-config-lifecycle#task#6  (the recorded Id in the path is a per-run value)

Cause 4 - fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors, step teardown#7, DeleteFieldLevelEncryptionProfile (1 affected step):
  detail: status: expected 204, got 412
  divergence_key: service=cloudfront|DeleteFieldLevelEncryptionProfile|status=204->412|keys=status
  The If-Match sent is the ETag the emulator itself issued for that profile earlier in the same fixture, so no modeled precondition is violated.

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown - @required boolean, doc "Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown."; no default.
  CreateFieldLevelEncryptionConfig - POST /2020-05-31/field-level-encryption, code 201; GetFieldLevelEncryptionConfig - GET /2020-05-31/field-level-encryption/{Id}/config, code 200; ListFieldLevelEncryptionConfigs - GET /2020-05-31/field-level-encryption, code 200; FieldLevelEncryptionSummary carries QueryArgProfileConfig.
  DeleteFieldLevelEncryptionProfile - DELETE /2020-05-31/field-level-encryption-profile/{Id}, code 204, output Unit; errors AccessDenied(403), FieldLevelEncryptionProfileInUse(409), InvalidIfMatchVersion(400), NoSuchFieldLevelEncryptionProfile(404), PreconditionFailed(412).

Prior art: 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md is marked FIXED yet all four of these steps still diverge, so this is a regression or an incomplete fix, not a duplicate filing.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture cloudfront-field-level-encryption-duplicate-and-ifmatch-errors to step task#4 - POST /2020-05-31/field-level-encryption with a FieldLevelEncryptionConfig whose QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown is false and one QueryArgProfile naming an existing profile id. The 201 body must carry that member as false.
3. Cause 2: same fixture, step task#6 - GET /2020-05-31/field-level-encryption/{Id}/config for that config; the flag must read back false.
4. Cause 3: fixture cloudfront-field-level-encryption-lifecycle, step task#9 - GET /2020-05-31/field-level-encryption; the summary for that Id must report the flag false.
5. Cause 4: fixture cloudfront-fle-config-not-found-and-invalid-ifmatch-errors to teardown#7 - DELETE /2020-05-31/field-level-encryption-profile/{Id} with If-Match set to exactly the ETag the service issued for that profile. Expected 204 with an empty body and a following read answering 404 NoSuchFieldLevelEncryptionProfile; observed 412 PreconditionFailed with the profile still present.
6. Confirm the modeled contract with smithy_query(query='operation', operation='CreateFieldLevelEncryptionConfig,GetFieldLevelEncryptionConfig,ListFieldLevelEncryptionConfigs,DeleteFieldLevelEncryptionProfile', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='QueryArgProfileConfig,FieldLevelEncryptionSummary').
7. Negative controls for cause 4: a stale/wrong If-Match must still answer 412 PreconditionFailed, a missing or malformed If-Match 400 InvalidIfMatchVersion, an unknown id 404 NoSuchFieldLevelEncryptionProfile, and a profile referenced by an FLE config 409 FieldLevelEncryptionProfileInUse.
8. Re-replay all four representative steps (cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4 and #task#6, cloudfront-field-level-encryption-lifecycle#task#9, cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#teardown#7) plus the other affected steps listed above; all four causes must close before submitting.

## Resolution

All four causes are DECLINED, on measurements taken from the replayed fixtures themselves
rather than from the report's account of them. Nothing in the emulator changed; the rules the
causes ask for are the ones it already implements, and the dimension of them no suite covered
is now pinned by
`tests/all/field_level_encryption_forwarding_flag_every_projection.rs`.

- Causes 1-3 ask for a value no modelled rule produces. The REQUEST the replay delivers to
  `cloudfront-field-level-encryption-duplicate-and-ifmatch-errors#task#4` — read off the wire by
  instrumenting the one seam that sees the raw body, `Service::override_operation` — carries
  `<ForwardWhenQueryArgProfileIsUnknown>true</ForwardWhenQueryArgProfileIsUnknown>` beside one
  query-argument mapping, and states no `ContentTypeProfileConfig` at all. The create of each of
  the other three fixtures carries the same. So the report's premise ("the recordings submit
  false") is not what the corpus holds: the emulator answers the boolean the request submitted,
  and the recorded answer is its NEGATION. A probe that refused every create submitting `false`
  never fired, so no recorded create here submits `false` either: the only rules that reproduce
  the recorded answers are "always report false" and "report the negation", and
  `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` is a `@required` boolean with no
  `@default` and no service-side value, so neither is a rule the model admits. Both also
  contradict the behavioural corpus, which requires `true` to read back `true`
  (`cloudfront.op-contract-get-field-level-encryption-config`, cause 8 of the open
  20261029T175823Z-cloudfront-10-more-divergences-the-edge-data-plane.md) and `false` to read
  back `false` (`cloudfront.op-contract-create-field-level-encryption-config`).
- Cause 4 is DECLINED as a per-run version token the replay binds to another resource.
  Instrumenting the version mint (`#[track_caller]` on the store's `next_etag`) shows that the
  whole of `cloudfront-fle-config-not-found-and-invalid-ifmatch-errors` mints exactly THREE
  tokens — the public key's, the profile's and the configuration's — and that the `If-Match` the
  replay delivers to `teardown#7` is the CONFIGURATION's token; the profile's own token is never
  sent. No read and no refused call re-mints a token, so the profile's version is the stored one
  the rule asks for. Admitting that delete would mean admitting a version token issued to a
  different resource, which makes the modelled `PreconditionFailed` unreachable and contradicts
  the recorded 412s of `cfetag-field-level-encryption-profile-etag-chain#task#5` and
  `cfetag-public-key-etag-chain#task#6`. The rule itself is pinned by
  `tests/all/field_level_encryption_profile_delete.rs` (whose rows already answer 412 for "a
  version token that is the configuration's", 204 for the profile's own, 400 for an absent or
  unreadable one, 404 for an id no profile holds and 409 while a configuration names it) and by
  `tests/all/if_match_is_the_entitys_own_version.rs`.
- Still diverging on these fixtures and NOT this issue's keys:
  `GetFieldLevelEncryptionConfig`'s unreadable-identifier sentence at
  `cloudfront-fle-config-not-found-and-invalid-ifmatch-errors#task#4`, and `DeletePublicKey` at
  `teardown#8`, which carries the same mis-bound token as `teardown#7` and is owned by the open
  20261202T020006Z-cloudfront-reopens-deletepublickey-refuses-a-current-etag-delete.md. Neither
  is affected by this change.
