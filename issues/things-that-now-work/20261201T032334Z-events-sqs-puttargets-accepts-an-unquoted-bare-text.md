Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.events-delivery-and-failure-unquoted-plain-text-template-rejected
Issue-Key: events__sqs.events-delivery-and-failure-unquoted-plain-text-template-rejected|run#11|AssertionError|assert code == "ValidationException", (
Issue-Commit: 02a9534c941bf95a725b43d394a4f2f2836b6665

# events__sqs: PutTargets accepts an unquoted bare-text InputTemplate instead of refusing it with ValidationException, and stores the target

> _Note: this issue was identified against the code base at commit `02a9534c941bf95a725b43d394a4f2f2836b6665`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
Cause 1 of 1: PutTargets accepts an InputTransformer whose InputTemplate is bare, unquoted text (not valid JSON), where AWS refuses the call.

AWS: PutTargets refuses an InputTransformer whose InputTemplate is not parseable JSON with HTTP 400 ValidationException (awsJson1_1) and stores no target. Smithy (com-amazonaws-eventbridge-awsevents, PutTargets): modeled errors are ConcurrentModificationException, InternalException, LimitExceededException, ManagedRuleException, ResourceNotFoundException — ValidationException is NOT modeled for PutTargets, so its code and wording are recorded behavior only, taken from the recorded refusal. InputTransformer.InputTemplate is @required, a plain string @length 1..8192; the member doc states the template may be "valid JSON with variables in quotes or out" and that each InputPathsMap value is referenced as <value> — a bare sentence such as `order <id> by <who>` is not valid JSON once the placeholders are read, so it is refused. The recorded refusal message is built as: fixed text "Invalid InputTemplate for target " + <TargetId> + " : [Source: (String)\"" + <template> + "\"; line: 1, column: 1]." — the variable parts are <TargetId> (the Id of the offending Targets entry in the request) and <template> (the submitted InputTemplate with every placeholder declared in InputPathsMap read as null). The target must not appear in ListTargetsByRule afterwards.

Emulator: the call SUCCEEDS. PutTargets answers HTTP 200 with FailedEntryCount 0 and no error at all (the check observed Error.Code None where ValidationException was required), so the target carrying the unparseable template is accepted and stored on the rule.

Why: a client that mis-writes a transformer template gets no feedback at configuration time; the rule keeps a target whose rendering can never match AWS's, and every later matching event is dispatched through a template AWS would never have allowed. Error-handling paths that catch ValidationException on PutTargets to reject bad user input silently pass invalid configuration through, and a subsequent ListTargetsByRule shows a target AWS would not hold.

Note: open issue 20261124T132051Z-events-sqs-5-causes-puttargets-refusal-messages-for.md (Cause 1) reports the SAME check refusing with an emulator-authored message ('InputTemplate for target text is not valid JSON.'); the emulator no longer refuses at all, so that issue's replay key no longer matches this failure and this is filed separately. The acceptance looks like an over-correction of the fixed issue 20261127T115057Z-events-sns-sqs-puttargets-refuses-a-valid-multi.md, which required a QUOTED multi-line string template to be accepted: the validation now appears to accept any string, including one that is not JSON at all.

Fix: the InputTransformer validation in the events PutTargets handler (parse the InputTemplate with the placeholders substituted and refuse an unparseable one before the target is stored) and the ValidationException message builder for that refusal.

Traces: events__sqs.events-delivery-and-failure-unquoted-plain-text-template-rejected.

## Evidence
Expected (AWS, recorded): PutTargets raises ValidationException (HTTP 400) with message 'Invalid InputTemplate for target text : [Source: (String)"order null by null"; line: 1, column: 1].' — fixed text: "Invalid InputTemplate for target ", " : [Source: (String)\"", "\"; line: 1, column: 1]."; variable parts: the target Id from the request (here "text") and the submitted template with each InputPathsMap placeholder read as null (here "order null by null" for template "order <id> by <who>" with InputPathsMap {"id":"$.detail.id","who":"$.detail.who"}). ListTargetsByRule must still show only the pre-existing control target.
Actual (replay): no error raised. check_events__sqs_events_delivery_and_failure_unquoted_plain_text_template_rejected.py line 44 — AssertionError: a bare-sentence InputTemplate must be refused with ValidationException, got None. The PutTargets response was a success (HTTP 200).

## Steps to Reproduce
1. events PutRule Name=<rule> EventPattern={"source":["<src>"]} on the default bus.
2. sqs CreateQueue and read its QueueArn; PutTargets a control target {Id:"raw", Arn:<queue arn>} (succeeds).
3. events PutTargets Rule=<rule> Targets=[{Id:"text", Arn:<second queue arn>, InputTransformer:{InputPathsMap:{"id":"$.detail.id","who":"$.detail.who"}, InputTemplate:"order <id> by <who>"}}] — note the template is NOT wrapped in quotes.
4. Observe the response: AWS raises ValidationException with the message above; the emulator answers FailedEntryCount 0.
5. events ListTargetsByRule Rule=<rule> — AWS shows only ["raw"], the emulator also holds "text".
