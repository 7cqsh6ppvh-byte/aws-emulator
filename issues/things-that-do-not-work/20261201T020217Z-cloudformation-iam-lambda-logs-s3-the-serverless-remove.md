Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__iam__lambda__logs__s3.serverless-remove-bucket-not-empty-blocks-stack-delete
Issue-Key: cloudformation__iam__lambda__logs__s3.serverless-remove-bucket-not-empty-blocks-stack-delete|_npm_install_serverless#12|Timeout|r = subprocess.run(
Issue-Commit: 420350f825c98dc2b3ede9e89f2eda74a3dff373

# cloudformation__iam__lambda__logs__s3: the `serverless remove` scenario reaches no verdict — a stack delete blocked by a non-empty bucket never settles DELETE_FAILED within the check's budget

> _Note: this issue was identified against the code base at commit `420350f825c98dc2b3ede9e89f2eda74a3dff373`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStack

## Description
Cause 1 of 1: the Serverless-Framework removal scenario never reaches a verdict against the emulator — the run ends on the replay's budget with no response captured, so none of the DELETE_FAILED / BucketNotEmpty assertions are graded. Failing check id: cloudformation__iam__lambda__logs__s3.serverless-remove-bucket-not-empty-blocks-stack-delete.

AWS: recorded behavior only — CloudFormation's stack-delete refusal path and S3's DeleteBucket refusal are not expressed in the Smithy models beyond the operations themselves. What the recording grades:
- With an object still stored in a stack-owned AWS::S3::Bucket, DeleteStack does not finish: the stack settles StackStatus 'DELETE_FAILED', and DescribeStackEvents carries exactly one DELETE_FAILED event for that bucket's logical id.
- That event's ResourceStatusReason is the resource-handler form: Resource handler returned message: "<message> (Service: <service>, Status Code: <status>, Request ID: <id>, Extended Request ID: <id>)" (RequestToken: <token>, HandlerErrorCode: <code>), whose graded fields are message='The bucket you tried to delete is not empty', service='S3', status='409', HandlerErrorCode='GeneralServiceException'. The request id, extended request id and request token are per-run values filling the template and are not part of the requirement.
- S3 itself refuses the same delete: DeleteBucket on a bucket holding an object answers HTTP 409, code 'BucketNotEmpty', message 'The bucket you tried to delete is not empty' (all fixed text), and the blocking object is still readable afterwards.
- The deployment bucket Serverless empties itself is already gone: GetBucketVersioning on it answers 'NoSuchBucket' / 'The specified bucket does not exist'.
- Emptying the offending bucket and retrying DeleteStack reaches DELETE_COMPLETE, after which DescribeStacks answers ValidationError 'Stack with id <stack-name> does not exist', GetFunction answers ResourceNotFoundException 'Function not found: <function-arn>', GetRole answers NoSuchEntity 'The role with name <role-name> cannot be found.', GetBucketVersioning answers NoSuchBucket 'The specified bucket does not exist', and DescribeLogStreams answers ResourceNotFoundException 'The specified log group does not exist.' — in each of those the sentence is fixed text and the stack name, function ARN, role name and bucket name are values from the request/state.
Emulator: the replay output carries no emulator response at all for this check — only 'Error: Check timed out after 60.0s', with no traceback and no assertion reached. The scenario therefore produces no verdict on any of the refusals above. Hypothesis: the run does not get past the Serverless-Framework deploy/remove it drives against the emulator's CloudFormation, Lambda, IAM, Logs and S3 endpoints (serverless deploy, then serverless remove, then the DELETE_IN_PROGRESS -> DELETE_FAILED poll), so the delete never settles inside the budget. The evidence here does not say which of those steps stalls; it says only that the emulator never brought the blocked delete to a terminal status in time.
Why: a customer removing a Serverless/CloudFormation stack whose bucket still holds objects relies on the delete FAILING fast and telling them why — DELETE_FAILED on the stack, one DELETE_FAILED event naming the bucket, and S3's 409 BucketNotEmpty behind it — and then on the retry succeeding once the bucket is emptied. Against the emulator that whole loop hangs instead of refusing, so the tool reports nothing actionable and the stack is left in an indefinite delete, and the positive control (retry after emptying reaches DELETE_COMPLETE and every resource is gone) is never observable.
Fix: the stack-delete path in the CloudFormation DeleteStack handler and the stack-resource state behind it — a resource delete that its service refuses must be recorded as a DELETE_FAILED resource event carrying the service's own status/code/message and must drive the stack to the terminal DELETE_FAILED status rather than remaining in progress — together with the S3 DeleteBucket validation that must answer 409 BucketNotEmpty for a bucket that still holds objects.
Traces: cloudformation__iam__lambda__logs__s3.serverless-remove-bucket-not-empty-blocks-stack-delete. Note for the fixer: this check drives real Serverless Framework v3 (npm install serverless@3.40.0, then `npx serverless deploy` / `npx serverless remove`) against the emulator before it asserts anything, and it is the only failure its service heading reports; if a re-replay shows the budget, not the emulator, ending the run, say so rather than inventing a defect.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 2765/3407 passed (81.2%). This is the only failing check under the report's `### cloudformation__iam__lambda__logs__s3` heading, and the report returns it with no owning issue and no blocking stub.

