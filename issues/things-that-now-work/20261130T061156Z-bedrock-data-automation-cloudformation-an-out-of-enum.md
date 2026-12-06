Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-data-automation__cloudformation.deploy-blueprint-invalid-type-enum-rejected
Issue-Key: bedrock-data-automation__cloudformation.deploy-blueprint-invalid-type-enum-rejected|run#18|AssertionError|assert rows == [
Issue-Commit: f370e2db4a9f7c0e73e164ea7246a4c3eedfe53f

# bedrock-data-automation__cloudformation: an out-of-enum AWS::Bedrock::Blueprint Type rolls the stack back but records no VALIDATION_ERROR operation event, so DescribeEvents reports nothing about the offending property

> _Note: this issue was identified against the code base at commit `f370e2db4a9f7c0e73e164ea7246a4c3eedfe53f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEvents

## Description
=== Cause 1 of 1: a resource-property enum violation produces no VALIDATION_ERROR operation event ===

AWS: when a template property's value is outside the resource type's schema enum, CloudFormation refuses it during early property validation — before the underlying service is ever called — rolls the stack back, and records exactly one operation event for the offending logical resource. DescribeEvents(StackName=<stack>) returns an OperationEvents entry with EventType=VALIDATION_ERROR, LogicalResourceId = the offending logical id, ValidationName=PROPERTY_VALIDATION, ValidationStatus=FAILED, ValidationFailureMode=FAIL, ValidationPath = the JSON pointer into the template (/Resources/<LogicalId>/Properties/<Path...>) and ValidationStatusReason worded from the schema as `<value> is not a valid enum value. Supported values: [<v1>, <v2>, ...]`. Smithy (cloudformation): OperationEvent declares EventType, LogicalResourceId, ValidationName, ValidationStatus, ValidationStatusReason, ValidationFailureMode and ValidationPath, and DescribeEvents returns OperationEvents. Smithy (bedrock-data-automation): Blueprint.type targets enum Type with values [DOCUMENT, IMAGE, AUDIO, VIDEO], so `TEXT` is out of enum and the AWS::Bedrock::Blueprint schema's Type enum is that same set. For this template the reason is `TEXT is not a valid enum value. Supported values: [DOCUMENT, IMAGE, AUDIO, VIDEO]` at ValidationPath `/Resources/Blueprint/Properties/Type`. Fixed text: ` is not a valid enum value. Supported values: [`, `, ` separators, `]`; variable parts: the rejected value taken from the request, the schema's supported-value list, the logical id and the property pointer. Recorded behavior only for the exact event shape.

Emulator: the stack is correctly refused — it reaches ROLLBACK_COMPLETE — but DescribeEvents(StackName=<stack>)["OperationEvents"] contains no entry with EventType == "VALIDATION_ERROR" at all. The check's row projection over those events yields `[]` (AssertionError: validation rows []), so none of ValidationName, ValidationStatus, ValidationFailureMode, ValidationStatusReason or ValidationPath can be read back for the rejected property.

Why: a client cannot learn WHICH property of WHICH resource its template got wrong, nor which values are accepted. Deploy tooling and CI that surface CloudFormation's property-validation events to a developer show an empty list and can only report that the stack rolled back, turning a precisely diagnosable enum typo into an opaque failure.

Fix: the CloudFormation stack-operation event recorder and its resource-schema property validation — emit a VALIDATION_ERROR operation event (carrying ValidationName=PROPERTY_VALIDATION, ValidationStatus, ValidationFailureMode, ValidationPath and the schema-worded ValidationStatusReason) whenever the property check refuses a value, and project it through DescribeEvents.

Related but NOT covering this: open issue 20261127T173710Z-cloudformation-iam-lambda-cloudformation-a-template-property-violating-a-resource-schema.md reports the same missing event class for a NUMERIC ceiling (AWS::Lambda::Function DurableConfig.ExecutionTimeout) under a different service heading and a different check; this check exercises the enum-refusal wording on AWS::Bedrock::Blueprint and is not carried by that issue's replay key. Open issue 20261129T044439Z-cloudformation-stack-and-operation-event-streams-diverge-in.md concerns ordering/EventType/ResourceProperties of the event streams, not the absence of validation events.

Traces: bedrock-data-automation__cloudformation.deploy-blueprint-invalid-type-enum-rejected.

## Evidence
From one replay of the behavioral suite (service heading `### bedrock-data-automation__cloudformation`, 2/3 passed).

[mismatch] bedrock-data-automation__cloudformation.deploy-blueprint-invalid-type-enum-rejected
  File "check_bedrock_data_automation__cloudformation_deploy_blueprint_invalid_type_enum_rejected.py", line 191, in run
    assert rows == [...]
  AssertionError: validation rows []

The check builds rows from `cfn.describe_events(StackName=<bad stack>)["OperationEvents"]`, keeping entries with `EventType == "VALIDATION_ERROR"` and projecting
  (LogicalResourceId, ValidationName, ValidationStatus, ValidationFailureMode, ValidationStatusReason, ValidationPath)

Expected (one row):
  ("Blueprint", "PROPERTY_VALIDATION", "FAILED", "FAIL",
   "TEXT is not a valid enum value. Supported values: [DOCUMENT, IMAGE, AUDIO, VIDEO]",
   "/Resources/Blueprint/Properties/Type")

Actual: [] — no VALIDATION_ERROR operation event exists.

Everything else in the check passed: the positive control (Type=DOCUMENT) stack reached CREATE_COMPLETE and the blueprint read back correctly through bedrock-data-automation ListBlueprints/GetBlueprint, and the bad stack reached ROLLBACK_COMPLETE as required. Only the validation event stream is empty.

## Steps to Reproduce
1. CreateStack with a single `AWS::Bedrock::Blueprint` resource, logical id `Blueprint`, Properties `{BlueprintName: <unique name>, Type: "DOCUMENT", Schema: <a valid JSON-schema document>}`, and one Output `BlueprintArn: {"Ref": "Blueprint"}`. Wait for CREATE_COMPLETE (control — this already works).
2. CreateStack with the same template but `Type: "TEXT"` (outside the resource schema's enum [DOCUMENT, IMAGE, AUDIO, VIDEO]).
3. Poll DescribeStacks until terminal: the stack reaches ROLLBACK_COMPLETE, as required.
4. Call `DescribeEvents(StackName=<that stack id>)` (paginated) and filter `OperationEvents` for `EventType == "VALIDATION_ERROR"`. Exactly one event is required, with LogicalResourceId `Blueprint`, ValidationName `PROPERTY_VALIDATION`, ValidationStatus `FAILED`, ValidationFailureMode `FAIL`, ValidationPath `/Resources/Blueprint/Properties/Type` and ValidationStatusReason `TEXT is not a valid enum value. Supported values: [DOCUMENT, IMAGE, AUDIO, VIDEO]`.
   Observed: the filtered list is empty — no validation events are recorded for the operation.
