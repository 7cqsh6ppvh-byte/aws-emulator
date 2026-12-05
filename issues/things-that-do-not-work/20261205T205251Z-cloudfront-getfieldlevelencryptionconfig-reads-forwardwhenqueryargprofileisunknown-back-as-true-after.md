Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.op-contract-create-field-level-encryption-config
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.op-contract-create-field-level-encryption-config|run#18|AssertionError|assert independent_cfg["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False
Issue-Commit: e5fc5a838eb9f504109b7f3dd40a41b63843ee2e

# CloudFront GetFieldLevelEncryptionConfig reads ForwardWhenQueryArgProfileIsUnknown back as true after a create that stated false

> _Note: this issue was identified against the code base at commit `e5fc5a838eb9f504109b7f3dd40a41b63843ee2e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFieldLevelEncryptionConfig

## Description
ONE net-new cause, grounded in behavioral check cloudfront.op-contract-create-field-level-encryption-config. The behavioral suite does NOT mark this check as ALREADY FILED or OWNED, so no open issue carries its replay key. The open issue 20261205T190936Z-cloudfront-field-level-encryption-answers-the-wrong-forwarding.md describes the same stored/serialized boolean from the WIRE corpus (its cause 2 is the GetFieldLevelEncryptionConfig projection) and names the resolved-folder prior art 20261127T211620Z-cloudfront-field-level-encryption-config-loses-its-declared.md and 20261203T052744Z-cloudfront-reopens-field-level-encryption-forwarding-flag-and.md; this filing is the behavioral-corpus evidence that the READ projection still diverges, and is named here so a fixer can close both with one change. Note the new information this check adds: the CREATE echo now agrees (the check's assertion on $.FieldLevelEncryption.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown passed), so the remaining divergence is isolated to the independent read path.

Cause 1 of 1: GetFieldLevelEncryptionConfig does not report the ForwardWhenQueryArgProfileIsUnknown the config was created with.
AWS: Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json) - CreateFieldLevelEncryptionConfig is POST /2020-05-31/field-level-encryption, success code 201, input member FieldLevelEncryptionConfig is the @required @httpPayload, output member FieldLevelEncryption is the @httpPayload; GetFieldLevelEncryptionConfig is GET /2020-05-31/field-level-encryption/{Id}/config, success code 200, output member FieldLevelEncryptionConfig is the @httpPayload and ETag is bound to the ETag header; modeled errors AccessDenied (403) and NoSuchFieldLevelEncryptionConfig (404). Shape QueryArgProfileConfig member ForwardWhenQueryArgProfileIsUnknown is a @required boolean with NO @default and no service-supplied value, documented "Flag to set if you want a request to be forwarded to the origin even if the profile specified by the field-level encryption query argument, fle-profile, is unknown." It is wholly caller-supplied, so a read of a config created with that flag false must report false at $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown, and a read of one created with it true must report true. The response is a 200 whose ETag header equals the ETag the create returned (the check's ETag and Comment assertions both passed), so only this boolean diverges.
Emulator: the create is accepted (201) and echoes the submitted false, but the subsequent GET /2020-05-31/field-level-encryption/{Id}/config for the same Id answers 200 with ForwardWhenQueryArgProfileIsUnknown NOT false - the check's `assert independent_cfg["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False` raises AssertionError on the independent read while the identical assertion on the create echo, and the ETag and Comment assertions on the same read, all pass. The Comment and the referenced ProfileId are never reached because the boolean assert aborts first.
Why: this member is the fail-open/fail-closed switch for a viewer request whose fle-profile query argument names an unknown profile. A client that created a config with the flag false (do not forward unknown-profile requests to the origin) and then reads it back is told the opposite: it believes requests are forwarded to the origin unencrypted in exactly the case it disabled. Read-modify-write clients and Terraform/CDK-style drift detection re-submit the posture they never chose, silently flipping the config to fail-open; an audit sweep that reads each config to find fail-open ones cannot distinguish them.
Fix: the GetFieldLevelEncryptionConfig handler's read projection of the stored FLE-config record onto the FieldLevelEncryptionConfig payload, and/or the stored record itself if the create persists a defaulted/inverted boolean rather than the submitted one - the create echo and the read must both report the boolean the request's QueryArgProfileConfig stated, with no defaulting or inversion on either path.
Traces: behavioral check cloudfront.op-contract-create-field-level-encryption-config.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (branch issues/finder-wi-fffdd457e163482ba2b877e28dad04ae-1796501378360): 670/709 passed (94.5%), cloudfront 453/471 (96%) with 18 failures, of which this is the only one not already marked OWNED by an open issue.

### cloudfront
#### [mismatch] cloudfront.op-contract-create-field-level-encryption-config
  Error: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
  File "check_cloudfront_op_contract_create_field_level_encryption_config.py", line 51, in run
    assert independent_cfg["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False
  AssertionError

What the check does before that line, and what therefore DID pass:
  - create_public_key + create_field_level_encryption_profile (a real RSA public key, one encryption entity, field pattern CardNumber) -> profile_id
  - create_field_level_encryption_config with FieldLevelEncryptionConfig = {CallerReference, Comment, QueryArgProfileConfig: {ForwardWhenQueryArgProfileIsUnknown: false, QueryArgProfiles: {Quantity: 1, Items: [{QueryArg: "q", ProfileId: <profile_id>}]}}} -> 201
  - PASSED: resp["FieldLevelEncryption"]["FieldLevelEncryptionConfig"]["Comment"] == comment
  - PASSED: resp[...]["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False   <- the create echo is correct
  - PASSED: resp[...]["QueryArgProfiles"]["Items"][0]["ProfileId"] == profile_id
  - get_field_level_encryption_config(Id=fle_id) -> 200
  - PASSED: independent["ETag"] == etag returned by the create
  - PASSED: independent["FieldLevelEncryptionConfig"]["Comment"] == comment
  - FAILED: independent["FieldLevelEncryptionConfig"]["QueryArgProfileConfig"]["ForwardWhenQueryArgProfileIsUnknown"] is False

Expected (AWS, and the create's own echo): false. Actual (emulator's independent read): not false.
The CallerReference, Comment string, generated FLE Id, profile Id and ETag in this check are per-run values and are not part of the requirement; the requirement is that the boolean read back equals the boolean submitted.

Model evidence (smithy_query, services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  CreateFieldLevelEncryptionConfig - POST /2020-05-31/field-level-encryption, code 201; input FieldLevelEncryptionConfig @httpPayload @required; output FieldLevelEncryption @httpPayload, Location + ETag headers.
  GetFieldLevelEncryptionConfig - GET /2020-05-31/field-level-encryption/{Id}/config, code 200; output FieldLevelEncryptionConfig @httpPayload, ETag header; errors AccessDenied(403), NoSuchFieldLevelEncryptionConfig(404).
  QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown - @required boolean, no @default, caller-supplied.

Related filings: open 20261205T190936Z-cloudfront-field-level-encryption-answers-the-wrong-forwarding.md carries the wire-corpus keys for the same boolean on Create/Get/List and does NOT carry this behavioral check's replay key (the suite reports this check with no owner). Resolved: 20261109T120741Z, 20261127T211620Z and 20261203T052744Z on the same member - they cover nothing, and the read still diverges.

## Steps to Reproduce
1. git clone the project repo and boot the emulator built from that checkout.
2. Run the behavioral suite (simparity-behavioral-aws-v1) and look at check cloudfront.op-contract-create-field-level-encryption-config under the `cloudfront` heading.
3. Or reproduce by hand against the emulator's cloudfront endpoint:
   a. CreatePublicKey with a PEM SubjectPublicKeyInfo RSA-2048 key, then CreateFieldLevelEncryptionProfile referencing that key id (one EncryptionEntity, ProviderId any string, FieldPatterns ["CardNumber"]) -> note the returned profile Id.
   b. POST /2020-05-31/field-level-encryption with FieldLevelEncryptionConfig = {CallerReference: <unique>, Comment: "sim2real behavioral check", QueryArgProfileConfig: {ForwardWhenQueryArgProfileIsUnknown: false, QueryArgProfiles: {Quantity: 1, Items: [{QueryArg: "q", ProfileId: <profile Id>}]}}}. Note the returned FLE Id and ETag; the 201 payload reports ForwardWhenQueryArgProfileIsUnknown false (correct today).
   c. GET /2020-05-31/field-level-encryption/<FLE Id>/config. Expected 200 with $.FieldLevelEncryptionConfig.QueryArgProfileConfig.ForwardWhenQueryArgProfileIsUnknown = false and the same ETag; observed 200 with that member not false.
4. Repeat step 3b/3c with ForwardWhenQueryArgProfileIsUnknown TRUE: the read must report true, so the fix must round-trip the submitted boolean rather than pin it to either constant.
5. Negative control that must keep working: GET /2020-05-31/field-level-encryption/<unknown Id>/config -> 404 NoSuchFieldLevelEncryptionConfig.
6. Confirm the contract with smithy_query(query='operation', operation='CreateFieldLevelEncryptionConfig,GetFieldLevelEncryptionConfig', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='QueryArgProfileConfig').
7. Re-replay cloudfront.op-contract-create-field-level-encryption-config; it must pass end to end (including its trailing NoSuchFieldLevelEncryptionProfile boundary assertion for a QueryArgProfile naming a nonexistent profile id, message "The specified field level encryption profile does not exist.") before submitting.
