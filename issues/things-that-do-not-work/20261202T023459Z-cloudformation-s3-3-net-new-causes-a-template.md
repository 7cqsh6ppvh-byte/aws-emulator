Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected cloudformation__s3.deploy-s3-bucket-blocked-encryption-types-switch-from-none-to-sse-c-gates-new-sse-c-uploads cloudformation__s3.stack-nested-child-update-failure-reason-chain cloudformation__s3.template-url-missing-object-rejected cloudformation__s3.template-url-summary-cost-and-stack-set
Issue-Key: cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected|_blocked#8|KeyError|return rules[0]["BlockedEncryptionTypes"]["EncryptionType"]
Issue-Key: cloudformation__s3.deploy-s3-bucket-blocked-encryption-types-switch-from-none-to-sse-c-gates-new-sse-c-uploads|_blocked#11|KeyError|return rules[0]["BlockedEncryptionTypes"]["EncryptionType"]
Issue-Key: cloudformation__s3.stack-nested-child-update-failure-reason-chain|run#16|AssertionError|assert failed == [("Child", "UPDATE_FAILED",
Issue-Key: cloudformation__s3.template-url-missing-object-rejected|run#11|AssertionError|assert _COST_FRAGMENT_RE.fullmatch(cost.fragment), (
Issue-Key: cloudformation__s3.template-url-summary-cost-and-stack-set|run#13|AssertionError|assert _COST_FRAGMENT_RE.fullmatch(parts.fragment), (
Issue-Commit: 814223794590206ce66cb4d1a202b821479f5785

# cloudformation__s3: 3 net-new causes — a template's BucketEncryption BlockedEncryptionTypes never reaches the bucket, the parent's nested-child UPDATE_FAILED reason names the child's terminal status, and EstimateTemplateCost's calculator Url puts the estimate in a signed query instead of the URL fragment

> _Note: this issue was identified against the code base at commit `814223794590206ce66cb4d1a202b821479f5785`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBucketEncryption

## Description
3 net-new root causes under `### cloudformation__s3`, grounded in five failing checks the replay report marks neither ALREADY FILED nor OWNED. Close all three before submitting.

