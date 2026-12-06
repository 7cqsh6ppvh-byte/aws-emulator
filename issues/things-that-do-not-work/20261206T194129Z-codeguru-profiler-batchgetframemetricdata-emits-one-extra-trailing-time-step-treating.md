Issue-Source: trace-sweep-divergence
Issue-Trace: codeguruprofiler-read-only-analysis-paths
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: codeguruprofiler-read-only-analysis-paths
Issue-Shape-Id: com.amazonaws.codeguruprofiler#CodeGuruProfiler
Issue-Key: codeguru-profiler|BatchGetFrameMetricData|2xx->2xx|$.endTimes[*]
Issue-Key: codeguru-profiler|BatchGetFrameMetricData|2xx->2xx|$.frameMetricData[*].values[*]
Issue-Commit: ab701c52e79a09c340c77b4b330fa5a58483ad4c

# BatchGetFrameMetricData emits one extra trailing time step, treating the period end as inclusive

> _Note: this issue was identified against the code base at commit `ab701c52e79a09c340c77b4b330fa5a58483ad4c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetFrameMetricData

## Description
One cause.

Cause 1 of 1: the frame-metric time series carries one time step too many, because the emulator counts the aggregation window that OPENS at the requested period's end as a step of the series.

AWS: Smithy: BatchGetFrameMetricData (POST /profilingGroups/{profilingGroupName}/frames/-/metrics, http code 200) returns the required members startTime, endTime, resolution, endTimes (ListOfTimestamps), unprocessedEndTimes and frameMetricData (list of FrameMetricDatum, whose required `values` is one value per step). The resolution comes from AggregationPeriod (PT5M | PT1H | P1D), and BatchGetFrameMetricDataRequest.endTime is documented as "The end time of the time period for the returned time series values". The model does not state the bucketing rule in prose, so for the step COUNT this is recorded behavior only: the recording shows the requested period being cut into exactly (period length / resolution) steps, i.e. the period's end bound is EXCLUSIVE — the aggregation window that begins exactly at `endTime` lies outside the requested period and is NOT reported. For a one-hour period at the PT5M resolution the recorded response therefore carries 12 entries in `endTimes` and 12 entries in each `frameMetricData[*].values`, the last instant being the final window that opens strictly before `endTime`.

Emulator: the response is HTTP 200 with the right shape, but `endTimes` has 13 entries and `frameMetricData[0].values` has 13 entries for the same request — one extra trailing element each. The replayed step reports `$.endTimes[12]: extra (expected None, got {'value': '2026-12-06T19:40:00.000Z'})` and `$.frameMetricData[0].values[12]: extra (expected None, got None)`; the extra instant is exactly the requested period's end bound, and its metric value is null because no aggregated profile exists in that not-yet-requested window. The cause is the step walk in `time_steps`, whose loop guard breaks only when a window's start is STRICTLY GREATER than the period end key (`if !steps.is_empty() && instant_key(step_start) > end_key { break; }`), so a window starting exactly at `endTime` is pushed as a step. The surrounding module documentation states this inclusive rule deliberately ("the series covers BOTH bounds of the requested period ... a period whose bounds sit on a window boundary holds its length over the resolution PLUS ONE step"), so the comment encodes the same off-by-one and must be corrected with the code.

Why: a client charting or diffing the series gets one spurious bucket past the window it asked for. Because the trailing bucket has no aggregated profile behind it, its metric value is null while its timestamp is a real instant, so consumers that zip `endTimes` with `frameMetricData[*].values` plot a phantom gap at the end of every query, and callers that page by using the last `endTimes` entry as the next `startTime` re-request a window they already covered. Any consumer that asserts `len(endTimes) == (endTime - startTime) / resolution` — the invariant the recorded AWS answers satisfy — fails against the emulator for every aligned period, and `unprocessedEndTimes` is likewise reasoned about over a series one element too long.

Fix: the time-step enumeration in this operation's handler — the `time_steps` walk must treat the requested period's end as exclusive, stopping before any window whose start instant is at or after the period end (break when `instant_key(step_start) >= end_key`, keeping the existing "first window is always a step" behavior for periods shorter than one resolution), and the `max_steps` bound and the module's rule documentation must drop the "plus the one step the period's end opens" allowance so the series length is period length over resolution.

Traces: codeguruprofiler-read-only-analysis-paths#task#3.

## Evidence
Fixture codeguruprofiler-read-only-analysis-paths, step task#3, operation BatchGetFrameMetricData, verdict mismatch.

Expected (recorded AWS): HTTP 200 with `endTimes` and `frameMetricData[0].values` of 12 elements each — indices 0..11 only; there is no index 12.

Actual (emulator): HTTP 200 with 13 elements each. Replay detail, verbatim:
  $.endTimes[12]: extra (expected None, got {'value': '2026-12-06T19:40:00.000Z'})
  $.frameMetricData[0].values[12]: extra (expected None, got None)

The extra trailing instant is the requested period's own end bound (the window that OPENS at `endTime`), and its paired metric value is null. The timestamp itself is a per-recording value, not a requirement; the requirement is the element COUNT — one step per aggregation window that opens strictly inside [startTime, endTime).

Source of the off-by-one: services/service-com-amazonaws-codeguruprofiler-codeguruprofiler/src/ops/batch_get_frame_metric_data.rs, `time_steps` loop guard at line 381 (`if !steps.is_empty() && crate::state::instant_key(step_start) > end_key { break; }`) and its `max_steps` bound at lines 366-370 (`MAX_PERIOD.as_secs() / step_seconds` then `.saturating_add(1)`); the inclusive rule is also asserted in the module doc comment at lines 19-31.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the wire corpus (replay_wire_corpus) and look at fixture `codeguruprofiler-read-only-analysis-paths`, step `task#3`.
3. Equivalently by hand: create a profiling group and post/aggregate profiles for it, then call BatchGetFrameMetricData on it — POST /profilingGroups/{profilingGroupName}/frames/-/metrics?startTime=<T>&endTime=<T+1h>&targetResolution=PT5M with a `frameMetrics` body — choosing startTime and endTime aligned to five-minute boundaries one hour apart.
4. Count the elements of `endTimes` and of `frameMetricData[0].values` in the 200 response. AWS returns 12 of each (the last being the final window opening before endTime); the emulator returns 13, the extra trailing instant being endTime itself with a null metric value.
5. The same +1 shows at the other resolutions: any period that is an exact multiple of the requested resolution comes back with one step more than period/resolution.
