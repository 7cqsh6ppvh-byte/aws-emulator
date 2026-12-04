Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.deleted-rule-stops-delivering-while-a-sibling-rule-on-the-same-pattern-keeps-delivering
Issue-Key: events__sqs.deleted-rule-stops-delivering-while-a-sibling-rule-on-the-same-pattern-keeps-delivering|run#35|TimeoutError|raise TimeoutError(
Issue-Commit: f5c9921c7c34073d7cbcc8e505dbb93f9897ab19

# events__sqs: the deleted-rule-stops-delivering differential reaches no verdict — no quiet window is ever observed for the deleted rule's queue before the run budget ends

> _Note: this issue was identified against the code base at commit `f5c9921c7c34073d7cbcc8e505dbb93f9897ab19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteRule

## Description
ONE root cause (Cause 1 of 1), grounded in the one failing behavioral check under the suite heading `### events__sqs` that the report marks neither "ALREADY FILED" nor "OWNED by" (the five other failures under that heading are OWNED by 20261202T075308Z, 20261027T000839Z, 20261130T211353Z and 20261113T113607Z and are skipped).

PER-SERVICE BOOTSTRAP GATE: get_bootstrap_status() reports `pending: []` — nothing is pending — and both crates behind this check, services/service-com-amazonaws-eventbridge-awsevents and services/service-com-amazonaws-sqs-amazonsqs, are in the bootstrapped set and answering: the emulator served CreateEventBus, PutRule, PutTargets, PutEvents, DescribeRule, ListRules, RemoveTargets, DeleteRule, CreateQueue, SetQueueAttributes and ReceiveMessage in this check, and the earlier legs PASSED. Composite headings never join the gate's crate tokens by exact equality, so the heading was resolved to its component crates, both bootstrapped. Filed as a fidelity finding.

HONEST SCOPE: the check raises its own budget-exhaustion branch — `TimeoutError: no 30 s window passed in which the deleted rule's queue received none of the fresh events: the run budget ended first; not graded` — so no verdict was produced. What IS grounded: every earlier leg of this check was graded and passed (both rules on the same pattern delivered the same event; DescribeRule on the deleted rule answered ResourceNotFoundException with exactly `Rule <rule> does not exist on EventBus <bus>.`; ListRules then held only the surviving rule), and the run then consumed its remaining budget in the final loop without ever observing a 30 s window in which the deleted rule's queue received none of the freshly sent events while the surviving rule's queue received each. Hypothesis (the replay output does not distinguish them): either the emulator keeps delivering to the removed target/deleted rule — the leak the window exists to detect — or the emulator's earlier legs consume so much of the budget that the convergence window cannot be watched. Both stages are this emulator's.

Cause 1 of 1 — the post-deletion routing convergence of DeleteRule is not observable: the differential between a deleted rule and a surviving sibling rule on the same pattern never reaches a verdict. Failing check id: events__sqs.deleted-rule-stops-delivering-while-a-sibling-rule-on-the-same-pattern-keeps-delivering.

AWS:      recorded behavior only — the Smithy model of DeleteRule/RemoveTargets/PutEvents states nothing about routing convergence. On AWS, once RemoveTargets plus DeleteRule have been applied to one of two rules carrying the SAME EventPattern on the same custom bus, delivery to that rule's queue stops: deletion reaches routing eventually rather than instantly, so an event may still arrive briefly, but within a bounded settling period every freshly published event reaches the surviving rule's queue and NONE reaches the deleted rule's queue, and that quiet state persists. Meanwhile DescribeRule on the deleted rule answers ResourceNotFoundException `Rule <rule name> does not exist on EventBus <bus name>.` (fixed text `Rule `, ` does not exist on EventBus `, `.`, with the rule and bus names taken from the request) and ListRules on the bus holds only the surviving rule — both of which the emulator already gets right here.
Emulator: the check's final leg never reaches a verdict within the replay budget: no 30 s quiet window (watched a further 10 s past the newest event) is ever observed in which the deleted rule's queue received none of the markers sent after the delete while the surviving rule's queue received each. The run ends in the check's own "not graded" branch, so the emulator never demonstrated that deletion stops delivery.
Why:      deleting a rule is how a client turns a fan-out off, and the only thing that proves it worked is that the removed target stops receiving while an identical sibling keeps receiving. If routing does not converge, events keep reaching consumers the operator believes are disconnected (duplicate processing, cost, data leaking to a decommissioned queue) with no API surface showing it — ListRules and DescribeRule already report the rule as gone. Equally, while this is unobservable, a regression in the opposite direction (deletion also silencing the sibling) cannot be caught.
Fix:      the EventBridge rule-deletion path in the events crate — DeleteRule/RemoveTargets must detach the rule from the bus's routing table promptly and bound the window in which an in-flight event can still reach the removed target, independently of any sibling rule carrying the same EventPattern; and the bus's PutEvents fan-out must keep delivering to the surviving rule's target throughout.

