Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: logs.test-transformer-grok-quotedstring-unwraps-quoted-value logs.grok-iso8601-second-out-of-range-and-twenty-first-rejected logs.grok-sixth-uriparam-in-one-match-rejected logs.grok-sysloghost-sixth-use-rejected logs.move-keys-event-without-target-key-rejected-left-untransformed
Issue-Shape-Id: com.amazonaws.cloudwatchlogs#Logs_20140328
Issue-Key: logs.test-transformer-grok-quotedstring-unwraps-quoted-value|run#3|AssertionError|assert double == {"msg": "Hello, world!"}, (
Issue-Key: cloudwatch-logs|TestTransformer|InvalidParameterException
Issue-Key: logs.grok-sixth-uriparam-in-one-match-rejected|_refusal#16|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: logs.grok-sysloghost-sixth-use-rejected|_refusal#15|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded: {result!r}")
Issue-Key: logs.move-keys-event-without-target-key-rejected-left-untransformed|_refusal#7|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Commit: 9e8c12f11bd48b19265a9f8ae9e66b5ef00f46be

# logs transformers: 4 net-new causes — grok QUOTEDSTRING keeps its quotes, ISO8601_SECOND refuses 60, the per-pattern 5-use limit is never enforced, and moveKeys accepts an event missing its target key

> _Note: this issue was identified against the code base at commit `9e8c12f11bd48b19265a9f8ae9e66b5ef00f46be`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TestTransformer

## Description
Four independent defects in the CloudWatch Logs transformation engine that backs TestTransformer / PutTransformer (grok pattern library + the moveKeys processor). All four were replayed against the booted emulator; none is marked ALREADY FILED or OWNED in the suite report. Related but NOT covering issues already open: 20261023T113357Z-logs-testtransformer-stub.md (TestTransformer now answers 200, so that stub note does not describe these), 20261031T171434Z-cloudwatch-logs-the-puttransformer-leading-parser-refusal-is.md (leading-parser refusal + applyOnTransformedLogs, a different cause), and 20261128T021229Z-logs-metric-filter-log-group-and-transformer-reads.md (GetTransformer record identity/content, not grok semantics).

