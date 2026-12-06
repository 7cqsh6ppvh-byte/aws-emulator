Issue-Source: trace-sweep-divergence
Issue-Trace: networkflowmonitor-error-paths
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: networkflowmonitor-error-paths
Issue-Shape-Id: com.amazonaws.networkflowmonitor#NetworkFlowMonitor
Issue-Key: networkflowmonitor|GetMonitor|4xx->4xx|$.message
Issue-Key: networkflowmonitor|DeleteMonitor|4xx->4xx|$.message
Issue-Key: networkflowmonitor|GetScope|4xx->4xx|$.message
Issue-Key: networkflowmonitor|CreateMonitor|4xx->4xx|$.message
Issue-Commit: d77066f62316dd461ed9fb5b230b90e1394b0ba4

# networkflowmonitor error responses omit the AWS error-metadata trailer from message

> _Note: this issue was identified against the code base at commit `d77066f62316dd461ed9fb5b230b90e1394b0ba4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMonitor

## Description
Every modeled error this service returns carries only the bare error sentence in the JSON body's `message`. In the recorded AWS responses the same `message` continues with the service's error-metadata trailer, i.e. the sentence followed by " (Service: NetworkFlowMonitor, Status Code: <httpStatus>, Request ID: <requestId>) (SDK Attempt Count: <n>)". The HTTP status and the error shape are correct on all four steps; only the `message` value diverges, and it diverges by the whole trailer, not merely by a per-run id inside it.

Fixed vs variable text of the trailer: the literal tokens "(Service: ", ", Status Code: ", ", Request ID: ", ") (SDK Attempt Count: " and the service name "NetworkFlowMonitor" are FIXED text for this service; the status code is the response's own HTTP status, the request id is this response's own request id (a per-run value — it must be the id this response reports, never the id recorded in the fixture), and the attempt count is the attempt that produced the response (1 on a first, unretried attempt). The leading sentence's own variable parts likewise come from the request (the monitor ARN built from the requested monitorName and the request's Region) — the emulator already words those sentences correctly.

This is a single root cause in the service's error channel: the sentence is built per-error (e.g. `crate::state::monitor_not_found`) and serialized without the trailer, so it is missing identically for every error of every operation. Four operations show it below.

Cause 1 of 4: GetMonitor on a monitor the store does not hold.
AWS: Smithy GetMonitor errors include ResourceNotFoundException (httpError 404, "The request specifies a resource that doesn't exist"); the wording of the message body is recorded behavior only. Recorded response: HTTP 404, message "Monitor [<monitorArn>] doesn't exist (Service: NetworkFlowMonitor, Status Code: 404, Request ID: <requestId>) (SDK Attempt Count: 1)". Fixed text: "Monitor [", "] doesn't exist" plus the trailer tokens; variable: the monitor ARN (from the requested monitorName and Region), the status code, the request id.
Emulator: HTTP 404 with message "Monitor [<monitorArn>] doesn't exist" — trailer absent.
Why: a client that parses or logs the service message loses the service name, status and request id AWS puts there, so correlating a failure with a request id (the normal support/debug path) is impossible and any client assertion on the full AWS message text fails.
Fix: the error serializer / error channel for this service (the shared path that renders a modeled exception's `message`), not the individual handler sentence. Traces: networkflowmonitor-error-paths#task#1 (handler sentence at services/service-com-amazonaws-networkflowmonitor-networkflowmonitor/src/ops/get_monitor.rs:178-186, message built by crate::state::monitor_not_found).

Cause 2 of 4: DeleteMonitor on a monitor the store does not hold.
AWS: Smithy DeleteMonitor errors include ResourceNotFoundException (httpError 404); message wording is recorded behavior only. Recorded: HTTP 404, message "Monitor [<monitorArn>] doesn't exist (Service: NetworkFlowMonitor, Status Code: 404, Request ID: <requestId>) (SDK Attempt Count: 1)".
Emulator: HTTP 404, message "Monitor [<monitorArn>] doesn't exist" — trailer absent.
Why: same loss of response metadata on the delete path; a client retry/cleanup loop cannot report the request id of the failure.
Fix: same error-serialization path. Traces: networkflowmonitor-error-paths#task#2.

Cause 3 of 4: GetScope with a scope identifier that is not a valid scope ARN.
AWS: Smithy GetScope errors include ValidationException (httpError 400, "Invalid request"); scopeId is @httpLabel with length min 1. Message wording is recorded behavior only. Recorded: HTTP 400, message "The provided Scope ARN is not valid (Service: NetworkFlowMonitor, Status Code: 400, Request ID: <requestId>) (SDK Attempt Count: 1)". Fixed text: "The provided Scope ARN is not valid" plus the trailer tokens; variable: status code, request id.
Emulator: HTTP 400, message "The provided Scope ARN is not valid" — trailer absent.
Why: validation failures surfaced to a user lose the service/status/request-id context AWS supplies.
Fix: same error-serialization path. Traces: networkflowmonitor-error-paths#task#3.

Cause 4 of 4: CreateMonitor naming a scope that does not exist.
AWS: Smithy CreateMonitor errors include AccessDeniedException (httpError 403, "You don't have sufficient permission to perform this action"); scopeArn is @required, pattern ^arn:.*$. Message wording is recorded behavior only. Recorded: HTTP 403, message "scope supplied doesn't exist (Service: NetworkFlowMonitor, Status Code: 403, Request ID: <requestId>) (SDK Attempt Count: 1)". Fixed text: "scope supplied doesn't exist" plus the trailer tokens; variable: status code, request id.
Emulator: HTTP 403, message "scope supplied doesn't exist" — trailer absent.
Why: the create path's authorization failure is reported without the metadata a caller needs to attribute it.
Fix: same error-serialization path. Traces: networkflowmonitor-error-paths#task#4.

Not covered by the one open networkflowmonitor issue, 20261202T081104Z-networkflowmonitor-stopquery-accepts-a-non-uuid-queryid-with.md, which is about StopQuery accepting a non-UUID queryId with a 200 instead of a ValidationException; it says nothing about error message rendering.

## Evidence
Replay of fixture networkflowmonitor-error-paths (trace set simparity-wire-aws-v1): 35 steps, 31 passed, 4 mismatched, score 88.6%. All four mismatches are `$.message: value_mismatch` with expected_status == actual_status.

task#1 GetMonitor, status 404 -> 404
  expected $.message: "Monitor [arn:aws:networkflowmonitor:us-west-2:000000000000:monitor/<name>] doesn't exist (Service: NetworkFlowMonitor, Status Code: 404, Request ID: <requestId>) (SDK Attempt Count: 1)"
  actual   $.message: "Monitor [arn:aws:networkflowmonitor:us-west-2:000000000000:monitor/<name>] doesn't exist"

task#2 DeleteMonitor, status 404 -> 404
  expected $.message: "Monitor [<same ARN form>] doesn't exist (Service: NetworkFlowMonitor, Status Code: 404, Request ID: <requestId>) (SDK Attempt Count: 1)"
  actual   $.message: "Monitor [<same ARN form>] doesn't exist"

task#3 GetScope, status 400 -> 400
  expected $.message: "The provided Scope ARN is not valid (Service: NetworkFlowMonitor, Status Code: 400, Request ID: <requestId>) (SDK Attempt Count: 1)"
  actual   $.message: "The provided Scope ARN is not valid"

task#4 CreateMonitor, status 403 -> 403
  expected $.message: "scope supplied doesn't exist (Service: NetworkFlowMonitor, Status Code: 403, Request ID: <requestId>) (SDK Attempt Count: 1)"
  actual   $.message: "scope supplied doesn't exist"

In every case the emulator's text is a strict prefix of the expected text: the leading sentence (including its request-derived ARN) matches exactly and the trailing error-metadata segment is entirely absent. The request id inside that segment is per-run; the segment's literal tokens, the service name and the status code are not.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Fixture networkflowmonitor-error-paths, step task#1: GET /monitors/{monitorName} for a monitorName no monitor exists under. Observe HTTP 404 whose body `message` ends at "doesn't exist", with no " (Service: NetworkFlowMonitor, Status Code: 404, Request ID: ...) (SDK Attempt Count: ...)" trailer.
3. Step task#2: DELETE /monitors/{monitorName} for the same missing name -> HTTP 404, same truncated message.
4. Step task#3: GET /scopes/{scopeId} with a scopeId that is not a valid scope ARN -> HTTP 400, message "The provided Scope ARN is not valid" with no trailer.
5. Step task#4: POST /monitors with a scopeArn naming a scope that does not exist -> HTTP 403, message "scope supplied doesn't exist" with no trailer.
6. Compare each body `message` against the fixture's recorded message; the trailer is missing in all four.
