Issue-Source: trace-sweep-divergence
Issue-Trace: s3-bucket-configuration-crud
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-bucket-configuration-crud s3-bucket-default-encryption-config s3-bucket-default-encryption-setup s3-bucket-encryption-aes256-explicit-bucket-key-off-then-on-objects-and-delete-to-default s3-bucket-encryption-and-public-access s3-bucket-encryption-lifecycle s3-cfg-sse-bucket-key-with-aes256 s3-cfg-us-east-1-reference-path s3-sseinv-dsse-kms-is-not-aws-kms s3-sseinv-get-encryption-bucket-reference-mistakes s3-sseinv-kms-key-reference-forms-echo-verbatim-and-dangling-key s3-sseinv-put-encryption-algorithm-and-key-mistakes s3-sseinv-us-east-1-location-constraint-is-empty s3-sseinv-walk-partitions-kms-from-s3-managed s3w-bucket-metadata-agent-shapes
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|GetBucketEncryption|2xx->2xx|$.ServerSideEncryptionConfiguration.Rule.BlockedEncryptionTypes
Issue-Commit: d4a4def73a1e1d0f77776bf98f018b494cd19be5

# s3 GetBucketEncryption omits the BlockedEncryptionTypes member from every ServerSideEncryptionRule on the wire

> _Note: this issue was identified against the code base at commit `d4a4def73a1e1d0f77776bf98f018b494cd19be5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBucketEncryption

## Description
1 net-new cause, from the only wire divergence cluster in this replay the report marks neither ALREADY FILED (no stub_path) nor OWNED (owned_by empty). It clusters 30 replayed steps across 17 fixtures onto one serializer/state defect.

Cause 1 of 1: the <ServerSideEncryptionRule> the emulator serialises for GetBucketEncryption carries no <BlockedEncryptionTypes> child, so no general purpose bucket ever reports SSE-C as blocked.

AWS: Smithy (com.amazonaws.s3) ServerSideEncryptionRule has THREE members — ApplyServerSideEncryptionByDefault (ServerSideEncryptionByDefault), BucketKeyEnabled (boolean) and BlockedEncryptionTypes (structure com.amazonaws.s3#BlockedEncryptionTypes { EncryptionType: EncryptionTypeList, @xmlFlattened, member xmlName EncryptionType, enum com.amazonaws.s3#EncryptionType values [NONE, SSE-C] }). The model documents BlockedEncryptionTypes as "A bucket-level setting for Amazon S3 general purpose buckets used to prevent the upload of new objects encrypted with the specified server-side encryption type", names it as used with PutBucketEncryption / GetBucketEncryption / DeleteBucketEncryption, and notes that "Currently, this parameter only supports blocking or unblocking server-side encryption with customer-provided keys (SSE-C)". Recorded behavior: GetBucketEncryption answers HTTP 200 and the rule carries BlockedEncryptionTypes with EncryptionType = SSE-C on a general purpose bucket, for every recorded variant — a bucket that was never configured (implicit AES256 rule with BucketKeyEnabled false), one that PUT a plain AES256 rule, one that PUT AES256 with BucketKeyEnabled true or false, one configured for aws:kms / a KMS key reference, and one whose configuration was deleted back to the default. It is DERIVED bucket state (SSE-C is blocked by default on a general purpose bucket), not an echo of the PutBucketEncryption request, because the recordings never send the member and still read it back.

Emulator: the same reads answer HTTP 200 with a rule that stops at the first two members; $.ServerSideEncryptionConfiguration.Rule.BlockedEncryptionTypes is missing (expected {'EncryptionType': 'SSE-C'}, got None). Status, content type and the rest of the rule match, so the only divergence is the absent element — a parsing client reads the member as None/absent on every bucket.

Why: a client that reads GetBucketEncryption to confirm its buckets refuse SSE-C uploads — a compliance gate, a config rule, a deploy-time hardening assertion, or any exact round-trip comparison of the rule it PUT — cannot distinguish "SSE-C is blocked" from "the setting is unset", and concludes the bucket is unhardened where AWS reports it hardened. Code that branches on the blocked set (skip SSE-C, or re-encrypt before upload) never takes the branch AWS's answer selects.

Fix: the s3 bucket default-encryption state plus the GetBucketEncryption ServerSideEncryptionRule XML serializer — the stored bucket-encryption state must carry the bucket's blocked-encryption-type set (SSE-C blocked by default on a general purpose bucket, including a bucket never configured and one whose configuration was deleted), and the serializer must emit the BlockedEncryptionTypes wrapper with its flattened EncryptionType element, for both the implicit default rule and a rule written by PutBucketEncryption.

Related open issues (neither carries this replay key, so neither covers this wire step): 20261202T023459Z-s3-2-causes-getbucketencryption-still-omits-blockedencryptiontypes-on.md reports the same read-model gap from the BEHAVIORAL corpus (its cause 1) and its cause 2 covers the matching enforcement gap on SSE-C writes; 20261202T023459Z-cloudformation-s3-3-net-new-causes-a-template.md reports the CloudFormation-provisioned path. A fix must reconcile the CFN-provisioned and API-provisioned paths rather than delete the member.

Traces: s3-bucket-configuration-crud#task#7 (representative) and 29 further steps in the same cluster, including s3-bucket-default-encryption-setup#task#3, s3-bucket-encryption-lifecycle#task#5, s3-cfg-sse-bucket-key-with-aes256#task#3, s3-sseinv-dsse-kms-is-not-aws-kms#task#5, s3-sseinv-kms-key-reference-forms-echo-verbatim-and-dangling-key#task#7, s3-bucket-default-encryption-config#teardown#10 and s3-cfg-us-east-1-reference-path#task#10.

## Evidence
Replay output (trace set simparity-wire-aws-v1; emulator_up true, /__admin/health 200). Cluster divergence_key service=s3|GetBucketEncryption|status=200->200|keys=$.ServerSideEncryptionConfiguration.Rule.BlockedEncryptionTypes, verdict mismatch, affected_count 30, stub_path empty, owned_by empty.

Representative step s3-bucket-configuration-crud#task#7 (GetBucketEncryption):
  expected_status 200, actual_status 200
  $.ServerSideEncryptionConfiguration.Rule.BlockedEncryptionTypes: missing (expected {'EncryptionType': 'SSE-C'}, got None)

Expected (AWS, per the recordings and the Smithy model): HTTP 200 with
  <ServerSideEncryptionConfiguration><Rule>
    <ApplyServerSideEncryptionByDefault>...</ApplyServerSideEncryptionByDefault>
    <BucketKeyEnabled>...</BucketKeyEnabled>
    <BlockedEncryptionTypes><EncryptionType>SSE-C</EncryptionType></BlockedEncryptionTypes>
  </Rule></ServerSideEncryptionConfiguration>
Observed: the same 200 response with the Rule's first two members only and no BlockedEncryptionTypes element.

Other members of the cluster (all GetBucketEncryption, all the same missing element): s3-bucket-configuration-crud#task#9, s3-bucket-default-encryption-config#task#3, s3-bucket-default-encryption-config#teardown#10, s3-bucket-default-encryption-setup#task#3/#task#5/#task#7, s3-bucket-encryption-aes256-explicit-bucket-key-off-then-on-objects-and-delete-to-default#task#3/#task#7/#task#11, s3-bucket-encryption-and-public-access#task#4/#task#6, s3-bucket-encryption-lifecycle#task#3/#task#5, s3-cfg-sse-bucket-key-with-aes256#task#3/#task#5, s3-cfg-us-east-1-reference-path#task#10, s3-sseinv-dsse-kms-is-not-aws-kms#task#3/#task#5, s3-sseinv-get-encryption-bucket-reference-mistakes#task#7, s3-sseinv-kms-key-reference-forms-echo-verbatim-and-dangling-key#task#3/#task#5/#task#7, s3-sseinv-put-encryption-algorithm-and-key-mistakes#task#6/#task#8. Bucket names in these fixtures are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Build and boot the emulator from this checkout (s3 is bootstrapped and serving on the data listener).
2. CreateBucket a general purpose bucket (with LocationConstraint when the region is not us-east-1) and call GetBucketEncryption WITHOUT configuring it. Expect the Rule to carry BlockedEncryptionTypes with EncryptionType SSE-C alongside ApplyServerSideEncryptionByDefault {SSEAlgorithm: AES256} and BucketKeyEnabled false; observe only the first two members.
3. PutBucketEncryption a single rule with ApplyServerSideEncryptionByDefault {SSEAlgorithm: AES256}, then with BucketKeyEnabled true, then with aws:kms plus a KMS key reference, re-reading with GetBucketEncryption each time. Expect BlockedEncryptionTypes/EncryptionType = SSE-C on every read; observe it absent.
4. DeleteBucketEncryption and re-read: expect the default rule still reporting SSE-C blocked.
5. Equivalently: re-replay fixture s3-bucket-configuration-crud step task#7 and the other 29 steps of the cluster listed under Evidence.
