Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appflow__cloudformation__s3.deploy-appflow-flow-s3-to-s3-round-trip-and-delete appflow__cloudformation__s3.deploy-appflow-flow-missing-bucket-policy-rejected-and-rolled-back
Issue-Key: appflow__cloudformation__s3.deploy-appflow-flow-s3-to-s3-round-trip-and-delete|run#30|AssertionError|assert task_types == ["Map_all", "Map", "Map", "Filter"], (
Issue-Key: appflow__cloudformation__s3.deploy-appflow-flow-missing-bucket-policy-rejected-and-rolled-back|run#20|AssertionError|assert got == want, f"unexpected (masked message, handler code) {got!r}, wanted {want!r}"
Issue-Commit: 82eeb58bdf0a5e113a5127a9ebf0ca36c4b11427

# appflow__cloudformation__s3: 2 causes — a Map_all task is never expanded into per-field Map + Filter tasks, and a failed AWS::AppFlow::Flow CREATE_FAILED reason drops the "Invalid request provided: <Type>" prefix

> _Note: this issue was identified against the code base at commit `82eeb58bdf0a5e113a5127a9ebf0ca36c4b11427`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFlow

## Description
Two root causes on the CloudFormation-deployed AppFlow S3-to-S3 flow path. 2 causes.

Cause 1 of 2: AppFlow stores a Map_all task verbatim and never expands it against the discovered source schema.
AWS: Smithy (com.amazonaws.appflow): CreateFlow.tasks is @required, a list of Task; Task.taskType is @required and targets enum TaskType whose values include Map_all, Map and Filter; Task.sourceFields is @required; Task.destinationField is len 0..256; Task.taskProperties targets TaskPropertiesMap and is documented as "A map used to store task-related information. The execution service looks for particular information based on the TaskType". DescribeFlow returns the flow's tasks list. For the expansion itself: recorded behavior only — AppFlow accepts a single Map_all task that declares an EMPTY sourceFields list and taskProperties EXCLUDE_SOURCE_FIELDS_LIST="[]", discovers the source schema (for an S3 CSV source, the header columns of the objects under the configured bucketPrefix) and persists, IN ADDITION to the declared Map_all task, one Map task per discovered column (destinationField = that column name) plus one trailing Filter task whose sourceFields are all discovered columns. DescribeFlow on such a flow therefore reports the taskType sequence [Map_all, Map (one per discovered column), Filter] and the declared Map_all keeps its taskProperties {"EXCLUDE_SOURCE_FIELDS_LIST": "[]"}. The number of Map tasks and the field names are variable (they come from the source object's schema); the presence of the Map_all, one Map per discovered field, and exactly one trailing Filter is the rule.
Emulator: DescribeFlow of the same flow (created through CloudFormation from a template whose Tasks are exactly that one Map_all, over a CSV source with columns id and message) reports tasks ['Map_all'] only — the declared task echoed back, with no Map task per source column and no trailing Filter. No destinationField mapping and no Filter sourceFields exist to read.
Why: a client that reads DescribeFlow to learn which source fields a Map_all flow actually transfers, and to which destination fields, sees no mapping at all: AppFlow reports the flow as moving nothing, so console/IaC drift checks, mapping editors and tests that enumerate the effective per-field tasks all conclude the flow is unmapped even though AWS would report the expansion. Any tooling that round-trips DescribeFlow tasks back into UpdateFlow also loses the expansion.
Fix: the appflow CreateFlow handler's task normalization and the flow state it persists (services/service-com-amazonaws-appflow-sandstoneconfigurationservicelambda/src/ops/create_flow.rs, which DescribeFlow reads back verbatim) — a Map_all task must be expanded against the source connector's discovered schema before the flow is stored.
Traces: appflow__cloudformation__s3.deploy-appflow-flow-s3-to-s3-round-trip-and-delete (the same expansion is also asserted by the positive control at the end of appflow__cloudformation__s3.deploy-appflow-flow-missing-bucket-policy-rejected-and-rolled-back, which does not reach it because of Cause 2).

