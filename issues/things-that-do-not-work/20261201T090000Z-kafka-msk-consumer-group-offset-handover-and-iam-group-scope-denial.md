Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.kafka-consumer-group-offsets-survive-a-rebalance-and-no-record-is-redelivered kafka.msk-iam-group-scope-denies-a-consumer-group-join-while-an-assigned-read-succeeds
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.kafka-consumer-group-offsets-survive-a-rebalance-and-no-record-is-redelivered|_invoke#13|Timeout|out = _HANDLER_NS["handler"](event, _Remaining(budget))
Issue-Key: kafka.msk-iam-group-scope-denies-a-consumer-group-join-while-an-assigned-read-succeeds|_invoke#13|Timeout|out = _HANDLER_NS["handler"](event, _Remaining(budget))
Issue-Commit: 060d089bb2f99d60b30e3dd4525aa9d0fac641a6

# MSK native data plane: the consumer-group offset handover stalls after the second consumer's JoinGroup, and the IAM group-scope denial never fires because the broker cannot resolve the identity that signed the connection (2 causes)

> _Note: these are the two causes of
> `20261127T020725Z-kafka-msk-bring-up-outlasts-a-client-sized-budget.md` that its
> fix did NOT close. That report's third cause (per-partition FIFO over the public
> SASL/SCRAM listener) is fixed and its unit passes; the bring-up timing it blamed
> for all three is no longer what stops these two, so they are re-filed here with
> the evidence that places each of them. Both are re-filed with their own replay
> keys, so neither is recorded as working._

## Operation
DescribeClusterV2

## Description
Both checks drive the MSK Serverless SASL/IAM data plane and both are still killed on
the harness's per-check ceiling (`Error: Check timed out after 60.0s`). What has
changed is WHERE they stop: the bring-up, the TLS handshake, the AWS_MSK_IAM /
OAUTHBEARER exchange, the wire `CreateTopics` and its `DescribeTopics` verification,
the produce, `FindCoordinator`, `JoinGroup`, `SyncGroup` and the first `Fetch` are
all reached now. Each leg below was placed by making ONE broker API answer a
distinctive Apache Kafka error and re-replaying: the check then reports its own
stage, which names the last leg it got to.

