Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ssm.deploy-ssm-opsitem-via-cloudformation-then-lifecycle cloudformation__ssm.deploy-ssm-service-setting-unknown-setting-id-rejected-then-round-trip-and-reset cloudformation__ssm.deploy-ssmquicksetup-lifecycleautomation-missing-automation-document-rejected cloudformation__ssm.deploy-ssmquicksetup-lifecycleautomation-round-trip-then-update-and-delete
Issue-Key: cloudformation__ssm.deploy-ssm-opsitem-via-cloudformation-then-lifecycle|run#23|AssertionError|raise AssertionError(f"OpsItem {item_id} still answers after the stack delete")
Issue-Key: cloudformation__ssm.deploy-ssm-service-setting-unknown-setting-id-rejected-then-round-trip-and-reset|failed_reason#9|AssertionError|assert len(rows) == 1, f"expected one {status} row for {logical_id}, got {rows!r}"
Issue-Key: cloudformation__ssm|CreateStack|ValidationError
Issue-Commit: f422e20124eed00372e0e03e13da3380aa5cfb0e

# cloudformation__ssm: 3 causes — a deleted stack leaves its AWS::SSM::OpsItem alive, a rolled-back AWS::SSM::ServiceSetting emits no CREATE_FAILED resource event, and AWS::SSMQuickSetup::LifecycleAutomation is an unrecognized resource type

