Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent
Issue-Key: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent|run#16|Timeout|observed = {rule: [i for f in fs for i in f.result()] for rule, fs in futures.items()}
Issue-Commit: 661b5d85f11fde2b44bfc7fd3496740092fb9b54

# events__sqs: a custom-bus fan-out across four rule patterns never reaches its verdict — prefix/numeric/detail-type/anything-but rules are not all delivered to (1 cause)

> _Note: this issue was identified against the code base at commit `661b5d85f11fde2b44bfc7fd3496740092fb9b54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Cause 1 of 1: a fan-out on a custom event bus, where one event space is routed through four rules whose EventPatterns use `prefix`, `numeric`, `detail-type` and `anything-but`, never produces a gradable result — the check makes no progress and is killed at the harness cap. Failing check: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent.

AWS: PutEvents on a custom bus accepts up to 10 entries per request and reports per-entry refusals in PutEventsResponse.FailedEntryCount (Smithy: PutEvents.Entries -> PutEventsRequestEntryList, PutEventsResponse.FailedEntryCount/Entries with EventId per accepted entry); every accepted entry is then delivered AT LEAST ONCE to every rule on that bus whose pattern matches, with no ordering guarantee. EventPattern is an opaque string in the model (@length 0..4096 on PutRule.EventPattern), so the matcher semantics are recorded/documented behavior only: a `detail-type`-only rule matches every event of that detail-type; `{"prefix":"t-000"}` and `{"anything-but":["t-000"]}` on the same detail field are complementary, so those two rules partition the same event set and their union is exactly what the match-everything rule received; `{"numeric":[">=",500]}` admits exactly the entries at or above the bound. A bus with four such rules and one SQS target each therefore has all four queues receiving traffic.

Emulator: the check never gets past its observable preconditions inside the budget and is reported as `Error: Check timed out after 60.0s`. The check's structure makes both possible stalls a delivery/matching stall, not a sleep: it first runs a warm-up that publishes one `t-000` and one `t-001` event per round and loops until EVERY one of the four rule queues has proven it can receive a message (nothing is measured before that), and it then drains each queue until the expected per-rule count arrives, giving up a queue only after 8 consecutive empty receives. A faithful bus confirms the warm-up in a few polls and drains promptly; here at least one of the four rules is never delivered to, so the loop spins to the cap. The already-open issue 20261127T115057Z-events-3-causes-the-event-pattern-matcher-drops.md records that `anything-but` over-excludes (it is filed under service `events` and covers neither this check nor custom-bus fan-out), which is consistent with the `anything-but` rule's queue never confirming.

Why: a client that fans one event out to several rules on its own bus sees some rules silently starved — PutEvents answers 200 with FailedEntryCount 0 and no error is raised anywhere — and a routing scheme built from two complementary patterns (a tenant allow-list rule plus its anything-but complement) loses part of the event stream instead of partitioning it.

Fix: the events crate's custom-bus dispatch path — the event-pattern matcher's `prefix`, `numeric` and `anything-but` operators, and the per-rule target dispatch that must deliver one accepted entry to every matching rule on the bus.

Traces: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent.

## Evidence
Expected (AWS): after CreateEventBus + four PutRule/PutTargets pairs, every one of the four rule queues receives at least one warm-up event, and 1,000 published entries arrive as 50 (prefix t-000), 500 (numeric >= 500), 1000 (detail-type only) and 950 (anything-but t-000) deliveries, with the prefix and anything-but sets disjoint and their union equal to the detail-type set.
Actual (emulator): `Error: Check timed out after 60.0s` — the check never completes the stage that waits for all four rule queues to receive a message / to drain their expected counts, so no per-rule delivery set is ever observed. PutEvents itself answers with FailedEntryCount 0, so the shortfall is invisible to the caller.

## Steps to Reproduce
1. events CreateEventBus with a custom name.
2. Create four SQS queues, each with a policy admitting events.amazonaws.com for the bus's rules; PutRule four rules on that bus with patterns {"source":[S],"detail":{"tenant":[{"prefix":"t-000"}]}}, {"source":[S],"detail":{"n":[{"numeric":[">=",500]}]}}, {"source":[S],"detail-type":[D]} and {"source":[S],"detail":{"tenant":[{"anything-but":["t-000"]}]}}; PutTargets one queue per rule.
3. PutEvents a batch containing one tenant `t-000` event and one tenant `t-001` event and poll all four queues: not every queue receives a message.
4. PutEvents 1,000 entries in batches of 10 over 20 tenants and drain each queue; the per-rule delivery sets do not match the patterns and the prefix/anything-but pair does not partition the detail-type set.
5. Re-replay the check in trace_ids to confirm the fix.
