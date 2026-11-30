Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.events-pattern-empty-string-operands-deliver-strings-only
Issue-Key: events__sqs.events-pattern-empty-string-operands-deliver-strings-only|_drain_one#1|Timeout|msgs = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10,
Issue-Commit: 8a5b7165277527b672d96996e3f1339e41bae480

# events__sqs: the empty-string prefix/suffix/wildcard/equals-ignore-case pattern matrix still reaches no verdict — the per-rule custom-bus→SQS delivery matrix never converges

> _Note: this issue was identified against the code base at commit `8a5b7165277527b672d96996e3f1339e41bae480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
This issue carries 1 net-new root cause: the failing check was marked neither ALREADY FILED nor OWNED, so no OPEN issue carries its replay key. Prior art (RESOLVED, and a resolved issue never covers a failing check): 20261125T024526Z-events-sqs-the-empty-string-operand-pattern-delivery.md names this exact check and claims the matrix now converges; it still does not. Neighbouring OPEN issue 20261127T115057Z-events-3-causes-the-event-pattern-matcher-drops.md covers anything-but / exists / suffix only and explicitly excludes the empty-string operand matrix, and OPEN 20261127T115057Z-events-sqs-6-causes-a-deleted-rule-keeps.md covers unrelated PutTargets/rule-lifecycle causes; neither carries this key.

Cause 1 of 1: a rule whose matcher uses an EMPTY string operand never reaches a live, convergent delivery state, so the empty-operand semantics of prefix, suffix, wildcard and equals-ignore-case are unobservable end to end.
AWS: recorded behavior only for the matcher semantics — EventPattern is an opaque string in Smithy (com.amazonaws.eventbridge: PutRule.EventPattern, TestEventPattern.EventPattern) and the semantics live in the content-filtering guide. Recorded behavior: with the leaf 'detail.k', {"prefix":""} and {"suffix":""} match EVERY string value including "" (so the 'text' and 'empty' cases are delivered), while {"wildcard":""} and {"equals-ignore-case":""} match only the empty string (the 'empty' case). None of the four ever matches a number, a boolean, JSON null, or an absent leaf. The same verdicts must come back from TestEventPattern and from live delivery to the rule's SQS target, and a control rule scoped to the source alone must receive every case of the round.
Emulator: the replay reports '[mismatch] events__sqs.events-pattern-empty-string-operands-deliver-strings-only — Error: Check timed out after 60.0s'. No AWS call is refused and no entry is reported failed; the determinable fact is that the matrix never reaches the state where every rule has delivered its expected case set in one round (the warm-up loop runs its rounds to the budget), so none of the graded assertions — per-rule expected-vs-delivered sets, the control rule's completeness, envelope fidelity, TestEventPattern agreement, and the no-non-string-leak assertion — is ever evaluated. Hypothesis (stated by neither the model nor the recording, and the first thing to measure): at least one empty-operand row never delivers its matching events at all (an empty prefix/suffix operand treated as 'match nothing' rather than 'match every string'), so the per-round liveness barrier can never be satisfied; alternatively the custom-bus→SQS delivery latency exceeds the per-round window.
Why: an empty prefix/suffix is the natural spelling of 'any string value of this field' and is used to assert a field is a string at all; an empty wildcard/equals-ignore-case is the spelling of 'exactly the empty string'. If these rows deliver nothing, rules a client validated against AWS silently route nothing, with no error anywhere — and because the check is cut off, the complementary risk (a string operand delivering a number, boolean or null) is not ruled out either.
Fix: the event-pattern matcher in the events crate — the empty-operand handling of prefix, suffix, wildcard and equals-ignore-case and their string-only typing, applied identically on the TestEventPattern path and on the live rule-match → SQS target dispatch path, together with the per-round delivery latency of a custom bus's rule to its SQS target.
Traces: events__sqs.events-pattern-empty-string-operands-deliver-strings-only.

## Evidence
Expected (AWS), per rule over the case set {text:{k:'x'}, empty:{k:''}, number:{k:5}, null:{k:None}, boolean:{k:True}, absent:{}}: empty-prefix → {empty, text}; empty-suffix → {empty, text}; empty-wildcard → {empty}; empty-ignore-case → {empty}; no rule ever delivers number/null/boolean/absent; the source-only control rule receives all six cases of the confirmation round; TestEventPattern returns the same verdict set as live delivery.

Actual (emulator): '### events__sqs → [mismatch] events__sqs.events-pattern-empty-string-operands-deliver-strings-only — Error: Check timed out after 60.0s'. The matrix never satisfies its per-round liveness barrier, so the first assertion is never reached: there is no per-rule delivered set, no control-rule verdict and no TestEventPattern comparison. Nothing was refused and no PutEvents entry carried an ErrorCode.

## Steps to Reproduce
1. events.CreateEventBus(Name=<bus>); pick a run-unique source S and detail-type D.
2. For each matcher M in [{"prefix":""}, {"suffix":""}, {"wildcard":""}, {"equals-ignore-case":""}]: sqs.CreateQueue; events.PutRule(EventBusName=<bus>, EventPattern={"detail":{"k":[M]},"source":[S],"detail-type":[D]}); sqs.SetQueueAttributes with a Policy allowing events.amazonaws.com sqs:SendMessage under ArnEquals aws:SourceArn=<rule arn>; events.PutTargets with the queue ARN. Add one control rule with EventPattern={"source":[S],"detail-type":[D]} and its own queue.
3. events.TestEventPattern for each (pattern, case) pair — record the verdicts.
4. events.PutEvents one round carrying every case (detail.k = 'x', '', 5, null, true, and the leaf absent) on <bus>; drain every queue.
5. AWS: each rule's queue holds exactly its expected case set and the control holds all six, within one round. Emulator: at least one row never goes live, the rounds run to the 60 s cap and no verdict is produced.
