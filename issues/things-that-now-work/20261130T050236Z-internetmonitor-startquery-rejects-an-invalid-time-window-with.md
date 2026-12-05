Issue-Source: trace-sweep-divergence
Issue-Trace: internetmonitor-start-query-validation-errors
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: internetmonitor-start-query-validation-errors
Issue-Shape-Id: com.amazonaws.internetmonitor#InternetMonitor20210603
Issue-Key: internetmonitor|StartQuery|4xx->4xx|$.code
Issue-Key: internetmonitor|StartQuery|4xx->4xx|$.message
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# internetmonitor: StartQuery rejects an invalid time window with the wrong, unmodeled error identity — BadRequestException "Invalid request body" instead of ValidationException "Invalid time window specified"

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQuery

## Description
Cause 1 of 1: StartQuery refuses a request whose StartTime/EndTime pair is not an acceptable query window, but it refuses it with the wrong error code and the wrong error message — and with an error shape that StartQuery does not even model.

AWS: Smithy (services/service-com-amazonaws-internetmonitor-internetmonitor20210603/smithy-model/com-amazonaws-internetmonitor-internetmonitor20210603.json) StartQuery — POST /v20210603/Monitors/{MonitorName}/Queries, success 200, output StartQueryOutput{QueryId required}; required input MonitorName (@httpLabel, @length 1..255, @pattern ^[a-zA-Z0-9_.-]+$), StartTime and EndTime (Timestamp, @timestampFormat date-time), QueryType; optional FilterParameters, LinkedAccountId (@length 12..12). StartQuery's modeled error set is exactly AccessDeniedException (403), InternalServerException (500), LimitExceededException (403), ThrottlingException (429) and ValidationException (400, 'Invalid request.') — BadRequestException exists in the model as a shape but is NOT bound to StartQuery, so it is not a legal error for this operation. The model pins no textual rule for the time window, so the message is recorded behavior only: the recording shows a StartQuery whose time window is unacceptable refused with HTTP 400, error code ValidationException, message "Invalid time window specified". That message is entirely fixed text — it interpolates nothing from the request and nothing from state, so the requirement is the literal string, not any timestamp from the recording. The window values themselves (the concrete StartTime/EndTime instants in the recording) are per-run inputs and are not part of the requirement; what is required is that an unacceptable window (EndTime not after StartTime / a window outside the queryable retention range) is the thing being discriminated and that it yields this error identity.

Emulator: the call is refused with the right HTTP status (400) but the wrong identity on both fields the replay compares: $.code is 'BadRequestException' where AWS sends 'ValidationException', and $.message is 'Invalid request body' where AWS sends 'Invalid time window specified'. The emulator therefore has no time-window validation of its own at all — the request is falling through to the generic request-body refusal (the same 400/BadRequestException/"Invalid request body" pair the emulator uses for other malformed StartQuery bodies), so every malformed StartQuery collapses onto one undifferentiated error. Both recorded steps of the fixture's validation sweep (task#2 and task#4) diverge identically, which is what shows the fall-through: two different bad windows produce the same generic body error.

Why: a client relying on AWS's behavior cannot handle this rejection. The AWS SDKs deserialize a modeled error by matching the response's error code against the operation's error set, so 'BadRequestException' — unbound to StartQuery — does not deserialize into a typed exception at all: `except ValidationException` / `catch (ValidationException)` never fires, and the caller sees an opaque generic client error instead. Code that distinguishes "my time window is wrong, narrow it and retry" from "my request body is malformed, fix the serialization" takes the wrong branch, since the emulator reports the latter for the former. And a user-facing message built from the error text says the request body is invalid when the only thing wrong is the window, sending the operator to debug the wrong thing.

Fix: StartQuery's input validation in this service crate (the StartQuery handler's pre-dispatch validation, plus the shared refusal text the crate's error construction draws on). Validate the StartTime/EndTime window explicitly and ahead of the generic body check, and emit HTTP 400 with error code ValidationException and the fixed message "Invalid time window specified". Leave the generic 400/BadRequestException "Invalid request body" refusal for genuinely malformed bodies, and keep accepting a well-formed request with a valid window as a 200 with a minted QueryId.

