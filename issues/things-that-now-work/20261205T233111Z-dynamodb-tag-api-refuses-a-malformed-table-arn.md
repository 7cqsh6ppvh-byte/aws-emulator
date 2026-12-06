Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-tag-api-resource-arn-validation-rejected
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-tag-api-resource-arn-validation-rejected dynamodb-tagging-and-resource-policy
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|TagResource|4xx->4xx|$.message
Issue-Key: dynamodb|UntagResource|4xx->4xx|$.message
Issue-Key: dynamodb|ListTagsOfResource|4xx->4xx|$.message
Issue-Commit: aa6a9223dbd7efe603614d23278af9f9819739db

# dynamodb: Tag API refuses a malformed table ARN with the generic invalid-parameter message (3 causes)

> _Note: this issue was identified against the code base at commit `aa6a9223dbd7efe603614d23278af9f9819739db`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
Three net-new root causes — one per DynamoDB tagging operation. Each refuses a syntactically well-formed DynamoDB table ARN whose table-name segment is invalid (shorter than the 3-character minimum DynamoDB table names must satisfy) with the right status and error code but the wrong message: the emulator emits its "not a DynamoDB resource arn" wording, which is the wording for an ARN that is not a DynamoDB resource at all, instead of AWS's invalid-TableArn wording.

Shared fault: one ResourceArn validator, used by all three tagging operations, has a single refusal message for every bad-ARN class. AWS distinguishes "this is not a DynamoDB ARN" from "this IS a DynamoDB table ARN but its resource part is not a usable table", and for the latter answers `Invalid TableArn: Invalid ResourceArn provided as input <resource-arn>`. Fixed text of that message: `Invalid TableArn: Invalid ResourceArn provided as input ` — the only variable part is the ARN exactly as the caller supplied it in ResourceArn. The emulator answers `One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <resource-arn>` (generic invalid-parameter-value prefix + a not-a-DynamoDB-resource clause).

Cause 1 of 3: TagResource. AWS: Smithy TagResource input ResourceArn -> ResourceArnString, @required, @length min 1 max 1283; the modelled per-operation errors are InternalServerError, InvalidEndpointException, LimitExceededException, ResourceInUseException, ResourceNotFoundException — ValidationException is an awsJson1.0 common error for DynamoDB and is not in the modelled list, so the message text is recorded behavior only. The recording shows HTTP 400, error code ValidationException, message `Invalid TableArn: Invalid ResourceArn provided as input <arn>`. Emulator: HTTP 400 and the same error code, message `One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>`. Why: a client that branches on refusal class treats a malformed-table-name ARN as "wrong service / wrong ARN kind" (a caller bug it reports and abandons) rather than "invalid TableArn" (an ARN it can correct), and any assertion on AWS's exact text fails even though status and code agree. Fix: the TagResource handler's ResourceArn validation in the DynamoDB service crate — the branch that rejects a dynamodb-namespace table ARN whose resource segment is not a valid table name must emit the Invalid TableArn message for that class instead of falling through to the generic invalid-parameter-value message. Traces: dynamodb-tag-api-resource-arn-validation-rejected#task#3.

Cause 2 of 3: UntagResource. AWS: Smithy UntagResource input ResourceArn -> ResourceArnString, @required, @length min 1 max 1283; same modelled error set, so the text is recorded behavior only. The recording shows the identical refusal tuple — HTTP 400, ValidationException, `Invalid TableArn: Invalid ResourceArn provided as input <arn>`. Emulator: HTTP 400, ValidationException, the generic `One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <arn>`. Why: as Cause 1, on the untag path — a tag-removal retry loop that keys off the message cannot tell a correctable ARN from a non-DynamoDB one. Fix: the UntagResource handler's ResourceArn validation (or the shared ARN validator all three operations call, so the class distinction is made once). Traces: dynamodb-tag-api-resource-arn-validation-rejected#task#7.

Cause 3 of 3: ListTagsOfResource. AWS: Smithy ListTagsOfResource input ResourceArn -> ResourceArnString, @required, @length min 1 max 1283; modelled errors InternalServerError, InvalidEndpointException, ResourceNotFoundException — text recorded behavior only. The recording shows HTTP 400, ValidationException, `Invalid TableArn: Invalid ResourceArn provided as input <arn>`. Emulator: HTTP 400, ValidationException, the generic not-a-DynamoDB-resource-arn message. Why: as Cause 1, on the read path, where tooling that enumerates tags across resources uses the message to decide whether to skip an ARN or fail the run. Fix: the ListTagsOfResource handler's ResourceArn validation / the shared validator. Traces: dynamodb-tag-api-resource-arn-validation-rejected#task#11, dynamodb-tagging-and-resource-policy#task#16.

Related but not covering: open issue 20261205T181219Z-dynamodb-ec2-dynamodb-tagresource-with-another-region-s-table-arn.md reports the SAME wrong message from the SAME validator for a different trigger (a valid table ARN belonging to another Region) and only for TagResource. It is grounded in a behavioral check, carries no replay key for these wire steps, and says nothing about UntagResource, ListTagsOfResource or the malformed-table-name class, so these three causes must be closed on their own evidence; a fixer should expect one shared validator change to settle both issues.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout. Three verdict=mismatch clusters, expected_status 400 / actual_status 400, divergence confined to $.message; no stub_path, no owned_by owner on any of them.

Cause 1 — dynamodb-tag-api-resource-arn-validation-rejected#task#3, TagResource:
  expected $.message: 'Invalid TableArn: Invalid ResourceArn provided as input arn:aws:dynamodb:us-west-2:000000000000:table/ab'
  actual   $.message: 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: arn:aws:dynamodb:us-west-2:000000000000:table/ab'

Cause 2 — dynamodb-tag-api-resource-arn-validation-rejected#task#7, UntagResource: same expected/actual pair.

Cause 3 — dynamodb-tag-api-resource-arn-validation-rejected#task#11 (cluster also contains dynamodb-tagging-and-resource-policy#task#16), ListTagsOfResource: same expected/actual pair.

Message anatomy: fixed text 'Invalid TableArn: Invalid ResourceArn provided as input ' followed by the ResourceArn taken verbatim from the request. The partition, region, account id and the two-character table name in the ARN above are the fixture's request values filling that slot — they are not part of the requirement. HTTP status (400) and error code (ValidationException) already agree; only the message diverges.

## Steps to Reproduce
1. Call TagResource with Tags=[{Key:k,Value:v}] and ResourceArn set to a well-formed dynamodb table ARN whose table-name segment is shorter than DynamoDB's 3-character minimum, e.g. arn:aws:dynamodb:<region>:<account>:table/ab.
2. Observe the refusal: AWS answers HTTP 400 ValidationException with message 'Invalid TableArn: Invalid ResourceArn provided as input <the arn you sent>'; the emulator answers HTTP 400 ValidationException with 'One or more parameter values were invalid: Provided Arn is not a DynamoDB resource arn: <the arn you sent>'.
3. Repeat with UntagResource (TagKeys=[k]) and the same ResourceArn — same divergence.
4. Repeat with ListTagsOfResource and the same ResourceArn — same divergence.
