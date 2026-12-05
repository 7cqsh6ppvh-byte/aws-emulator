Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.op-contract-get-field-level-encryption-config cloudfront.get-field-level-encryption-profile-type-confusion-rejected
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.op-contract-get-field-level-encryption-config|run#26|AssertionError|assert fwd_qa is True, f"expected ForwardWhenQueryArgProfileIsUnknown True, got {fwd_qa!r}"
Issue-Key: cloudfront.get-field-level-encryption-profile-type-confusion-rejected|run#12|AssertionError|assert message == "Id format is invalid", (
Issue-Commit: 38e1e0ad42bcd84c43ff32f82d137b0184676744

# cloudfront: 2 net-new causes — GetFieldLevelEncryptionConfig reports the stored QueryArgProfile forwarding flag as false, and a wrong-type Id on GetFieldLevelEncryptionProfile carries the not-found sentence instead of "Id format is invalid"

> _Note: this issue was identified against the code base at commit `38e1e0ad42bcd84c43ff32f82d137b0184676744`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFieldLevelEncryptionConfig

## Description
TWO net-new behavioral causes on CloudFront's field-level-encryption (FLE) resources. Both must be closed before submitting. They are the only two failing behavioral checks in the whole suite that are neither ALREADY FILED nor OWNED by an open issue.

