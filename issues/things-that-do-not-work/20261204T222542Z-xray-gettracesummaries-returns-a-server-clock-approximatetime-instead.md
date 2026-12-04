Issue-Source: trace-sweep-divergence
Issue-Trace: xray-trace-summaries-hourly-pagination
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: xray-trace-summaries-hourly-pagination xray-trace-window-unit-mistakes
Issue-Shape-Id: com.amazonaws.xray#AWSXRay
Issue-Key: xray|GetTraceSummaries|2xx->2xx|$.ApproximateTime
Issue-Commit: 20faff6bd10257e194266500839414d91e710e4b

# xray GetTraceSummaries returns a server-clock ApproximateTime instead of the page's start time

> _Note: this issue was identified against the code base at commit `20faff6bd10257e194266500839414d91e710e4b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTraceSummaries

## Description
Cause 1 of 1: GetTraceSummaries populates the output member ApproximateTime with a value derived from the emulator's own clock/boot time rather than with the start time of the page of results it is returning.

AWS: Smithy model services/service-com-amazonaws-xray-awsxray/smithy-model/com-amazonaws-xray-awsxray.json, operation GetTraceSummaries (POST /TraceSummaries, HTTP 200), output shape GetTraceSummariesResult, member ApproximateTime -> Timestamp, documented as "The start time of this page of results." Combined with the required input members StartTime/EndTime and the paginated trait (inputToken/outputToken NextToken, items TraceSummaries), AWS reports for each page the start instant of the window that page covers: for the first page that is the request's StartTime, and for a continuation page it is the start of the sub-window the NextToken resumes at. It is a function of the request's time range and the pagination cursor only; it is never the server's current time.

Emulator: for every GetTraceSummaries call in the corpus the emulator answers 200 but serializes a single constant, clock-derived instant into $.ApproximateTime that bears no relation to the requested window. On the replayed steps the recorded response carries the requested hour-aligned window start while the emulator answers an earlier, unrelated epoch-seconds value (recording: $.ApproximateTime value_mismatch, expected 1796421600, got 1796419461 — those two numbers are this run's values, not the requirement; the requirement is that the member equal the start of the window the returned page covers). The same single value is emitted for the first page and for each NextToken continuation, and for a differently-shaped request window in a second fixture, so the member is plainly not computed from the request at all.

Why: a client that paginates trace summaries uses ApproximateTime to label and to advance its scan window — it is the documented anchor of the page. Because the emulator returns a fixed server-clock instant, a paging client cannot tell which slice of its StartTime..EndTime range it has just consumed: pages appear to come from a window the caller never asked for, time-bucketed UIs and ingestion loops (console trace lists, exporters that checkpoint on ApproximateTime) place every page at the wrong instant, and a loop that advances its cursor from ApproximateTime either re-reads the same window forever or skips the range entirely. It also makes the value go stale/non-deterministic across runs, so assertions on the page anchor cannot hold.

Fix: the GetTraceSummaries handler/response construction in the xray service crate — derive ApproximateTime from the resolved query window (request StartTime for the first page, the resumed sub-window start carried by NextToken for continuations) and serialize that into the output shape, instead of stamping the emulator's current/boot time. The pagination cursor must carry the window offset for continuation pages to be able to report it.

Traces: xray-trace-summaries-hourly-pagination#task#1 (representative), xray-trace-summaries-hourly-pagination#task#2, xray-trace-summaries-hourly-pagination#task#4, xray-trace-window-unit-mistakes#task#5.

Not covered by any open issue: the existing open xray GetTraceSummaries issues concern different root causes — 20261025T043615Z-xray-3-net-new-behavioral-root-causes-getservicegraph.md (ResponseTimeRoot never derived) and 20261121T160051Z-cloudwatch-ecs-ssm-xray-2-net-new-causes.md (summaries stay empty for Fargate-published segments) — neither touches the ApproximateTime page anchor, and the replay reports this cluster as unowned.

## Evidence
Replay cluster service=xray|GetTraceSummaries|status=200->200|keys=$.ApproximateTime, verdict mismatch, expected_status 200 / actual_status 200.
Detail: "$.ApproximateTime: value_mismatch (expected 1796421600, got 1796419461)".
Expected (AWS, per Smithy doc "The start time of this page of results."): $.ApproximateTime == the start of the window the returned page covers (the request's StartTime on the first page; the resumed sub-window start on a NextToken page).
Actual (emulator): a constant instant taken from the emulator's own clock, identical across the first page, both continuation pages and a second fixture with a different requested window.
Affected steps: xray-trace-summaries-hourly-pagination#task#1, #task#2, #task#4 and xray-trace-window-unit-mistakes#task#5 (4 steps, affected_count 4).

## Steps to Reproduce
1. git_clone, boot the emulator from the checkout.
2. Replay fixture xray-trace-summaries-hourly-pagination, step task#1: POST /TraceSummaries with StartTime at an hour boundary and EndTime at the end of that hour.
3. Compare $.ApproximateTime in the 200 response against the request's StartTime: the emulator returns an unrelated, clock-derived epoch-seconds value instead.
4. Follow the returned NextToken (steps task#2 and task#4) — $.ApproximateTime does not advance with the page window; the identical value is returned again.
5. Replay xray-trace-window-unit-mistakes#task#5, which requests a differently-shaped window, and observe the same constant value, confirming it is not derived from the request.
