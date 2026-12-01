Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__iotsitewise.cfn-iotsitewise-asset-model-invalid-attribute-default-value-rejected
Issue-Key: cloudformation__iotsitewise.cfn-iotsitewise-asset-model-invalid-attribute-default-value-rejected|run#20|AssertionError|assert status == "ROLLBACK_COMPLETE", (
Issue-Commit: b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f

# cloudformation + iotsitewise: an AWS::IoTSiteWise::AssetModel whose attribute DefaultValue does not match its INTEGER DataType is accepted — the stack reaches CREATE_COMPLETE instead of rolling back with the IoT SiteWise refusal

> _Note: this issue was identified against the code base at commit `b62be638b4c53dfa96eb24ee2bd0bc15fb9ea30f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAssetModel

## Description
ONE net-new root cause for this service heading.

Cause 1 of 1: an asset model whose attribute property declares DataType INTEGER while its Attribute.DefaultValue is a non-numeric string is created instead of refused, so the stack reaches CREATE_COMPLETE where AWS rolls it back.
Failing check: cloudformation__iotsitewise.cfn-iotsitewise-asset-model-invalid-attribute-default-value-rejected (1 check).

AWS: Smithy (iotsitewise, com.amazonaws.iotsitewise#AWSIoTSiteWise): CreateAssetModel is POST /asset-models (hostPrefix api., success code 202) with input {assetModelName required @length 1-256, assetModelType, assetModelProperties: AssetModelPropertyDefinitions, ...} and modeled errors ConflictingOperation(409), InternalFailure(500), InvalidRequest(400), LimitExceeded(410), ResourceAlreadyExists(409), ResourceNotFound(404), Throttling(429). An attribute property definition whose Attribute.DefaultValue is not of the property's declared DataType is refused with InvalidRequestException (HTTP 400). The message text is recorded behavior only: `Property <PropertyName> Attribute default value is not the expected type.` — fixed text `Property ` + ` Attribute default value is not the expected type.` with the offending property's Name taken from the request. Through CloudFormation the resource create fails and the stack settles ROLLBACK_COMPLETE, with the AssetModel resource's CREATE_FAILED ResourceStatusReason `Resource handler returned message: "Property <PropertyName> Attribute default value is not the expected type. (Service: IoTSiteWise, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)`, and the rejected model never appears in ListAssetModels.
Emulator: the identical template (differing from a passing positive control only in DataType: STRING -> INTEGER) is accepted: the stack reaches CREATE_COMPLETE, so neither the 400 InvalidRequest refusal nor the ROLLBACK_COMPLETE outcome nor the handler reason exists, and a model whose attribute default value contradicts its declared type is persisted.
Why: a client relying on AWS's behavior uses the stack outcome as its type check — AWS refuses the bad model at create time and leaves nothing behind. Here the deploy "succeeds", so an asset model with an integer-typed attribute defaulted to a non-numeric string becomes live; every later consumer of that property reads a value of the wrong type, and the template error is discovered far from the deploy that introduced it.
Fix: the IoT SiteWise CreateAssetModel handler's validation of each AssetModelProperty's Attribute.DefaultValue against its DataType (and the CloudFormation AWS::IoTSiteWise::AssetModel handler that must surface that 400 as a resource failure so the stack rolls back).
Traces: cloudformation__iotsitewise.cfn-iotsitewise-asset-model-invalid-attribute-default-value-rejected.

## Evidence
One replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1492/2813 passed (53.0%), 765 mismatched, 556 errored, 0 skipped, bootstrap_signal false. cloudformation answers; this is the only net-new failure under the cloudformation__iotsitewise heading.

[mismatch] cloudformation__iotsitewise.cfn-iotsitewise-asset-model-invalid-attribute-default-value-rejected
  check_cloudformation__iotsitewise_cfn_iotsitewise_asset_model_invalid_attribute_default_value_rejected.py:237 in run
  assert status == 'ROLLBACK_COMPLETE'
  AssertionError: expected the bad model to roll the stack back, got 'CREATE_COMPLETE'

The positive control in the same check PASSED: the same template with DataType STRING deploys and reads back ('Operator', 'STRING', 'not-a-number'). Only the INTEGER variant diverges.

Template (the sole difference is DataType):
  AssetModel: Type: AWS::IoTSiteWise::AssetModel
    AssetModelName: !Sub '${AWS::StackName}-model'
    AssetModelProperties:
      - LogicalId: OperatorAttr
        Name: Operator
        DataType: INTEGER            # STRING in the control
        Type: { TypeName: Attribute, Attribute: { DefaultValue: not-a-number } }

Expected (AWS): stack ROLLBACK_COMPLETE; the AssetModel's CREATE_FAILED ResourceStatusReason parses to message 'Property Operator Attribute default value is not the expected type. (Service: IoTSiteWise, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)' with HandlerErrorCode 'InvalidRequest'; the model is absent from ListAssetModels while the control's model is present. Fixed text: 'Property ' + ' Attribute default value is not the expected type.'; 'Operator' is the request's property Name; the request id, attempt count and token are per-run.
Actual (emulator): stack status 'CREATE_COMPLETE' — no refusal, no rollback, no handler reason, and the invalid model is created.

Model grounding — smithy_query on services/service-com-amazonaws-iotsitewise-awsiotsitewise/smithy-model/com-amazonaws-iotsitewise-awsiotsitewise.json: CreateAssetModel http {POST /asset-models, code 202}, endpoint hostPrefix 'api.', errors include InvalidRequestException with httpError 400; no message text is modeled, so the sentence above is recorded behavior only.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1.
2. Positive control (must keep passing): CreateStack with one AWS::IoTSiteWise::AssetModel whose single AssetModelProperties entry is {LogicalId: OperatorAttr, Name: Operator, DataType: STRING, Type: {TypeName: Attribute, Attribute: {DefaultValue: not-a-number}}}. Expected and observed: CREATE_COMPLETE, and DescribeAssetModel reports ('Operator','STRING','not-a-number').
3. The defect: CreateStack with the same template and only DataType changed to INTEGER, then poll DescribeStacks until the stack is terminal.
   Expected: StackStatus 'ROLLBACK_COMPLETE'.
   Observed: StackStatus 'CREATE_COMPLETE'.
4. Read DescribeStackEvents(StackName=<that stack>) for the AssetModel resource.
   Expected: a CREATE_FAILED row with ResourceStatusReason 'Resource handler returned message: "Property Operator Attribute default value is not the expected type. (Service: IoTSiteWise, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)'.
   Observed: no such row; the resource reached CREATE_COMPLETE.
5. Direct-path check: call iotsitewise.CreateAssetModel(assetModelName='t-<unique>', assetModelProperties=[{name:'Operator', dataType:'INTEGER', type:{attribute:{defaultValue:'not-a-number'}}}]).
   Expected: HTTP 400 InvalidRequestException with that message. Observed: the model is created.
6. Re-replay cloudformation__iotsitewise.cfn-iotsitewise-asset-model-invalid-attribute-default-value-rejected; the check also asserts the exact handler reason and that the rejected model is absent from ListAssetModels, both of which are unreached today.
