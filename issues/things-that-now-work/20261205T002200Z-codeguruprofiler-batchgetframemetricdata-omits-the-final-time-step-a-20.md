Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order
Issue-Shape-Id: com.amazonaws.codeguruprofiler#CodeGuruProfiler
Issue-Key: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order|run#19|AssertionError|assert len(steps) == 5 and gaps == {300.0}, (
Issue-Commit: b4ac8b790f35bfd11b9f919718a01b54c7c4f52c

# BatchGetFrameMetricData omits the final time step: a 20-minute range at PT5M returns 4 endTimes instead of 5

> _Note: this issue was identified against the code base at commit `b4ac8b790f35bfd11b9f919718a01b54c7c4f52c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetFrameMetricData

## Description
One cause.

Cause 1 of 1: the endTimes time-series enumeration drops the step stamped at the request's endTime, so every answer is one step short and every frameMetricData.values list is one value short.

AWS: Smithy (codeguruprofiler, BatchGetFrameMetricData, POST /profilingGroups/{profilingGroupName}/frames/-/metrics): input startTime/endTime (timestamp, date-time, httpQuery), targetResolution (AggregationPeriod, httpQuery); output requires startTime, endTime, resolution, endTimes (ListOfTimestamps), unprocessedEndTimes, frameMetricData. Modelled doc for endTimes: "List of instances, or time steps, in the time series." Recorded behavior: for a request whose [startTime, endTime] span is 20 minutes with targetResolution PT5M, AWS answers with 5 time steps spaced 300 s apart — the series is inclusive of BOTH range boundaries (startTime, startTime+5m, startTime+10m, startTime+15m, endTime) — and each frameMetricData entry carries exactly one value per time step (null at the steps with no aggregated profile). The step count is therefore (endTime-startTime)/resolution + 1, not (endTime-startTime)/resolution.

Emulator: the same request returns only 4 time steps — the boundaries startTime .. endTime-resolution, i.e. the step at the request's endTime is never emitted. Replay output: expected 5 time steps 300 s apart over a 20-minute range, got ['2026-12-05 00:00:00+00:00', '2026-12-05 00:05:00+00:00', '2026-12-05 00:10:00+00:00', '2026-12-05 00:15:00+00:00'] (the step at 00:20:00+00:00, equal to the request's endTime, is missing). Status is 200 and no error is raised, so the shortfall is silent. The dates/clock values here are per-run; the requirement is the COUNT and the spacing: one step per resolution boundary from startTime through endTime inclusive.

Why: a client reading the time series mis-aligns it. Callers index the series positionally (values[i] belongs to endTimes[i]) and compute the window from the last element; with the final boundary absent, the most recent resolution bucket is invisible, charts/alarms silently lose their newest point, and any caller that derives the covered range from endTimes[-1] concludes the data ends one resolution period earlier than the endTime it asked for. A caller that sizes a buffer as (endTime-startTime)/resolution+1 also sees a short values list for every requested frameMetric.

Fix: the BatchGetFrameMetricData handler's time-step enumeration in the codeguruprofiler service crate — the loop that walks startTime to endTime by the resolved resolution must include the endTime boundary (inclusive upper bound), and the per-frame values vectors (and the unprocessedEndTimes keying) must be built from that same, one-longer, step list so values stay 1:1 with endTimes.

Traces: codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order (the check posts one agent profile, waits for the PT5M aggregate, then requests a 20-minute window at targetResolution PT5M).

## Evidence
Check codeguruprofiler.batch-get-frame-metric-data-mixed-batch-answers-every-entry-in-order, verdict mismatch.

Assertion that failed (check_codeguruprofiler_batch_get_frame_metric_data_mixed_batch_answers_every_entry_in_order.py:128):
    steps = [s['value'] for s in answer['endTimes']]
    gaps = {(b - a).total_seconds() for a, b in zip(steps, steps[1:])}
    assert len(steps) == 5 and gaps == {300.0}

Expected (real AWS): 5 endTimes, 300 s apart, covering startTime .. endTime inclusive for a request with endTime - startTime = 20 min and targetResolution=PT5M.
Actual (emulator): 4 endTimes — AssertionError: expected 5 time steps 300 s apart over a 20-minute range, got ['2026-12-05 00:00:00+00:00', '2026-12-05 00:05:00+00:00', '2026-12-05 00:10:00+00:00', '2026-12-05 00:15:00+00:00'].
The gap set is correct (300 s); only the final boundary step (== the request's endTime) is absent. HTTP status 200, no error code — the response is silently short. The concrete timestamps above are per-run values; the invariant is len(endTimes) == (endTime-startTime)/resolution + 1 and len(frameMetricData[i]['values']) == len(endTimes).

## Steps to Reproduce
1. cgp.create_profiling_group(profilingGroupName=G) and cgp.configure_agent(profilingGroupName=G, fleetInstanceId=<any>).
2. Compute window_end = floor(now, 5 min), window_start = window_end - 5 min; post one agent profile covering [window_start, window_end] via cgp.post_agent_profile(profilingGroupName=G, agentProfile=<json callgraph>, contentType='application/json').
3. Poll cgp.get_profile(profilingGroupName=G, period='PT5M', accept='application/json') until the aggregate exists.
4. Call cgp.batch_get_frame_metric_data(profilingGroupName=G, startTime=window_start-10min, endTime=window_start+10min, targetResolution='PT5M', frameMetrics=[{frameName, type:'AggregatedRelativeTotalTime', threadStates:[...]}, ...]).
5. Observe len(response['endTimes']) == 4 (steps startTime .. endTime-5min) where AWS returns 5 (startTime .. endTime inclusive), and each frameMetricData[i]['values'] has 4 entries instead of 5.
