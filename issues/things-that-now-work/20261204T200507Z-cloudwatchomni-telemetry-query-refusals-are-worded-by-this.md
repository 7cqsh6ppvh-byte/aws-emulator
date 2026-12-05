Issue-Source: trace-sweep-divergence
Issue-Trace: cloudwatchomni-telemetry-query-results-and-stop-refusals
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudwatchomni-telemetry-query-results-and-stop-refusals cloudwatchomni-telemetry-query-session-lifecycle cloudwatchomni-telemetry-query-validation-and-session-termination
Issue-Shape-Id: com.amazonaws.cloudwatchomni#CloudWatchOmniFrontend
Issue-Key: cloudwatchomni|GetTelemetryQueryResults|4xx->4xx|$.message
Issue-Key: cloudwatchomni|StartTelemetryQuery|4xx->4xx|$.message
Issue-Commit: d2984a87a201b7836aef6ce7dde001992451cf52

# cloudwatchomni telemetry-query refusals are worded by this emulator rather than by AWS

> _Note: this issue was identified against the code base at commit `d2984a87a201b7836aef6ce7dde001992451cf52`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTelemetryQueryResults

## Description
Two causes, both ValidationException (HTTP 400) refusals in the CloudWatch Omni telemetry-query plane whose status and error code are right but whose message text is this emulator's own prose. Under the message rule the error message is a requirement, so each is a defect. The open issue 20261204T000000Z-cloudwatchomni-starttelemetryquery-unbounded-time-range-refusal-wording.md covers a DIFFERENT clause of the same service (the unbounded-time-range refusal) and carries no replay key for either step below; neither cause is covered by it.

Cause 1 of 2: the refusal of a pagination token GetTelemetryQueryResults did not mint is reworded.
AWS: Smithy GetTelemetryQueryResults models ValidationException (HTTP 400, member message required) and is @paginated{inputToken:nextToken, outputToken:nextToken, pageSize:maxResults, items:rows}; input nextToken is a plain String with no pattern, so the model states no text. Recorded behavior: a read carrying a nextToken this service did not issue for that query is refused with HTTP 400 and the message 'Invalid nextToken'. That message is ENTIRELY fixed text — it interpolates no part of the request or of the emulator's state, so there is no variable part to fill in.
Emulator: HTTP 400 with message 'nextToken is not a valid pagination token for GetTelemetryQueryResults'.
Why: a client that branches on, logs or asserts the refusal text of a stale/foreign pagination token (a common resume-after-restart path) does not recognise the emulator's sentence, so retry and alerting logic keyed on AWS's wording does not fire.
Fix: the message passed to ValidationException in that operation's handler — the nextToken-decode failure branch of ops/get_telemetry_query_results.rs; ideally a named constant in the service's state module so the text lives in one place.
Traces: cloudwatchomni-telemetry-query-results-and-stop-refusals#task#7.

Cause 2 of 2: the refusal of a sessionId the account holds no session under is reworded, and drops the id.
AWS: Smithy StartTelemetryQuery models no ResourceNotFoundException, so an unknown session is a ValidationException (HTTP 400, message required); sessionId carries @length(1,64) and @pattern ^[a-z0-9-]+$, so a syntactically valid id that names nothing reaches this clause. Recorded behavior: the refusal is HTTP 400 with the message 'session <sessionId> not found' — fixed text 'session ' and ' not found', with <sessionId> taken VERBATIM from the request's sessionId member (the recording shows the submitted missing-session id echoed in that slot; that particular id is one run's value, not part of the template).
Emulator: HTTP 400 with the fixed sentence 'The specified session ID is not valid.', which names no id at all.
Why: the refusal no longer says WHICH session was not found, so a client (or an operator reading logs) cannot tell an unknown session from a malformed one, and text-matching error handling on AWS's wording does not fire. Losing the id also makes the failure unattributable when several sessions are in flight.
Fix: the rejection reason the session check produces for StartTelemetryQuery — query_session_rejection in the service's state module (state/telemetry_query.rs), whose returned reason ops/start_telemetry_query.rs puts into ValidationException.message; the unknown-id clause must render 'session {sessionId} not found' from the request's sessionId.
Traces: cloudwatchomni-telemetry-query-session-lifecycle#task#7 (cluster also covers cloudwatchomni-telemetry-query-validation-and-session-termination#task#4).

## Evidence
Replay of simparity-wire-aws-v1 against the emulator. Both steps answered the expected HTTP status (400) and error code; only $.message diverges:
- GetTelemetryQueryResults, cloudwatchomni-telemetry-query-results-and-stop-refusals#task#7: $.message expected 'Invalid nextToken', got 'nextToken is not a valid pagination token for GetTelemetryQueryResults'. Fixed text: the whole message; variable parts: none.
- StartTelemetryQuery, cloudwatchomni-telemetry-query-session-lifecycle#task#7 (also cloudwatchomni-telemetry-query-validation-and-session-termination#task#4): $.message expected 'session <sessionId> not found' (the recording shows the request's own missing-session id in that slot), got 'The specified session ID is not valid.'. Fixed text: 'session ' + ' not found'; variable part: the sessionId copied from the request.

## Steps to Reproduce
1. Point an AWS client at the emulator; call cloudwatchomni StartTelemetryQuerySession -> sessionId, then StartTelemetryQuery -> queryId.
2. GetTelemetryQueryResults(queryId=<id>, nextToken='<a token this service never minted for that query>') -> AWS: HTTP 400 ValidationException with message 'Invalid nextToken'; emulator: HTTP 400 with 'nextToken is not a valid pagination token for GetTelemetryQueryResults'.
3. StartTelemetryQuery(sessionId='<a well-formed id matching ^[a-z0-9-]+$ that names no session of this caller>', queryString=<any valid bounded query>) -> AWS: HTTP 400 ValidationException with message 'session <that sessionId> not found'; emulator: HTTP 400 with 'The specified session ID is not valid.'.
4. Replay fixtures cloudwatchomni-telemetry-query-results-and-stop-refusals (task#7) and cloudwatchomni-telemetry-query-session-lifecycle (task#7) to confirm both causes.
