Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__events__sqs.delivered-event-publishes-ingestion-to-invocation-latency
Issue-Key: cloudwatch__events__sqs.delivered-event-publishes-ingestion-to-invocation-latency|_poll#16|Timeout|time.sleep(interval_s)
Issue-Commit: 79242e49dfeb1303cb0edfb71a31c1b32f9c23f7

# cloudwatch__events__sqs: a delivered rule invocation publishes no AWS/Events Invocations or IngestionToInvocationSuccessLatency series, so the rule-latency metric check reaches no verdict

> _Note: this issue was identified against the code base at commit `79242e49dfeb1303cb0edfb71a31c1b32f9c23f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStatistics

## Description
One net-new root cause under the service heading cloudwatch__events__sqs.

Cause 1 of 1: an EventBridge rule that demonstrably delivers an event to its SQS target publishes no AWS/Events per-rule metering series, so the check is cut off at the harness cap (Error: Check timed out after 60.0s) with no datapoint ever observed.

AWS: recorded/documented behavior only — the AWS/Events metric namespace is not expressed in any Smithy model (CloudWatch's model only provides the generic GetMetricStatistics surface: Namespace, MetricName, Dimensions, StartTime, EndTime, Period, Statistics). AWS documents (https://docs.aws.amazon.com/eventbridge/latest/userguide/eb-monitoring.html) that for every rule that matches and successfully invokes a target, EventBridge publishes into namespace AWS/Events, dimensioned Dimensions=[{"Name":"RuleName","Value":<rule name>}]: (a) `Invocations` — a Count series whose Sum over the window is >= 1 once the target invocation has succeeded, and (b) `IngestionToInvocationSuccessLatency` — a series whose Unit is "Milliseconds" and whose values are non-negative, emitted once the first invocation succeeds. GetMetricStatistics for either, over a window covering the delivery with Period=60, must therefore return at least one datapoint; the latency series' datapoints must carry Unit "Milliseconds" and Minimum >= 0.

Emulator: GetMetricStatistics(Namespace="AWS/Events", Dimensions=[{"Name":"RuleName","Value":<rule>}]) returns an empty Datapoints list for both MetricName="Invocations" and MetricName="IngestionToInvocationSuccessLatency". The check polls each of those two series on a 300 s internal budget at a 10 s interval and is terminated by the suite at its 60 s cap with neither series ever producing a datapoint, so no assertion in the check is reached. Hypothesis (the replay output reports only the cutoff, not which poll was blocked): the delivery leg itself succeeds — the check only starts polling metrics after it has read the delivered event off the SQS target, and PutEvents/PutTargets/rule-delivery checks under neighbouring headings pass — so what is missing is the AWS/Events per-rule metric emission rather than the delivery. Open issue 20261127T115057Z-cloudwatch-events-eventbridge-publishes-no-aws-events-putevents.md reports the sibling AWS/Events *PutEvents* metering gap (PutEventsApproximateCallCount) under the different heading cloudwatch__events and does not carry this check's replay key; this cause is the per-rule Invocations / IngestionToInvocationSuccessLatency series, not the PutEvents call-count series.

Why: a client that monitors or alarms on EventBridge rule health — an alarm on AWS/Events Invocations dropping to zero, or a dashboard tracking IngestionToInvocationSuccessLatency to detect a slow target — gets permanently empty series against this emulator. Every such alarm sits in INSUFFICIENT_DATA forever, and the operational regression the alarm exists to catch ships undetected; worse, a test suite that asserts "Invocations > 0 after a delivery" fails against the emulator even though the delivery happened, so teams are pushed to delete the assertion.

Fix: the EventBridge rule-dispatch path's metric emission — whatever publishes per-rule telemetry into the CloudWatch metric store when a rule matches an event and its target invocation succeeds (Invocations as Count, plus the ingestion-to-invocation latency series in Milliseconds, both dimensioned by RuleName) — and the CloudWatch metric-store read path's handling of the AWS/Events namespace so GetMetricStatistics resolves those dimensioned series.

Traces: cloudwatch__events__sqs.delivered-event-publishes-ingestion-to-invocation-latency.

## Evidence
Replay verdict: [mismatch] cloudwatch__events__sqs.delivered-event-publishes-ingestion-to-invocation-latency — `Error: Check timed out after 60.0s`. No assertion in the check body was reached.

Expected (AWS), in order, after a default-bus rule on {"source":[<unique source>]} with an SQS target has delivered a PutEvents entry:
  1. GetMetricStatistics(Namespace="AWS/Events", MetricName="Invocations", Dimensions=[{"Name":"RuleName","Value":<rule>}], Period=60, Statistics=["Sum"]) returns >= 1 datapoint and the Sum over the window is >= 1;
  2. GetMetricStatistics(Namespace="AWS/Events", MetricName="IngestionToInvocationSuccessLatency", same Dimensions, Period=60, Statistics=["SampleCount","Minimum"]) returns >= 1 datapoint;
  3. every such datapoint carries Unit == "Milliseconds" and Minimum >= 0.

Actual (emulator): the check is terminated at the 60 s harness cap with none of 1-3 observed. Its own internal budgets are 120 s for the delivery leg and 300 s for each of the two metric polls (10 s interval), i.e. it declares far more than the cap; the two metric polls return an empty Datapoints list on every probe, which is why the first of them never terminates.

## Steps to Reproduce
1. sqs.CreateQueue; read QueueArn via GetQueueAttributes; SetQueueAttributes with a Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on that ARN, conditioned StringEquals aws:SourceAccount = <account>.
2. events.PutRule(Name=<rule>, EventPattern={"source":["<unique.source>"]}, State="ENABLED") on the default bus; events.PutTargets(Rule=<rule>, Targets=[{"Id":"queue","Arn":<queue arn>}]) and assert FailedEntryCount == 0.
3. events.PutEvents(Entries=[{"Source":"<unique.source>","DetailType":"sim2real-metrics","Detail":"{}"}]) and confirm the event arrives on the queue via ReceiveMessage (this leg succeeds).
4. cloudwatch.GetMetricStatistics(Namespace="AWS/Events", MetricName="Invocations", Dimensions=[{"Name":"RuleName","Value":<rule>}], StartTime=now-5min, EndTime=now+5min, Period=60, Statistics=["Sum"]). Observe Datapoints == [] — expected at least one datapoint with Sum >= 1.
5. Repeat step 4 with MetricName="IngestionToInvocationSuccessLatency" and Statistics=["SampleCount","Minimum"]. Observe Datapoints == [] — expected at least one datapoint with Unit "Milliseconds" and Minimum >= 0. Steps 4-5 remain empty however long they are repolled, which is what blocks the check.
