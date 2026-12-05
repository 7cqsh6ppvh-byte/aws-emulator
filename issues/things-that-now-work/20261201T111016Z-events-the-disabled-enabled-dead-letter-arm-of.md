Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events.disabled-rule-with-a-dead-letter-configured-target-drops-the-event-instead-of-dead-lettering-it
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events.disabled-rule-with-a-dead-letter-configured-target-drops-the-event-instead-of-dead-lettering-it|_receive#21|Timeout|for m in sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5,
Issue-Commit: 31008b2a5c2c77363bab81e16d16bc46f65f0063

# events: the DISABLED→ENABLED dead-letter arm of a rule with a DeadLetterConfig-carrying SQS target never reaches a verdict (no dead letter for the re-enabled rule's unauthorized target)

> _Note: this issue was identified against the code base at commit `31008b2a5c2c77363bab81e16d16bc46f65f0063`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
One net-new root cause, grounded in the single failing check the suite lists under `events` that is neither ALREADY FILED nor OWNED by an open issue.

Cause 1 of 1: the delivery/dead-letter path for a rule that is disabled and then re-enabled, whose single SQS target carries a RetryPolicy and a DeadLetterConfig, does not produce the dead letter AWS produces, so the check burns its whole budget without a verdict. Failing check: events.disabled-rule-with-a-dead-letter-configured-target-drops-the-event-instead-of-dead-lettering-it.

AWS: two requirements, both exercised by this check.
(a) While the rule is DISABLED, a matching event is never evaluated against it, so the target is never attempted and NOTHING is ever written to the target's dead-letter queue — not during the window and not later. Smithy (eventbridge) DisableRule documentation: "Disables the specified rule. A disabled rule won't match any events, and won't self-trigger if it has a schedule expression" (DisableRule input Name @required, pattern ^[\.\-_A-Za-z0-9]+$, EventBusName optional; errors ConcurrentModificationException/ManagedRuleException/ResourceNotFoundException, all httpError 400, InternalException 500). DescribeRule must report State=DISABLED, and after EnableRule State=ENABLED.
(b) Once ENABLED, the next matching event IS attempted against the target. An SQS target is sent under no assumed role — the send is authorized solely by the destination queue's resource policy — and the target queue in this check has NO policy at all, so the send is refused and EventBridge writes the event to the Target.DeadLetterConfig.Arn queue. PutTargets is modeled (Targets @required, list length 1..100, FailedEntryCount default 0) but the dead-letter message attributes are not modeled at all, so their values are recorded behavior only. The recording requires, on the dead-lettered copy of the post-enable event: ERROR_CODE = the fixed token `NO_PERMISSIONS`; ERROR_MESSAGE = the fixed sentence `User: events.amazonaws.com is not authorized to perform: sqs:sendmessage on resource: <target queue ARN> because no resource-based policy allows the sqs:sendmessage action (Service: AmazonSQS; Status Code: 403; Error Code: AccessDenied; Request ID: <id>; Proxy: null)` — every word is fixed text except the target queue ARN, which comes from the target in state, and the per-call request id (a per-run value, not part of the requirement); RULE_ARN = the failing rule's ARN from state. CAUTION/context: open issue 20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md records the NO_RESOURCE/`AWS.SimpleQueueService.NonExistentQueue` classification for a DIFFERENT check's un-policied SQS target; it does not carry this check's replay key and does not cover it. The discriminator must stay "which refusal the target service actually returned" — a fix for this check must not regress that one, and vice versa.

Emulator: the check reaches its dead-letter polling phase and then produces no verdict at all — the replay ends with `Check timed out after 60.0s` and no assertion result, so neither the DISABLED-window silence nor the post-enable dead letter (ERROR_CODE/ERROR_MESSAGE/RULE_ARN) is ever observed to be correct. Every modeled setup call ahead of that phase (CreateEventBus, PutRule, CreateQueue/SetQueueAttributes, PutTargets with FailedEntryCount==0, DisableRule, DescribeRule) is reached without raising, so the divergence sits in the post-PutEvents delivery/dead-letter path, not in the control-plane calls. Note for the fixer: the check's DISABLED-silence drain window is itself 60s wide, so the timeout alone does not isolate which of the two requirements above is violated — re-replay this check with the target-delivery and dead-letter write path instrumented and confirm both arms (no DLQ message at all while DISABLED, exactly one correctly-attributed DLQ message for the post-enable event).

