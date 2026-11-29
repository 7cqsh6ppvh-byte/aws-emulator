Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent
Issue-Key: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent|run#16|Timeout|with ThreadPoolExecutor(max_workers=12) as pool:
Issue-Commit: fbb1a06f1c20de0c01a698c058987963365385aa

# events__sqs: custom-bus fan-out to four pattern rules makes no observable progress — the at-least-once/order-independent fan-out check reaches no verdict

> _Note: this issue was identified against the code base at commit `fbb1a06f1c20de0c01a698c058987963365385aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
One root cause.

Cause 1 of 1: events published to a custom event bus are not fanned out to the SQS targets of four concurrently-configured rules within any usable time, so the check cannot even pass its readiness barrier (which requires every one of the four queues to receive one warm-up event) and is killed with no verdict. Failing check: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent.

AWS: Smithy (services/service-com-amazonaws-eventbridge-awsevents) PutEvents takes Entries (@length 1..10) and answers FailedEntryCount plus one PutEventsResultEntry per entry with an EventId; PutTargets attaches the SQS target. EventBridge's documented delivery semantics for an accepted entry are at-least-once to every rule on that bus whose EventPattern matches, with no ordering guarantee — so for N published events each rule's SQS target must receive at least one copy of every event its pattern selects and nothing it does not select. The four pattern families the check exercises over the same event space are prefix (detail.tenant prefix "t-000"), numeric (detail.n numeric >= 500), detail-type equality, and anything-but (detail.tenant anything-but "t-000"); prefix and anything-but are complementary by construction, so their delivered sets must partition exactly what the match-everything rule receives. Delivery is expected promptly after an accepted PutEvents (recorded behaviour: every accepted batch reports FailedEntryCount 0 and its events arrive on the targets while the check's drain is running).

Emulator: every PutEvents batch is accepted, but the fan-out never produces enough deliveries for the check to proceed; the run ends "Error: Check timed out after 60.0s" with no assertion reached. Because the check's warm-up barrier only advances when each of the four rules' queues has yielded at least one message, at least one of those four pattern families never delivers to its SQS target (the anything-but rule is the prime suspect, since an engine that silently ignores anything-but would deliver nothing matching the complementary pattern), and/or the custom-bus fan-out path is far too slow to drain a 1,000-event publication. Nothing the emulator returns distinguishes "accepted and dropped" from "accepted and not yet delivered": FailedEntryCount stays 0 either way.

Why: a client that publishes to a custom bus and relies on EventBridge's at-least-once fan-out sees accepted PutEvents responses (FailedEntryCount 0, an EventId per entry) while matched events never reach one or more of its queues. Silent, unreported loss of matched events is indistinguishable from an upstream bug, and pattern semantics that are not applied (notably anything-but) make a rule either over- or under-deliver with no error anywhere.

Fix: the EventBridge custom-bus delivery path — the rule-matching engine's pattern operators (prefix, numeric, anything-but) and the per-target SQS delivery worker that must deliver every matched event at least once for a batch PutEvents has accepted.

No open issue names this check: the other open events__sqs items (e.g. 20261124T132051Z-events-sqs-5-causes-puttargets-refusal-messages-for.md and 20261125T024526Z-events-sqs-the-empty-string-operand-pattern-delivery.md) cover PutTargets refusal wording and the empty-string operand pattern, not custom-bus fan-out across these four operators.

Traces: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent.

## Evidence
Failing check: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent — verdict mismatch, "Error: Check timed out after 60.0s". No assertion in the check was reached, so the failure is an absence of delivery, not a wrong value.

Expected (AWS): on a custom bus with four ENABLED rules, each with one SQS target and the patterns {source + detail.tenant prefix "t-000"}, {source + detail.n numeric >= 500}, {detail-type equality}, {source + detail.tenant anything-but "t-000"}, publishing 1,000 events in batches of 10 (each batch accepted with FailedEntryCount 0) results in: every queue receiving at least one copy of each event its pattern selects and none it does not; the detail-type rule receiving all 1,000 distinct events; and the prefix and anything-but rules partitioning exactly that set (disjoint, union equal).

Actual (emulator): all PutEvents batches are accepted (FailedEntryCount 0 with an EventId per entry) but the queues do not fill — the check cannot get past its readiness barrier, which requires one warm-up event to arrive on each of the four queues, and is cut off at the harness's 60 s cap with no verdict.

The bus/rule/queue names, the 1,000-event workload size and the tenant strings are per-run values from the request; the requirement is at-least-once delivery of every matched event to each rule's target and correct application of the prefix, numeric and anything-but operators.

## Steps to Reproduce
1. CreateEventBus with a fresh name.
2. For each of the four patterns below, CreateQueue, set a queue policy allowing events.amazonaws.com to sqs:SendMessage, PutRule on that bus with State=ENABLED, and PutTargets with the queue ARN (FailedEntryCount must be 0):
   r1 {"source":[S],"detail":{"tenant":[{"prefix":"t-000"}]}}
   r2 {"source":[S],"detail":{"n":[{"numeric":[">=",500]}]}}
   r3 {"source":[S],"detail-type":[D]}
   r4 {"source":[S],"detail":{"tenant":[{"anything-but":["t-000"]}]}}
3. Publish a couple of warm-up events (one with tenant t-000, one with tenant t-001) and ReceiveMessage on each of the four queues. Expected: each queue yields at least one message. Observed: the barrier never completes.
4. Publish 1,000 events in batches of 10 with Detail {"tenant":"t-0NN","n":i,"id":...}; each PutEvents must report FailedEntryCount 0.
5. Drain each queue. Expected: r3 receives all 1,000 ids, r1 receives exactly the 50 t-000 ids, r2 the 500 ids with n >= 500, r4 the 950 non-t-000 ids, with r1 and r4 disjoint and their union equal to r3's set. Observed: no verdict — the check exhausts its budget with the queues not filling.

## Resolution

Cause 1 is FIXED, and what the pattern operators do was never the defect: the four
families this check exercises — `prefix`, a `numeric` range, a `detail-type` value list
and `anything-but` — already selected exactly 50 / 500 / 1,000 / 950 of the workload,
disjointly and completely, and every batch was accepted and delivered. What the check
never reached was a VERDICT, because the publication half of the fan-out cost the
publisher more than the budget left it.

(a) The observable difference: publishing 1,000 events in batches of ten onto a custom
bus with four rules, each with an SQS target, left the client's drain unable to finish
inside its budget — against AWS the same client reaches its assertions. Measured on the
emulator the check ran against, the 100 accepted publications cost 4.27 s and the whole
check 60.1 s against a 60 s cap; the fan-out's own deliveries were all made and all
drained in 0.9 s.

(b) The rule: the fan-out of one accepted publication to the Amazon SQS queue targets of
the rules that matched it costs one batched send per queue, and those sends are
independent — EventBridge delivers to the targets of a matched rule in no guaranteed
order — so a publication waits for ONE delivery rather than for the sum over its targets;
and whether a queue admits the delivery is read from that queue's own current `Policy`
(and the key its messages are encrypted under), which is a property of the queue the
service reads for itself, not a call made on the account's behalf — so it costs the
publisher no round trip and appears in no event history.

(c) The root cause, in `ops/put_events`: each publication read every target queue's
`Policy` and `KmsMasterKeyId` through that queue's own `GetQueueAttributes` over the
in-process callback — a whole signed request per (publication, queue), recorded in the
account's management-event log as a read AWS never records — and then sent each queue's
batch one after another, awaiting each. One publication to four queue targets therefore
paid eight in-process requests in series.

What it does now: the two documents are read in the Amazon SQS store of the same shared
engine (`state::sqs_state`, the records `SetQueueAttributes` wrote and
`GetQueueAttributes` reports), still once per queue per request and still as fresh as the
client's last write; and the batches of DIFFERENT queues go out at once, each on a task of
its own, while the batches of one queue keep their order. A 10-entry publication to the
four rules fell from 8 in-process requests and ~42 ms to 3 and ~22 ms; the 1,000-event
workload's publications fell from 4.27 s to 2.25 s and the check now reaches its verdict
and passes. Nothing about the deliveries changed: each is still the `sqs:SendMessage`
batch Amazon SQS's own handler serves, and every refusal, dead letter, invocation record
and metric is what that answer says.

Pinned by `tests/all/queue_delivery_decision_from_the_queues_own_documents.rs` (one
publication, seven rules on one bus, the rows differing in what each queue's document says
at the instant of the publication — absent, unconditional, scoped to this rule, scoped to
another's, granted beside a deny, written only after the target, and narrowed before the
publication — asserting the exact id set each queue received and that the publication added
no Amazon SQS management event to the account's history), beside the existing
`tests/all/bulk_fan_out.rs`, `tests/all/queue_target_policy_authorization.rs` and
`core/router/tests/all/zz_bulk_profile.rs`.

