Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest
Issue-Key: codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest|run#15|AssertionError|assert _rule_is_live(ctx, events, sqs, url, f"{stem}-liveness"), (
Issue-Commit: 564800c116fe087f7a6dae9fc20c1a83c204468d

# codecommit__events__sqs: a rule whose EventPattern nests a {"prefix": ...} matcher under detail never delivers a matching PutEvents event to its SQS target

> _Note: this issue was identified against the code base at commit `564800c116fe087f7a6dae9fc20c1a83c204468d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Cause 1 of 1: an event that satisfies a rule's nested detail content matcher is accepted by PutEvents but never routed to the rule's target.
AWS: recorded behavior only for the matcher semantics (EventBridge event patterns are not described by a Smithy shape; PutRule takes the pattern as an opaque EventPattern string, and PutEvents answers FailedEntryCount 0 for an accepted entry). AWS's documented rule is that an event matches when every member of the pattern matches: a `source` list matches if the event's source equals ANY listed value, and a content filter `{"prefix": "<p>"}` nested under `detail` matches when that detail field's string value starts with "<p>". So a rule with pattern {"source":["aws.codecommit","<custom source>"],"detail-type":["<type>"],"detail":{"approvalRuleTemplateName":[{"prefix":"<stem>"}]}} matches a PutEvents entry with that custom source, that detail-type and detail {"approvalRuleTemplateName":"<stem>-liveness"}, and the event is delivered to the rule's SQS target. The prefix operand and the field value are values from the request, not fixed text.
Emulator: PutEvents accepts the entry (FailedEntryCount == 0), but 18 rounds of ReceiveMessage (WaitTimeSeconds=5) on the target queue return no message, and the check fails its liveness gate with AssertionError: "no liveness event reached the rule's queue" — before it ever issues a CodeCommit call. The target was accepted (PutTargets FailedEntryCount == 0) and the queue policy allows events.amazonaws.com with ArnEquals aws:SourceArn = the rule ARN, so the rule simply does not match or does not route. Hypothesis: the pattern matcher does not evaluate a content matcher nested inside `detail` (or drops the whole pattern when `detail` carries one), so no event ever matches the rule. The open issue 20261126T215914Z-events-sqs-the-empty-string-operand-pattern-matrix.md covers prefix/suffix/wildcard operands that are the EMPTY string and does not cover this check; 20261022T171422Z-codecommit-events-sqs-codecommit-createbranch-is-a-501-stub-and-no.md covers CodeCommit not emitting its own events, which is a different leg — this failure is on a plain custom PutEvents.
Why: any client whose rule narrows events by a nested detail field — the common shape for scoping a rule to one resource by name prefix — receives nothing, while PutEvents reports success. Delivery silently stops with no error anywhere, and a downstream consumer waits forever.
Fix: the EventBridge event-pattern matcher in the events service — content matchers ({"prefix": ...} and its siblings) nested under `detail` must be evaluated against the event's detail fields, and a matching event routed to each of the rule's targets.
Traces: codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest (the assertion at check line 173 / run.py line 461).

## Evidence
Suite report, ### codecommit__events__sqs:
[mismatch] codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest
Error: File "check_codecommit__events__sqs_approval_rule_template_create_and_update_reach_a_rule_queue_with_the_template_digest.py", line 173, in run
  assert _rule_is_live(ctx, events, sqs, url, f"{stem}-liveness")
AssertionError: no liveness event reached the rule's queue

The rule under test (check lines 24736-24747):
  PutRule(Name=<rule>, State="ENABLED", EventPattern={"source": ["aws.codecommit", "com.example.review-gates"], "detail-type": ["CodeCommit Approval Rule Template Change"], "detail": {"approvalRuleTemplateName": [{"prefix": "<stem>"}]}})
  PutTargets(Rule=<rule>, Targets=[{"Id": "art-queue", "Arn": <queue arn>}]) -> FailedEntryCount == 0
  queue Policy: Allow events.amazonaws.com sqs:SendMessage on the queue, Condition ArnEquals aws:SourceArn = <rule arn>
The liveness event (check lines 24668-24677):
  PutEvents(Entries=[{"Source": "com.example.review-gates", "DetailType": "CodeCommit Approval Rule Template Change", "Detail": "{\"approvalRuleTemplateName\": \"<stem>-liveness\"}"}]) -> FailedEntryCount == 0 (asserted)
Expected: the event reaches the queue (its body's "source" is the custom source).
Actual: 18 ReceiveMessage rounds with WaitTimeSeconds=5 return no such message.

## Steps to Reproduce
1. Create an SQS queue and set a policy allowing events.amazonaws.com sqs:SendMessage with Condition ArnEquals aws:SourceArn = the rule ARN created in step 2.
2. events PutRule with EventPattern {"source":["aws.codecommit","com.example.review-gates"],"detail-type":["CodeCommit Approval Rule Template Change"],"detail":{"approvalRuleTemplateName":[{"prefix":"<stem>"}]}}, State ENABLED, then PutTargets with the queue ARN (both succeed).
3. events PutEvents with one entry: Source "com.example.review-gates", DetailType "CodeCommit Approval Rule Template Change", Detail {"approvalRuleTemplateName":"<stem>-liveness"}. FailedEntryCount is 0.
4. ReceiveMessage on the queue: AWS delivers the event; the emulator delivers nothing, however long the poll runs.