Why: a client that configures DeadLetterConfig on an EventBridge target relies on the dead letter being the record of why a delivery failed, and on a DISABLED rule being genuinely inert. If no dead letter is written for the re-enabled rule, an operator loses every undeliverable event silently; if a disabled-window event is dead-lettered (immediately or late), the client is told a rule it had switched off still fired, and redrive tooling replays events AWS never evaluated.

Fix: the EventBridge target-delivery path — the rule-state gate that must drop (never queue for later evaluation) events matching a DISABLED rule, and the failed-send handler that writes the dead letter to Target.DeadLetterConfig.Arn and fills its ERROR_CODE/ERROR_MESSAGE/RULE_ARN message attributes from the refusal SQS returned and from the rule/target in state.

Traces: events.disabled-rule-with-a-dead-letter-configured-target-drops-the-event-instead-of-dead-lettering-it.

## Evidence
Suite report, service heading `### events`:
  [mismatch] events.disabled-rule-with-a-dead-letter-configured-target-drops-the-event-instead-of-dead-lettering-it
  Error: Check timed out after 60.0s

No assertion verdict was produced. The assertions the check would have evaluated, and the required values:
  - while DISABLED: `_drain_for(dlq_url, 60s) == []` and the DISABLED-window EventId absent from the DLQ, then still absent after a further 20s drain.
  - after EnableRule: a DLQ message whose body `id` is the post-enable EventId, with
      ERROR_CODE    = 'NO_PERMISSIONS'  (fixed token)
      ERROR_MESSAGE = 'User: events.amazonaws.com is not authorized to perform: sqs:sendmessage on resource: <target queue ARN> because no resource-based policy allows the sqs:sendmessage action (Service: AmazonSQS; Status Code: 403; Error Code: AccessDenied; Request ID: <id>; Proxy: null)' — all fixed text except the target queue ARN (from state) and the per-run Request ID
      RULE_ARN      = the ARN PutRule returned for the rule

Smithy (eventbridge) DisableRule doc: "A disabled rule won't match any events, and won't self-trigger if it has a schedule expression." The dead-letter message attributes are not in the model — recorded behavior only.

Related but NOT covering: open issue 20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md (same dead-letter classifier, different check and opposite recorded ERROR_CODE for its own scenario).

## Steps to Reproduce
1. CreateEventBus with a unique name; PutRule on that bus with EventPattern {"source": ["<unique-source>"]} and keep the returned RuleArn.
2. CreateQueue twice: a 'bare' target queue left with NO resource policy, and a 'dlq' queue; SetQueueAttributes on the DLQ with a Policy allowing events.amazonaws.com sqs:SendMessage with Condition ArnEquals aws:SourceArn = the rule ARN.
3. PutTargets on the rule with one target: Arn = the bare queue ARN, RetryPolicy {MaximumRetryAttempts: 185, MaximumEventAgeInSeconds: 86400}, DeadLetterConfig.Arn = the DLQ ARN. Assert FailedEntryCount == 0.
4. DisableRule; DescribeRule must report State == 'DISABLED'.
5. PutEvents one entry on that bus matching the pattern. Poll the DLQ with ReceiveMessage(MaxNumberOfMessages=10, WaitTimeSeconds=5, MessageAttributeNames=['All']) for the silence window.
   Expected: no message EVER arrives for this event — neither during the window nor after re-enabling.
6. EnableRule; DescribeRule must report State == 'ENABLED'. PutEvents a second matching entry.
   Expected: that event's copy arrives on the DLQ with ERROR_CODE='NO_PERMISSIONS', the 403 AccessDenied sqs:sendmessage sentence naming the bare queue ARN, and RULE_ARN = the rule's ARN.
   Emulator: the replay never reaches a verdict — it ends at the harness's 60s budget with no dead letter observed.
7. Drain the DLQ for a further 20s and confirm the step-5 event id never appears (it must never be evaluated late).

## Resolution

Cause 1 is DECLINED: the scenario does not diverge, and no emulator behaviour can make this
check reach a verdict.