=== Cause 1 of 2: the consumer-group offset handover stalls in the SECOND consumer, after its JoinGroup ===
AWS: a consumer that reads the first N records of a single-partition topic and
commits through them leaves the coordinator holding next-offset = N (`OffsetFetch`
answers N for that topic:partition); a second consumer joining the SAME group in a
fresh session resumes AT N — nothing before N is delivered again and nothing after
it is lost — and a committed read does not change the log, so `ListOffsets` still
reports the full end offset. Apache Kafka's group-coordinator protocol plus recorded
behavior; the Smithy model has no member for a committed group offset.
Emulator: everything up to and including consumer B's `JoinGroup` is served —
consumer A reads its records, its `OffsetCommit` is reached and accepted, and the
check's own assertion that the coordinator reports exactly what was committed
PASSES — and then the check never returns: it is killed with nothing after that
asserted. Probing `JoinGroup` with a refusal for a group that already holds a
committed offset makes the check report "consumer B failed", which places B's join
as reached; the stall is in what B does after it (its `SyncGroup`, its own
`OffsetFetch`, the fetch from the committed offset, or the end-offset read).
Why: a client relying on at-least-once-with-committed-offsets cannot tell whether
the emulator hands a resumed consumer its committed position at all. An emulator
that silently restarts a second consumer at the log's end (reading nothing) or at
its start (redelivering everything) is indistinguishable from a correct one here.
Fix: the native broker plane's group coordinator in
services/service-com-amazonaws-kafka-kafka/src/state/broker_plane (groups.rs's
`fetch_offsets`/`poll_sync` and wire.rs's `Fetch`/`ListOffsets` path), for a member
that joins a group whose offsets another member committed.
Traces: kafka.kafka-consumer-group-offsets-survive-a-rebalance-and-no-record-is-redelivered.

=== Cause 2 of 2: MSK IAM group-scope authorization is never evaluated, because the signing identity does not resolve ===
AWS: on an IAM-authenticated MSK cluster the broker decides the `kafka-cluster`
GROUP resource per ACTION (MSK IAM access-control documentation):
`kafka-cluster:AlterGroup` governs JoinGroup/SyncGroup/Heartbeat and
`kafka-cluster:DescribeGroup` governs FindCoordinator/OffsetFetch. So a group id
covered by neither is refused with Kafka error 30 GROUP_AUTHORIZATION_FAILED (a
protocol constant) under `subscribe()` AND under `assign()`, a DescribeGroup-only id
succeeds under `assign()` but is refused under `subscribe()`, and a refusal consumes
nothing.
Emulator: the broker authorizes EVERYTHING on these connections, so no leg is ever
refused and the check waits for a refusal that never comes until the ceiling kills
it. The reason is in
services/service-com-amazonaws-kafka-kafka/src/state/broker_plane/iam_access.rs:
`PolicySource::permissions` answers `Permissions::unbounded()` — which allows every
action by design, for a credential whose permission set cannot be read — because
`PolicySource::identity_arn` finds the access key id the SASL/IAM token carries in
NEITHER the STS session store (which does hold sessions at that instant) nor IAM's
access keys. Probes confirm each half: forcing an unbounded permission set to DENY
refuses the check at `CreateTopics` with error 29, so the gate itself works; and
resolving the key to a principal with no documents also refuses it, so the only
thing missing is WHICH identity the connection speaks for.
Why: IAM group scoping is how multi-tenant consumers are isolated on MSK. A policy
developed against this emulator carries no evidence that it denies anything, because
the broker never evaluates the group resource at all.
Fix: the identity resolution behind the broker's IAM access control — the access key
id a SASL/IAM exchange signs with must resolve to the session or user it was minted
for (STS's session store / IAM's access keys), so the `kafka-cluster` decision is
taken against that principal's documents; until it does, every IAM-authenticated
connection is treated as unbounded and no group-scope denial can be observed.
Traces: kafka.msk-iam-group-scope-denies-a-consumer-group-join-while-an-assigned-read-succeeds.

Note on what is NOT claimed: the 60.0 s figure is the runner's per-check ceiling, and
no literal duration is a requirement. Neither cause is a lifecycle-timing cause any
more: the bring-up these checks share now completes well inside the budget (the
sibling check `kafka.topic-partition-message-ordering-preserved`, which crosses the
same control-plane spans, passes).

## Evidence
Both checks report, verbatim and completely, `Error: Check timed out after 60.0s`.
The legs below are from probe replays against commit 060d089bb2f99d60b30e3dd4525aa9d0fac641a6
(one broker API made to answer a distinctive Kafka error per replay, which surfaces
in the check's own stage text):

Cause 1 — kafka.kafka-consumer-group-offsets-survive-a-rebalance-and-no-record-is-redelivered
  reached: `create_topic` over SASL/IAM ("the AdminClient could not create ... over SASL/IAM on '127.0.0.1:<port>' (stage 'create_topic')" when CreateTopics was made to answer error 37);
  reached: the produce of all records ("producing 20 records to ... failed" when Produce was made to answer error 10);
  reached: consumer A's subscribe/join ("consumer A failed (stage 'handler')" when JoinGroup was made to answer error 23);
  reached: consumer A's first fetch (same stage, error 29 from Fetch);
  reached: consumer A's OffsetCommit (same stage, error 12 from OffsetCommit);
  reached: consumer B's JoinGroup ("consumer B failed (stage 'handler')" when a join on a group holding a committed offset was made to answer error 23) — so the check's "the coordinator reports exactly what was committed" assertion passed before it;
  NOT reached: whatever consumer B does next — the unprobed run is killed at the ceiling with no assertion after that.

Cause 2 — kafka.msk-iam-group-scope-denies-a-consumer-group-join-while-an-assigned-read-succeeds
  reached: `create_topic` over SASL/AWS_MSK_IAM, the produce of its one record, the positive control's subscribe, join and first fetch (same probe technique, each surfacing as "the positive control failed: ... (stage 'subscribe')");
  the denials never fire: with `Permissions::unbounded()` in force every `kafka-cluster` action is allowed, which is why forcing the opposite (deny) changes the outcome while forcing allow-everything changes nothing at all.

## Steps to Reproduce
1. Boot the emulator with kafka, ec2, iam, sts, kms and secretsmanager mounted.
2. Cause 1: CreateClusterV2 Serverless with ClientAuthentication.Sasl.Iam.Enabled=true;
   poll DescribeClusterV2 to ACTIVE; GetBootstrapBrokers.bootstrapBrokerStringSaslIam;
   over SASL_SSL/AWS_MSK_IAM create a 1-partition topic, produce N records, read the
   first half with consumer A and commit through them, close A, read the group's
   committed offsets, then join the SAME group with consumer B and assert B returns
   only the records A did not commit past, that the two sets are disjoint, that their
   union is everything produced, and that the partition's end offset is unchanged.
3. Cause 2: on the same bring-up, sign every data-plane call as an IAM role whose
   kafka-cluster statements cover one group-name prefix for DescribeGroup+AlterGroup,
   one for DescribeGroup only and one for neither; assert errno 30
   GROUP_AUTHORIZATION_FAILED for the fully-denied id under subscribe() AND assign(),
   success under assign() for the DescribeGroup-only id, errno 30 under subscribe()
   for it, and that an independent authorized group still reads the record.
4. Re-replay both trace ids and confirm each reaches a verdict and passes.
