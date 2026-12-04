Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.op-contract-create-field-level-encryption-config
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.op-contract-create-field-level-encryption-config|run#12|AssertionError|assert returned["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False
Issue-Commit: 1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d

# CreateFieldLevelEncryptionConfig echoes QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown as true when the request declared false

> _Note: this issue was identified against the code base at commit `1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFieldLevelEncryptionConfig

## Description
One net-new behavioral cause on CloudFront's field-level-encryption (FLE) configuration write path.

Cause 1 of 1: CreateFieldLevelEncryptionConfig does not round-trip the caller-supplied QueryArgProfileConfig forwarding flag — a config created with ForwardWhenQueryArgProfileIsUnknown=false comes back with the flag set.

AWS: Smithy (com.amazonaws.cloudfront#Cloudfront2020_05_31): CreateFieldLevelEncryptionConfig is http POST /2020-05-31/field-level-encryption with success code 201; its input member FieldLevelEncryptionConfig is the @httpPayload and its output member FieldLevelEncryption is the @httpPayload. QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown is a @required boolean documented "Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown." It is wholly caller-supplied and has no service-side default, so AWS persists the submitted boolean and returns it verbatim at $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown in the 201 body. Submitting false must read back false.

Emulator: the 201 create response reports that member as something other than the submitted false (the check's `is False` identity assertion on the returned value fails, while the member is present, so the emulator is returning true — or a non-boolean truthy rendering of it — for a request that declared false). The member path asserted is resp["FieldLevelEncryption"]["FieldLevelEncryptionConfig"]["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"].

Why: this flag decides whether a viewer request carrying an unrecognised fle-profile query argument is forwarded to the origin anyway. Flipping a declared false to true turns a fail-closed FLE configuration into a fail-open one: unencrypted fields reach the origin on an unknown profile, which is exactly the posture the caller disabled. A client that round-trips the config (read it, change one profile mapping, write it back) also silently re-submits the wrong posture, and no read can recover the value it asked for. Because the create echo already diverges, everything the same check exercises behind it is unverified: the independent GetFieldLevelEncryptionConfig read of the same flag/ETag/Comment/ProfileId, and the NoSuchFieldLevelEncryptionProfile (404, message "The specified field level encryption profile does not exist.") refusal for a QueryArgProfile naming a nonexistent ProfileId. Those must also hold once the flag is persisted.

Fix: the CreateFieldLevelEncryptionConfig handler's state write — store the submitted ForwardWhenQueryArgProfileIsUnknown instead of a hardcoded/defaulted true — together with the FieldLevelEncryption/FieldLevelEncryptionConfig XML serializer that projects it back onto the 201 payload (and the shared read/list projections of the same stored record).

Related open issue: 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md describes the same flag being lost on the wire corpus, but it carries only wire replay keys (cloudfront|CreateFieldLevelEncryptionConfig|2xx->2xx|$...ForwardWhenQueryArgProfileIsUnknown etc.) and does NOT carry this behavioral check's id, so this check is not covered by it and is filed here with its own replay key.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 672/709 passed; this is the only net-new failure (all other 36 failing checks are OWNED by open issues).

[mismatch] cloudfront.op-contract-create-field-level-encryption-config
  File "check_cloudfront_op_contract_create_field_level_encryption_config.py", line 41, in run
    assert returned["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False
  AssertionError

The check first provisions a real public key and FLE profile (CreatePublicKey + CreateFieldLevelEncryptionProfile both succeed), then calls CreateFieldLevelEncryptionConfig with FieldLevelEncryptionConfig = {CallerReference, Comment, QueryArgProfileConfig: {ForwardWhenQueryArgProfileIsUnknown: false, QueryArgProfiles: {Quantity: 1, Items: [{QueryArg: "q", ProfileId: <created profile id>}]}}}.

Expected (AWS): 201, $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown == false.
Actual (emulator): the same member is not false (true). The assertion is reached, so the member is serialized — only its value diverges. The Comment assertion immediately before it passed, so the surrounding payload is otherwise echoed.

Not asserted here as requirements: the generated FieldLevelEncryption Id, the ETag value, the CallerReference and profile ids are per-run values; the requirement is only that the boolean submitted is the boolean returned, and that the independent read agrees with the create echo.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay the behavioral suite and observe cloudfront.op-contract-create-field-level-encryption-config.
3. Manually: CreatePublicKey with an RSA SubjectPublicKeyInfo PEM, then CreateFieldLevelEncryptionProfile referencing that key id.
4. POST /2020-05-31/field-level-encryption (CreateFieldLevelEncryptionConfig) with a FieldLevelEncryptionConfig whose QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown is false and one QueryArgProfile {QueryArg: "q", ProfileId: <profile id>}.
5. Inspect the 201 body: $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown must be false, not true.
6. Then GET /2020-05-31/field-level-encryption/{Id}/config and confirm the same flag, the Comment, the ProfileId and the ETag returned by create all agree.
7. Finally POST the same operation with a QueryArgProfile whose ProfileId does not exist and confirm 404 NoSuchFieldLevelEncryptionProfile with message "The specified field level encryption profile does not exist." — the check asserts this after the flag assertion and it is currently unreached.
