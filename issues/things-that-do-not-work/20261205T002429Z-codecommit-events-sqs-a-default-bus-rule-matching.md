Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest
Issue-Key: codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest|run#15|AssertionError|assert _rule_is_live(ctx, events, sqs, url, f"{stem}-liveness"), (
Issue-Commit: b4ac8b790f35bfd11b9f919718a01b54c7c4f52c

# codecommit__events__sqs: a default-bus rule matching on source + detail-type + a detail prefix delivers nothing to its SQS target, so the approval-rule-template event check never reaches a verdict

> _Note: this issue was identified against the code base at commit `b4ac8b790f35bfd11b9f919718a01b54c7c4f52c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Cause 1 of 1: an enabled default-bus EventBridge rule whose EventPattern combines a multi-valued `source`, a `detail-type` value and a `detail` content filter using the `prefix` matcher never invokes its SQS target, even though PutEvents accepts every entry. The check's liveness probe — the gate that proves the rule has propagated before any CodeCommit event is expected — is the step that fails, so none of the CodeCommit Approval Rule Template Change assertions (template id, digest, callerUserArn, creationDate/lastModifiedDate) are ever evaluated.

AWS: PutEvents (Smithy: events#PutEvents, input Entries @length 1..10, output FailedEntryCount default 0 plus per-entry Entries; only InternalException is modeled) reports FailedEntryCount 0 for an entry it has accepted onto the bus. EventBridge then evaluates each ENABLED rule on that bus (PutRule EventPattern @length 0..4096, refused with InvalidEventPatternException when unparsable — so a pattern PutRule accepted is a pattern the matcher must honour) and invokes every target PutTargets accepted with FailedEntryCount 0. For a pattern of the form {"source":["aws.codecommit","<custom.source>"],"detail-type":["CodeCommit Approval Rule Template Change"],"detail":{"approvalRuleTemplateName":[{"prefix":"<stem>"}]}}, an event whose `source` is either listed value, whose `detail-type` equals the listed value, and whose detail.approvalRuleTemplateName begins with <stem> MATCHES; the SQS target then receives one message whose Body is the full event envelope JSON (version, id, detail-type, source, account, time, region, resources, detail). Recorded behavior confirms the custom-source liveness event arrives on the queue within the probe window.

Emulator: the queue, its events.amazonaws.com SendMessage policy scoped by aws:SourceArn, the rule and the target are all created without error (PutTargets FailedEntryCount 0), and each of the up-to-18 liveness PutEvents calls answers FailedEntryCount 0 — yet ReceiveMessage (MaxNumberOfMessages=10, WaitTimeSeconds=5) on the target queue never yields a body whose `source` is the custom source. The check ends at `AssertionError: no liveness event reached the rule's queue`. Nothing is refused and no error code is produced; the event is simply accepted and dropped.

Why: a client that fans out through an EventBridge rule to an SQS queue gets silence while the API reports complete success — PutEvents says FailedEntryCount 0 and PutTargets says the target is attached. Event-driven workflows (approval-gate automation here) never run, and there is no error anywhere for the client to react to. It also makes every downstream behavioral assertion on CodeCommit's Approval Rule Template Change events unobservable.

Fix: the events service's rule-evaluation and target-dispatch path for the default bus — the matcher that evaluates a stored EventPattern against a PutEvents entry (content filters such as `prefix` nested under `detail`, combined with a multi-valued `source` list and a `detail-type` list) and the SQS target delivery it should trigger. Related open issues describe other arms of the same surface but do not cover this check: 20261204T181635Z-events-sqs-a-custom-bus-fan-out-across.md and 20261204T053205Z-events-sqs-the-1-000-event-custom-bus--r2.md (custom bus, prefix/numeric/anything-but fan-out), 20261127T115057Z-events-3-causes-the-event-pattern-matcher-drops.md (anything-but/exists/suffix), 20261130T211353Z-events-sqs-the-empty-string-prefix-suffix-wildcard.md (empty-string matchers), and 20261202T171010Z-codecommit-events-sqs-a-reference-moving-putfile-publishes--r2.md (CodeCommit not publishing repository state-change events). This one is the default bus with a populated `prefix` matcher inside `detail` and a custom source listed alongside aws.codecommit.

Traces: codecommit__events__sqs.approval-rule-template-create-and-update-reach-a-rule-queue-with-the-template-digest (fails at the liveness probe, run.py BODY phase, check line 173).

## Evidence
Expected (AWS): the liveness PutEvents entry (Source=com.example.review-gates, DetailType="CodeCommit Approval Rule Template Change", Detail={"approvalRuleTemplateName":"<stem>-liveness"}) matches the rule's pattern and one message carrying that envelope (body["source"] == the custom source) is received from the target queue within the probe window; the check then proceeds to assert the CodeCommit-published Created/Updated events.

Actual (emulator): PutEvents returns FailedEntryCount 0 on every attempt (asserted and passing) and PutTargets returned FailedEntryCount 0, but no message with that source ever appears on the queue over 18 probe rounds of ReceiveMessage(WaitTimeSeconds=5). Replay output:
  AssertionError: no liveness event reached the rule's queue
  at check_codecommit__events__sqs_approval_rule_template_create_and_update_reach_a_rule_queue_with_the_template_digest.py line 173 -> _rule_is_live(...)
No HTTP error, no error code, no dead letter: the accepted event is silently not routed. The template name/queue/rule names in the recording are generated per run and are not part of the requirement; the requirement is that an accepted event matching an accepted pattern is delivered to the attached SQS target.

## Steps to Reproduce
1. sqs:CreateQueue, read QueueArn via GetQueueAttributes, and SetQueueAttributes with a Policy allowing events.amazonaws.com sqs:SendMessage on that ARN with Condition ArnEquals aws:SourceArn = the rule ARN.
2. events:PutRule on the default bus, State=ENABLED, EventPattern={"source":["aws.codecommit","com.example.review-gates"],"detail-type":["CodeCommit Approval Rule Template Change"],"detail":{"approvalRuleTemplateName":[{"prefix":"<stem>"}]}}.
3. events:PutTargets attaching the queue ARN (assert FailedEntryCount == 0).
4. events:PutEvents with Entries=[{Source: "com.example.review-gates", DetailType: "CodeCommit Approval Rule Template Change", Detail: '{"approvalRuleTemplateName":"<stem>-liveness"}'}] (observe FailedEntryCount == 0).
5. sqs:ReceiveMessage(QueueUrl, MaxNumberOfMessages=10, WaitTimeSeconds=5) in a loop; observe no message whose body "source" is com.example.review-gates ever arrives, where AWS delivers the envelope.