Cause 1 of 3: an AWS::S3::Bucket whose BucketEncryption rule declares BlockedEncryptionTypes is provisioned without that setting, and the bucket never reports it.
AWS: Smithy (com.amazonaws.s3) models ServerSideEncryptionRule with three members — ApplyServerSideEncryptionByDefault, BucketKeyEnabled and BlockedEncryptionTypes (structure com.amazonaws.s3#BlockedEncryptionTypes { EncryptionType: EncryptionTypeList, @xmlFlattened }). Its doc: "A bucket-level setting for Amazon S3 general purpose buckets used to prevent the upload of new objects encrypted with the specified server-side encryption type ... Currently, this parameter only supports blocking or unblocking server-side encryption with customer-provided keys (SSE-C)", and "This data type is used with the following actions: PutBucketEncryption, GetBucketEncryption, DeleteBucketEncryption". Recorded behavior: a stack carrying "BucketEncryption": {"ServerSideEncryptionConfiguration": [{"ServerSideEncryptionByDefault": {"SSEAlgorithm": "AES256"}, "BlockedEncryptionTypes": {"EncryptionType": [<value>]}}]} reaches CREATE_COMPLETE and s3 GetBucketEncryption on the stack's bucket answers one rule whose BlockedEncryptionTypes.EncryptionType is exactly the list the template declared ("SSE-C" or "NONE"); an update naming a value outside that pair is refused before the bucket resource is touched and the previously blocked set is kept.
Emulator: GetBucketEncryption on the stack-created bucket answers a rule with ApplyServerSideEncryptionByDefault and BucketKeyEnabled only — no BlockedEncryptionTypes member at all (the SDK raises KeyError: 'BlockedEncryptionTypes'), so the declared blocking state is unobservable and the enum/update legs are never reached.
Why: a client that declares SSE-C blocked in its template and then verifies the bucket (compliance gate, drift read, hardening assertion) cannot tell "SSE-C blocked" from "the setting is unset", and a template that switches the blocked set has no observable effect.
Fix: the CloudFormation AWS::S3::Bucket BucketEncryption provisioner (carry BlockedEncryptionTypes into the bucket's encryption state and validate its value set on create and update) together with the s3 bucket-encryption state/serializer it writes to. The same missing member is reported for the direct s3 path in the sibling issue filed in this sweep under `### s3`; both paths must be reconciled, not one deleted — note the OPEN issue 20261111T003921Z-cloudformation-s3-2-net-new-causes-the-legacy.md, which reports the member being emitted where the template asked for an aws:kms rule.
Traces: cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected, cloudformation__s3.deploy-s3-bucket-blocked-encryption-types-switch-from-none-to-sse-c-gates-new-sse-c-uploads.

Cause 2 of 3: the parent stack's UPDATE_FAILED event for a failing nested child reports the child's TERMINAL status instead of the status it held when the parent recorded the failure.
AWS: recorded behavior only (no modeled constraint on ResourceStatusReason). When a nested AWS::CloudFormation::Stack child fails its update, the parent emits one event for the child's logical id with ResourceStatus UPDATE_FAILED and ResourceStatusReason whose FIXED text is "Embedded stack <child stack id> was not successfully updated. Currently in UPDATE_ROLLBACK_IN_PROGRESS with reason: <the child's own reason>. " — its VARIABLE parts are only the child's stack ARN (as DescribeStackResource reports PhysicalResourceId) and the child's own failure reason; the status token is UPDATE_ROLLBACK_IN_PROGRESS, because the parent records the child's state at the moment the failure is observed, before the child's rollback completes.
Emulator: the same event reads "Embedded stack <child arn> was not successfully updated. Currently in UPDATE_ROLLBACK_COMPLETE with reason: The following resource(s) failed to create: [Fast]. " — the status token is the child's final state, so the sentence AWS writes once, mid-rollback, is rewritten after the fact.
Why: a caller that parses the parent's event chain to decide whether the child is still rolling back (the documented way to follow a nested failure without polling the child) is told the rollback already finished and stops waiting on a stack that is still transitioning; exact-match assertions on the reason sentence fail.
Fix: the CloudFormation nested-stack update path that composes the parent's UPDATE_FAILED ResourceStatusReason — it must capture the child's status when the failure is recorded rather than re-reading it after the child settles.
Traces: cloudformation__s3.stack-nested-child-update-failure-reason-chain.

Cause 3 of 3: EstimateTemplateCost returns a signed URL whose estimate id lives in the query string, not a Simple Monthly Calculator URL whose fragment carries it.
AWS: Smithy (com.amazonaws.cloudformation) EstimateTemplateCost -> EstimateTemplateCostOutput.Url, documented as "An Amazon Web Services Simple Monthly Calculator URL with a query string that describes the resources required to run the template." Recorded behavior: the Url is an https URL on the calculator host whose FRAGMENT matches /estimate?id=cloudformation/<40 lowercase hex> — the estimate id is minted per call (so only the form is a requirement), the fragment is non-empty, and the URL carries no request signature.
Emulator: the Url is https://<emulator host>/estimate?id=cloudformation%2F<40 hex>&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=...&X-Amz-Date=...&X-Amz-Expires=604800&X-Amz-SignedHeaders=host&X-Amz-Signature=... with an EMPTY fragment: the estimate id was moved from the fragment into the query and the whole URL was sigv4-presigned against the cloudformation service. (The host and port differ per environment and are not part of the requirement; the fragment form is.)
Why: a client that hands the Url to a browser or extracts the estimate id from the fragment — the documented shape of this answer — gets a URL with no fragment and an estimate id buried behind presigning parameters, so the cost estimate cannot be opened or correlated.
Fix: the EstimateTemplateCost handler's Url composer — emit the calculator URL with the estimate id in the fragment (/estimate?id=cloudformation/<sha>) and do not presign this value.
Traces: cloudformation__s3.template-url-missing-object-rejected, cloudformation__s3.template-url-summary-cost-and-stack-set (in both, the cost assertion is the first one reached, so the TemplateURL refusal legs behind it are unmeasured).

## Evidence
Replay output (simparity-behavioral-aws-v1, section ### cloudformation__s3; emulator serving, overall 2853/3407 = 83.7%).

Cause 1 — [error] cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected:
  File "check_...py", line 80, in run / assert _blocked(s3, bucket) == ["SSE-C"] ... line 53, in _blocked / return rules[0]["BlockedEncryptionTypes"]["EncryptionType"] -> KeyError: 'BlockedEncryptionTypes'
  [error] cloudformation__s3.deploy-s3-bucket-blocked-encryption-types-switch-from-none-to-sse-c-gates-new-sse-c-uploads:
  line 107, in run / assert _blocked(s3, bucket) == ["NONE"] ... -> KeyError: 'BlockedEncryptionTypes'
  Expected (AWS): GetBucketEncryption answers Rules=[{ApplyServerSideEncryptionByDefault:{SSEAlgorithm:AES256}, BucketKeyEnabled:false, BlockedEncryptionTypes:{EncryptionType:[<declared value>]}}].
  Actual (emulator): Rules=[{ApplyServerSideEncryptionByDefault:{SSEAlgorithm:AES256}, BucketKeyEnabled:false}].

Cause 2 — [mismatch] cloudformation__s3.stack-nested-child-update-failure-reason-chain:
  AssertionError: the parent's event for the failed child: [('Child', 'UPDATE_FAILED', 'Embedded stack arn:aws:cloudformation:<region>:<account>:stack/<parent>-Child-<id>/<uuid> was not successfully updated. Currently in UPDATE_ROLLBACK_COMPLETE with reason: The following resource(s) failed to create: [Fast]. ')]
  Expected (AWS): the identical sentence with 'Currently in UPDATE_ROLLBACK_IN_PROGRESS'. The stack arn/uuid above are per-run values; the diverging token is the status word.

Cause 3 — [mismatch] cloudformation__s3.template-url-missing-object-rejected:
  AssertionError: EstimateTemplateCost of the present key must return a calculator Url: SplitResult(scheme='https', netloc='127.0.0.1:38409', path='/estimate', query='id=cloudformation%2Ff8cc7a36a8faabbb2ff6c8b80352a0786700fe00&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=EMULATOR...%2F<date>%2F<region>%2Fcloudformation%2Faws4_request&X-Amz-Date=...&X-Amz-Expires=604800&X-Amz-SignedHeaders=host&X-Amz-Signature=...', fragment='')
  [mismatch] cloudformation__s3.template-url-summary-cost-and-stack-set: the same SplitResult shape (fragment='', path='/estimate', presigned query).
  Expected (AWS): fragment matching /estimate?id=cloudformation/[0-9a-f]{40} on an https calculator URL with no signature. Host, port, estimate hash, credential and date are per-run values.

## Steps to Reproduce
Cause 1:
1. Build and boot the emulator from this checkout (cloudformation and s3 are serving).
2. CreateStack with one AWS::S3::Bucket whose Properties.BucketEncryption.ServerSideEncryptionConfiguration = [{"ServerSideEncryptionByDefault":{"SSEAlgorithm":"AES256"},"BlockedEncryptionTypes":{"EncryptionType":["SSE-C"]}}]; wait for CREATE_COMPLETE.
3. Call s3 GetBucketEncryption on that bucket. Expect the single rule to carry BlockedEncryptionTypes {EncryptionType:["SSE-C"]}; observe the member absent.
4. UpdateStack with BlockedEncryptionTypes EncryptionType ["SSE-KMS"] — expect UPDATE_ROLLBACK_COMPLETE with no UPDATE_* event on the bucket resource and the SSE-C block still in place — then with ["NONE"] — expect UPDATE_COMPLETE and the bucket reporting ["NONE"].
5. Equivalently: re-replay the two check ids in trace_ids for this cause.

Cause 2:
1. Put two child templates in S3: one with only a WaitConditionHandle, one that adds a WaitCondition (Timeout 1, Count 1) so its create fails.
2. CreateStack a parent whose only resource is an AWS::CloudFormation::Stack pointing at child-v1; wait for CREATE_COMPLETE.
3. UpdateStack the parent to point at child-v2; wait for UPDATE_ROLLBACK_COMPLETE.
4. DescribeStackEvents on the PARENT and read the 'Child' UPDATE_FAILED event's ResourceStatusReason. Expect 'Embedded stack <child arn> was not successfully updated. Currently in UPDATE_ROLLBACK_IN_PROGRESS with reason: The following resource(s) failed to create: [Fast]. '; observe UPDATE_ROLLBACK_COMPLETE in the status position.
5. Equivalently: re-replay cloudformation__s3.stack-nested-child-update-failure-reason-chain.

Cause 3:
1. PutObject a small valid template at s3://<bucket>/present.json.
2. Call cloudformation EstimateTemplateCost with TemplateURL=https://s3.<region>.amazonaws.com/<bucket>/present.json.
3. Split the returned Url. Expect scheme https, a non-empty fragment matching /estimate?id=cloudformation/<40 hex>, and no X-Amz-* query parameters; observe path=/estimate, the id plus a full sigv4 presign in the query and an empty fragment.
4. Equivalently: re-replay cloudformation__s3.template-url-missing-object-rejected and cloudformation__s3.template-url-summary-cost-and-stack-set.