Cause 1 of 2: GetFieldLevelEncryptionConfig reads back QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown as false for a config whose QueryArgProfiles list is non-empty; AWS's stored projection reports true.
AWS: Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json) — GetFieldLevelEncryptionConfig is http GET /2020-05-31/field-level-encryption/{Id}/config, success code 200, Id @required @httpLabel, output member FieldLevelEncryptionConfig the @httpPayload and ETag the ETag header; modeled errors AccessDenied (403) and NoSuchFieldLevelEncryptionConfig (404). Shape QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown is a @required boolean ("Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown."). The model states no normalisation rule, so this is recorded behavior only: the recording this check replays creates the config with ForwardWhenQueryArgProfileIsUnknown=false and ONE QueryArgProfile naming a real profile, and the independent read of the stored config answers 200 with that member true — i.e. CloudFront's persisted config carries the flag set whenever QueryArgProfiles is non-empty, whatever the create sent. The same recording shows ContentTypeProfileConfig.ForwardWhenContentTypeIsUnknown read back as submitted (true), so the normalisation is specific to the QueryArgProfile flag, and the create operation's own 201 echo of the submitted false is NOT what this cause is about (the sibling check cloudfront.op-contract-create-field-level-encryption-config, which asserts the 201 echo is false, currently PASSES and must keep passing).
Emulator: the GET answers 200 with $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown = false (the check's `assert fwd_qa is True` fails with "expected ForwardWhenQueryArgProfileIsUnknown True, got False"). CallerReference, Comment, the QueryArgProfiles item and the ETag all agree, so only this boolean diverges on the read path.
Why: this flag is the fail-open/fail-closed switch for a viewer request carrying an unrecognised fle-profile query argument. A client that reads the config to audit its FLE posture, or that does a read-modify-write of one profile mapping, sees and then re-writes a posture the service does not actually hold — so the effective edge behaviour and the behaviour the client believes it configured disagree, in a security-relevant direction, with no API call able to reveal it.
Fix: the GetFieldLevelEncryptionConfig read projection over the stored FLE-config record (and the stored record itself, if the flag is persisted verbatim rather than normalised on write) — the create echo path must be left answering the submitted value.
CONFLICT A FIXER MUST RECONCILE, NOT GUESS: the open wire issue 20261203T052744Z-cloudfront-reopens-field-level-encryption-forwarding-flag-and.md asserts the OPPOSITE for this same member on this same operation (its cause 2 expects the read to answer false for a submitted false, from the wire corpus). That issue carries only wire replay keys and does not carry this behavioral check id, so it does not cover this check. Whichever projection is changed, re-replay BOTH this check and that issue's steps; if they cannot both hold, say so in the fix rather than silently flipping one corpus to satisfy the other.
Traces: cloudfront.op-contract-get-field-level-encryption-config (assertion at check_cloudfront_op_contract_get_field_level_encryption_config.py line 118).

Cause 2 of 2: GetFieldLevelEncryptionProfile given an Id that belongs to a different, existing resource type (a real PublicKey Id) answers the right code with the wrong message — the generic not-found sentence instead of the format refusal.
AWS: Smithy — GetFieldLevelEncryptionProfile is GET /2020-05-31/field-level-encryption-profile/{Id}, code 200, Id @required @httpLabel; modeled errors AccessDenied (403) and NoSuchFieldLevelEncryptionProfile (404, shape doc "The specified profile for field-level encryption doesn't exist."). The model does not fix the Message text, so the message is recorded behavior only: the recording shows that when the supplied Id carries another resource type's id shape (here a PublicKey id, which the same recording confirms resolves correctly through GetPublicKey), CloudFront refuses it on FORMAT, answering 404 NoSuchFieldLevelEncryptionProfile with Message exactly "Id format is invalid". That sentence is wholly fixed text — it interpolates nothing from the request or from state (notably not the offending id). The not-found sentence "The specified field level encryption profile does not exist." is the message for a well-formed id that simply is not present (the same suite asserts the config analogue of that sentence for a deleted id), so the two cases are distinguished by message, not by code.
Emulator: answers 404 NoSuchFieldLevelEncryptionProfile — the code and the cross-type isolation are correct — with Message 'The specified field level encryption profile does not exist.' The divergence is the message only.
Why: both refusals share one code, so the message is the only signal distinguishing "you passed something that cannot be a profile id" from "that profile is gone". A client (or an assertion in a test suite, or an operator reading a log) that branches on the message mis-diagnoses a type-confused/malformed identifier as a deleted resource and retries or re-creates instead of fixing the identifier it passed.
Fix: the GetFieldLevelEncryptionProfile handler's id validation — classify an Id whose format is not a valid FLE-profile id before the state lookup and emit the fixed "Id format is invalid" message under the NoSuchFieldLevelEncryptionProfile 404, keeping the existing not-found sentence for a well-formed-but-absent id.
Traces: cloudfront.get-field-level-encryption-profile-type-confusion-rejected (assertion at check_cloudfront_get_field_level_encryption_profile_type_confusion_rejected.py line 51).

The generated public-key ids, profile ids, FLE config ids, CallerReferences and ETag strings in these checks are per-run values and are not requirements. The requirements are: the stored FLE config's QueryArgProfile forwarding flag as the read projection reports it, and the status, code and fixed message text of the format refusal.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 672/709 passed (94.8%); 34 mismatched, 3 errored, 0 skipped. Of the 37 failing checks, 35 are marked OWNED by an open issue (or already filed) and are skipped; the two below are the only unowned failures, both under the `### cloudfront` heading.

Cause 1 — [mismatch] cloudfront.op-contract-get-field-level-encryption-config
  File "check_cloudfront_op_contract_get_field_level_encryption_config.py", line 118, in run
    assert fwd_qa is True, f"expected ForwardWhenQueryArgProfileIsUnknown True, got {fwd_qa!r}"
  AssertionError: expected ForwardWhenQueryArgProfileIsUnknown True, got False
The check provisions a public key (CreatePublicKey with an RSA SubjectPublicKeyInfo PEM) and an FLE profile referencing it, then CreateFieldLevelEncryptionConfig with QueryArgProfileConfig = {ForwardWhenQueryArgProfileIsUnknown: false, QueryArgProfiles: {Quantity: 1, Items: [{QueryArg: "sim2real-profile", ProfileId: <profile id>}]}} and ContentTypeProfileConfig = {ForwardWhenContentTypeIsUnknown: true, ContentTypeProfiles: {Quantity: 0}}. The GetFieldLevelEncryptionConfig assertions on CallerReference, Comment and the QueryArgProfiles item all pass before line 118, so the payload is otherwise correct.
  Expected (recorded AWS): 200, $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown == true.
  Actual (emulator): 200 with that member false.
The check's own in-code note states the rule: "CloudFront stores True whenever QueryArgProfiles is non-empty, whatever value the create sent." The trailing assertions of the same check (ETag non-empty; after DeleteFieldLevelEncryptionConfig the read answers NoSuchFieldLevelEncryptionConfig with message "The specified field level encryption config does not exist.") are unreached and must also hold once the flag is corrected.

Cause 2 — [mismatch] cloudfront.get-field-level-encryption-profile-type-confusion-rejected
  File "check_cloudfront_get_field_level_encryption_profile_type_confusion_rejected.py", line 51, in run
    assert message == "Id format is invalid"
  AssertionError: expected AWS's exact message, got 'The specified field level encryption profile does not exist.'
The check creates a PublicKey, confirms GetPublicKey(Id=<pubkey id>) echoes that Id (positive control passes), then calls GetFieldLevelEncryptionProfile(Id=<that same pubkey id>). The code assertion (NoSuchFieldLevelEncryptionProfile) passes; only the Message assertion fails.
  Expected (recorded AWS): 404 NoSuchFieldLevelEncryptionProfile, Message "Id format is invalid" (fixed text, no interpolation).
  Actual (emulator): 404 NoSuchFieldLevelEncryptionProfile, Message "The specified field level encryption profile does not exist."

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json), via smithy_query:
  GetFieldLevelEncryptionConfig — GET /2020-05-31/field-level-encryption/{Id}/config, code 200; output FieldLevelEncryptionConfig @httpPayload + ETag header; errors AccessDenied(403), NoSuchFieldLevelEncryptionConfig(404).
  GetFieldLevelEncryptionProfile — GET /2020-05-31/field-level-encryption-profile/{Id}, code 200; errors AccessDenied(403), NoSuchFieldLevelEncryptionProfile(404).
  CreateFieldLevelEncryptionConfig — POST /2020-05-31/field-level-encryption, code 201.
  QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown — @required boolean, no default, no modeled normalisation.

