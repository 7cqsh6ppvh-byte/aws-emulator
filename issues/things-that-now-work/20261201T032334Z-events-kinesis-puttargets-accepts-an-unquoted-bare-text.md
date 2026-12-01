Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__kinesis.kinesis-target-unquoted-text-input-template-rejected
Issue-Key: events__kinesis.kinesis-target-unquoted-text-input-template-rejected|_refusal#22|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {answer!r}")
Issue-Commit: 02a9534c941bf95a725b43d394a4f2f2836b6665

# events__kinesis: PutTargets accepts an unquoted bare-text InputTemplate on a Kinesis-stream target instead of refusing it with ValidationException

> _Note: this issue was identified against the code base at commit `02a9534c941bf95a725b43d394a4f2f2836b6665`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
Cause 1 of 1: PutTargets accepts an InputTransformer whose InputTemplate is bare, unquoted text on a Kinesis-stream target, where AWS refuses the whole call and stores nothing.

AWS: PutTargets refuses an InputTransformer whose InputTemplate is not parseable JSON with HTTP 400 ValidationException (awsJson1_1), and ListTargetsByRule then shows no target for the rule. Smithy (com-amazonaws-eventbridge-awsevents, PutTargets): modeled errors are ConcurrentModificationException, InternalException, LimitExceededException, ManagedRuleException, ResourceNotFoundException — ValidationException is NOT modeled for this operation, so its code and wording are recorded behavior only, taken from the recorded refusal. InputTransformer.InputTemplate is @required, a plain string @length 1..8192, and its doc allows "valid JSON with variables in quotes or out" with each InputPathsMap key referenced as <key>; bare prose such as `signed in as <user> today` is not valid JSON and is refused, while the same text wrapped in double quotes ('"signed in as <user> today"') is a JSON string literal and is accepted. The recorded refusal message is: fixed text "Invalid InputTemplate for target " + <TargetId>, followed by " : [" and the parser's source/line/column detail — the variable parts are the Targets entry's Id and the submitted template (placeholders read as null).

Emulator: the call SUCCEEDS. PutTargets answers HTTP 200 with {'FailedEntryCount': 0, 'FailedEntries': []} and keeps the target, so the refusal and the "nothing stored" guarantee are both lost.

Why: a client wiring a Kinesis target with a malformed transformer template is told the configuration is valid; the stream then receives record data rendered from a template AWS would never have stored, and code that catches ValidationException to surface the template error to a user never sees it. Because PutTargets' ValidationException is unmodeled, clients discriminate it by message, so an accepted call is indistinguishable from a correct template.

Fix: the InputTransformer validation in the events PutTargets handler (refuse an InputTemplate that does not parse as JSON after placeholder substitution, before the target is stored) and the ValidationException message builder for that refusal. The same validation gap is reported for an SQS target under service heading events__sqs; closing it in the shared PutTargets validation path closes both.

Traces: events__kinesis.kinesis-target-unquoted-text-input-template-rejected.

## Evidence
Expected (AWS, recorded): PutTargets raises ValidationException whose message begins with the fixed text "Invalid InputTemplate for target " + the target Id from the request (here the Id "text-line"), followed by " : [" and a non-empty parser detail (Source/line/column); ListTargetsByRule then returns []. A second PutTargets with the same text quoted ('"signed in as <user> today"') is accepted, and ListTargetsByRule shows exactly that quoted template.
Actual (replay): check_events__kinesis_kinesis_target_unquoted_text_input_template_rejected.py line 130 -> _refusal line 26 — AssertionError: the call was expected to be refused but succeeded: {'FailedEntryCount': 0, 'FailedEntries': []}. No error code, no message, and the target is stored.

## Steps to Reproduce
1. iam CreateRole with a trust policy for events.amazonaws.com; kinesis CreateStream ShardCount=1 and read its StreamARN; grant the role kinesis:PutRecord on that ARN.
2. events CreateEventBus Name=<bus>; events PutRule Name=<rule> EventBusName=<bus> EventPattern={"source":["<src>"]}.
3. events PutTargets Rule=<rule> EventBusName=<bus> Targets=[{Id:"text-line", Arn:<stream arn>, RoleArn:<role arn>, InputTransformer:{InputPathsMap:{"user":"$.detail.user"}, InputTemplate:"signed in as <user> today"}}] — the template is bare text, not quoted.
4. Observe the response: AWS raises ValidationException 'Invalid InputTemplate for target text-line : [...]'; the emulator answers FailedEntryCount 0.
5. events ListTargetsByRule Rule=<rule> EventBusName=<bus> — AWS returns no targets, the emulator returns the stored target.
