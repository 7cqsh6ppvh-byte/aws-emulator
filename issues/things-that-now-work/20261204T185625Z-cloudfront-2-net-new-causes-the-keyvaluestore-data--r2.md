Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge cloudfront.distribution-oversized-comment-without-cache-policy-rejected
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge|run#10|EgressRefused|before = kvs.describe_key_value_store(KvsARN=kvs_arn)
Issue-Key: cloudfront.distribution-oversized-comment-without-cache-policy-rejected|run#10|AssertionError|assert (code, message) == _COMMENT_TOO_BIG, (
Issue-Commit: 2367485e2bbb391ca7dee2c626db595c9a10d86f

# cloudfront: 2 net-new causes — the KeyValueStore data plane is announced on an account-id-prefixed host the emulator does not serve, and CreateDistribution reports MinTTL-required ahead of the Comment-too-big refusal

## Resolution

Cause 2 — the refusal ORDER a submitted `DistributionConfig` carrying several faults is
answered in — is FIXED. A member the document STATES is now judged before a member it does
not: the value checks of `Comment`, `CacheTagConfig$HeaderName` and
`OriginCustomHeader$HeaderName` run ahead of the one member the service demands of a document
that left it out (a cache behaviour's deprecated cache key), so a 129-character `Comment` on a
behaviour that attaches no cache policy is refused `InvalidArgument` / "The parameter Comment
is too big." rather than for the absent `MinTTL`, and nothing is stored. The order is stated
once, on the shared reading every operation that writes a whole `DistributionConfig` takes
(`services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/src/state/config_members.rs`,
`config_member_refusal`), so `CreateDistribution`, `CreateDistributionWithTags`,
`UpdateDistribution`, `UpdateDistributionWithStagingConfig` and `CopyDistribution` all answer
it; covered by
`tests/all/distribution_refusal_precedence.rs`. The check
`cloudfront.distribution-oversized-comment-without-cache-policy-rejected` passes.

Cause 1 — the key value store DATA-PLANE ADDRESS and the check
`cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge` — is unchanged here, and the
emulator half of it is already implemented and pinned: the control plane mints the 12-digit
account segment the endpoint resolution reads, and all six data-plane operations are answered
at every address that resolution builds, the account-id-labelled one included
(`core/router/tests/all/cloudfront_key_value_store_derived_host.rs`,
`services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/tests/all/function_runtime_modules.rs`).
What blocks the check is outside this repository: the host is built CLIENT-side from the
`KvsARN` by the modelled endpoint rules (both branches prepend the ARN's account id as a
leading DNS label), and a run may dial only the endpoint under test, so the address never
becomes a request. The full account lives in
`issues/things-that-now-work/20261202T063641Z-cloudfront-keyvaluestore-the-data-plane-host-a-client-derives-resolves-nowhere.md`,
which carries this same trace id and key.

> _Note: this issue was identified against the code base at commit `2367485e2bbb391ca7dee2c626db595c9a10d86f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDistribution, DescribeKeyValueStore

## Description
Two independent root causes in the cloudfront surface, both grounded in failing behavioral checks that no open issue carries.

Cause 1 of 2: the cloudfront-keyvaluestore data-plane endpoint announced for a key value store created through CloudFront is a host the emulator serves nothing on, so every KVS data-plane call is refused before it is made. Failing check: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge.
AWS: Smithy binds the key-value-store data plane (DescribeKeyValueStore, PutKey, GetKey, DeleteKey, ListKeys, UpdateKeys) to the store's own data-plane host; the host returned for a store created by CreateKeyValueStore is the host that answers those operations, and PutKey writes a key that a cloudfront-js-2.0 function resolving cf.kvs() then reads. The address FORM is environment-specific and is not a requirement; the requirement is that the address the service announces is the address it answers on.
Emulator: the announced host is the emulator's own authority with the account id prefixed onto it, and nothing is served there, so the call is refused: 'CapabilityNotOffered: the target serves no address for <account-id>.<emulator host>' / 'simparity.egress.EgressRefused: egress refused: ... is not the endpoint under test; an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on'. The literal account id (000000000000) and loopback authority in the replay are per-run values; the defect is announcing a host other than the served one.
Why: a client cannot write or read a single key, so neither the KVS data plane nor a CloudFront Function's cf.kvs() read of an associated store can be exercised at all — the whole feature is unreachable rather than wrong.
Fix: the cloudfront-keyvaluestore endpoint resolution/announcement (the host published for a key value store must be an address the emulator serves) and the listener that answers the KVS data-plane operations on it. Open issue 20261117T143723Z-cloudfront-cloudfront-keyvaluestore-s3-the-cloudfront-keyvaluestore-data.md records the same defect but carries only the two cloudfront__cloudfront-keyvaluestore__s3 checks, and 20261116T223611Z-cloudfront-keyvaluestore-data-plane-is-unaddressable-the-sdk.md is filed under the cloudfront-keyvaluestore service; neither carries this cloudfront check, so fixing them must be verified against it.
Traces: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge.

Cause 2 of 2: CreateDistribution applies the DefaultCacheBehavior legacy-cache-config requirement before the Comment length rule, so an oversized Comment is reported as a missing MinTTL. Failing check: cloudfront.distribution-oversized-comment-without-cache-policy-rejected.
AWS: Smithy DistributionConfig.Comment is required, target CommentType, documented 'The comment cannot be longer than 128 characters'; the refusal is InvalidArgument (errorKind client, httpError 400). For a CreateDistribution whose Comment is 129 characters AND whose DefaultCacheBehavior has neither CachePolicyId nor ForwardedValues, the recorded AWS response is HTTP 400 with Error.Code 'InvalidArgument' and Error.Message 'The parameter Comment is too big.' — i.e. the Comment-length rule is evaluated ahead of the cache-configuration rule, and nothing is created. The message's fixed text is 'The parameter <member> is too big.' with the member name taken from the offending request member (Comment here).
Emulator: the same request is refused 'InvalidArgument' / 'The parameter MinTTL is required.' — the right error class but the wrong rule, so the Comment-length violation is never reported while any Comment length is accepted whenever a CachePolicyId is present.
Why: a client that validates its own input against CloudFront's refusal is told to supply MinTTL (a deprecated legacy field) and gets no indication that its Comment exceeds 128 characters; add the MinTTL and the create then fails again on a rule the service never named. Negative tests of the Comment limit pass against the emulator and fail against AWS.
Fix: the refusal ordering in CreateDistribution's DistributionConfig validation in the cloudfront service crate — the Comment length check (<=128) must be evaluated before the DefaultCacheBehavior CachePolicyId/ForwardedValues+MinTTL requirement, and must raise InvalidArgument with AWS's 'The parameter Comment is too big.' wording. Open issue 20261022T025800Z-cloudfront-createdistribution-accepts-configurations-aws-rejects.md covers validations CreateDistribution does not perform at all; it does not cover this precedence defect or the Comment limit.
Traces: cloudfront.distribution-oversized-comment-without-cache-policy-rejected.

## Evidence
Cause 1 — check cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge.
Expected: CreateKeyValueStore -> store reaches READY -> DescribeKeyValueStore on the announced data-plane host returns ItemCount 0 and an ETag, PutKey with that IfMatch returns ItemCount 1, GetKey returns the written value, and TestFunction on a cloudfront-js-2.0 function with that KeyValueStoreAssociation serves the value in its response body.
Actual: 'Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1' ... 'simparity.egress.EgressRefused: egress refused: \'000000000000.127.0.0.1\' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on'. No KVS operation is executed.

Cause 2 — check cloudfront.distribution-oversized-comment-without-cache-policy-rejected.
Expected: CreateDistribution with a 129-character Comment and DefaultCacheBehavior {TargetOriginId, ViewerProtocolPolicy} (no CachePolicyId, no ForwardedValues) is refused HTTP 400 with ('InvalidArgument', 'The parameter Comment is too big.') and leaves no distribution behind.
Actual: 'AssertionError: expected (\'InvalidArgument\', \'The parameter Comment is too big.\'), got (\'InvalidArgument\', \'The parameter MinTTL is required.\')' — the Comment-length rule is never reached because the legacy cache-config rule fires first.

## Steps to Reproduce
Cause 1:
1. CreateKeyValueStore(Name=<name>) through the cloudfront control plane and poll DescribeKeyValueStore until Status == READY.
2. Build a cloudfront-keyvaluestore client and call DescribeKeyValueStore(KvsARN=<the ARN returned in step 1>).
Observed: the client is pointed at <account-id>.<emulator authority>, an address the emulator serves nothing on, and the request is refused with CapabilityNotOffered before any KVS operation runs (so PutKey/GetKey and the function's cf.kvs() read are unreachable).

Cause 2:
1. CreateDistribution with DistributionConfig = {CallerReference: <unique>, Comment: <129 characters>, Enabled: false, Origins: one custom origin, DefaultCacheBehavior: {TargetOriginId: <that origin>, ViewerProtocolPolicy: 'redirect-to-https'}} — no CachePolicyId, no ForwardedValues, no MinTTL.
Observed: 400 InvalidArgument 'The parameter MinTTL is required.'
Expected: 400 InvalidArgument 'The parameter Comment is too big.'
2. Repeat with a 128-character Comment and DefaultCacheBehavior.CachePolicyId set to a managed cache policy id: the create must succeed with 201 and GetDistributionConfig must read the Comment back with no ForwardedValues.
