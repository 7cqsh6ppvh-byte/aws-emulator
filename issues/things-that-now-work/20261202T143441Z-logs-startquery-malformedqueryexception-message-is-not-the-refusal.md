Issue-Source: trace-sweep-divergence
Issue-Trace: logs-insights-start-query-and-describe-workflow
Issue-Step: task#4
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: logs-insights-start-query-and-describe-workflow logs-log-group-query-discovery logs-osdocstat-traj-insights-query-audit-group logs-osdocstat-traj-log-group-arn-forms
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs|StartQuery|4xx->4xx|$.message
Issue-Commit: 3b5375cf793f9cace174e0dce96299ae576d2d1b

# logs: StartQuery MalformedQueryException message is not the refusal string CloudWatch Logs serves

> _Note: this issue was identified against the code base at commit `3b5375cf793f9cace174e0dce96299ae576d2d1b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQuery

## Description
One cause, seen on four replayed StartQuery refusals.

Cause 1 of 1: when CloudWatch Logs StartQuery refuses a query the Insights/LogsQL compiler cannot compile, the emulator answers the right verdict and the right error identity but a `message` string that does not reproduce the service's refusal string on the wire.

AWS: Smithy (services/service-com-amazonaws-cloudwatchlogs-logs-20140328) — `StartQuery` models `MalformedQueryException` (errorKind client, httpError 400, defaulted), alongside InvalidParameterException, LimitExceededException, ResourceNotFoundException and ServiceUnavailableException; required input members are startTime, endTime and queryString (QueryString @length 0..10000). The model does not state any message text, so the message is recorded behavior only. In the recordings a StartQuery refusal of a malformed query is HTTP 400 with `__type` `MalformedQueryException`, and the `message` is the compiler's own diagnostic sentence followed, in the same string, by the service's per-call refusal suffix. Fixed text of that suffix: `" (Service: AWSLogs; Status Code: "`, `"; Error Code: "`, `"; Request ID: "`, `"; Proxy: null)"`. Its variable parts come from the refusal and from the call itself: the status code (400 for this error class), the error code (`MalformedQueryException`), and the request id OF THIS CALL — the same 36-character uuid the response reports as its request id, which is the whole reason the service embeds it (this error exposes it nowhere else). The leading sentence is likewise variable and is the compiler diagnostic for the submitted query, e.g. `unexpected symbol found <token> at line <n> and position <p>`, with the token taken from the request's queryString and the position an offset into the service's rewritten query text.

Emulator: for the replayed refusals the status (400) and the error code (`MalformedQueryException`) are correct, but the `message` the emulator serves does not satisfy the recorded message's shape and is reported as a value mismatch against it. The replayed value is of the form `'<compiler diagnostic> (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <a uuid>; Proxy: null)'` — i.e. the suffix is present and its fixed text and its status/code fields look right, yet the string still diverges from the recorded refusal, which the replay reports as `$.message: value_mismatch (expected '<shaped-not-asserted>', got ...)`: the recorded message is the one field the corpus normalizes rather than asserting literally, and the emulator's value is what the normalization could not reconcile. Hypothesis: the embedded `Request ID:` uuid is minted independently at message-build time instead of being the request id of the refusing call that the response itself reports, so the per-call id cannot be normalized away and the two strings cannot be made to agree; a divergence in the diagnostic sentence (its token or its position offset) for the same queryString would produce the same verdict. Both are defects in the same string.

Why: a client that reads the refusal text gets something that does not round-trip as a CloudWatch Logs Insights refusal. SDK/CLI users and support paths scrape the `Error Code:`/`Request ID:` fields out of exactly this message to report a malformed query, so a request id that is not the call's own request id points at a call that never happened and makes the refusal unreportable; and any exact-message or regex comparison a caller makes against a documented Insights refusal fails against the emulator even though the status and the code are right.

Fix: the serialization of `MalformedQueryException` for the CloudWatch Logs query operations — the one place the compiler diagnostic is turned into the error `message` and the `(Service: AWSLogs; Status Code: <status>; Error Code: <code>; Request ID: <this call's request id>; Proxy: null)` suffix is appended. It must take the request id from the refusing call's own response context (never generate a fresh one) and must emit the diagnostic sentence the compiler produced for the submitted queryString, not a re-derived one. Related but not covering: open behavioral issue 20261127T024408Z-logs-every-malformedqueryexception-from-startquery-omits-the-awslogs.md reports the suffix being ABSENT entirely; here the suffix is present and the message still does not match the recorded refusal, so that issue's replay keys do not exercise this step (the replay reports this cluster as owned by nothing).

Traces: logs-insights-start-query-and-describe-workflow#task#4 (representative), and the same cause on logs-log-group-query-discovery#task#6, logs-osdocstat-traj-insights-query-audit-group#task#7, logs-osdocstat-traj-log-group-arn-forms#task#7.

## Evidence
Replayed cluster service=logs|StartQuery|status=400->400|keys=$.message, verdict mismatch, 4 affected steps.

Expected status 400, actual status 400 — the verdict and the error identity (`__type` = `MalformedQueryException`) agree; only `$.message` diverges.

$.message: value_mismatch
  expected: '<shaped-not-asserted>'  (the recorded refusal message, normalized by the corpus rather than asserted literally)
  actual:   'unexpected symbol found abc at line 1 and position 24 (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: 0b19052d-4ea9-4d8b-8328-43c9aa04d95c; Proxy: null)'

In that actual string the requirement is split as follows. Fixed text, which must appear verbatim: ' (Service: AWSLogs; Status Code: ', '; Error Code: ', '; Request ID: ', '; Proxy: null)'. Values taken from the refusal: the status code (400) and the error code (MalformedQueryException) — both correct here. Values taken from the call: the request id, which must be the request id this very response reports (the literal uuid 0b19052d-4ea9-4d8b-8328-43c9aa04d95c above is one run's value, not part of the requirement), and the leading diagnostic sentence, whose token ('abc') and position (24) must be those the compiler produced for the request's queryString.

Affected steps in this cluster: logs-insights-start-query-and-describe-workflow#task#4, logs-log-group-query-discovery#task#6, logs-osdocstat-traj-insights-query-audit-group#task#7, logs-osdocstat-traj-log-group-arn-forms#task#7.

The replay marks this cluster with an empty owned_by and an empty stub_path: no open issue carries its replay key and no unimplemented operation blocks it.

## Steps to Reproduce
1. Boot the emulator and create a log group with logs.CreateLogGroup.
2. Call logs.StartQuery against that group with startTime/endTime set and a queryString the Insights/LogsQL compiler refuses (the fixture's step submits a query whose parse fails on an unexpected symbol).
3. Observe the refusal: HTTP 400 with __type MalformedQueryException (both correct).
4. Read the response's `message` and, separately, the request id the response reports for the call. The message ends in the ' (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <uuid>; Proxy: null)' suffix, but the message as served does not reconcile with the recorded CloudWatch Logs refusal for the same query — compare the embedded Request ID against the call's own request id, and the leading diagnostic sentence (token and position) against the compiler diagnostic for the submitted queryString.
5. Replay fixture logs-insights-start-query-and-describe-workflow step task#4 (also logs-log-group-query-discovery#task#6, logs-osdocstat-traj-insights-query-audit-group#task#7, logs-osdocstat-traj-log-group-arn-forms#task#7) to see the $.message mismatch.
