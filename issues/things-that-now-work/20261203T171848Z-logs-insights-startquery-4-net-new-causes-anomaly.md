Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: logs.insights-anomaly-without-preceding-pattern-rejected logs.insights-anomaly-window-starting-before-group-creation-rejected logs.insights-filter-index-function-operand-rejected logs.insights-jsonparse-argument-count-rejected logs.insights-unnest-without-into-target-rejected
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs.insights-anomaly-without-preceding-pattern-rejected|_refusal#22|AssertionError|raise AssertionError(f"expected StartQuery to be refused, it returned {out!r}")
Issue-Key: logs.insights-anomaly-window-starting-before-group-creation-rejected|run#15|AssertionError|assert got == ("MalformedQueryException", _BASELINE_REFUSAL), (
Issue-Key: logs.insights-filter-index-function-operand-rejected|run#17|AssertionError|assert msg.startswith(_HEAD) and msg.endswith(_TAIL), (
Issue-Key: logs.insights-jsonparse-argument-count-rejected|run#23|AssertionError|assert (a, b) == (head, head + len(cmd) - 1), (
Issue-Key: logs.insights-unnest-without-into-target-rejected|run#16|AssertionError|assert (code, msg) == ("MalformedQueryException", expected), (
Issue-Commit: 3425fae5b35863a59dfe10ef63085bafecc1fb79

# logs Insights StartQuery: 4 net-new causes — `anomaly` without `pattern` accepted, wrong anomaly-baseline and filterIndex refusal text, and refusal offsets measured over the submitted query instead of the compiled one

> _Note: this issue was identified against the code base at commit `3425fae5b35863a59dfe10ef63085bafecc1fb79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartQuery

## Description
Four net-new root causes in the CloudWatch Logs Insights `StartQuery` query validation / refusal-message path. All four are about the synchronous HTTP 400 `MalformedQueryException` AWS answers at submission time (Smithy, com.amazonaws.cloudwatchlogs#StartQuery: errors include MalformedQueryException, errorKind client, httpError 400; queryString is required, @length 0..10000). None of these is covered by the open issue 20261127T155721Z-logs-startquery-performs-no-query-validation-27-malformed.md (that issue enumerates function-arity, argument-range and command-sequencing rules; the `anomaly` and `unnest` grammar rules and the offset base below are not among its 27 rules), nor by 20261127T155721Z-logs-insights-10-documented-cwli-functions-parse-but.md or 20261127T155721Z-logs-insights-9-more-evaluation-divergences-lookup-and.md.

Cause 1 of 4: `anomaly` not preceded by `pattern` (and `anomaly` given an argument) is accepted instead of refused.
AWS: the CWLI `anomaly` command is only legal directly after a `pattern` command and takes no argument (https://docs.aws.amazon.com/AmazonCloudWatch/latest/logs/CWL_QuerySyntax-Anomaly.html). `fields @timestamp, @message | anomaly` is refused at StartQuery with HTTP 400, Error Code `MalformedQueryException`, message whose fixed text is `Compile Error - Anomaly compilation Failed : Anomaly operation has to be used after Pattern`, followed by the service envelope ` (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <this request's id>; Proxy: null)` — the request id is the only per-call part. `pattern @message | anomaly @message` and `fields @timestamp, @message | pattern @message | anomaly @message` are refused with the fixed text `unexpected symbol found <symbol> at line 1 and position <pos>`, where <symbol> is the offending token (`@`) and <pos> is its index in the COMPILED query text (see Cause 4), both taken from the request.
Emulator: StartQuery returns HTTP 200 with a queryId (observed `{'queryId': '00000000-0000-4000-8000-000000000003', ... 'HTTPStatusCode': 200}`) and starts the query.
Why: a client that relies on StartQuery to reject an illegal `anomaly` pipeline gets a queryId, then polls GetQueryResults and sees empty/Complete or a bare Failed with no diagnosis, so a grammar error is indistinguishable from 'no data matched'; query-builder and CI validation lose their only check.
Fix: the StartQuery handler's query validation (CWLI grammar check for the `anomaly` command's placement and arity) must refuse before a queryId is minted.
Traces: logs.insights-anomaly-without-preceding-pattern-rejected.

