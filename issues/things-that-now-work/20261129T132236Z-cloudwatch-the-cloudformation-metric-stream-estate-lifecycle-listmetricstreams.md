Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle|_drain#6|Timeout|time.sleep(2)
Issue-Commit: e02659c66366b0bc97b83397312c7d9ae8b6a15e

# cloudwatch: the CloudFormation metric-stream estate lifecycle (ListMetricStreams/GetMetricStream exclude-filter walk) reaches no verdict — the check is killed at its 60 s replay cap

> _Note: this issue was identified against the code base at commit `e02659c66366b0bc97b83397312c7d9ae8b6a15e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStream

## Description
Cause 1 of 1: the metric-stream end-to-end lifecycle produces nothing observable — the check consumes its entire replay budget and is killed (`Check timed out after 60.0s`) without reaching a single assertion's verdict, so none of the four phases (deploy, solve, cleanup, destroy) is ever confirmed. Failing check: cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle.

AWS:      Smithy (service com.amazonaws.cloudwatch, GraniteServiceVersion20100801) models exactly the contract this lifecycle walks. GetMetricStream takes the required Name (@length 1..255) and returns Arn, Name, IncludeFilters, ExcludeFilters, FirehoseArn, RoleArn, State, CreationDate, LastUpdateDate, OutputFormat, StatisticsConfigurations and IncludeLinkedAccountsMetrics, with ResourceNotFoundException (httpError 404, awsQueryError ResourceNotFoundException) for a stream that does not exist. ListMetricStreams is paginated (NextToken/MaxResults, MaxResults @range 1..500) and returns Entries. StopMetricStreams takes the required Names list and returns an empty output. So AWS: a stream created by AWS::CloudWatch::MetricStream reads back with the ExcludeFilters it was declared with (Namespace AWS/EC2 and its MetricNames in template order), the FirehoseArn it was given, State 'running'; the include-only stream reads back with its IncludeFilters and NO ExcludeFilters member at all; StopMetricStreams moves both to State 'stopped'; and after the stack is deleted GetMetricStream on the gone stream answers ResourceNotFoundException with an EMPTY message while DescribeStackResources answers ValidationError "Stack with id <stack name> does not exist" (fixed text plus the requested stack name). The particular names, ARNs and bucket of one run are not requirements.

Emulator: nothing of that is reached. The replay reports only `Error: Check timed out after 60.0s` for the whole check — no phase verdict, no assertion failure, no response to diagnose. The check's own plan budgets 900 s for the stack to reach a terminal state and 600 s for the Firehose destination bucket to drain, so against an emulator (where resources are provisioned synchronously rather than over the 1-3 minutes real Firehose takes) the deploy phase must settle in seconds for any phase to be observed; instead the whole budget is consumed. Hypothesis (neither the model nor the recording states the mechanism): the CreateStack for the estate — S3 bucket + bucket policy + two IAM roles + AWS::KinesisFirehose::DeliveryStream + two AWS::CloudWatch::MetricStream resources — never reaches CREATE_COMPLETE, so DescribeStacks is polled at 10 s intervals until the budget ends and the first GetMetricStream is never issued.

Why:      a client relying on AWS's behavior cannot provision metric streams declaratively at all: the stack it creates never settles, so the exclude/include filter configuration it declared is never readable, the ListMetricStreams + GetMetricStream walk that an operator (or a console page) uses to find which stream excludes a namespace returns nothing to walk, stopping the streams and draining the destination bucket cannot be performed, and the stack cannot be deleted — every workflow built on CloudWatch metric streams blocks indefinitely rather than failing fast with an error the client could handle.

Fix:      the CloudFormation provisioning path for this estate together with the CloudWatch metric-stream state it must create — the AWS::CloudWatch::MetricStream and AWS::KinesisFirehose::DeliveryStream resource handlers and the stack-status machinery that must drive the stack to a terminal state promptly — and then the GetMetricStream / ListMetricStreams / StopMetricStreams handlers and serializers that must report ExcludeFilters/IncludeFilters, FirehoseArn and State, and the ResourceNotFoundException-with-empty-message refusal after deletion.

Related OPEN issue that does NOT cover this check (it does not carry its replay key): 20261127T225047Z-cloudformation-cloudwatch-2-net-new-causes-an-alarm.md (GetAtt on AWS::CloudWatch::MetricStream, a different cause in a different service group).

Traces:   cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle (killed at the 60 s cap, phases deploy/solve/cleanup/destroy all unreached).

## Evidence
Failing check: [mismatch] cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle
  Error: Check timed out after 600.0s → reported as: `Check timed out after 60.0s`

No assertion was reached, so there is no emulator response to quote; the divergence is the absence of any observable progress inside the budget. The check's internal deadlines are _STACK_DEADLINE_S = 900 s (stack to a terminal state, polled every 10 s), _DRAIN_DEADLINE_S = 600 s and _QUIET_S = 90 s, and its phases are (deploy, solve, cleanup, destroy).

Expected (AWS), the first assertions it would have evaluated:
  - DescribeStacks(StackName=<stack>) reaches StackStatus 'CREATE_COMPLETE' and its Outputs carry BucketName, DeliveryStreamArn, ExcludeStreamName, IncludeStreamName;
  - GetMetricStream(Name=<exclude stream>) → ExcludeFilters == [{'Namespace': 'AWS/EC2', 'MetricNames': ['CPUUtilization','NetworkIn','NetworkOut','DiskReadBytes','DiskWriteBytes']}] (names in template order), FirehoseArn == the stack's delivery-stream ARN, State == 'running';
  - GetMetricStream(Name=<include stream>) → no 'ExcludeFilters' member and IncludeFilters == [{'Namespace':'AWS/EC2'},{'Namespace':'AWS/Lambda'}], State == 'running';
  - ListMetricStreams + GetMetricStream walk visits exactly the stack's two streams and selects the exclude one;
  - StopMetricStreams(Names=[both]) then GetMetricStream reports State 'stopped' for both;
  - after DeleteStack: DescribeStackResources answers ValidationError 'Stack with id <stack name> does not exist' and GetMetricStream answers ResourceNotFoundException with an empty message; a second delete is a clean no-op.
Actual: the check is cut off with none of these evaluated.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from that checkout, and replay simparity-behavioral-aws-v1.
2. CreateStack with the check's inlined template (parameters BucketName, DeliveryStreamName, ExcludeStreamName, IncludeStreamName; Capabilities CAPABILITY_IAM): an AWS::S3::Bucket + AWS::S3::BucketPolicy, an AWS::IAM::Role for firehose.amazonaws.com and two roles for streams.metrics.cloudwatch.amazonaws.com / cloudwatch.amazonaws.com, an AWS::KinesisFirehose::DeliveryStream with S3DestinationConfiguration (GZIP, 60 s / 1 MB buffering), and two AWS::CloudWatch::MetricStream resources — one with IncludeFilters [AWS/EC2, AWS/Lambda] and a p95 StatisticsConfiguration, one with ExcludeFilters [{AWS/EC2, [CPUUtilization, NetworkIn, NetworkOut, DiskReadBytes, DiskWriteBytes]}], a p99 StatisticsConfiguration and IncludeLinkedAccountsMetrics false.
3. Poll DescribeStacks(StackName=<stack>) every 10 s for a terminal StackStatus. Observed: no terminal state is observed before the replay budget ends; expected CREATE_COMPLETE within seconds against an emulator.
4. Then GetMetricStream on each stream name and compare ExcludeFilters/IncludeFilters/FirehoseArn/State; StopMetricStreams both names and re-read State; DeleteStack and confirm DescribeStackResources answers ValidationError 'Stack with id <stack> does not exist' and GetMetricStream answers ResourceNotFoundException with an empty message.
5. Re-replay cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle to confirm the fix.

## Resolution

Cause 1 of 1 — DECLINED: no emulator divergence, and the issue's hypothesis (the stack never
reaching a terminal state) is disproved. The estate the check deploys — ONE `CreateStack` with four
template parameters and `CAPABILITY_IAM`, an `AWS::S3::Bucket` beside its `AWS::S3::BucketPolicy`,
IAM roles the template does not name, an `AWS::KinesisFirehose::DeliveryStream` declaring the
deprecated `S3DestinationConfiguration` spelling with GZIP and a 1 MB / 60 s buffer, and two
`AWS::CloudWatch::MetricStream` resources carrying `StatisticsConfigurations` and
`IncludeLinkedAccountsMetrics` — reaches `CREATE_COMPLETE` in a few seconds, and every call of the
recorded lifecycle after it answers from state: both `GetMetricStream` reads (the declared filter
half reported in template order, the other half absent, `FirehoseArn` the stack's delivery stream,
`State` `running`), the paginated `ListMetricStreams` walk with and without `MaxResults`,
`StopMetricStreams` moving both to `stopped`, emptying the destination, `DeleteStack`, and the
post-destroy `ResourceNotFoundException` and `ValidationError "Stack with id <name> does not exist"`.
That whole walk is now pinned over a table of estate shapes by
`core/router/tests/all/cloudformation_metric_stream_estate_lifecycle.rs`, beside the change-set
deployment of `core/router/tests/all/cloudformation_monitoring_metric_streams_lifecycle.rs` and the
delivery of `core/router/tests/all/cloudformation_metric_stream_estate_is_drainable.rs`.

What consumes the check's budget is the check's own teardown wait, not a call: its `_drain` loop
sleeps 2 s a pass until the emptied destination has STAYED empty for `_QUIET_S` = 90 s, which is
longer than the harness's whole 60 s per-check cap — and that wait exists because the records a
stopped stream has already handed to the delivery stream are written at its next flush, up to the
`BufferingHints$IntervalInSeconds` the check's own template asks for (60 s). A documented wait keeps
the value the request gives it, so the destination holds its records for that interval to the second
(`services/service-com-amazonaws-firehose-firehose-20150804/src/state/delivery.rs`,
`delivery_window`) rather than being shortened to whatever a reader happens to be waiting for. With
deploy and solve costing ~12 s of the cap at the check's own 10 s `DescribeStacks` poll granularity,
the drain is entered with less than 50 s left and its 90 s window cannot fit. Same
budget-exhaustion shape as 20261116T122519Z-codebuild-ecr-ecs-elbv2-logs-both-container-ci.md and
20261120T073735Z-lambda-rds-secretsmanager-the-iam-auth-rds-proxy.md.