Cause 2 of 2: the CREATE_FAILED ResourceStatusReason for a refused AWS::AppFlow::Flow omits the "Invalid request provided: <ResourceType>" prefix.
AWS: recorded behavior only (CloudFormation's stack-event ResourceStatusReason text is not modeled). When a resource provider refuses a create with a client error, CloudFormation records the resource's CREATE_FAILED reason as the fixed envelope 'Resource handler returned message: "<message>" (RequestToken: <token>, HandlerErrorCode: <code>)'. For an invalid-request refusal the <message> itself is composed of the FIXED prefix "Invalid request provided: " followed by the resource type ("AWS::AppFlow::Flow") and then, immediately and with no separator, the downstream service's own message — here AppFlow's "Create Flow request failed: [...] (Service: Appflow, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)". HandlerErrorCode is InvalidRequest. Variable parts: the resource type, the request token, and the downstream service message (its bucket name, action list, principal and resource ARNs all come from the request and the emulator's state).
Emulator: the stack correctly reaches ROLLBACK_COMPLETE with the decisive events ('Flow', CREATE_FAILED) then (stack, ROLLBACK_COMPLETE), and the HandlerErrorCode is the correct 'InvalidRequest', but the recorded message begins directly with the downstream text — "Create Flow request failed: [The provided S3 Bucket [<bucket>] is missing the following permitted actions: [s3:listbucket, s3:getobject]\n. These policies must be applied to the [appflow.amazonaws.com] service principal and must be attached to all the following resources: [arn:<partition>:s3:::<bucket>, arn:<partition>:s3:::<bucket>/*]] (Service: Appflow, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" — with the whole "Invalid request provided: AWS::AppFlow::Flow" prefix missing.
Why: the reason is the only machine-readable account of WHY a stack rolled back. A client (CI gate, cdk/sam/serverless output parser, operator runbook) that keys on CloudFormation's documented "Invalid request provided: <Type>" classification to tell a request-validation refusal apart from a throttle, a permissions failure or a provider timeout cannot classify this event, and the failing resource type is no longer named in the reason at all, so the message cannot be attributed to a resource type without a second API call.
Note: open issues 20261109T141116Z-cloudformation-scheduler-cloudformation-create-failed-reason-for-a-rejected-aws.md and 20261110T165732Z-cloudformation-cloudwatch-logs-a-failed-aws-logs-metricfilter.md report the same missing prefix for AWS::Scheduler::Schedule and AWS::Logs::MetricFilter; neither carries this check's replay key and the suite did not mark this failure owned, so it is filed here for AWS::AppFlow::Flow — fixing the shared formatter would likely close all three.
Fix: the CloudFormation resource-provider error-to-event layer that builds a resource's CREATE_FAILED ResourceStatusReason from a provider refusal (the 'Resource handler returned message: ...' wrapper and the "Invalid request provided: <Type>" classification it must prepend for an InvalidRequest handler error).
Traces: appflow__cloudformation__s3.deploy-appflow-flow-missing-bucket-policy-rejected-and-rolled-back.

## Evidence
Cause 1 — check appflow__cloudformation__s3.deploy-appflow-flow-s3-to-s3-round-trip-and-delete:
  AssertionError: DescribeFlow tasks are ['Map_all'], expected the Map_all expansion for id+message
  Expected [t['taskType'] for t in DescribeFlow(flowName)['tasks']] == ['Map_all', 'Map', 'Map', 'Filter'] for a CSV source with columns id,message; actual ['Map_all'].
  The follow-on assertions that could not be reached: the Map tasks' destinationField set should be {'id','message'}, the single Filter task's sourceFields sorted should be ['id','message'], and the declared Map_all's taskProperties should be {'EXCLUDE_SOURCE_FIELDS_LIST': '[]'}.
  Template resource: AWS::AppFlow::Flow with Tasks=[{SourceFields: [], TaskType: 'Map_all', TaskProperties: [{Key: 'EXCLUDE_SOURCE_FIELDS_LIST', Value: '[]'}]}], S3 source bucketPrefix 'input' holding data.csv with header 'id,message'. Stack reached CREATE_COMPLETE and Ref/GetAtt FlowArn agreed with DescribeFlow, so only the task list diverges.

Cause 2 — check appflow__cloudformation__s3.deploy-appflow-flow-missing-bucket-policy-rejected-and-rolled-back:
  AssertionError: unexpected (masked message, handler code)
  actual   = ('Create Flow request failed: [The provided S3 Bucket [<src-bucket>] is missing the following permitted actions: [s3:listbucket, s3:getobject]\n. These policies must be applied to the [appflow.amazonaws.com] service principal and must be attached to all the following resources: [arn:aws:s3:::<src-bucket>, arn:aws:s3:::<src-bucket>/*]] (Service: Appflow, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)', 'InvalidRequest')
  expected = ('Invalid request provided: AWS::AppFlow::FlowCreate Flow request failed: [ ...identical remainder... ]', 'InvalidRequest')
  i.e. the only divergence is the absent fixed prefix 'Invalid request provided: AWS::AppFlow::Flow'. The surrounding envelope that the check unwrapped — 'Resource handler returned message: "<message>" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)' — matched, as did the stack status ROLLBACK_COMPLETE, the decisive event order [('Flow','CREATE_FAILED'), (<stack>,'ROLLBACK_COMPLETE')] and the absence-of-effect read (DescribeFlow → 404 ResourceNotFoundException).
  Bucket names, request ids, attempt counts and request tokens in the above are per-run values filling the template, not part of it.

Model basis: Smithy CreateFlow (POST /create-flow) tasks @required list<Task>; Task.taskType @required enum TaskType = [Arithmetic, Filter, Map, Map_all, Mask, Merge, Passthrough, Truncate, Validate, Partition]; Task.sourceFields @required; DescribeFlow output member tasks list<Task>; CreateFlow errors include ValidationException(400) and ConnectorServerException(400).

## Steps to Reproduce
Cause 1:
1. Boot the emulator and create two S3 buckets; grant appflow.amazonaws.com the source actions (s3:ListBucket, s3:GetObject) on the source bucket and the destination actions on the destination bucket via bucket policies.
2. PutObject s3://<src>/input/data.csv with body 'id,message\n1,x\n'.
3. CreateStack with a template holding one AWS::AppFlow::Flow (TriggerConfig OnDemand, S3 source <src>/input, S3 destination <dst>/output FileType JSON) whose Tasks are a single {SourceFields: [], TaskType: 'Map_all', TaskProperties: [{Key: 'EXCLUDE_SOURCE_FIELDS_LIST', Value: '[]'}]}. Wait for CREATE_COMPLETE.
4. Call appflow DescribeFlow(flowName=<flow>) and list [t['taskType'] for t in resp['tasks']]. Observe ['Map_all'] instead of ['Map_all', 'Map', 'Map', 'Filter'] with destinationField id and message and a trailing Filter over both.
   Replay: appflow__cloudformation__s3.deploy-appflow-flow-s3-to-s3-round-trip-and-delete

Cause 2:
1. Create a source and a destination bucket; grant the AppFlow destination actions on the destination bucket but attach NO bucket policy to the source bucket, and PutObject s3://<src>/input/data.csv.
2. CreateStack with the same single-AWS::AppFlow::Flow template. Wait for the stack to settle: it reaches ROLLBACK_COMPLETE with a ('Flow', CREATE_FAILED) event.
3. DescribeStackEvents and read the ResourceStatusReason of the single CREATE_FAILED row for logical id 'Flow'. Unwrap 'Resource handler returned message: "<message>" (RequestToken: ..., HandlerErrorCode: ...)'. Observe <message> starts with 'Create Flow request failed: [...' instead of 'Invalid request provided: AWS::AppFlow::FlowCreate Flow request failed: [...'.
   Replay: appflow__cloudformation__s3.deploy-appflow-flow-missing-bucket-policy-rejected-and-rolled-back
