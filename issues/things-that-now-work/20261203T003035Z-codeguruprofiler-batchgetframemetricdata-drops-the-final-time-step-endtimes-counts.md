Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order
Issue-Shape-Id: com.amazonaws.codeguruprofiler#CodeGuruProfiler
Issue-Key: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order|run#19|AssertionError|assert len(steps) == 5 and gaps == {300.0}, (
Issue-Commit: bd0cd684f091146b5510bbd610af591e2bdc5b81

# BatchGetFrameMetricData drops the final time step: endTimes counts whole resolution steps instead of covering the window holding endTime

> _Note: this issue was identified against the code base at commit `bd0cd684f091146b5510bbd610af591e2bdc5b81`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetFrameMetricData

## Description
Cause 1 of 1: BatchGetFrameMetricData returns one time step too few, because the series length is computed as floor(span / resolution) instead of covering every aggregation window the requested period touches (the window holding startTime through the window holding endTime, inclusive). Failing check: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order.

AWS: recorded behavior only — the Smithy model (services/service-com-amazonaws-codeguruprofiler-codeguruprofiler/smithy-model/com-amazonaws-codeguruprofiler-codeguruprofiler.json) declares BatchGetFrameMetricData input startTime/endTime/period/targetResolution (AggregationPeriod) and required output members startTime, endTime, resolution, endTimes (ListOfTimestamps), unprocessedEndTimes, frameMetricData; its only statement about the series size is BatchGetFrameMetricDataResponse.endTimes' doc, "List of instances, or time steps, in the time series. For example, if the period is one day (PT24H), and the resolution is five minutes (PT5M), then there are 288 endTimes in the list that are each five minutes apart" — it does not state whether the bounding windows are inclusive. The recording settles it: for startTime and endTime both aligned to 5-minute UTC boundaries and 20 minutes apart, with targetResolution PT5M, AWS answers with FIVE endTimes 300 s apart — the window holding startTime, the three windows between, and the window holding endTime. In general the series runs from the aggregation window containing startTime through the aggregation window containing endTime, inclusive of both, each step reported as the instant its window begins; the HTTP status is 200 and no error is involved.

Emulator: for the same request it answers with FOUR endTimes (the replay recorded ['2026-12-03 00:10:00+00:00', '2026-12-03 00:15:00+00:00', '2026-12-03 00:20:00+00:00', '2026-12-03 00:25:00+00:00'] for a 20-minute range at PT5M — the dates/times are this run's clock values, the defect is the COUNT). The window holding endTime is never emitted. The step spacing (300 s), the request-order of frameMetricData, resolution=PT5M and unprocessedEndTimes={} are all correct; only the last step is missing.

Why: a client that asks for a window gets the series silently truncated at its most recent end, so the newest aggregated profile in the requested period is reported as if it were outside the request. Values are positionally aligned with endTimes, so every consumer that maps endTimes[i] -> frameMetricData[*].values[i] and then reads the last element reads the second-to-last step's share; dashboards and anomaly checks that poll a trailing window never see the newest data point, and any assertion on the number of steps for a known span (288 per day, 5 per 20 minutes) fails. When startTime happens to land mid-window the truncation also shifts which window is last, so the same span returns different step counts depending on clock alignment.

Fix: the BatchGetFrameMetricData handler's time-step generation. Its own module doc already states the correct rule ("the series covers every window the requested period TOUCHES — from the one holding the period's start through the one holding its end, so both boundary instants are reported on"), but the step-count computation contradicts it by taking the number of WHOLE resolution-length stretches the period's length holds, rounded down, and walking exactly that many windows from the aligned start. The count must instead be driven by the window containing endTime, so the walk ends at (and includes) that window; the existing UTC alignment, the unprocessed-step handling and the per-metric tally are correct and should not change.

Traces: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order (asserts 5 steps 300 s apart over a 20-minute PT5M range, and that the step stamped window_start is present). Source: services/service-com-amazonaws-codeguruprofiler-codeguruprofiler/src/ops/batch_get_frame_metric_data.rs, fn time_steps (lines 341-380; step_count derived at lines 351-361 from length_nanos.div_euclid(step_nanos)), against the documented rule in the same file at lines 19-21.

## Evidence
Request: BatchGetFrameMetricData(profilingGroupName=<group>, startTime=W-10m, endTime=W+10m, targetResolution="PT5M", frameMetrics=[{shop.Checkout.handle, AggregatedRelativeTotalTime, [RUNNABLE]}, {shop.Inventory.reserve, ..., [RUNNABLE]}, {shop.Checkout.priceCart, ..., [WALL_TIME]}]) where W is a 5-minute-aligned UTC instant.

Expected (AWS, from the recording): 200 with resolution="PT5M", unprocessedEndTimes={}, and len(endTimes) == 5 with consecutive gaps of exactly 300.0 s, the series spanning the window holding startTime through the window holding endTime, and W itself present among them.

Actual (emulator): 200, resolution="PT5M", unprocessedEndTimes={}, but len(endTimes) == 4. Replay assertion:
  AssertionError: expected 5 time steps 300 s apart over a 20-minute range, got ['2026-12-03 00:10:00+00:00', '2026-12-03 00:15:00+00:00', '2026-12-03 00:20:00+00:00', '2026-12-03 00:25:00+00:00']
The step whose window begins at endTime (00:30:00+00:00 in that run) is absent. The timestamps shown are that run's clock; the requirement is the step COUNT and the inclusive span, not these values.

## Steps to Reproduce
1. CreateProfilingGroup(profilingGroupName=<group>), then ConfigureAgent(profilingGroupName=<group>, fleetInstanceId=<host>).
2. Compute W = floor(now_ms / 300000) * 300000 and PostAgentProfile for the window [W-300000, W] with a JSON callgraph whose root counts are {RUNNABLE:100, WALL_TIME:200} and whose children carry shop.Checkout.handle {RUNNABLE:80, WALL_TIME:50} and, under it, shop.Checkout.priceCart {RUNNABLE:10, WALL_TIME:30}.
3. Poll GetProfile(profilingGroupName=<group>, period="PT5M", accept="application/json") until the aggregated profile for that window exists.
4. Call BatchGetFrameMetricData(profilingGroupName=<group>, startTime=W-10min, endTime=W+10min, targetResolution="PT5M", frameMetrics=the three entries above).
5. Inspect endTimes: AWS returns 5 timestamps 300 s apart, the last one equal to endTime; the emulator returns 4 and omits the step beginning at endTime.