Traces:   events__sqs.deleted-rule-stops-delivering-while-a-sibling-rule-on-the-same-pattern-keeps-delivering (run -> the post-delete quiet-window loop, check source line 233 as the report prints it). Bus, rule and queue names, the marker strings and the account id are per-run values.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout (emulator serving; bootstrap_signal false — 1739/1931 passed, 90.1%). The report lists this check under `### events__sqs`; the heading's other failures are OWNED and skipped.

#### [error] events__sqs.deleted-rule-stops-delivering-while-a-sibling-rule-on-the-same-pattern-keeps-delivering
  File "run.py", line 461, in <lambda> -> body = calls.in_phase(calls.BODY, lambda: fn(ctx))
  File "check_events__sqs_deleted_rule_stops_delivering_while_a_sibling_rule_on_the_same_pattern_keeps_delivering.py", line 233, in run -> raise TimeoutError(
  TimeoutError: no 30 s window passed in which the deleted rule's queue received none of the fresh events: the run budget ended first; not graded

Legs that PASSED first (so the failure is specifically the post-deletion convergence): both rules, created with the same EventPattern {"source":[...],"detail-type":[...]} on the same custom bus with an SQS target each, delivered the same marker event; after RemoveTargets + DeleteRule, DescribeRule on the deleted rule answered ResourceNotFoundException with exactly `Rule <rule> does not exist on EventBus <bus>.`; ListRules on the bus then returned only the surviving rule.

Expected (AWS): with a marker published every 5 s after the delete, there is a 30 s window (confirmed a further 10 s past the newest marker) in which every marker sent inside the window reached the surviving rule's queue and NONE reached the deleted rule's queue.

Actual (emulator): that window is never observed; the run ends in the check's own not-graded branch with the budget exhausted, so the emulator produced no verdict on whether DeleteRule stops delivery.

## Steps to Reproduce
1. git_clone the repo, then run_behavioral_suite (it builds and boots the emulator).
2. Re-replay the check id in trace_ids with enough wall clock that its final loop can run (it needs a 30 s quiet window plus a 10 s hold, and allows up to 300 s).
3. Or directly: events:CreateEventBus <bus>; for each of two rules, events:PutRule(Name=<rule>, EventBusName=<bus>, EventPattern={"source":["sim2real.rule-removal"],"detail-type":["OrderPlaced"]}), sqs:CreateQueue and a queue Policy allowing events.amazonaws.com sqs:SendMessage for that rule ARN, then events:PutTargets with the queue ARN.
4. events:PutEvents a marker on <bus> until BOTH queues have received it (positive control).
5. events:RemoveTargets then events:DeleteRule for one rule; confirm events:DescribeRule answers ResourceNotFoundException `Rule <rule> does not exist on EventBus <bus>.` and events:ListRules holds only the surviving rule.
6. events:PutEvents a fresh marker every 5 s and drain both queues.
   Expected: within a bounded settling period, a 30 s window passes in which each marker sent inside it reaches the surviving rule's queue and none reaches the deleted rule's queue.
   Actual: no such window is ever observed before the budget ends — the emulator never shows deletion stopping delivery.
