Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent
Issue-Key: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent|run#16|Timeout|observed = {rule: [i for f in fs for i in f.result()] for rule, fs in futures.items()}
Issue-Commit: aab79f2c97be2a468af0fe1ebf562cb983288037

# events__sqs: the 1,000-event custom-bus fanout over prefix/numeric/detail-type/anything-but rules still reaches no verdict — the run is cut off at the harness cap before the four-queue warm-up ever confirms

> _Note: this issue was identified against the code base at commit `aab79f2c97be2a468af0fe1ebf562cb983288037`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
One net-new root cause under the service heading events__sqs. This failing check was reported by the replay suite WITHOUT an owning issue and WITHOUT an unimplemented-stub attribution, so it is filed here.

Cause 1 of 1: a custom event bus fanning one event space out to four rules whose patterns use four different matcher families (prefix, numeric range, detail-type-only, anything-but) produces no observable at-least-once / partition behavior — the run is cut off at the harness cap before the warm-up can confirm that all four rules' SQS targets are live, so not one of the per-rule cardinality or partition assertions is ever reached.

AWS: Smithy (com.amazonaws.eventbridge) models PutEvents.Entries as @required with @length min 1 max 10 (a 1,000-event workload is therefore 100 calls of 10), output carrying FailedEntryCount and one Entries element per input entry each with an EventId; PutRule.EventPattern is an opaque string and PutRule raises InvalidEventPatternException (HTTP 400) for a pattern it rejects; PutTargets reports FailedEntryCount/FailedEntries (0 = the wiring exists). The pattern semantics are not expressed in the model — recorded behavior only, per EventBridge's documented content filtering: `{"detail":{"tenant":[{"prefix":"t-000"}]}}` matches exactly the events whose tenant string starts with that operand; `{"detail":{"tenant":[{"anything-but":["t-000"]}]}}` matches exactly those whose tenant is a string other than the listed one; `{"detail":{"n":[{"numeric":[">=",500]}]}}` matches by numeric comparison; a pattern naming only source and detail-type matches every event of that source and type. prefix "t-000" and anything-but "t-000" are exactly complementary on the tenant field, so over 1,000 events spread across 20 tenants they partition into 50 and 950, their union is precisely the match-everything rule's set and their intersection is empty; delivery is at-least-once (a duplicate is legal, a drop is not) and has no ordering guarantee. Crucially, EventBridge returns NO error for an event it cannot deliver (FailedEntryCount stays 0), so waiting for a message to actually arrive on each of the four queues is the only way to establish that all four targets are live before a later absence may be read as a filter decision.

Emulator: verdict `mismatch`, whole detail `Error: Check timed out after 60.0s`. No assertion in the check body was reached and no error was returned by any call — CreateEventBus, the four PutRule calls and the four PutTargets calls (FailedEntryCount 0) all succeeded. Hypothesis (the cap does not localise the stall, it only establishes that nothing downstream was observed): the first blocking gate is the warm-up, which publishes one `t-000` and one `t-001` event per round and will not proceed until ALL FOUR queues have each yielded at least one message, looping up to 240 s. The anything-but rule can only ever confirm on the `t-001` event, and the emulator's anything-but matcher is already recorded as dropping events AWS matches (open issue 20261127T115057Z-events-3-causes-the-event-pattern-matcher-drops.md, under the `events` heading), so that queue never confirms. The same evidence admits a second reading: that the 100-call publish plus the four-queue drain simply cannot complete in budget, i.e. a throughput defect in the custom-bus dispatch path. The check's own budgets (240 s warm-up, 120 s per drain-to-empty, 300 s final drain) all exceed the 60 s cap, so the cutoff is consistent with either.

Why: a client fanning a real event stream out to per-concern consumers on one custom bus gets silent, unbounded event loss. A consumer written as the complement of another (process everything except tenant X) stops seeing its traffic while every API call still answers 200 with FailedEntryCount 0 and an EventId per entry, so a completely broken topology is indistinguishable from a working one; and the exactly-complementary partition a client may rely on for correctness (nothing processed twice, nothing dropped) does not hold.

Fix: the eventbridge crate's event-pattern matcher — specifically the `anything-but` operator and its operand typing as reached from the custom-bus rule-evaluation path — together with the custom-bus PutEvents fanout dispatch that must deliver each matching event to every matching rule's SQS target at least once under a 1,000-event workload.