Cause 2 of 4: the anomaly baseline-window refusal uses the wrong error text (and leaves a placeholder unfilled).
AWS: `pattern @message | anomaly` over a window whose baseline end time precedes the log group's creation time (or falls outside its retention) is refused with HTTP 400 `MalformedQueryException` and the fixed message text `Compile Error - Anomaly compilation Failed : Query's baseline end time is either before the log groups creation time or exceeds the log groups log retention settings` (recorded behavior plus the Anomaly syntax doc; the message has no variable part beyond the service envelope). The refused query also leaves no record — DescribeQueries on the group lists nothing for it.
Emulator: answers `MalformedQueryException` with the message `Query's start date and time is either before the log groups creation time or exceeds the log groups log retention settings <no span>` — it emits the generic query-window refusal instead of the Anomaly compile error, drops the `Compile Error - Anomaly compilation Failed : ` prefix, says `start date and time` where AWS says `baseline end time`, and appends a literal unfilled placeholder `<no span>`.
Why: clients and test suites match on the documented refusal text to tell 'my baseline window is bad' from 'my query window is bad'; the `<no span>` placeholder also leaks emulator internals into a message AWS never varies.
Fix: the StartQuery handler's anomaly-compilation validation and its error serializer — emit the anomaly compile-error text and stop templating a span into it.
Traces: logs.insights-anomaly-window-starting-before-group-creation-rejected.

