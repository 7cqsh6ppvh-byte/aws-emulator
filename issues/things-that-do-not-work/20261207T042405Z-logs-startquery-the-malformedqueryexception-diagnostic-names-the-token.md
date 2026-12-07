Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: logs.malformed-query-rejected
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs.malformed-query-rejected|run#15|AssertionError|assert code_msg == expected, f"expected message {expected!r}, got {code_msg!r}"
Issue-Commit: 09ee92d01ac08c27a5adb1a20d183298bd0c94b1

# logs StartQuery: the MalformedQueryException diagnostic names the token AFTER the offending symbol

> _Note: this issue was identified against the code base at commit `09ee92d01ac08c27a5adb1a20d183298bd0c94b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQuery

## Description
Cause 1 of 1: CloudWatch Logs StartQuery correctly refuses an uncompilable Insights query with HTTP 400 / MalformedQueryException, but the compiler diagnostic embedded in the message names the wrong token — the token that FOLLOWS the symbol the parse actually failed on. Failing check id: logs.malformed-query-rejected.

AWS: Smithy (services/service-com-amazonaws-cloudwatchlogs-logs-20140328) — StartQuery takes required startTime, endTime and queryString (QueryString @length 0..10000) and models MalformedQueryException (errorKind client, httpError 400, defaulted) alongside InvalidParameterException, LimitExceededException, ResourceNotFoundException and ServiceUnavailableException. The model states no message text, so the message is recorded behavior only. The recording shows HTTP 400, error code MalformedQueryException and a message built as: the compiler's diagnostic sentence, then the per-call refusal suffix CloudWatch Logs appends. Fixed text of the diagnostic: "unexpected symbol found ", " at line ", " and position ". Its variable parts come from the request and from the service's parse of it: the offending SYMBOL — the first token the parser cannot accept in the submitted queryString; the line number; and the position, an offset into the service's rewritten query text. Fixed text of the suffix: " (Service: AWSLogs; Status Code: ", "; Error Code: ", "; Request ID: ", "; Proxy: null)"; its variable parts are the status (400), the error code (MalformedQueryException) and the request id of this very call. For a queryString whose first unparseable symbol is the pipe, the diagnostic names the pipe; the concrete position number and request id of any one run are values filling that template, not part of it.

Emulator: the status (400), the error code (MalformedQueryException) and the whole suffix are right, and the refusal correctly creates no visible query. Only the diagnostic's symbol diverges: for a query whose parse fails at the pipe, the emulator answers 'unexpected symbol found valid at line 1 and position 109 (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <this call's id>; Proxy: null)' where AWS answers 'unexpected symbol found | at line 1 and position <offset> (...)'. 'valid' is the word that comes after the pipe in the submitted query, so the reported symbol is one token late and the reported position therefore does not correspond to the symbol the sentence names.

Why: this diagnostic is the only thing that tells a client WHERE its Insights query is wrong. Naming a token that is itself perfectly legal sends the author to the wrong place in the query, and the symbol/position pair contradicts itself. Any client, CLI wrapper or test that compares the refusal text against the documented CloudWatch Logs wording fails even though the status and the error identity are right.

Fix: the error reporting of the Insights/LogsQL parser used by the logs StartQuery validation path — the place the parse failure is turned into the 'unexpected symbol found <symbol> at line <line> and position <position>' sentence. It must report the token at which the parse stopped, and the position of THAT token in the rewritten query text, instead of advancing to the next token. Related but not covering: open issue 20261127T155721Z-logs-startquery-performs-no-query-validation-27-malformed.md reports queries being ACCEPTED rather than refused (this call is refused, and the replay reports this check as owned by nothing); resolved issues 20261127T024408Z-logs-every-malformedqueryexception-from-startquery-omits-the-awslogs.md and 20261202T143441Z-logs-startquery-malformedqueryexception-message-is-not-the-refusal.md addressed the suffix and the embedded request id, and the suffix is now correct — the diagnostic token is a separate, still-diverging part of the same string.

Traces: logs.malformed-query-rejected.

## Evidence
Check logs.malformed-query-rejected, verdict mismatch:

AssertionError: expected message 'unexpected symbol found | at line 1 and position <none> (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: 4a7c8712-129f-4dc4-9ebd-a3b8ce959610; Proxy: null)', got 'unexpected symbol found valid at line 1 and position 109 (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: 4a7c8712-129f-4dc4-9ebd-a3b8ce959610; Proxy: null)'

queryString submitted: 'this is not | valid @@ Insights >>> syntax {{{'

Expected (AWS): error code MalformedQueryException, HTTP 400, message 'unexpected symbol found | at line 1 and position <offset> (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <this call's request id>; Proxy: null)'. Fixed text: 'unexpected symbol found ', ' at line ', ' and position ', ' (Service: AWSLogs; Status Code: ', '; Error Code: ', '; Request ID: ', '; Proxy: null)'. Values from the request/state: the offending symbol (the pipe, read from the submitted queryString), the line number (1), the position offset into the service's rewritten query, and the call's own request id. The literal '<offset>'/uuid of any one run are not part of the requirement — the check reads the position and the request id out of the served message and only asserts the rest.

Actual (emulator): same code, same status, same suffix; the diagnostic names 'valid' — the token following the pipe — instead of '|'. The '<none>' in the expected string is the check's placeholder: its position regex is anchored on the correct symbol, so when the symbol diverges no position can be read back.

The rejected call correctly created no visible query (that leg of the check passed before the message assertion was reached).

## Steps to Reproduce
1. Boot the emulator. logs.CreateLogGroup(logGroupName=<group>), logs.CreateLogStream, logs.PutLogEvents with one marker event.
2. Call logs.StartQuery(logGroupName=<group>, startTime=now-3600, endTime=now, queryString='this is not | valid @@ Insights >>> syntax {{{').
3. Observe the refusal: HTTP 400, Error.Code MalformedQueryException — both correct.
4. Read Error.Message. It reads 'unexpected symbol found valid at line 1 and position 109 (Service: AWSLogs; ...)'. AWS names the first symbol the parse cannot accept — the pipe — so the sentence must read 'unexpected symbol found | at line 1 and position <offset> (Service: AWSLogs; ...)' with the offset being that symbol's position in the rewritten query.
5. Re-replay behavioral check logs.malformed-query-rejected to confirm.