> _Note: this issue was identified against the code base at commit `f422e20124eed00372e0e03e13da3380aa5cfb0e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Three net-new root causes in the CloudFormation↔SSM resource providers. All three are grounded in failing behavioral checks listed under the `cloudformation__ssm` heading of the replay report. None is covered by an open issue; the nearest neighbours are 20261122T095236Z-cloudformation-ssm-quicksetup-a-quick-setup-configuration-manager.md and 20261130T135731Z-cloudformation-ssm-quicksetup-both-quick-setup-cloudformation-estates.md (they concern AWS::SSMQuickSetup::ConfigurationManager estates, not the resource-type registry gap below), and 20261126T215013Z-cloudformation-ssm-cloudformation-a-failed-resource-provider-call-s-create.md (a different failing-provider check).

Cause 1 of 3: deleting a stack that owns an AWS::SSM::OpsItem does not delete the OpsItem.
AWS: the AWS::SSM::OpsItem provider's delete handler removes the item, so after the stack reaches DELETE_COMPLETE a GetOpsItem on that OpsItemId is refused. Smithy (com-amazonaws-ssm-amazonssm): GetOpsItem declares error OpsItemNotFoundException, errorKind client, HTTP 400; the recorded refusal body is error code `OpsItemNotFoundException` with message `OpsItem not found. (Service: AmazonSSM; Status Code: 400; Error Code: OpsItemNotFoundException; Request ID: <id>; Proxy: null)` — fixed text is everything except the request id, which comes from the call.
Emulator: the stack delete succeeds, but GetOpsItem on the item the stack created still answers 200 with the OpsItem (`AssertionError: OpsItem <oi-...> still answers after the stack delete`).
Why: a client that tears down a stack keeps a live, billable, searchable OpsItem per deploy; a later DescribeOpsItems/GetOpsItem that a client expects to be refused succeeds, and re-deploying the same template accumulates duplicates.
Fix: the AWS::SSM::OpsItem resource provider's delete handler in the CloudFormation resource-provider layer (it must call through to SSM's OpsItem state), and SSM's GetOpsItem handler must refuse a deleted item with OpsItemNotFoundException.
Traces: cloudformation__ssm.deploy-ssm-opsitem-via-cloudformation-then-lifecycle.

Cause 2 of 3: a resource whose provider call was refused rolls the stack back without ever emitting a CREATE_FAILED event row for that logical resource.
AWS: when the AWS::SSM::ServiceSetting create handler's UpdateServiceSetting call is refused, CloudFormation writes exactly one DescribeStackEvents row for the logical resource with ResourceStatus CREATE_FAILED and ResourceStatusReason in the registry-handler form `Resource handler returned message: "<provider message>" (RequestToken: <token>, HandlerErrorCode: <code>)`. For an unknown SettingId the provider message is ` (Service: SSM; Operation: UpdateServiceSetting; Status Code: 400; Error Code: ServiceSettingNotFound; Request ID: <id>)` and the HandlerErrorCode is `NotFound` — fixed text is that whole suffix; the variable parts are the request id and the request token. Smithy: UpdateServiceSetting declares error ServiceSettingNotFound, errorKind client, HTTP 400.
Emulator: the stack does reach ROLLBACK_COMPLETE, but DescribeStackEvents carries no CREATE_FAILED row at all for the logical resource (`AssertionError: expected one CREATE_FAILED row for Setting, got []`), so the refusal, its error code and its HandlerErrorCode are nowhere in the stack's event history.
Why: the stack events are the only place a client (and the CDK/CLI, which print them) learns why a deploy rolled back; with no CREATE_FAILED row and no handler reason the failure is undiagnosable and any tooling that greps the reason for a HandlerErrorCode sees nothing.
Fix: the CloudFormation stack-event recording in the create/rollback path of the resource-provider layer — a refused provider call must record a CREATE_FAILED resource event carrying the handler-formatted reason before the stack transitions to rollback.
Traces: cloudformation__ssm.deploy-ssm-service-setting-unknown-setting-id-rejected-then-round-trip-and-reset.

Cause 3 of 3: AWS::SSMQuickSetup::LifecycleAutomation is not in the resource-type registry, so every template using it is refused at CreateStack.
AWS: AWS::SSMQuickSetup::LifecycleAutomation is a published resource type; CreateStack accepts the template and the stack proceeds (the two checks then exercise its refusal of a missing automation document and its create/update/delete round trip).
Emulator: CreateStack answers HTTP 400 `ValidationError` with message `Template format error: Unrecognized resource types: [AWS::SSMQuickSetup::LifecycleAutomation]` — fixed text is `Template format error: Unrecognized resource types: [...]`, the bracketed list is taken from the template. The stack is never created, so nothing downstream is exercised.
Why: any template or CDK app that declares a Quick Setup lifecycle automation cannot be deployed at all, and the error misreports a supported type as a template format error.
Fix: register the AWS::SSMQuickSetup::LifecycleAutomation type in the CloudFormation resource-type registry and add its create/update/delete handlers to the SSM Quick Setup resource-provider layer.
Traces: cloudformation__ssm.deploy-ssmquicksetup-lifecycleautomation-missing-automation-document-rejected, cloudformation__ssm.deploy-ssmquicksetup-lifecycleautomation-round-trip-then-update-and-delete.

## Evidence
Cause 1 — cloudformation__ssm.deploy-ssm-opsitem-via-cloudformation-then-lifecycle [mismatch]
  Expected after DELETE_COMPLETE: GetOpsItem refused, ('OpsItemNotFoundException', 'OpsItem not found. (Service: AmazonSSM; Status Code: 400; Error Code: OpsItemNotFoundException; Request ID: <id>; Proxy: null)').
  Actual: GetOpsItem returned the item — `AssertionError: OpsItem oi-1ed0db72d8c4 still answers after the stack delete`.

Cause 2 — cloudformation__ssm.deploy-ssm-service-setting-unknown-setting-id-rejected-then-round-trip-and-reset [mismatch]
  Stack status was ROLLBACK_COMPLETE as expected.
  Expected one DescribeStackEvents row LogicalResourceId=Setting / ResourceStatus=CREATE_FAILED whose ResourceStatusReason parses as ('  (Service: SSM; Operation: UpdateServiceSetting; Status Code: 400; Error Code: ServiceSettingNotFound; Request ID: <id>)', HandlerErrorCode 'NotFound').
  Actual: `AssertionError: expected one CREATE_FAILED row for Setting, got []`.

Cause 3 — cloudformation__ssm.deploy-ssmquicksetup-lifecycleautomation-missing-automation-document-rejected and ...-round-trip-then-update-and-delete [error]
  Expected: CreateStack accepts the template declaring AWS::SSMQuickSetup::LifecycleAutomation.
  Actual: `botocore.exceptions.ClientError: An error occurred (ValidationError) when calling the CreateStack operation: Template format error: Unrecognized resource types: [AWS::SSMQuickSetup::LifecycleAutomation]`.

## Steps to Reproduce
1. Cause 1: CreateStack with a template whose only resource is AWS::SSM::OpsItem {Title, Description, Source} and output Ref of that resource; wait CREATE_COMPLETE; DescribeOpsItems filtered on the Title to get OpsItemId; DeleteStack and wait DELETE_COMPLETE; call GetOpsItem(OpsItemId=<that id>) — it answers instead of being refused with OpsItemNotFoundException.
2. Cause 2: CreateStack with a template whose only resource is AWS::SSM::ServiceSetting {SettingId: '/ssm/parameter-store/does-not-exist-setting', SettingValue: 'true'}; wait for ROLLBACK_COMPLETE; paginate DescribeStackEvents for the stack — there is no CREATE_FAILED row for the logical resource and therefore no handler reason naming ServiceSettingNotFound / HandlerErrorCode NotFound.
3. Cause 3: CreateStack with any template declaring a resource of type AWS::SSMQuickSetup::LifecycleAutomation — the call itself is refused with ValidationError 'Template format error: Unrecognized resource types: [AWS::SSMQuickSetup::LifecycleAutomation]'.