Bootstrap gate: get_bootstrap_status() reports an empty `pending` list, so no service is awaiting bootstrap; CloudFront is clearly serving (453/471 cloudfront checks pass, and both failing checks reached real create/read responses). Note the status tool reports crate-style tokens (e.g. "service-com-amazonaws-cloudfront-cloudfront2020-05-31") rather than the suite's "cloudfront" heading, so no exact-equality join was possible; the issue is filed because nothing is pending and the service demonstrably answers.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout; run the behavioral suite (simparity-behavioral-aws-v1).
2. Cause 1: replay cloudfront.op-contract-get-field-level-encryption-config. Manually — CreatePublicKey with an RSA SubjectPublicKeyInfo PEM; CreateFieldLevelEncryptionProfile referencing that key id with one FieldPattern; CreateFieldLevelEncryptionConfig with QueryArgProfileConfig {ForwardWhenQueryArgProfileIsUnknown: false, QueryArgProfiles: Quantity 1, Items [{QueryArg: "sim2real-profile", ProfileId: <profile id>}]} and ContentTypeProfileConfig {ForwardWhenContentTypeIsUnknown: true, ContentTypeProfiles: Quantity 0}.
3. GET /2020-05-31/field-level-encryption/{Id}/config for the created config. Expected 200 with QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown = true (stored/normalised because QueryArgProfiles is non-empty), ForwardWhenContentTypeIsUnknown = true, the submitted CallerReference/Comment/QueryArgProfiles item echoed, and a non-empty ETag; observed the forwarding flag false.
4. Regression control for cause 1: the sibling check cloudfront.op-contract-create-field-level-encryption-config asserts the CREATE 201 echo of that member is false and currently passes — re-replay it after the fix, and re-replay the wire steps named in open issue 20261203T052744Z-cloudfront-reopens-field-level-encryption-forwarding-flag-and.md (its cause 2 expects the read to answer false), reconciling the two corpora explicitly rather than flipping one.
5. Then DeleteFieldLevelEncryptionConfig with the current ETag and GET the same Id again: expected 404 NoSuchFieldLevelEncryptionConfig with message "The specified field level encryption config does not exist." (currently unreached by the check).
6. Cause 2: replay cloudfront.get-field-level-encryption-profile-type-confusion-rejected. Manually — CreatePublicKey, confirm GetPublicKey(Id=<pubkey id>) returns it, then call GetFieldLevelEncryptionProfile(Id=<that pubkey id>). Expected 404 NoSuchFieldLevelEncryptionProfile with Message exactly "Id format is invalid"; observed the same 404 with Message "The specified field level encryption profile does not exist."
7. Negative controls for cause 2: a well-formed FLE-profile Id that was created and then deleted must still answer 404 NoSuchFieldLevelEncryptionProfile with "The specified field level encryption profile does not exist.", and the cross-type isolation must be preserved (a PublicKey id must never resolve as a profile).
8. Confirm the modeled contract with smithy_query(query='operation', operation='GetFieldLevelEncryptionConfig,GetFieldLevelEncryptionProfile,CreateFieldLevelEncryptionConfig', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='QueryArgProfileConfig,NoSuchFieldLevelEncryptionProfile', same model_path).
9. Both checks in trace_ids must pass before submitting.