Cause 3 of 4: the `filterIndex` function-operand refusal invents its own message text.
AWS: `filterIndex` must name an indexed field compared with `=` or `in`; a function call in the operand position (e.g. `filterIndex strlen(@logStream) = 8 | fields @message`) is refused with HTTP 400 `MalformedQueryException` whose entire message is the fixed text `Query cannot be compiled` plus the service envelope ` (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <this request's id>; Proxy: null)` — AWS deliberately does not explain the operand rule (https://docs.aws.amazon.com/AmazonCloudWatch/latest/logs/CWL_QuerySyntax-FilterIndex.html).
Emulator: returns the right code but a self-authored message, `Compile Error - FilterIndex compilation Failed : FilterIndex operation does not support a function expression as an operand (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <id>; Proxy: null)`.
Why: the message is a requirement; a client asserting on AWS's `Query cannot be compiled` text (or logging it for triage) sees text AWS never sends.
Fix: the StartQuery handler's filterIndex validation / error serializer — use the generic compile refusal text for this class.
Traces: logs.insights-filter-index-function-operand-rejected.

Cause 4 of 4: refusal offsets are measured over the submitted queryString instead of the compiled query text.
AWS: a refusal that points at a position reports the offset into the COMPILED query AWS rewrites the submission into and DescribeQueries lists — `SOURCE "<logGroupName>" START=<startTime*1000> END=<endTime*1000+999> | <submitted text>` — i.e. the submitted text begins at offset 50 + len(logGroupName). This holds for both offset forms: the range form `<label> ([<start>,<end>])` (labels `Too Few Arguments` / `Too Many Arguments` for `fields jsonParse() as m` / `fields jsonParse(raw, i) as m`, the range spanning the offending command) and the point form `unexpected symbol found <EOF> at line 1 and position <pos>` (for `... | unnest doc.parts` and `... | unnest doc.parts into`, pointing just past the submitted text). The label, the offsets and the log group name all come from the request; only the envelope's request id is per-call.
Emulator: computes both forms against the raw submitted string. `fields jsonParse() as m` is refused with range `[0,22]` where AWS reports `[78,100]` (78 = 50 + len(group)); `fields jsonParse(@message) as doc | unnest doc.parts` is refused with `position 52` where AWS reports `position 130`. Code (`MalformedQueryException`) and label text are otherwise correct, and the shift is exactly the missing compiled prefix.
Why: tooling that highlights the offending span in the user's query (consoles, editors, CI linters) maps the reported offsets back through the known compiled prefix; an offset based on a different string points at the wrong characters, and a prefix-shifted variant of the same query no longer shifts as AWS's does.
Fix: the StartQuery handler's query-compilation/validation error reporting — base every reported position and range on the compiled `SOURCE "<group>" START=... END=... | ` text, the same text DescribeQueries returns as queryString.
Traces: logs.insights-jsonparse-argument-count-rejected, logs.insights-unnest-without-into-target-rejected.

## Evidence
Cause 1 — logs.insights-anomaly-without-preceding-pattern-rejected:
  Expected: HTTP 400 MalformedQueryException, message 'Compile Error - Anomaly compilation Failed : Anomaly operation has to be used after Pattern (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <rid>; Proxy: null)' for 'fields @timestamp, @message | anomaly'.
  Actual: "expected StartQuery to be refused, it returned {'queryId': '00000000-0000-4000-8000-000000000003', 'ResponseMetadata': {... 'HTTPStatusCode': 200 ...}}".

Cause 2 — logs.insights-anomaly-window-starting-before-group-creation-rejected:
  Expected: ('MalformedQueryException', "Compile Error - Anomaly compilation Failed : Query's baseline end time is either before the log groups creation time or exceeds the log groups log retention settings").
  Actual: ('MalformedQueryException', "Query's start date and time is either before the log groups creation time or exceeds the log groups log retention settings <no span>").

Cause 3 — logs.insights-filter-index-function-operand-rejected:
  Expected message: 'Query cannot be compiled (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: <uuid>; Proxy: null)'.
  Actual message: 'Compile Error - FilterIndex compilation Failed : FilterIndex operation does not support a function expression as an operand (Service: AWSLogs; Status Code: 400; Error Code: MalformedQueryException; Request ID: 80f1bedd-026b-40bf-bfa9-4cf7ddb20fc6; Proxy: null)'.

Cause 4 — logs.insights-jsonparse-argument-count-rejected:
  "'fields jsonParse() as m': range [0,22]; expected [78,100], the command after the 78-char compiled prefix" (78 = len('SOURCE "<group>" START=<ms> END=<ms> | ') = 50 + len(group)).
Cause 4 — logs.insights-unnest-without-into-target-rejected:
  Expected: 'unexpected symbol found <EOF> at line 1 and position 130 (Service: AWSLogs; ...)' for 'fields jsonParse(@message) as doc | unnest doc.parts'.
  Actual:   'unexpected symbol found <EOF> at line 1 and position 52 (Service: AWSLogs; ...)'.

## Steps to Reproduce
Setup (each cause): create a log group, a log stream, and put a few log events; use startTime/endTime seconds spanning the events.

Cause 1: call logs:StartQuery with queryString 'fields @timestamp, @message | anomaly' — expect HTTP 400 MalformedQueryException 'Compile Error - Anomaly compilation Failed : Anomaly operation has to be used after Pattern (Service: AWSLogs; ...)'; the emulator answers HTTP 200 with a queryId. Repeat with 'pattern @message | anomaly @message' and 'fields @timestamp, @message | pattern @message | anomaly @message' — expect 'unexpected symbol found @ at line 1 and position <offset of the @ in the compiled query>'.

Cause 2: note the group's creationTime from DescribeLogGroups, then call StartQuery with queryString 'pattern @message | anomaly' and startTime = creationTime/1000 - 600 (i.e. before the group existed). Expect MalformedQueryException "Compile Error - Anomaly compilation Failed : Query's baseline end time is either before the log groups creation time or exceeds the log groups log retention settings"; the emulator returns the 'start date and time' text with a trailing '<no span>'. Then DescribeQueries on the group must list no record for the refused query.

Cause 3: with two streams in the group, call StartQuery with queryString 'filterIndex strlen(@logStream) = 8 | fields @message'. Expect MalformedQueryException with message exactly 'Query cannot be compiled' + the service envelope; the emulator returns a FilterIndex-specific sentence.

Cause 4: call StartQuery with queryString 'fields jsonParse() as m' and again with 'fields i | fields jsonParse() as m' (and the 'fields jsonParse(raw, i) as m' pair). Expect 'Too Few Arguments ([a,b])' / 'Too Many Arguments ([a,b])' where a = 50 + len(logGroupName) (the length of the compiled prefix 'SOURCE "<group>" START=<startTime*1000> END=<endTime*1000+999> | ') and b = a + len(command) - 1, shifting by len(prefix) when the command is prefixed. Then call StartQuery with 'fields jsonParse(@message) as doc | unnest doc.parts' and with '... | unnest doc.parts into'. Expect 'unexpected symbol found <EOF> at line 1 and position <50 + len(group) + len(submitted text)>'. The emulator reports offsets starting at 0 of the submitted string in all four cases. Finally confirm via DescribeQueries that no refused query was started.