ALREADY-OPEN, NOT ATTRIBUTED TO THIS CHECK: 20261204T053205Z-events-sqs-the-1-000-event-custom-bus--r2.md describes this same scenario but carries NO replay key (no Issue-Trace-Ids / Issue-Key headers), which is why the replay suite reported this check as unowned; 20261127T115057Z-events-3-causes-the-event-pattern-matcher-drops.md covers the single-operator matcher matrices under the `events` heading, not custom-bus fanout. Neither carries this check's replay key, so it is filed here against its own signature; a fixer closing this cause should close those together.

Traces: events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent

## Evidence
Cause 1 — events__sqs.custom-bus-fanout-is-at-least-once-and-order-independent
Replay verdict: [mismatch], whole detail `Error: Check timed out after 60.0s`.

Setup (per the check): events:CreateEventBus(Name=<bus>); four SQS queues, each with a Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on that queue's ARN scoped to the bus's rules; four events:PutRule on <bus> with State ENABLED and patterns r1 {"source":[S],"detail":{"tenant":[{"prefix":"t-000"}]}}, r2 {"source":[S],"detail":{"n":[{"numeric":[">=",500]}]}}, r3 {"source":[S],"detail-type":[D]}, r4 {"source":[S],"detail":{"tenant":[{"anything-but":["t-000"]}]}}; events:PutTargets each rule to its own queue (every call answered FailedEntryCount 0).

Expected (AWS): (a) warm-up — publishing one tenant `t-000` and one tenant `t-001` event per round causes at least one message to arrive on EACH of the four queues (r1 and r4 are complementary, so no single event can reach all four); (b) 1,000 events published in 100 PutEvents batches of 10, each batch FailedEntryCount 0 with 10 Entries each carrying an EventId; (c) per-rule deliveries, by multiset support: r1 exactly 50 ids, r2 exactly 500, r3 exactly 1,000, r4 exactly 950, with no missing ids, no foreign ids and total messages >= expected count (duplicates legal, drops not); (d) support(r1) and support(r4) disjoint and their union exactly support(r3); (e) the verdict is invariant under shuffling the observations, i.e. no ordering is assumed.

Actual (emulator): the run is terminated at the 60 s cap with none of (a)–(e) observed. Every control-plane call succeeded and PutEvents/PutTargets reported no failures, so the loss is silent.

What this establishes and does not: it establishes that the four-queue fanout never reached an observable state on this emulator inside the budget. It does NOT say which wait blocked — the warm-up's four-queue confirmation and the drain both exceed the cap — so the anything-but attribution above is labelled Hypothesis. The generated bus/queue/rule names, the source and detail-type tokens, the event ids and the account/region are per-run values and are not part of the requirement; the 50/500/1000/950 cardinalities, the disjointness of r1 and r4, the r1|r4 == r3 coverage and the at-least-once floor are.

## Steps to Reproduce
1. Boot the emulator. events:CreateEventBus(Name=<bus>).
2. sqs:CreateQueue four times; on each set Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on that queue's ARN with Condition ArnLike aws:SourceArn = arn:aws:events:<region>:<account>:rule/<bus>/*.
3. events:PutRule four times on <bus> with State='ENABLED' and EventPattern:
   r1 {"source":["sim2real.d5"],"detail":{"tenant":[{"prefix":"t-000"}]}}
   r2 {"source":["sim2real.d5"],"detail":{"n":[{"numeric":[">=",500]}]}}
   r3 {"source":["sim2real.d5"],"detail-type":["sim2real.ordering"]}
   r4 {"source":["sim2real.d5"],"detail":{"tenant":[{"anything-but":["t-000"]}]}}
   events:PutTargets each rule to its own queue; expect FailedEntryCount 0.
4. Warm-up: repeatedly events:PutEvents two entries on <bus> with Detail {"tenant":"t-000","n":999,"id":...} and {"tenant":"t-001","n":999,"id":...}, polling all four queues with ReceiveMessage(WaitTimeSeconds=2) until each has yielded at least one message.
   Expect: all four confirm. Observe: the run stalls here and is killed at the 60 s cap; check specifically whether the r4 (anything-but) queue ever yields a message for the `t-001` event.
5. events:PutEvents 1,000 entries in 100 batches of 10, Detail {"tenant":"t-<i mod 20, 3 digits>","n":i,"id":"<bus>-<i:04d>"}; every batch must answer FailedEntryCount 0 with 10 Entries each carrying an EventId.
6. Drain all four queues and compare the set of received detail.id values per rule against 50/500/1000/950; assert nothing missing, nothing foreign, total >= expected; assert support(r1) and support(r4) are disjoint and support(r1)|support(r4) == support(r3).
Replay the check id in trace_ids to confirm a fix.
