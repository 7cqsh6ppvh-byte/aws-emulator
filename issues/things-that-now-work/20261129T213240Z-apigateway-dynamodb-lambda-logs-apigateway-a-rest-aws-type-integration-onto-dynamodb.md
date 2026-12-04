Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__dynamodb__lambda__logs.apigw-dynamodb-batch-write-integration-positive
Issue-Key: apigateway__dynamodb__lambda__logs.apigw-dynamodb-batch-write-integration-positive|run#16|AssertionError|assert "Item" in got_a, f"batch item {id_a!r} was not written by the API Gateway integration"
Issue-Commit: 5017cea16dca06bfe28405f03dafcc775cc5d1cc

# apigateway: a REST `AWS`-type integration onto dynamodb:BatchWriteItem answers 200 from TestInvokeMethod but writes nothing to the table

> _Note: this issue was identified against the code base at commit `5017cea16dca06bfe28405f03dafcc775cc5d1cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestInvokeMethod

## Description
Cause 1 of 1: an API Gateway REST method whose integration is `type: AWS` pointed at the DynamoDB BatchWriteItem action is executed as a no-op — the integration request mapping template is accepted and a 200 is returned, but no backing DynamoDB call is ever issued.

AWS: Smithy (apigateway) PutIntegration takes `type` AWS with `uri` of the form arn:aws:apigateway:<region>:dynamodb:action/BatchWriteItem and `credentials` set to a role that apigateway.amazonaws.com may assume and that holds dynamodb:BatchWriteItem on the target table; `requestTemplates` renders the integration request body from the client body. TestInvokeMethod (GET /restapis/{restApiId}/resources/{resourceId}/methods/{httpMethod}) executes the method exactly as a deployed stage would and answers `status`, `body`, `log` and `latency`. For an AWS-type integration AWS signs and issues the named action with the integration credentials, so a 200 from the method means the DynamoDB write happened: every item named by a PutRequest in the rendered RequestItems document is subsequently readable with GetItem, with the attribute values the template produced. The rule is the requirement; the concrete key names and attribute values in any one run come from the request body and are not part of it.

Emulator: TestInvokeMethod answers status 200 with a body (the check's poll for status==200 is satisfied), yet GetItem on the table returns no `Item` for any of the keys the request template wrote. The check fails with `AssertionError: batch item '<id>' was not written by the API Gateway integration`, where the quoted id is a per-run generated name, not a requirement. The rendered RequestItems document is never dispatched to DynamoDB, so the AWS-type integration is a success-shaped stub.

Why: the REST-API-as-DynamoDB-service-proxy pattern is the canonical use of an AWS-type integration. A client gets 200 OK for a batch write and believes the items landed; every later read sees nothing. This is silent data loss, not a visible failure, so a caller has no signal to retry.

Fix: the apigateway execute-api / TestInvokeMethod integration dispatcher for `type: AWS` — the component that renders `requestTemplates`, assumes `credentials`, and signs and issues the AWS action named by the integration `uri`. The 200 must come from the backing action's answer, not be synthesised ahead of it.

Traces: the failing check below. The open issue 20261029T180026Z-apigateway-dynamodb-lambda-logs-4-of-the-9-causes-remain-open.md describes the REST `AWS` DynamoDB integration in the same service group, but the replay report does not mark this check as owned by it, so it is filed separately and that issue is named here for cross-reference.

## Evidence
Expected (AWS): TestInvokeMethod on POST /batch answers status 200, and afterwards dynamodb:GetItem for each `id` key written by the request mapping template returns an `Item` whose `value` attribute is the value the template rendered from the request body (three items from one call, in this check).

Actual (emulator): TestInvokeMethod answers status 200, but GetItem for every key returns a response with no `Item` member. Replay detail:
  File "check_apigateway__dynamodb__lambda__logs_apigw_dynamodb_batch_write_integration_positive.py", line 66, in run
    assert "Item" in got_a, f"batch item {id_a!r} was not written by the API Gateway integration"
  AssertionError: batch item 'sim2real-batch-a-5f612b3395bb' was not written by the API Gateway integration
(the id is a per-run generated name; the requirement is that the items the template named exist.)

## Steps to Reproduce
1. CreateTable with HASH key `id` (S), PAY_PER_REQUEST, and wait for ACTIVE.
2. CreateRole trusting apigateway.amazonaws.com with dynamodb:BatchWriteItem on that table's ARN.
3. CreateRestApi; PutMethod POST on a `batch` resource; PutIntegration with type=AWS, integrationHttpMethod=POST, uri=arn:aws:apigateway:<region>:dynamodb:action/BatchWriteItem, credentials=<role arn>, and a requestTemplates entry that renders {"RequestItems": {"<table>": [ {"PutRequest": {"Item": {"id": {"S": "$item.id"}, "value": {"S": "$item.value"}}}} ... ]}} by #foreach over $input.path('$.items'); PutIntegrationResponse/PutMethodResponse for 200.
4. TestInvokeMethod with body {"items": [{"id": A, "value": "one"}, {"id": B, "value": "two"}, {"id": C, "value": "three"}] } and Content-Type application/json; observe status 200.
5. GetItem the table for keys A, B and C — each response has no `Item`.
