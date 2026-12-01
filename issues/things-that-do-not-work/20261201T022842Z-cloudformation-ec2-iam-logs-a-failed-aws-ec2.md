Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2__iam__logs.deploy-ec2-flow-log-missing-deliver-logs-permission-arn-rejected-and-rolled-back
Issue-Key: cloudformation__ec2__iam__logs.deploy-ec2-flow-log-missing-deliver-logs-permission-arn-rejected-and-rolled-back|run#11|AssertionError|assert got == _REJECTED, f"CREATE_FAILED reason: expected {_REJECTED!r}, got {got!r}"
Issue-Commit: d55374894e3ddee24c038fe1978053c4e755c0a5

# cloudformation__ec2__iam__logs: a failed AWS::EC2::FlowLog records the EC2 refusal with the SDK-v1 envelope ("; Error Code: …; Proxy: null") instead of AWS's comma-separated envelope plus "(SDK Attempt Count: N)"

> _Note: this issue was identified against the code base at commit `d55374894e3ddee24c038fe1978053c4e755c0a5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStackEvents

## Description
Cause 1 of 1: the resource-handler failure reason CloudFormation records for an AWS::EC2::FlowRog/FlowLog whose EC2 call was refused relays the downstream EC2 exception with the wrong envelope format.

AWS: recorded behavior only — neither the CloudFormation nor the EC2 Smithy model states the text of ResourceStatusReason; the recording is the contract. When an AWS::EC2::FlowLog declares LogDestinationType "cloud-watch-logs" with no DeliverLogsPermissionArn, EC2 refuses the create and CloudFormation records the resource's CREATE_FAILED event with ResourceStatusReason of the form:
  Resource handler returned message: "<service message> (Service: <Sdk>, Status Code: <http status>, Request ID: <request id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: <code>)
Fixed text, verbatim: the literal `Resource handler returned message: "`, the relayed service message (here `DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs.`), then the COMMA-separated envelope `(Service: `, `, Status Code: `, `, Request ID: ` and `)`, then a separate trailing group `(SDK Attempt Count: <n>)`, then `" (RequestToken: `, `, HandlerErrorCode: `, `)`. Variable parts taken from the request/state: the service sdk id (`Ec2`), the HTTP status of the refused call (`400`), the request id, the SDK attempt count, the request token, and the handler error code (`InvalidRequest`). AWS's envelope carries NO `Error Code:` field and NO `Proxy:` field for this resource type, and its separator is `, ` not `; `.

Emulator: for the same template the stack does reach ROLLBACK_COMPLETE and the relayed service message is correct, but the envelope is emitted in the legacy AWS-SDK-for-Java-v1 shape — semicolon separated, with two extra fields and no attempt-count group:
  "DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs. (Service: Ec2; Status Code: 400; Error Code: InvalidParameter; Request ID: <id>; Proxy: null)"
where AWS serves
  "DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs. (Service: Ec2, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)".
The HandlerErrorCode (`InvalidRequest`) and the HTTP status (400) match; only the envelope wording diverges.

Why: a client that parses ResourceStatusReason to recover the downstream service, status, request id or attempt count — which CDK, cfn-lint-style tooling and operators' log scrapers all do with the documented AWS-SDK-v2 envelope regex — fails to match the emulator's reason at all, or extracts the wrong fields. It also surfaces an `Error Code: InvalidParameter` that real AWS never puts in this reason, so error-classification logic keyed on that substring behaves differently against the emulator than against AWS.

Fix: the CloudFormation resource-handler error relaying that formats a downstream service exception into the stack event's ResourceStatusReason (the component that builds `Resource handler returned message: …` for AWS::EC2::FlowLog creates). It must emit the comma-separated Service/Status Code/Request ID group followed by the separate `(SDK Attempt Count: <n>)` group, and must not emit `Error Code:` or `Proxy:`. Note that other already-open issues cover MISSING envelopes for other resource types (e.g. 20261119T173202Z-cloudformation-ecs-a-stack-event-resourcestatusreason-carrying-an.md, 20261118T201606Z-cloudformation-cloudfront-the-create-failed-handler-reason-for.md, 20261129T054559Z-cloudformation-docdb-docdb-resource-handler-failure-reasons-name-service-docdb.md); none of them covers this per-type envelope FORMAT (v1 semicolon style vs v2 comma style) for AWS::EC2::FlowLog, so this is a distinct cause.

Traces: cloudformation__ec2__iam__logs.deploy-ec2-flow-log-missing-deliver-logs-permission-arn-rejected-and-rolled-back.

## Evidence
Failing check: [mismatch] cloudformation__ec2__iam__logs.deploy-ec2-flow-log-missing-deliver-logs-permission-arn-rejected-and-rolled-back

AssertionError: CREATE_FAILED reason: expected ("DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs. (Service: Ec2, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)", 'InvalidRequest'), got ("DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs. (Service: Ec2; Status Code: 400; Error Code: InvalidParameter; Request ID: <id>; Proxy: null)", 'InvalidRequest')

(The check masks the per-run request id to <id> and the attempt count to <n>, so the divergence is purely in the fixed envelope text: `, ` vs `; ` separators, the extra `Error Code:` and `Proxy: null` fields, and the missing trailing `(SDK Attempt Count: <n>)` group.)

Expected (AWS), after masking:
  Resource handler returned message: "DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs. (Service: Ec2, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)

Actual (emulator), after masking:
  Resource handler returned message: "DeliverLogsPermissionArn can't be empty if LogDestinationType is cloud-watch-logs. (Service: Ec2; Status Code: 400; Error Code: InvalidParameter; Request ID: <id>; Proxy: null)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)

## Steps to Reproduce
1. CreateStack with a template declaring:
   - AWS::EC2::VPC (any CidrBlock, e.g. 10.89.0.0/16)
   - AWS::Logs::LogGroup (RetentionInDays: 1)
   - AWS::EC2::FlowLog with ResourceId: {Ref: Vpc}, ResourceType: VPC, TrafficType: ALL, LogDestinationType: cloud-watch-logs, LogGroupName: {Ref: LogGroup} and NO DeliverLogsPermissionArn.
2. Wait for the stack to settle; it reaches ROLLBACK_COMPLETE (correct).
3. DescribeStackEvents on the stack and take the single event with LogicalResourceId "FlowLog" and ResourceStatus "CREATE_FAILED".
4. Read ResourceStatusReason. It matches `Resource handler returned message: "<msg>" (RequestToken: …, HandlerErrorCode: InvalidRequest)`, but <msg> ends with the semicolon-separated SDK-v1 envelope `(Service: Ec2; Status Code: 400; Error Code: InvalidParameter; Request ID: …; Proxy: null)` instead of AWS's `(Service: Ec2, Status Code: 400, Request ID: …) (SDK Attempt Count: N)`.

Replay: run the behavioral suite check cloudformation__ec2__iam__logs.deploy-ec2-flow-log-missing-deliver-logs-permission-arn-rejected-and-rolled-back.