## Resolution

Cause 1 FIXED, cause 2 ALREADY FIXED on the mainline this branch forked from. Both replayed
units pass.

- Cause 1: a field-level encryption configuration is now HELD forwarding what its query
  argument-profile section cannot resolve — the record carries
  `QueryArgProfileConfig$ForwardWhenQueryArgProfileIsUnknown` set whenever that section's
  `QueryArgProfiles` maps at least one query argument to a profile, whatever the request
  submitted — while the call that SUBMITTED the document (the create, the update) answers with
  the document as submitted. The normalisation lives in the one place a configuration record is
  written (`state::stored_field_level_encryption_config`, applied by the create's write and by
  `apply_field_level_encryption_config`), so the resource read, the configuration-document read,
  the listing's summary and the edge all read the one record. A section that maps NOTHING keeps
  the boolean it submitted, which is what leaves a configuration able to hold back a request
  naming a profile at all.
- The two corpora RECONCILE under that split, rather than one being flipped to satisfy the
  other: the behavioural create check asserts the 201 echo of a submitted `false` over one
  mapping and still passes, because the echo is the submitted document; the behavioural read
  check asserts `true` for the same input and now passes, because the read answers the record.
  The wire keys of
  `20261203T052744Z-cloudfront-reopens-field-level-encryption-forwarding-flag-and.md` (resolved
  as declined) are untouched by this change: the creates of those fixtures submit `true` over a
  non-empty mapping, which this rule holds as `true` on every projection exactly as before.
- Which configuration a request DESCRIBES is now the RECORD it would leave behind, so a repeat
  of a create under a taken caller reference is the same request again wherever the record holds
  both settings of the flag identically, and the different configuration it was before wherever
  the record keeps them apart (`tests/all/field_level_encryption_replayed_create_submitted_flag.rs`
  tables both halves).
- Cause 2 needed no change: an operation addressed by a profile `Id` already reports the
  identifier it cannot READ, "Id format is invalid", for a value this account really holds
  another kind's record under, and the absent-profile sentence for every other unresolvable
  well-formed id — pinned over four live resource kinds and all four profile routes by
  `tests/all/field_level_encryption_profile_id_of_another_live_resource.rs`.
- The rule is tabled end to end by the new
  `tests/all/field_level_encryption_held_query_arg_forwarding.rs`, and the suites that stated the
  old reading now state the split between the submitting call's answer and the record.