Cause 1 of 4: grok QUOTEDSTRING captures the surrounding quotes instead of the quoted text.
AWS: Smithy — TestTransformer(transformerConfig: Processors @length 1..20, logEventMessages: TestEventMessages @length 1..50) -> TransformedLogs; errors InvalidOperationException/InvalidParameterException/ServiceUnavailableException. The Grok.match member documents the supported grok pattern set (CloudWatch-Logs-Transformation-Configurable.html#CloudWatch-Logs-Transformation-Grok). Recorded behavior: with transformerConfig [{"grok":{"match":"%{QUOTEDSTRING:msg}"}}], a double-quoted event message yields the text INSIDE the quotes bound to the named capture; a single-quoted message likewise; a quoted value that itself holds escaped quotes is captured whole (quotes included); and a message with no leading quote captures nothing and is refused with InvalidParameterException and the message "Grok pattern was unable to capture any fields" (fixed text, no variable part).
Emulator: the capture retains the delimiting quote characters — for a double-quoted message the named field came back as the message text wrapped in its own quote characters rather than the inner text (replay: parsed to {'msg': '"Hello, world!"'} where AWS gives {'msg': 'Hello, world!'}).
Why: a client that groks quoted fields (HTTP request lines, syslog messages, CSV-ish payloads) gets every such field value polluted with literal quote characters, so downstream filters, metric filters and Insights predicates comparing the field to an unquoted literal never match.
Fix: the grok pattern library used by the transformation engine behind TestTransformer/PutTransformer — the QUOTEDSTRING definition must capture the quoted body, not the delimiters, while still returning the whole value when it contains escaped quotes.
Traces: logs.test-transformer-grok-quotedstring-unwraps-quoted-value.

Cause 2 of 4: grok ISO8601_SECOND refuses a second of 60, so a valid TestTransformer call is refused.
AWS: recorded behavior only (the Smithy model constrains only the list lengths above; the pattern semantics live in the Supported-grok-patterns documentation referenced by Grok.match). ISO8601_SECOND accepts a one- or two-digit second from 0 through 60 inclusive, optionally followed by a '.' or ':' and fractional digits; only a value past the largest second (61) is refused, and that refusal is InvalidParameterException with the message "Grok pattern was unable to capture any fields" (fixed text).
Emulator: TestTransformer with transformerConfig [{"grok":{"match":"sec=%{ISO8601_SECOND:sec}"}}] over the event "sec=60" is REFUSED with InvalidParameterException "Grok pattern was unable to capture any fields" (HTTP 400) instead of returning the capture {"sec":"60"}. The emulator's ISO8601_SECOND therefore stops short of the documented upper bound (and the same pattern must still accept the colon/decimal fractional forms).
Why: a leap-second timestamp — a legitimate value in real log data — makes the whole transformer fail at the API instead of parsing, so a client's valid configuration is rejected and, on ingest, matching events lose all their parsed fields.
Fix: the ISO8601_SECOND entry in the grok pattern library of the transformation engine (its numeric range and fractional-part alternatives).
Traces: logs.grok-iso8601-second-out-of-range-and-twenty-first-rejected.

Cause 3 of 4: the per-pattern "used at most 5 times in one match" limit is not enforced by PutTransformer or TestTransformer.
AWS: recorded behavior only. A single grok match may use a given named pattern at most 5 times; a sixth use of the SAME pattern name is refused by BOTH PutTransformer and TestTransformer with InvalidParameterException and the message "Pattern '<PATTERN_NAME>' is used more than the allowed limit of 5 times" — the fixed text is "Pattern '" / "' is used more than the allowed limit of 5 times" and the variable part is the offending pattern name taken from the request's match string (e.g. URIPARAM, SYSLOGHOST). The limit is counted per pattern name, so five uses of one pattern plus five of another in the same match is accepted. A refused PutTransformer must leave the previously installed transformerConfig untouched (GetTransformer still returns it, or [] when none was installed).
Emulator: both calls succeed. PutTransformer with six URIPARAM uses in one match returned HTTP 200 with an empty body instead of the refusal; TestTransformer with six SYSLOGHOST uses returned HTTP 200 and happily emitted all six captures (host0..host5) instead of refusing.
Why: a client that exceeds the documented per-pattern limit is told its transformer is valid and installs it, then the real service refuses the identical configuration — the emulator hides a configuration error until deployment, and the emulated group ends up carrying a transformer AWS would never have stored.
Fix: validation in the transformation engine's grok compiler, applied on the request path of both the PutTransformer and the TestTransformer handler (count uses per pattern name in each match, cap 5, refuse with the message above before any processing or state mutation).
Traces: logs.grok-sixth-uriparam-in-one-match-rejected, logs.grok-sysloghost-sixth-use-rejected.

Cause 4 of 4: the moveKeys processor accepts an event that does not carry the target key, instead of refusing it.
AWS: Smithy — the MoveKeys processor "moves a key from one field to another. The original key is deleted." Recorded behavior: moveKeys requires the entry's target key to already exist in the event. With transformerConfig [{"parseJSON":{}},{"moveKeys":{"entries":[{"source":"user","target":"ctx"}]}}], an event that carries the target is transformed (source nested under target, source removed), while an event WITHOUT the target key is refused with InvalidParameterException and the message "No corresponding field. Field Name: '<target>', Processor: 'MoveKeysProcessor'" — fixed text "No corresponding field. Field Name: '" / "', Processor: 'MoveKeysProcessor'", the variable part being the missing target key name from the request's moveKeys entry. On ingest, such an event keeps only its raw @message and gains no parsed fields.
Emulator: TestTransformer returned HTTP 200 for the event missing the target key and CREATED the target, answering transformedEventMessage {"tag":"without","ctx":{"user":"u2"}} instead of raising InvalidParameterException.
Why: a client gets a silently fabricated target object where AWS reports a configuration/data error, so malformed events are indexed with invented structure instead of being left untransformed — Insights queries over the group return fields that do not exist in production.
Fix: the moveKeys processor in the transformation engine (presence check on each entry's target before moving, raising the modelled InvalidParameterException), shared by the TestTransformer handler and the ingest-time transform applied by PutLogEvents.
Traces: logs.move-keys-event-without-target-key-rejected-left-untransformed.

## Evidence
Suite: simparity-behavioral-aws-v1, 1201/1450 passed. Service heading '### logs'.

Cause 1 — logs.test-transformer-grok-quotedstring-unwraps-quoted-value [mismatch]:
  AssertionError: a double-quoted message parsed to {'msg': '"Hello, world!"'}, expected the text inside the quotes
  Expected (AWS): TestTransformer(transformerConfig=[{'grok':{'match':'%{QUOTEDSTRING:msg}'}}], logEventMessages=['"Hello, world!"']) -> transformedEventMessage {"msg":"Hello, world!"}
  Actual (emulator): transformedEventMessage {"msg":"\"Hello, world!\""} (quotes retained)

Cause 2 — logs.grok-iso8601-second-out-of-range-and-twenty-first-rejected [error]:
  botocore.errorfactory.InvalidParameterException: An error occurred (InvalidParameterException) when calling the TestTransformer operation: Grok pattern was unable to capture any fields
  Expected (AWS): TestTransformer(transformerConfig=[{'grok':{'match':'sec=%{ISO8601_SECOND:sec}'}}], logEventMessages=['sec=60']) -> HTTP 200, transformedEventMessage {"sec":"60"}; only 'sec=61' is refused with that code+message.
  Actual (emulator): HTTP 400 InvalidParameterException 'Grok pattern was unable to capture any fields' for 'sec=60'.

Cause 3 — logs.grok-sixth-uriparam-in-one-match-rejected [mismatch]:
  AssertionError: the call was expected to be refused but returned {'ResponseMetadata': {'HTTPStatusCode': 200, ...}}
  Expected (AWS): PutTransformer(logGroupIdentifier=<group>, transformerConfig=[{'grok':{'match':'%{URIPARAM:q1} ... %{URIPARAM:q6}'}}]) -> HTTP 400 InvalidParameterException "Pattern 'URIPARAM' is used more than the allowed limit of 5 times", installed config unchanged.
  Actual (emulator): HTTP 200, empty body (transformer stored).
  logs.grok-sysloghost-sixth-use-rejected [mismatch]:
  AssertionError: expected a refusal, but the call succeeded: {'transformedLogs': [{'eventNumber': 1, 'transformedEventMessage': '{"host0":...,"host5":"198.51.100.9"}'}], ... 'HTTPStatusCode': 200}
  Expected (AWS): TestTransformer with six %{SYSLOGHOST:hostN} uses -> HTTP 400 InvalidParameterException "Pattern 'SYSLOGHOST' is used more than the allowed limit of 5 times".
  Actual (emulator): HTTP 200 with all six captures returned. (Five SYSLOGHOST + five IPORHOST in one match correctly parses, so only the cap is missing.)

Cause 4 — logs.move-keys-event-without-target-key-rejected-left-untransformed [mismatch]:
  AssertionError: expected the call to be refused, but it succeeded: {'transformedLogs': [{'eventMessage': '{"tag": "without", "user": "u2"}', 'transformedEventMessage': '{"tag":"without","ctx":{"user":"u2"}}'}], ... 'HTTPStatusCode': 200}
  Expected (AWS): HTTP 400 InvalidParameterException "No corresponding field. Field Name: 'ctx', Processor: 'MoveKeysProcessor'".
  Actual (emulator): HTTP 200, target object fabricated.

Smithy (services/service-com-amazonaws-cloudwatchlogs-logs-20140328/smithy-model/com-amazonaws-cloudwatchlogs-logs-20140328.json): TestTransformer errors = InvalidOperationException(400), InvalidParameterException(400), ServiceUnavailableException(500); PutTransformer errors additionally LimitExceededException, OperationAbortedException, ResourceNotFoundException. MoveKeys doc: "This processor moves a key from one field to another. The original key is deleted."

## Steps to Reproduce
Against the booted emulator (logs endpoint), with botocore:

Cause 1:
  logs.test_transformer(transformerConfig=[{'grok': {'match': '%{QUOTEDSTRING:msg}'}}], logEventMessages=['"Hello, world!"'])
  -> expect transformedEventMessage {"msg":"Hello, world!"}; emulator returns the value with its quotes. Repeat with "'Jane Doe signed in'" (single quotes) and with '"path \\"C:\\" ok"' (escaped quotes must be kept whole), and with 'Hello, world!' (no quotes) which must be refused InvalidParameterException 'Grok pattern was unable to capture any fields'.

Cause 2:
  logs.test_transformer(transformerConfig=[{'grok': {'match': 'sec=%{ISO8601_SECOND:sec}'}}], logEventMessages=['sec=60'])
  -> expect HTTP 200 {"sec":"60"}; emulator raises InvalidParameterException 'Grok pattern was unable to capture any fields'. 'sec=61' must still be refused with exactly that code and message. Also verify the fractional/colon forms (e.g. '59.25', '30:125', '12:5', '6:75', '50:999') capture.

Cause 3:
  g = <new log group>; logs.create_log_group(logGroupName=g)
  at_limit = [{'grok': {'match': ' '.join('%%{URIPARAM:q%d}' %% n for n in range(1, 6))}}]
  logs.put_transformer(logGroupIdentifier=g, transformerConfig=at_limit)   # accepted
  over = [{'grok': {'match': ' '.join('%%{URIPARAM:q%d}' %% n for n in range(1, 7))}}]
  logs.put_transformer(logGroupIdentifier=g, transformerConfig=over)
  -> expect InvalidParameterException "Pattern 'URIPARAM' is used more than the allowed limit of 5 times" and logs.get_transformer(logGroupIdentifier=g) still returning at_limit; emulator returns 200 and overwrites.
  logs.test_transformer(transformerConfig=over, logEventMessages=['?page=1&sort=asc ...'])
  -> expect the same refusal.
  Same with six '%{SYSLOGHOST:hostN}' uses via test_transformer and put_transformer; confirm five SYSLOGHOST + five IPORHOST in one match is still accepted.

Cause 4:
  cfg = [{'parseJSON': {}}, {'moveKeys': {'entries': [{'source': 'user', 'target': 'ctx'}]}}]
  logs.test_transformer(transformerConfig=cfg, logEventMessages=['{"tag": "with", "ctx": {}, "user": "u1"}'])  # -> {"tag":"with","ctx":{"user":"u1"}}
  logs.test_transformer(transformerConfig=cfg, logEventMessages=['{"tag": "without", "user": "u2"}'])
  -> expect InvalidParameterException "No corresponding field. Field Name: 'ctx', Processor: 'MoveKeysProcessor'"; emulator returns 200 with {"tag":"without","ctx":{"user":"u2"}}. Then install cfg on a group with put_transformer and ingest both events: the event without the target must keep only its raw @message (no parsed fields) in Logs Insights, while GetLogEvents still returns both raw messages.
