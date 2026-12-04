Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle|_drain#6|Timeout|time.sleep(2)
Issue-Commit: d2984a87a201b7836aef6ce7dde001992451cf52

# cloudwatch: the CloudFormation-deployed metric-stream lifecycle never reaches a verdict — the two AWS::CloudWatch::MetricStream estate never converges so ListMetricStreams/GetMetricStream/StopMetricStreams are never answerable

> _Note: this issue was identified against the code base at commit `d2984a87a201b7836aef6ce7dde001992451cf52`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStream

## Description
One net-new root cause, grounded in the single failing check listed under `### cloudwatch` that is marked neither ALREADY FILED nor OWNED. The open issue 20261127T225047Z-cloudformation-cloudwatch-2-net-new-causes-an-alarm.md touches AWS::CloudWatch::MetricStream (GetAtt State) but is filed under service `cloudformation__cloudwatch`, does not carry this check's replay key and therefore does not cover it; a fixer should dedupe against it.

Cause 1 of 1: the four-phase metric-stream lifecycle (deploy, solve, cleanup, destroy) never reaches a graded assertion — the replay is killed while blocked on state the deployed metric-stream estate must produce.

AWS: Smithy (cloudwatch, Granite/2010-08-01) — GetMetricStream takes Name (@length 1..255, required) and returns Arn, Name, IncludeFilters/ExcludeFilters (MetricStreamFilters entries of Namespace + MetricNames, in the order declared), FirehoseArn, RoleArn, State (MetricStreamState), CreationDate, LastUpdateDate, OutputFormat, StatisticsConfigurations and IncludeLinkedAccountsMetrics; its modelled errors include ResourceNotFoundException (client, HTTP 404). ListMetricStreams is @paginated (NextToken in/out, MaxResults @range 1..500) and its Entries list every stream in the account/region. StopMetricStreams takes Names (required list) and returns an empty body. Recorded behavior: a stream created by CloudFormation reads State "running" and echoes exactly the filters the template declared (an include-only stream carries no ExcludeFilters member at all); after StopMetricStreams both named streams read State "stopped"; after the stack is deleted GetMetricStream on the removed stream answers error code ResourceNotFoundException with an EMPTY message, and cloudformation DescribeStackResources on the deleted stack answers ValidationError with the message "Stack with id <StackName> does not exist" (fixed text "Stack with id " + the requested stack name + " does not exist"; the stack name is the only variable part).

Emulator: the check is killed with `Error: Check timed out after 60.0s`, with no assertion reported and no phase journal emitted, so the emulator never produces the state one of the lifecycle's bounded waits blocks on. Those waits, in order, are: the stack (S3 destination bucket + bucket policy + two IAM roles + a Firehose delivery stream + two AWS::CloudWatch::MetricStream resources, one exclude-filtered and one include-filtered) reaching CREATE_COMPLETE on a DescribeStacks poll; GetMetricStream on both streams echoing the declared filters, FirehoseArn and State "running"; a paginated ListMetricStreams + GetMetricStream walk that must see exactly this stack's two streams and select the exclude-filtered one; StopMetricStreams flipping both to "stopped"; the Firehose destination bucket draining to zero objects; and the stack delete reaching DELETE_COMPLETE with GetMetricStream then refusing with ResourceNotFoundException and an empty message. Hypothesis: the metric-stream estate never converges (the CloudFormation MetricStream resource and/or the Firehose it targets never reach a terminal CREATE_COMPLETE), so the very first poll never satisfies and nothing downstream is exercised.

Why: a client that provisions metric streams declaratively and then discovers them with ListMetricStreams + GetMetricStream never gets a stream it can read, stop or delete. Metric export pipelines (streams to Firehose to S3) cannot be stood up, inspected for their include/exclude filters, quiesced before teardown, or confirmed removed — the whole control surface for metric streams is unusable through CloudFormation.

Fix: the CloudFormation AWS::CloudWatch::MetricStream resource handler (create/update/delete the stream and settle the resource to a terminal status) together with the CloudWatch metric-stream state behind PutMetricStream/GetMetricStream/ListMetricStreams/StopMetricStreams (filter echo in declaration order, State running/stopped, the ResourceNotFoundException-with-empty-message refusal after deletion), and whichever of the stack's dependencies (AWS::KinesisFirehose::DeliveryStream, AWS::S3::Bucket/BucketPolicy, AWS::IAM::Role) does not settle.

Traces: cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle.

## Evidence
Suite: service token `cloudwatch` 728/732 (99%), 4 failed; three of those four are marked OWNED and this one carries no OWNED/ALREADY FILED marker.

Expected (AWS): deploy reaches CREATE_COMPLETE; GetMetricStream on the exclude stream reports ExcludeFilters == [{"Namespace": "AWS/EC2", "MetricNames": ["CPUUtilization", "NetworkIn", "NetworkOut", "DiskReadBytes", "DiskWriteBytes"]}] in template order and FirehoseArn equal to the stack's delivery-stream ARN; the include stream carries only IncludeFilters == [{"Namespace": "AWS/EC2"}, {"Namespace": "AWS/Lambda"}] and NO ExcludeFilters member; both read State "running"; the ListMetricStreams + GetMetricStream walk fires exactly (cloudwatch ListMetricStreams, cloudwatch GetMetricStream) and selects the exclude stream; StopMetricStreams leaves both "stopped"; the destination bucket drains to 0 objects; the stack delete reaches DELETE_COMPLETE, DescribeStackResources then answers ValidationError "Stack with id <stack> does not exist", GetMetricStream answers ResourceNotFoundException with message "", and a second destroy is a clean no-op.

Actual (mismatch, no assertion reached): `Error: Check timed out after 60.0s`. The 60 s budget is a per-run harness value and not itself a requirement; the requirement is that each of these reads answers with the state AWS would have, so the replay reaches a verdict instead of blocking.

## Steps to Reproduce
1. CreateStack a template containing an AWS::S3::Bucket (+ BucketPolicy), an IAM role for Firehose, an AWS::KinesisFirehose::DeliveryStream writing to that bucket, two IAM roles for metric streaming, and two AWS::CloudWatch::MetricStream resources — one with ExcludeFilters [{Namespace: AWS/EC2, MetricNames: [CPUUtilization, NetworkIn, NetworkOut, DiskReadBytes, DiskWriteBytes]}] and one with IncludeFilters [{Namespace: AWS/EC2}, {Namespace: AWS/Lambda}] — then poll DescribeStacks to a terminal status.
2. cloudwatch GetMetricStream on each stream name and compare ExcludeFilters/IncludeFilters, FirehoseArn and State against the template's declaration.
3. Walk cloudwatch ListMetricStreams (following NextToken) and GetMetricStream each entry; confirm exactly the two deployed streams are visible and only the exclude-filtered one reports ExcludeFilters.
4. cloudwatch StopMetricStreams on both names, then GetMetricStream each and confirm State == "stopped".
5. Empty the destination bucket and DeleteStack; poll to DELETE_COMPLETE, then cloudformation DescribeStackResources on the deleted stack (expect ValidationError "Stack with id <stack> does not exist") and cloudwatch GetMetricStream on the removed stream (expect ResourceNotFoundException with an empty message).
6. Observed: the replay never reaches a verdict and is killed by its budget with no assertion and no phase journal. Re-replay check cloudwatch.mstrx-e2e-find-metric-streams-excluding-namespace-lifecycle.