Both arms the cause names are served, driven step for step the way the check drives them —
a custom bus, a rule whose single target is a queue carrying NO policy, that target's
`RetryPolicy` at both published maxima (185 attempts, 86400 seconds) and its
`DeadLetterConfig` naming a queue whose grant is scoped by `ArnEquals` on `aws:SourceArn`
to the rule's own ARN:

* `PutTargets` answers `FailedEntryCount` 0 and `DescribeRule` reports `DISABLED` then
  `ENABLED`;
* every event published inside the disabled window reaches neither queue, is counted on
  none of the rule's series (`MatchedEvents`, `TriggeredRules`, `Invocations`,
  `FailedInvocations`, `InvocationsSentToDlq`) and decides no handover at all — then or
  after `EnableRule`, which evaluates nothing the window swallowed;
* the first event published after `EnableRule` is handed to the target, refused by that
  queue's own document, counted once on `FailedInvocations` and once on
  `InvocationsSentToDlq`, and parked on the dead-letter queue carrying `RULE_ARN` = the
  rule's ARN and `TARGET_ARN` = the refused target — handed over by the FIRST poll that
  looks.

WHY THE CHECK STILL REPORTS NO VERDICT: it measures an ABSENCE over a window as wide as the
replay cap. This issue says so itself ("the check's DISABLED-silence drain window is itself
60s wide") and the cap is 60.0 s, so the drain the check is killed inside (`_receive`,
polling with `WaitTimeSeconds` 5) runs to its end exactly when the emulator is RIGHT — a
drain over a correctly silent queue ends only when the window does. The recorded history of
this same check shows it from the other side: while the emulator wrongly dead-lettered
inside the disabled window the drain yielded at once and the check got as far as its
attribute assertions (the `AssertionError` keys in
`issues/things-that-now-work/20261107T205257Z-events-4-net-new-causes-an-oauth-connection.md`
and `issues/things-that-now-work/20261029T182228Z-events-eventbridge-does-not-authorize-sqs-targets-against-the.md`),
and every run in which it withholds correctly reports this timeout instead — as it did for
`issues/things-that-now-work/20261121T191023Z-events-2-net-new-causes-the-disabled-rule.md`
and `issues/things-that-now-work/20261126T052918Z-events-2-net-new-causes-a-custom-bus.md`,
which carry this very replay key. The only thing that would make the check grade is the
emulator producing what it asserts must not exist: a dead letter for an event published
while the rule was disabled. That is not a fix.

The dead letter's `ERROR_CODE`/`ERROR_MESSAGE` class is NOT this issue's to settle and is
left exactly as it stands. It is the subject of an open, explicitly stated corpus conflict:
`issues/things-that-do-not-work/20261204T231231Z-elbv2-events-sqs-the-dead-letter-for-an.md`
records `NO_PERMISSIONS` with the 403 `AccessDenied` sentence for its check while
`issues/things-that-do-not-work/20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md`
records `NO_RESOURCE` with the `AWS.SimpleQueueService.NonExistentQueue` sentence for its
own, over the same configuration, and that issue's own instruction is not to flip the single
classifier. It also cannot be why THIS unit fails: the cut falls before any attribute is
read, and the same key was reported while the emulator answered the permission class.

Pinned live by the two suites this change adds, beside the suites that already held the
queue arm (`tests/all/rule_state_gates_evaluation_and_dead_lettering.rs`,
`tests/all/rule_state_governs_the_dead_letter_path.rs` and
`core/router/tests/all/events_custom_bus_delivery_for_a_long_polling_consumer.rs`):

* `services/service-com-amazonaws-eventbridge-awsevents/tests/all/rule_state_gates_the_delivery_accounting.rs`
  — the COUNTERS under the rule-state gate, over rows spanning how the rule reached
  `DISABLED`, how many events the window swallows, and the spelling of the dead-letter
  queue's grant (unconditioned, scoped to this rule, scoped to another rule);
* `services/service-com-amazonaws-eventbridge-awsevents/tests/all/resumed_rule_dead_letter_arm.rs`
  — the HANDOVER LOG under the same gate, over rows spanning repeated switching and what
  the target's own policy does with the handover it is finally given.