[mismatch] cloudformation__iam__lambda__logs__s3.serverless-remove-bucket-not-empty-blocks-stack-delete
  Error: Check timed out after 60.0s

No emulator response was captured: there is no traceback and no assertion frame, so nothing downstream of the deploy was graded.

Expected, as the check grades it (after `serverless deploy` of a service whose template adds a DataBucket, a PutObject of 'blocker.txt' into it, and `serverless remove`):
  - `serverless remove` exits non-zero.
  - DescribeStacks(<service>-dev).Stacks[0].StackStatus == 'DELETE_FAILED'.
  - Exactly one DescribeStackEvents entry with LogicalResourceId='DataBucket' and ResourceStatus='DELETE_FAILED', whose ResourceStatusReason parses as Resource handler returned message: "<message> (Service: <service>, Status Code: <status>, Request ID: ..., Extended Request ID: ...)" (RequestToken: ..., HandlerErrorCode: <handler>) with (message, service, status, handler) == ('The bucket you tried to delete is not empty', 'S3', '409', 'GeneralServiceException').
  - DeleteBucket(<data bucket>) == ('BucketNotEmpty', 'The bucket you tried to delete is not empty'); GetObject of 'blocker.txt' still reads the written marker.
  - GetBucketVersioning(<serverless deployment bucket>) == ('NoSuchBucket', 'The specified bucket does not exist').
  - After emptying the bucket, the retried DeleteStack reaches DELETE_COMPLETE and then: DescribeStacks -> ('ValidationError', 'Stack with id <stack> does not exist'); GetFunction -> ('ResourceNotFoundException', 'Function not found: arn:aws:lambda:<region>:<account>:function:<fn>'); GetRole -> ('NoSuchEntity', 'The role with name <role> cannot be found.'); GetBucketVersioning -> ('NoSuchBucket', 'The specified bucket does not exist'); DescribeLogStreams -> ('ResourceNotFoundException', 'The specified log group does not exist.').

Actual: none of the above was observed — the run ended on the 60 s cap with the blocked delete never reaching a terminal status. In the expected values above, the stack name, function ARN, role name, bucket names, request ids and request tokens are per-run values filling the templates; the fixed text, the status 409 and the codes/HandlerErrorCode are the requirement.

## Steps to Reproduce
1. In a temp dir, `npm install serverless@3.40.0`, write a handler plus a serverless.yml for service <name> (provider aws, runtime python3.12) whose `resources.Resources` adds a plain `DataBucket` of Type AWS::S3::Bucket, and point the Node SDK at the emulator (path-style S3).
2. `npx serverless deploy --stage dev`; expect exit 0 and read the stack <name>-dev resources with DescribeStackResources to get the physical ids of DataBucket, ServerlessDeploymentBucket, IamRoleLambdaExecution and HelloLogGroup.
3. PutObject(Bucket=<DataBucket>, Key='blocker.txt', Body=<marker>).
4. `npx serverless remove --stage dev`; expect a non-zero exit.
5. Poll DescribeStacks(<name>-dev) out of DELETE_IN_PROGRESS. AWS settles 'DELETE_FAILED'; the emulator does not reach a terminal status within the budget, and the check's 60 s cap fires here with no verdict.
6. DescribeStackEvents(<name>-dev): expect exactly one DELETE_FAILED event for LogicalResourceId 'DataBucket' whose ResourceStatusReason is the resource-handler message with message 'The bucket you tried to delete is not empty', Service 'S3', Status Code 409 and HandlerErrorCode 'GeneralServiceException'.
7. DeleteBucket(<DataBucket>) directly: expect 409 BucketNotEmpty 'The bucket you tried to delete is not empty', and GetObject(<DataBucket>, 'blocker.txt') still returns the marker. GetBucketVersioning(<ServerlessDeploymentBucket>) must be NoSuchBucket 'The specified bucket does not exist'.
8. Empty <DataBucket>, DeleteStack again and wait: expect DELETE_COMPLETE, then the five absence refusals listed in the evidence.
9. Re-replay to confirm: cloudformation__iam__lambda__logs__s3.serverless-remove-bucket-not-empty-blocks-stack-delete.