Related open issues, none of which cover this cause: 20261127T054551Z-internetmonitor-startquery-refuses-a-valid-query-with-http.md (StartQuery answering 400 for a request AWS ACCEPTS — the opposite direction, and nothing about error identity on a rejection), and 20261127T125225Z-internetmonitor-2-net-new-query-interface-causes-startquery.md (StartQuery wrongly ACCEPTING FilterParameters=[], where the correct refusal genuinely is BadRequestException "Invalid request body"; plus the form of the minted QueryId). Neither names the time-window validation path or this fixture step, so this divergence is net-new and is not owned by them. Note the interaction for a fixer: the two refusals are NOT the same error — an empty FilterParameters list is BadRequestException "Invalid request body", an unacceptable time window is ValidationException "Invalid time window specified" — so the fix must keep them distinct rather than unify them.

Traces: internetmonitor-start-query-validation-errors#task#2 (representative) and internetmonitor-start-query-validation-errors#task#4, the same cluster.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 9 fixtures replayed, 78 steps, 76 passed, 2 mismatched, score 97.4%. The single divergence cluster is this one.

Cluster key: service=internetmonitor|StartQuery|status=400->400|keys=$.code,$.message
Fixture: internetmonitor-start-query-validation-errors
Representative step: task#2 (cluster also contains task#4; affected_count 2)
Verdict: mismatch (stub_path empty, owned_by empty — not blocked by an unimplemented operation and not owned by any open issue)

Expected status 400, actual status 400 — the status is correct; the error identity is not:
* $.code: value_mismatch — expected 'ValidationException', got 'BadRequestException'
* $.message: value_mismatch — expected 'Invalid time window specified', got 'Invalid request body'

Fixed vs variable text: the expected message "Invalid time window specified" is 100% fixed text — it carries no name, id, timestamp, limit or member name from the request or from emulator state, so it must be reproduced verbatim. Likewise the error code 'ValidationException' is fixed. The only per-run values in these steps are the monitor name and the StartTime/EndTime instants in the request, and none of them appear in the required response text.

Model evidence that the emitted code is not merely different but illegal for this operation: smithy_query(operation=StartQuery).errors = [AccessDeniedException/403, InternalServerException/500, LimitExceededException/403, ThrottlingException/429, ValidationException/400]. BadRequestException (com.amazonaws.internetmonitor#BadRequestException, client error, httpError 400, doc 'A bad request was received.') is defined in the model but is NOT in StartQuery's error list, so an SDK cannot map it to a typed exception for this call. ValidationException (com.amazonaws.internetmonitor#ValidationException, client error, httpError 400, doc 'Invalid request.') is the modeled 400 for StartQuery.

That both task#2 and task#4 — two different unacceptable windows — produce the identical generic body error is the evidence that no time-window check exists and the requests are falling through to the catch-all 400.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1). Fixture internetmonitor-start-query-validation-errors diverges at steps task#2 and task#4; everything else in the fixture passes.
3. By hand: CreateMonitor(MonitorName=<name>) and poll GetMonitor until Status=ACTIVE.
4. Call StartQuery(MonitorName=<name>, QueryType=MEASUREMENTS, StartTime/EndTime set to an unacceptable window — e.g. EndTime at or before StartTime, and separately a window outside the queryable retention range), with FilterParameters omitted so the empty-list defect tracked in 20261127T125225Z-... is not in play.
5. Observe the response. AWS answers HTTP 400 with error code ValidationException and message "Invalid time window specified". The emulator answers HTTP 400 with error code BadRequestException and message "Invalid request body".
6. Confirm the SDK-level consequence: with a generated AWS SDK client, catch the modeled ValidationException around the call. Against AWS the typed exception is raised; against the emulator nothing matches and a generic client error surfaces instead, because BadRequestException is not in StartQuery's modeled error set.
7. After fixing, re-replay internetmonitor-start-query-validation-errors steps task#2 and task#4, and re-check that a genuinely malformed StartQuery body (e.g. FilterParameters=[]) still yields 400/BadRequestException/"Invalid request body" rather than being folded into the new time-window error.
