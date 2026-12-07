Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-model-schema-type-rejected
Issue-Key: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-model-schema-type-rejected|run#10|AssertionError|assert status == "ROLLBACK_COMPLETE", f"rejected stack ended {status!r}"
Issue-Commit: 55b49505570b3fbb1cfe97d232a757931f3e292e

# apigatewayv2__cloudformation: a stack whose AWS::ApiGatewayV2::Model Schema is a JSON string reaches CREATE_COMPLETE instead of failing property validation and rolling back

> _Note: this issue was identified against the code base at commit `55b49505570b3fbb1cfe97d232a757931f3e292e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: CloudFormation does not type-check the AWS::ApiGatewayV2::Model Schema property, so a template that AWS refuses before provisioning anything is deployed successfully.
Failing check: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-model-schema-type-rejected.
AWS: the AWS::ApiGatewayV2::Model resource's Schema property is a JSON object (the model's JSON-Schema document), not a string. A template that supplies it as a JSON-encoded string fails CloudFormation's early property validation: the stack never provisions the resources, it ends in ROLLBACK_COMPLETE, and DescribeEvents reports one VALIDATION_ERROR OperationEvent for the offending resource with ValidationName 'PROPERTY_VALIDATION', ValidationStatus 'FAILED', ValidationFailureMode 'FAIL', ValidationStatusReason 'Property [Schema] expected type: JSONObject, found: String' and ValidationPath '/Resources/Model/Properties/Schema'. In that reason the fixed text is 'Property [' ... '] expected type: JSONObject, found: String' with the property name taken from the template, and the path is the template path of the offending property; the logical id ('Model' here) is the template's own. Because validation precedes provisioning, the sibling AWS::ApiGatewayV2::Api is never created — GetApis must not list an API with the refused stack's Api name. Recorded behavior only for the exact event wording. Control: the identical template with Schema given as a JSON object reaches CREATE_COMPLETE, and GetModels returns the model with ContentType 'application/json' and the schema round-tripped.
Emulator: the bad stack reaches CREATE_COMPLETE — the string-valued Schema is accepted, no VALIDATION_ERROR event is emitted, no rollback occurs, and the stack's Api/Model are provisioned (the check fails at its first assertion, 'rejected stack ended CREATE_COMPLETE', so the absent-Api and validation-row assertions are unreached).
Why: a client relying on CloudFormation to reject a mistyped property gets the opposite outcome — a malformed Model is deployed and reads back as if it were valid, an infrastructure test that asserts the template is refused (ROLLBACK_COMPLETE plus the PROPERTY_VALIDATION event) passes nothing against the emulator, and the operator never sees the diagnostic that names the property and its expected type. Worse, the resources AWS would never have created exist, so cleanup and drift reasoning diverge too.
Fix: the CloudFormation resource-property validation for AWS::ApiGatewayV2::Model (the template/property type-check stage that runs before provisioning and feeds DescribeEvents' VALIDATION_ERROR rows) — a non-object Schema must fail PROPERTY_VALIDATION with the FAIL failure mode, record the reason and the '/Resources/<LogicalId>/Properties/Schema' path, and drive the stack to ROLLBACK_COMPLETE without creating the stack's other resources.
Traces: apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-model-schema-type-rejected (check line 189: AssertionError: rejected stack ended 'CREATE_COMPLETE').

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 377/403 passed (93.5%). Service apigatewayv2__cloudformation 22/25 (88%), 3 failed; two of them are OWNED by existing issues, this one is unowned (no ALREADY FILED / OWNED marker).

[mismatch] apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-model-schema-type-rejected
  check_apigatewayv2__cloudformation_deploy_apigatewayv2_cfn_model_schema_type_rejected.py line 189:
    assert status == 'ROLLBACK_COMPLETE', f'rejected stack ended {status!r}'
    AssertionError: rejected stack ended 'CREATE_COMPLETE'

Template under test (names are per-run unique values, not requirements):
  Resources.Api  = AWS::ApiGatewayV2::Api  {Name: <api name>, ProtocolType: 'WEBSOCKET', RouteSelectionExpression: '$request.body.action'}
  Resources.Model = AWS::ApiGatewayV2::Model {ApiId: {Ref: Api}, Name: <model name>, ContentType: 'application/json',
                      Schema: json.dumps({'$schema':'http://json-schema.org/draft-04/schema#','type':'object'})  <-- a String, not a JSONObject}

Expected (AWS): DescribeStacks StackStatus 'ROLLBACK_COMPLETE'; DescribeEvents OperationEvents contains exactly one EventType 'VALIDATION_ERROR' row =
  (LogicalResourceId 'Model', ValidationName 'PROPERTY_VALIDATION', ValidationStatus 'FAILED', ValidationFailureMode 'FAIL',
   ValidationStatusReason 'Property [Schema] expected type: JSONObject, found: String', ValidationPath '/Resources/Model/Properties/Schema');
  and apigatewayv2 GetApis lists no API with the refused stack's Api name.
Actual (emulator): StackStatus 'CREATE_COMPLETE' — the mistyped property is accepted, no validation event is produced and the stack's resources are provisioned.

Positive control in the same check (the same template with Schema as a JSON object reaching CREATE_COMPLETE and reading back through GetApis/GetModels) is unreached because the negative leg fails first.

## Steps to Reproduce
1. git_clone(), then run_behavioral_suite(); the failure is listed under '### apigatewayv2__cloudformation' with no OWNED/ALREADY FILED marker.
2. By hand: cloudformation CreateStack with a template whose Resources.Model is an AWS::ApiGatewayV2::Model referencing a sibling AWS::ApiGatewayV2::Api, with ContentType 'application/json' and Schema supplied as a JSON-encoded STRING (json.dumps of {'$schema':'http://json-schema.org/draft-04/schema#','type':'object'}).
3. Poll DescribeStacks(StackName=<StackId>) to a terminal status.
   Expected: 'ROLLBACK_COMPLETE'.
   Actual: 'CREATE_COMPLETE'.
4. DescribeEvents(StackName=<StackId>) and filter EventType == 'VALIDATION_ERROR'.
   Expected: one row — LogicalResourceId 'Model', ValidationName 'PROPERTY_VALIDATION', ValidationStatus 'FAILED', ValidationFailureMode 'FAIL', ValidationStatusReason 'Property [Schema] expected type: JSONObject, found: String', ValidationPath '/Resources/Model/Properties/Schema'.
   Actual: no such row.
5. apigatewayv2 GetApis: expected to list no API with the refused stack's Api name; actual, the API exists because the stack was provisioned.
6. Control that must keep passing: the same template with Schema as a JSON object reaches CREATE_COMPLETE and GetModels returns ContentType 'application/json' with the schema round-tripped.
7. Replay apigatewayv2__cloudformation.deploy-apigatewayv2-cfn-model-schema-type-rejected.
