Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__sqs.bus-to-bus-forwarding-happens-once-and-preserves-the-envelope events__sqs.replay-redelivers-each-archived-event-exactly-once-and-never-the-out-of-window-one
Issue-Key: events__sqs.bus-to-bus-forwarding-happens-once-and-preserves-the-envelope|_drain#46|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=wait)
Issue-Key: events__sqs.replay-redelivers-each-archived-event-exactly-once-and-never-the-out-of-window-one|_drain#44|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# events__sqs: 2 causes — the bus-to-bus forwarding envelope/at-most-one-hop check and the replay-exactly-once check both reach no verdict (archive ingestion and replay re-emission never settle)

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartReplay

## Description
Two distinct EventBridge behaviours are left ungraded: both checks are killed at the 60s replay budget with no assertion reached, so neither the forwarding envelope nor replay cardinality is observable on this emulator.

=== Cause 1 of 2: a rule target that names another event bus ===
AWS: a target whose `Arn` is another event bus in the same Region (reached as the target's `RoleArn`) republishes the event onto that bus UNCHANGED: `source`, `detail-type`, `detail` (byte-for-byte), `resources`, `account` and `region` are preserved, no `replay-name` field is added, and the forwarded envelope has exactly the same field set, with the same values, as the same event delivered directly onto the destination bus (only the per-event `id`, `time` and `detail` differ between two distinct events). Smithy: PutTargets Target.Arn / Target.RoleArn model the bus target and the identity it is forwarded under, but the hop rule itself is documented behaviour only: EventBridge forwards an event between same-Region buses AT MOST ONCE, so a bus-B rule whose target is bus C must NOT forward an event that already arrived at B by a forward from bus A, even though the same B->C wiring demonstrably forwards an event published directly on B.
Emulator: no verdict — the replay reports `Check timed out after 60.0s`. The envelope comparison (forwarded vs directly-delivered), the absence of a second hop onto bus C, and the still-live B->C control at the end of the window were all never reached. Hypothesis: one of the bus-target forwarding legs (A->B or B->C) does not deliver within the check's bounded liveness windows.
Why: a client that fans events between buses either loses the envelope it routes on (a rewritten/stripped `resources`, `account`, `region` or `detail-type` makes downstream rule patterns miss) or, if the hop limit is not applied, receives the same event twice on a downstream bus and double-processes it.
Fix: the bus-target branch of the PutEvents delivery path (the republish path in services/service-com-amazonaws-eventbridge-awsevents/src/ops/put_events.rs) — it must forward the envelope verbatim and must mark a forwarded event so the destination bus's own bus-target rules do not forward it a second time.
Traces: events__sqs.bus-to-bus-forwarding-happens-once-and-preserves-the-envelope

=== Cause 2 of 2: archive ingestion and replay cardinality ===
AWS: Smithy: DescribeArchive output carries `EventCount` (Long, default 0) and `SizeBytes` (Long, default 0), which grow as events matching the archive's `EventPattern` are published onto the archived bus; an archive settles out of CREATING into `State` ENABLED. StartReplay (required `ReplayName`, `EventSourceArn` = the archive ARN, `EventStartTime`, `EventEndTime`, `Destination`) re-emits every archived event whose archived `time` falls inside [EventStartTime, EventEndTime] to the rules named in `Destination.FilterArns` EXACTLY ONCE — not zero times, not twice — stamps each re-emitted envelope with `replay-name` equal to the replay's name (a live delivery never carries that field), never re-emits an event whose archived time is after `EventEndTime`, and the replay reaches terminal `State` COMPLETED (ReplayState); after COMPLETED it emits nothing further and the destination queue's ApproximateNumberOfMessages returns to 0.
Emulator: no verdict — the replay reports `Check timed out after 60.0s`. The check's bounded polls on DescribeArchive (`EventCount` reaching the three published events, `SizeBytes` > 0) and on DescribeReplay reaching COMPLETED, and then the cardinality/`replay-name` assertions, were never reached. Hypothesis: the archive never counts the published events and/or the accepted replay never re-emits, consistent with the open issues 20261027T000839Z-events-sqs-an-accepted-eventbridge-replay-still-re.md and 20261113T113607Z-events-sqs-an-accepted-startreplay-over-an-enabled.md — neither of those carries this check's replay key, so this cause is filed separately and may be closed by the same state/emit work.
Why: a client that relies on archive+replay for recovery cannot audit what was archived (EventCount/SizeBytes stay empty), gets nothing back from a replay it was told COMPLETED, and cannot distinguish a replayed delivery from a late live one without the `replay-name` stamp.
Fix: the archive-ingest side of the PutEvents delivery path and the replay engine/state for EventBridge (the CreateArchive/DescribeArchive and StartReplay/DescribeReplay handlers and the archived-event store in services/service-com-amazonaws-eventbridge-awsevents/src) — archived events must be counted and stored, and a started replay must re-emit each in-window archived event once to the FilterArns rules with `replay-name` set, then settle COMPLETED.
Traces: events__sqs.replay-redelivers-each-archived-event-exactly-once-and-never-the-out-of-window-one

## Evidence
Cause 1 — Expected: an event published once on bus A arrives at bus B's SQS target with source/detail-type/detail/resources/account/region identical to a direct delivery on B, with no `replay-name` and no added or removed envelope field, and bus C's queue receives nothing for that event (ApproximateNumberOfMessages '0') while the B->C hop still delivers a fresh event afterwards. Actual: `[mismatch] events__sqs.bus-to-bus-forwarding-happens-once-and-preserves-the-envelope / Error: Check timed out after 60.0s` — no envelope was compared and no absence window completed.
Cause 2 — Expected: DescribeArchive State ENABLED, then EventCount >= the 3 published events with SizeBytes > 0; StartReplay over [EventStartTime, EventEndTime] reaching State COMPLETED; each of the 2 in-window events redelivered exactly once carrying `replay-name` = the replay name, the out-of-window event redelivered 0 times, queue depth 0 and nothing arriving after COMPLETED. Actual: `[mismatch] events__sqs.replay-redelivers-each-archived-event-exactly-once-and-never-the-out-of-window-one / Error: Check timed out after 60.0s` — the archive-count and replay-terminal polls never satisfied, so no cardinality or replay-name assertion was graded.

## Steps to Reproduce
Cause 1: create buses A, B, C and an events-assumable role allowed events:PutEvents on B and C; PutRule on A with target Arn = B's ARN + that RoleArn; PutRule on B with target Arn = C's ARN + that RoleArn; PutRule on B and on C each with an SQS queue target (queue policies granting events.amazonaws.com sqs:SendMessage for the rule ARN). Prove B->C and A->B live, then PutEvents ONCE on A with Resources set and compare the envelope arriving on B's queue with a direct PutEvents on B; then watch C's queue for the forwarded marker. Replay check events__sqs.bus-to-bus-forwarding-happens-once-and-preserves-the-envelope.
Cause 2: create a bus, a rule on it with an SQS target, and an archive over the bus (EventPattern on source, RetentionDays 1); wait for State ENABLED; PutEvents 2 entries (in-window), then after the window closes PutEvents 1 more (out-of-window); poll DescribeArchive for EventCount >= 3 and SizeBytes > 0; StartReplay over the closed window with Destination {Arn: bus ARN, FilterArns: [rule ARN]}; poll DescribeReplay for COMPLETED; drain the queue and count per nonce. Replay check events__sqs.replay-redelivers-each-archived-event-exactly-once-and-never-the-out-of-window-one.

## Resolution

Cause 2 is FIXED; cause 1 is DECLINED as a defect of this emulator, with the
measurements that decide it recorded here so the next reader does not re-file it.

### Cause 2 — an event's own time is the instant the event REPORTS

(a) The difference: an event published part way through a second — the only way a
clock reading ever lands — was DELIVERED stating the whole second it was published
in, while the archive held it at the sub-second instant inside that second. A
`StartReplay` whose window ENDED at the instant the delivery stated therefore
re-published nothing, settled COMPLETED, and left the client that wrote its window
from the times it read off its own events with silence.

(b) The rule: an event's own time is the instant the event CARRIES — the whole
second its envelope's `time` names, which is the only reading of that time a
consumer ever gets — so every place this service holds or compares an event's time
holds that same instant: the delivered envelope, the routing log, the archived copy,
and so the inclusive window a replay selects by ("only events that occurred between
the EventStartTime and EventEndTime are replayed").

(c) The root cause: `src/ops/put_events.rs::screen` wrote the event's own time as
the raw instant it took it from (the entry's `Time` with its fractional part, or the
clock), and that unrounded instant is what the routing log and the archive stored,
while the envelope every consumer reads was formatted through
`state::to_event_time`, which truncates to the second. The truncation is now one
derivation, `state::event_instant`, applied where an event's time is TAKEN — the
`PutEvents` and `PutPartnerEvents` screens and a scheduled rule's own firing — and
`to_event_time` formats from it, so the instant an event is held at and the instant
it is reported at cannot diverge.

Pinned by `tests/all/replay_window_uses_the_reported_event_time.rs`.

### Cause 1 — served, and not what the replayed check spends its 60 s on

The forward and the hop limit are served: the forwarded envelope carries the same
field set, with the same values, as the same event delivered by a publication made
directly onto the destination bus (bar the id the receiving bus mints, the event's
own time and the detail), carries no replay name, and the copy that arrived by the
forward is not forwarded on while the link it would have crossed still carries an
event published directly on that bus. Pinned by
`tests/all/forwarded_envelope_is_the_published_one.rs`, beside the existing
`tests/all/bus_forward_happens_once.rs`, `tests/all/zz_probe.rs` and
`core/router/tests/all/zz_probe_forward_replay.rs`.

What the check spends its cap on is client-side waiting that no emulator latency
shortens: it is an ABSENCE check (bus C must receive nothing for the forwarded
event), an absence is only provable by waiting the window out, its own budgets are
120 s liveness / 90 s delivery against a harness that caps every check at 60 s, and
its replay key lands INSIDE `sqs.receive_message(..., WaitTimeSeconds=…)`, which is
where a long poll over a queue that is (correctly) empty spends exactly the seconds
the client asked for. The same shape was measured and recorded in
`issues/things-that-now-work/20261124T132051Z-events-sqs-5-causes-puttargets-refusal-messages-for.md`,
where the whole forward scenario cost the assembled router about 0.6 s. The
emulator owes no clock-driven transition anywhere in that scenario.
