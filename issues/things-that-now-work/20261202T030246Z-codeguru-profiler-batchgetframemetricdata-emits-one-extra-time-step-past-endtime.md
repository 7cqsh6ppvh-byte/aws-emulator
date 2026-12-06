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
Issue-Commit: 0c67676350e68d8d8e0669c33ee880df751b9b6e

# BatchGetFrameMetricData emits one extra time step past endTime in endTimes and frameMetricData values

> _Note: this issue was identified against the code base at commit `0c67676350e68d8d8e0669c33ee880df751b9b6e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetFrameMetricData

## Description
Cause 1 of 1: BatchGetFrameMetricData builds the response time series over a CLOSED interval instead of the half-open one AWS uses, so every response carries one time step too many.

AWS: Smithy model services/service-com-amazonaws-codeguruprofiler-codeguruprofiler — BatchGetFrameMetricData, POST /profilingGroups/{profilingGroupName}/frames/-/metrics, http code 200; output BatchGetFrameMetricDataResponse with required members startTime, endTime, resolution, endTimes (ListOfTimestamps), unprocessedEndTimes, frameMetricData (list of FrameMetricDatum, each with a parallel `values` list). The model documents the cardinality of the series on the endTimes member: "List of instances, or time steps, in the time series. For example, if the period is one day (PT24H), and the resolution is five minutes (PT5M), then there are 288 endTimes in the list that are each five minutes apart." PT24H / PT5M = 288 exactly, i.e. the series is the half-open interval [startTime, endTime) sliced by the resolution: it contains period/resolution steps and the final step's end coincides with endTime rather than starting a further step. Each frameMetricData[i].values list is index-parallel to endTimes and therefore has the same length. No ValidationException or other modeled error is involved — the recorded response is a 200.

Emulator: for the same request the emulator answers 200 but returns period/resolution + 1 steps. Replay reports two extra JSON members against the recording at the same index, one past the last expected element: `$.endTimes[12]: extra (expected None, got {'value': '2026-12-02T03:00:00.000Z'})` where the recording's endTimes ends at index 11 (12 steps), and `$.frameMetricData[0].values[12]: extra (expected None, got None)` — the parallel values list is padded in lockstep with a null, because there is no aggregated datum for the surplus bucket. The surplus timestamp is the interval's upper bound (the request's endTime, resolution-aligned), i.e. the boundary is being treated as the start of one more bucket. The concrete timestamp above is this recording's value and is not itself a requirement; the requirement is the step COUNT and the fact that no step may begin at or after endTime.

Why: clients consume endTimes and frameMetricData[*].values as index-parallel series — e.g. zipping them to plot or aggregate. Against AWS the series length is exactly period/resolution and every value slot corresponds to a real aggregation window; against the emulator every call yields one trailing bucket whose value is null, so a client that iterates to the end of endTimes reads a null/absent metric for a window AWS never reports, double-counts the boundary instant when it stitches consecutive windows together, and any client that asserts len(endTimes) == period/resolution (the relationship the model documents) fails outright.

Fix: the BatchGetFrameMetricData handler's time-series construction in the codeguru-profiler service crate — the loop that enumerates resolution-sized buckets between startTime and endTime must use a half-open upper bound (emit a step only while step_start < endTime, or equivalently emit exactly period/resolution steps), and the per-frame `values` lists must be built from the same bucket enumeration so they stay index-parallel instead of being padded with a trailing null.

Traces: fixture codeguruprofiler-read-only-analysis-paths, step task#3 (BatchGetFrameMetricData, expected 200 / actual 200, body mismatch at $.endTimes[12] and $.frameMetricData[0].values[12]).

Note on neighbouring issues: the open issue "PostAgentProfile accepts an invalid agent profile with 204 and GetProfile then serves it instead of 404" (20261022T213013Z-codeguru-profiler-postagentprofile-accepts-an-invalid-agent-profile-with-204.md) covers the other codeguru-profiler divergence in this corpus (PostAgentProfile validation) and does NOT cover this read-path bucketing defect.

## Evidence
Fixture codeguruprofiler-read-only-analysis-paths, step task#3, operation BatchGetFrameMetricData.

Expected (recorded AWS response): HTTP 200; endTimes has 12 elements (indices 0..11); frameMetricData[0].values has 12 elements (indices 0..11). Per the model's endTimes documentation the series length is period/resolution (PT24H at PT5M -> 288), i.e. the half-open interval [startTime, endTime).

Actual (emulator): HTTP 200 with 13 elements in each parallel list. Replay detail verbatim:
  $.endTimes[12]: extra (expected None, got {'value': '2026-12-02T03:00:00.000Z'})
  $.frameMetricData[0].values[12]: extra (expected None, got None)

The extra endTimes element is the interval's upper bound (the request's endTime), and the parallel values entry for it is null, so the emulator reports one aggregation window beyond the requested range with no data in it. Status and error code do not diverge (200 vs 200); the divergence is purely the series cardinality. The timestamp value shown is this run's data and is not part of the requirement.

## Steps to Reproduce
1. git_clone() the repo and boot the emulator built from it.
2. Replay the wire corpus (replay_wire_corpus) for trace set simparity-wire-aws-v1.
3. Observe fixture codeguruprofiler-read-only-analysis-paths, step task#3: POST /profilingGroups/{profilingGroupName}/frames/-/metrics with startTime, endTime, period and targetResolution query parameters plus a frameMetrics list.
4. Compare the 200 response body with the recording: the emulator's endTimes and frameMetricData[0].values each contain one more element than recorded (index 12 present where the recording stops at index 11), the surplus endTimes entry being the requested endTime boundary and the surplus values entry being null.
5. Expected: exactly period/resolution time steps, none beginning at or after endTime, with frameMetricData[*].values index-parallel to endTimes.
