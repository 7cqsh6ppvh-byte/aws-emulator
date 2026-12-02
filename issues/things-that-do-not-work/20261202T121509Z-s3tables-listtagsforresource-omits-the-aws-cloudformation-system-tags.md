Issue-Source: trace-sweep-divergence
Issue-Trace: cloudformation-cfns3cnt-bucket-side-reverse-lookup
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudformation-cfns3cnt-bucket-side-reverse-lookup
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: s3tables|ListTagsForResource|2xx->2xx|$.tags.aws:cloudformation:logical-id
Issue-Key: s3tables|ListTagsForResource|2xx->2xx|$.tags.aws:cloudformation:stack-id
Issue-Key: s3tables|ListTagsForResource|2xx->2xx|$.tags.aws:cloudformation:stack-name
Issue-Commit: 1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d

# s3tables ListTagsForResource omits the aws:cloudformation system tags on a CloudFormation-provisioned table bucket

> _Note: this issue was identified against the code base at commit `1a42fc1dd22faa394d89fdf992f14bbaa72e8a2d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListTagsForResource

## Description
One root cause: a table bucket provisioned by CloudFormation as an AWS::S3Tables::TableBucket carries none of the aws:cloudformation:* system tags, so the resource-side reverse lookup from the table bucket back to its owning stack returns nothing. Reached with the emulator serving the corpus (bootstrap_signal=false, emulator_up=true); the cluster is marked neither already-filed (stub_path empty) nor OWNED (owned_by empty) in the replay report.

Cause 1 of 1: ListTagsForResource on a CloudFormation-provisioned table bucket ARN returns only the user tags, not the three aws:cloudformation:* system tags.

AWS: s3tables#ListTagsForResource (Smithy: GET /tag/{resourceArn}; input member resourceArn @required @httpLabel @length(min 1, max 2048) @pattern "^arn:aws[-a-z0-9]*:[a-z0-9]+:[-a-z0-9]*:[0-9]{12}:(bucket|storage-lens)/.+$"; output member tags : map Tags; errors BadRequestException 400, ConflictException 409, ForbiddenException 403, NotFoundException 404, TooManyRequestsException 429, InternalServerErrorException 500) returns the complete tag set on the resource, including tags applied on the resource's behalf. The propagation rule itself is recorded behavior only: when CloudFormation provisions a taggable resource it stamps it with three reserved system tags, and the recording shows all three present on the table bucket's tag map alongside the user tags. Their keys are fixed text and their values come entirely from the stack and the template: `aws:cloudformation:stack-name` = the owning stack's StackName, `aws:cloudformation:stack-id` = that stack's StackId ARN (`arn:aws:cloudformation:<region>:<account>:stack/<stack-name>/<stack-uuid>`), and `aws:cloudformation:logical-id` = the logical id the template gives that resource. Nothing about the three keys, nor the shape of the stack-id ARN, is specific to one run; the recorded stack name, stack uuid and logical id are the values that filled the template in that run, not part of it. Smithy also models the write path that must carry them (s3tables#TagResource POST /tag/{resourceArn}, tags @required; and CreateTableBucket PUT /buckets accepts an optional tags map at create time), so the system tags are expressible on this resource.

Emulator: ListTagsForResource answers 200 with a correctly shaped tags map, but all three reserved keys are absent from it — the replay reports `$.tags.aws:cloudformation:stack-name: missing`, `$.tags.aws:cloudformation:logical-id: missing` and `$.tags.aws:cloudformation:stack-id: missing` (expected the owning stack's name, the resource's template logical id, and the stack's StackId ARN respectively; got None for each). The status and the envelope are right; only the system tags were never written to the table bucket's tag set when CloudFormation created it.

Why: a client cannot get from an S3 Tables table bucket back to the stack that owns it. The aws:cloudformation:* tags are the documented reverse-lookup channel: console and CLI "which stack owns this resource" views, Resource Groups and the Tagging API, drift/inventory reconciliation, cost allocation by stack, and cleanup tooling that refuses to delete or that selects resources by stack-id or stack-name all read exactly these keys. Against this emulator every such query classifies a stack-managed table bucket as unmanaged, so tooling can treat it as orphaned and delete it, or silently exclude it from stack-scoped reporting. Because the user tags DO come through, the failure is invisible to a caller who only checks that tagging works at all.

Fix: the CloudFormation provisioning path for the AWS::S3Tables::TableBucket resource type — its create handler — must merge the three reserved aws:cloudformation:* entries (stack-name, stack-id, logical-id, taken from the in-flight stack operation and the template resource) into the tag set it passes to the S3 Tables create/tag path, and the s3tables tag state must store and return reserved aws:-prefixed keys rather than dropping them, so ListTagsForResource on the table bucket ARN reports them.

Related but NOT covering this: 20261130T220915Z-cloudformation-s3tables-2-net-new-causes-describeevents-emits.md covers propagation of the stack's USER Tags to the AWS::S3Tables::Table resource (and explicitly records that the table BUCKET read of the user tag passed), not the reserved aws:cloudformation:* system tags on the bucket. 20261111T111216Z-cloudformation-s3tables-aws-s3tables-tablebucket-physical-resource-id-is-not.md and 20261101T233620Z-s3tables-via-cloudformation-fn-getatt-on-aws-s3tables.md concern the bucket's physical resource id and Fn::GetAtt resolution, not its tags.

Traces: cloudformation-cfns3cnt-bucket-side-reverse-lookup#task#10 (1 affected step in the cluster).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator_up=true, bootstrap_signal=false), divergence cluster index 27:

  service: s3tables
  operation: ListTagsForResource
  verdict: mismatch
  fixture_id: cloudformation-cfns3cnt-bucket-side-reverse-lookup
  step_key: task#10
  expected_status: 200, actual_status: 200
  affected (1): cloudformation-cfns3cnt-bucket-side-reverse-lookup#task#10
  stub_path: "" (not blocked by an unimplemented operation)
  owned_by: [] (not owned by any open issue)
  divergence_key: service=s3tables|ListTagsForResource|status=200->200|keys=$.tags.aws:cloudformation:logical-id,$.tags.aws:cloudformation:stack-id,$.tags.aws:cloudformation:stack-name

  detail:
    $.tags.aws:cloudformation:stack-name: missing (expected the owning stack's StackName, got None)
    $.tags.aws:cloudformation:logical-id: missing (expected the resource's template logical id, got None)
    $.tags.aws:cloudformation:stack-id: missing (expected the owning stack's StackId ARN arn:aws:cloudformation:<region>:<account>:stack/<stack-name>/<stack-uuid>, got None)

Expected: GET /tag/{tableBucketArn} -> 200 with a tags map containing all three reserved keys aws:cloudformation:stack-name, aws:cloudformation:stack-id and aws:cloudformation:logical-id (keys are fixed text; values are the stack name, the stack-id ARN and the template logical id of that run).
Actual: 200 with a tags map in which all three keys are absent.

Smithy (services/service-com-amazonaws-s3tables-s3tablebuckets/smithy-model/com-amazonaws-s3tables-s3tablebuckets.json):
  ListTagsForResource: GET /tag/{resourceArn}, code 200; input resourceArn @required @httpLabel @length(1,2048) @pattern ^arn:aws[-a-z0-9]*:[a-z0-9]+:[-a-z0-9]*:[0-9]{12}:(bucket|storage-lens)/.+$ ; output tags : map Tags; @readonly
  TagResource: POST /tag/{resourceArn}, input resourceArn @required @httpLabel, tags : map Tags @required; @idempotent
  CreateTableBucket: PUT /buckets, input name @required @length(3,63) @pattern ^[0-9a-z-]*$, optional tags : map Tags; output arn : TableBucketARN @required
The aws:cloudformation:* propagation rule itself is recorded behavior only (not modeled in Smithy).

## Steps to Reproduce
1. CreateStack with a template declaring an AWS::S3Tables::TableBucket under some logical id (the fixture uses logical id 'Tab'), and wait for the stack to reach CREATE_COMPLETE.
2. Resolve the table bucket ARN for that resource (s3tables ListTableBuckets, or the stack resource's physical id).
3. Call s3tables ListTagsForResource with resourceArn = that table bucket ARN (GET /tag/{resourceArn}).
4. Inspect the returned tags map for the three reserved keys.
   Observed: 200, and aws:cloudformation:stack-name, aws:cloudformation:stack-id and aws:cloudformation:logical-id are all absent.
   AWS: 200 with all three present — aws:cloudformation:stack-name = the stack's StackName, aws:cloudformation:stack-id = that stack's StackId ARN, aws:cloudformation:logical-id = the template logical id of the table bucket resource.
5. Replay the recorded unit directly: fixture cloudformation-cfns3cnt-bucket-side-reverse-lookup, step task#10.
