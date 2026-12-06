Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__ec2.ddb-ltr-tag-resource-with-another-regions-table-arn-rejected
Issue-Key: dynamodb__ec2.ddb-ltr-tag-resource-with-another-regions-table-arn-rejected|run#17|AssertionError|assert got == want, f"TagResource in {primary} with the {secondary} table's ARN answered {got!r}, expected {want!r}"
Issue-Commit: 2c055b736f3dd268d4939bc0b531b3d16a047dd6

# dynamodb: TagResource with another Region's table ARN answers the wrong ValidationException message

> _Note: this issue was identified against the code base at commit `2c055b736f3dd268d4939bc0b531b3d16a047dd6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
One net-new root cause.

Cause 1 of 1: DynamoDB TagResource, sent to one Region with a table ARN belonging to a different (enabled) Region, is refused with the correct error code but an emulator-authored message that does not match AWS's wording for this refusal class.

AWS: TagResource takes a required ResourceArn (Smithy: TagResource input member ResourceArn -> ResourceArnString, @required, @length min 1 max 1283; the operation's modeled errors are InternalServerError, InvalidEndpointException, LimitExceededException, ResourceInUseException, ResourceNotFoundException — ValidationException is a protocol/common error for awsJson1.0 DynamoDB and is not in the modeled per-operation list, so the message text is recorded behavior only). The recording shows AWS refusing a cross-Region ResourceArn with HTTP 400, error code `ValidationException`, and the message `Invalid TableArn: Invalid ResourceArn provided as input <resource-arn>`. Fixed text: `Invalid TableArn: Invalid ResourceArn provided as input `; the single variable part is the ARN exactly as the caller supplied it in ResourceArn. The refusal is region-scoped: the same TagResource call issued against the ARN's own Region succeeds and the tag becomes visible, and the refused call must tag neither the foreign table nor the same-named table at the endpoint it reached.

Emulator: same error code (`ValidationException`) and status, but the message is `One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <resource-arn>` — the generic "one or more parameter values were invalid" prefix plus a "not a DynamoDB resource arn" clause. That is the wording for an ARN that is not a DynamoDB resource at all, not for a DynamoDB table ARN that is valid but belongs to another Region. The emulator therefore mis-classifies a cross-Region ARN as a malformed/non-DynamoDB ARN.

Why: a client that distinguishes refusal classes by message — cross-Region misrouting (retry against the right endpoint) versus a genuinely non-DynamoDB ARN (a caller bug) — takes the wrong branch. Tests and tooling that assert AWS's exact `Invalid TableArn: Invalid ResourceArn provided as input ...` text fail against the emulator even though the code and status agree, so the emulator cannot be used to validate cross-Region tagging error handling.

Fix: the TagResource handler's ResourceArn validation in the DynamoDB service crate — the branch that rejects an ARN whose Region segment differs from the endpoint's Region must emit the `Invalid TableArn: Invalid ResourceArn provided as input <arn>` message for that class instead of falling through to the generic invalid-parameter-value message. The pre-existing region-scoping behavior (foreign ARN refused, own-Region call accepted) is correct and should be preserved.

Traces: dynamodb__ec2.ddb-ltr-tag-resource-with-another-regions-table-arn-rejected — the check tags the foreign table successfully in its own Region (positive control passes), then asserts the refusal tuple for the cross-Region call and sees ('ValidationException', 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>') where AWS returns ('ValidationException', 'Invalid TableArn: Invalid ResourceArn provided as input <arn>').

## Evidence
Check dynamodb__ec2.ddb-ltr-tag-resource-with-another-regions-table-arn-rejected, assertion in check_dynamodb__ec2_ddb_ltr_tag_resource_with_another_regions_table_arn_rejected.py line 45:

AssertionError: TagResource in us-west-2 with the us-east-1 table's ARN answered ('ValidationException', 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: arn:aws:dynamodb:us-east-1:<account>:table/<table-name>'), expected ('ValidationException', 'Invalid TableArn: Invalid ResourceArn provided as input arn:aws:dynamodb:us-east-1:<account>:table/<table-name>')

Expected (AWS): HTTP 400, code ValidationException, message 'Invalid TableArn: Invalid ResourceArn provided as input <arn>' (fixed text 'Invalid TableArn: Invalid ResourceArn provided as input ' + the ResourceArn from the request).
Actual (emulator): HTTP 400, code ValidationException, message 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>'.
The error code and status agree; only the message diverges. Account id, table name and Region in the ARN are per-run values that fill the template, not part of it.

## Steps to Reproduce
1. In Region B (e.g. us-east-1) create a DynamoDB table NAME and wait for ACTIVE; note its TableArn.
2. In Region A (e.g. us-west-2) create a table with the same NAME and wait for ACTIVE.
3. Positive control: call TagResource against Region B with the Region-B TableArn and a tag; ListTagsOfResource in Region B shows the tag (this passes).
4. Call TagResource against the Region A endpoint passing the Region-B TableArn.
5. Observe the error: AWS answers ValidationException 'Invalid TableArn: Invalid ResourceArn provided as input <arn>'; the emulator answers ValidationException 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>'.
