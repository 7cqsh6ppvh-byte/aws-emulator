Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudwatch.deploy-cloudwatch-alarm-wall-clock-window-invalid-period-rejected-rollback
Issue-Key: cloudformation__cloudwatch.deploy-cloudwatch-alarm-wall-clock-window-invalid-period-rejected-rollback|run#21|AssertionError|assert got == _REJECTED, f"CREATE_FAILED (masked message, handler code) {got!r}, expected {_REJECTED!r}"
Issue-Commit: b258bdb0e16b6177ba9a138fe69d16c468c16da4

# cloudformation__cloudwatch: the CREATE_FAILED reason and HandlerErrorCode for a refused AWS::CloudWatch::Alarm render the CloudWatch error in a non-SDK format and classify it as InvalidRequest instead of GeneralServiceException

> _Note: this issue was identified against the code base at commit `b258bdb0e16b6177ba9a138fe69d16c468c16da4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStackEvents

## Description
One net-new root cause, grounded in the failing behavioral check the suite lists under the heading `cloudformation__cloudwatch`. The closest open issue is 20261126T041316Z-cloudformation-cloudwatch-the-create-failed-reason-for-a.md, which carries the same class of wrapper-rendering divergence for AWS::CloudWatch::Dashboard only (its single trace id is cfn-dashboard-invalid-body-reason-then-delete-removes-dashboard); it does not carry this check id, this resource type, or the HandlerErrorCode mis-classification below, which the Dashboard case does not exhibit (there the handler code was already correct).

Cause 1 of 1: when CloudWatch refuses a PutMetricAlarm for an AWS::CloudWatch::Alarm, the ResourceStatusReason CloudFormation records on the resource's CREATE_FAILED stack event must wrap CloudWatch's error in the AWS SDK's exception rendering and must carry the handler error code AWS assigns to a downstream service refusal. The emulator diverges in both the wrapped suffix and the handler code.

AWS: recorded behavior only — Smithy (services/service-com-amazonaws-cloudformation-cloudformation) models StackEvent$ResourceStatusReason only as a string. The recording shows the reason has the fixed shape `Resource handler returned message: "<service error message> (Service: <sdkId>, Status Code: <status>, Request ID: <request id>) (SDK Attempt Count: <n>)" (RequestToken: <client request token>, HandlerErrorCode: <handler error code>)`, with the variable parts taken from the refusing service's response and the stack operation: the CloudWatch message (here `Wall Clock evaluation period must be 1 minute, 5 minutes, 1 hour, 1 day or 1 week.` for an alarm with EvaluationWindow.WallClockWindow and Period 120), the SDK id `CloudWatch`, the HTTP status 400, the service request id, the stack's request token, and the handler error code `GeneralServiceException`. Note the three segments Service/Status Code/Request ID are comma-separated, there is NO `Error Code:` segment and no `Proxy:` segment, and the quoted block ends with ` (SDK Attempt Count: <n>)`.

Emulator: the same refusal is rendered as `Wall Clock evaluation period must be 1 minute, 5 minutes, 1 hour, 1 day or 1 week. (Service: AmazonCloudWatch; Status Code: 400; Error Code: ValidationError; Request ID: <id>; Proxy: null)` with HandlerErrorCode `InvalidRequest`. Divergences: (1) the service label is `AmazonCloudWatch` instead of the SDK id `CloudWatch`; (2) the segments are separated by `; ` instead of `, `; (3) an `Error Code: ValidationError; ` segment AWS does not emit is inserted; (4) a `Proxy: null` segment is appended; (5) the trailing ` (SDK Attempt Count: <n>)` clause is missing; (6) the HandlerErrorCode is `InvalidRequest` where AWS reports `GeneralServiceException` for a refusal raised by the downstream service rather than by schema validation. The wrapped CloudWatch message itself, the ROLLBACK_COMPLETE outcome, the absence of the alarm after rollback and the untouched Period-300 control alarm all matched.

Why: the reason string and its HandlerErrorCode are the only machine-readable explanation a client gets for a rolled-back resource. CDK, deployment pipelines and operators parse the wrapper for the service, the status code and the handler error code, and they branch on GeneralServiceException (a downstream service said no, retry/inspect the service) versus InvalidRequest (the request itself was malformed, do not retry). Naming a service the SDK never calls `AmazonCloudWatch`, using `;` where the parser expects `,`, adding `Error Code:`/`Proxy:` segments, dropping the SDK Attempt Count clause and reporting the wrong handler code all make that parse and that branch diverge from AWS.

Fix: the CloudFormation provisioning path that converts a downstream service refusal into a resource-level failure — the component that formats the `Resource handler returned message: …` wrapper for the CREATE_FAILED/UPDATE_FAILED stack event and the component that maps a downstream service error onto a HandlerErrorCode. The CloudWatch-side validation that produces the message and the 400 status is already correct.

Traces: cloudformation__cloudwatch.deploy-cloudwatch-alarm-wall-clock-window-invalid-period-rejected-rollback.

## Evidence
AssertionError: CREATE_FAILED (masked message, handler code) ('Wall Clock evaluation period must be 1 minute, 5 minutes, 1 hour, 1 day or 1 week. (Service: AmazonCloudWatch; Status Code: 400; Error Code: ValidationError; Request ID: <id>; Proxy: null)', 'InvalidRequest'), expected ('Wall Clock evaluation period must be 1 minute, 5 minutes, 1 hour, 1 day or 1 week. (Service: CloudWatch, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)', 'GeneralServiceException')

The tuple is (the message inside `Resource handler returned message: "…"`, the HandlerErrorCode from `(RequestToken: …, HandlerErrorCode: …)`), with the request id, request token, account and run-unique names already masked by the harness — those per-run values are not part of the requirement. The requirement is the fixed text and the handler code: `(Service: CloudWatch, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)` and `GeneralServiceException`. The CloudWatch message `Wall Clock evaluation period must be 1 minute, 5 minutes, 1 hour, 1 day or 1 week.` is already byte-identical.

Also matched in the same check (no defect): the invalid-period stack ended ROLLBACK_COMPLETE, DescribeAlarms for the rolled-back alarm name returned [], and the Period-300 control alarm created before the rejection was still present afterwards.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the failing check is cloudformation__cloudwatch.deploy-cloudwatch-alarm-wall-clock-window-invalid-period-rejected-rollback under '### cloudformation__cloudwatch'.
2. CreateStack a control stack whose single resource (logical id `Alarm`) is Type AWS::CloudWatch::Alarm with Properties {AlarmName, Namespace, MetricName: "ProbeSignal", Statistic: "Average", Period: 300, EvaluationPeriods: 1, Threshold: 50.0, ComparisonOperator: "GreaterThanThreshold", EvaluationWindow: {WallClockWindow: {}}} and confirm it reaches CREATE_COMPLETE.
3. CreateStack the same template with Period: 120 (not one of 60 / 300 / 3600 / 86400 / 604800) and poll DescribeStacks by StackId until terminal; it reaches ROLLBACK_COMPLETE (correct).
4. Call DescribeStackEvents for that stack and take the single event with LogicalResourceId == "Alarm" and ResourceStatus == "CREATE_FAILED".
5. Parse its ResourceStatusReason with `^Resource handler returned message: "(?P<message>.*)" \(RequestToken: [0-9a-f-]+, HandlerErrorCode: (?P<code>[A-Za-z]+)\)$` and compare (message, code) with AWS's ('Wall Clock evaluation period must be 1 minute, 5 minutes, 1 hour, 1 day or 1 week. (Service: CloudWatch, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)', 'GeneralServiceException'); the emulator returns the `AmazonCloudWatch`/`; `-separated/`Error Code:`/`Proxy: null` form with code 'InvalidRequest'.
