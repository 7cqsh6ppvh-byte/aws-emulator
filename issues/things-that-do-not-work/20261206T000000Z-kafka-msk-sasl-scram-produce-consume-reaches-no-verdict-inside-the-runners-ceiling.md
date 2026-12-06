Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.e2e-cluster-scram-auth-produce-consume-teardown kafka.topic-retention-config-echoed-over-scram-message-readable
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.e2e-cluster-scram-auth-produce-consume-teardown|run#41|Timeout|received = {record.value for record in consumer}
Issue-Key: kafka.topic-retention-config-echoed-over-scram-message-readable|_consume_from_earliest#20|Timeout|for record in consumer:
Issue-Commit: 86af144fc64485a2727b773583de5dc582a2324a

# MSK SASL/SCRAM produce-consume reaches no verdict: both SCRAM data-plane checks are killed inside their consume, and the remaining cost is NOT the cluster/topic spans (1 cause)

> _This is cause 2 of
> `20261124T060000Z-kafka-msk-asynchronous-spans-outlast-a-client-sized-poll-scram-consume-and-the-cluster-replicator-guards.md`,
> re-filed OPEN so it is not recorded as working. Cause 1 of that report (an accepted cluster
> update being observable as complete on the caller's first read of the operation it answered)
> is fixed and replays green; this one is not, and the measurements below are what working
> cause 1 established about it, so the next fixer does not repeat them._

## Operation
GetBootstrapBrokers

## Description

Cause 1 of 1: on a SASL/SCRAM + TLS provisioned cluster the data-plane leg reaches no verdict.
(Failing checks: kafka.e2e-cluster-scram-auth-produce-consume-teardown,
kafka.topic-retention-config-echoed-over-scram-message-readable.)

AWS: BatchAssociateScramSecret returns an empty UnprocessedScramSecrets, and once the
credential has propagated a SCRAM-SHA-512 SASL_SSL client on BootstrapBrokerStringSaslScram
produces and consumes records and its AdminClient DescribeConfigs reports the topic's
`retention.ms`, `segment.ms` and `cleanup.policy` as CreateTopic set them.

Emulator: every one of those calls is SERVED — a SCRAM user of an associated secret
authenticates over TLS, including one whose secret value Secrets Manager really sealed under a
customer managed KMS key
(`services/service-com-amazonaws-kafka-kafka/tests/all/scram_credential_sealed_under_a_customer_key.rs`),
the produce lands, the record survives retention because `PartitionLog` never deletes its
ACTIVE segment, and DescribeConfigs answers. Both checks are nonetheless killed at
`Check timed out after 60.0s` inside their consume.

What is NOT the cause (measured on this checkout, so the next fixer does not repeat it):
1. The cluster-update span. Removed (cause 1 of the parent report); neither check moves.
2. `TOPIC_ACTIVATION_DELAY`. With it at zero, neither check moves.
3. The cluster's own CREATE span cannot be the fix even though zeroing it makes
   `kafka.topic-retention-config-echoed-over-scram-message-readable` pass: with
   `CLUSTER_ACTIVATION_DELAY = 0` the sibling check
   `kafka.cluster-replicator-updates-blocked-while-creating-rejected` then fails on its own
   `assert creating_info["State"] == "CREATING"` at `run#5`. Both clients read the cluster
   within a few hundred milliseconds of the create, so no span value serves both. The
   recordings also pin the transient: `CreateClusterV2` answers `State CREATING` and
   `CreateTopic` answers `Status CREATING` (two racing CreateTopic calls both answering
   `CREATING` is the whole subject of
   `20261029T175822Z-kafka-createtopic-is-not-asynchronous-a-second-identical-createtopic.md`).
4. `kafka.e2e-cluster-scram-auth-produce-consume-teardown` times out at the SAME frame with
   all three spans at zero, so at least that check has a cost that is not a span at all.
5. The emulator's own cost on this path, measured end to end in process: cluster create 2 ms,
   bootstrap publication 4 ms, secret association 5 ms, TLS accept 48 ms and the whole SCRAM
   exchange 110 ms per connection (PBKDF2 plus the Secrets Manager read and its KMS decrypt),
   0.1 ms per subsequent request on an established connection — about 1.5 s for the ten
   connections such a client opens. Dropping `groups::MAX_REBALANCE_BARRIER` to 500 ms moves
   neither check, and the only other wait in the broker plane is a fetch bounded by the
   client's own `MaxWaitMs` (at most `wire::MAX_FETCH_WAIT`, 5 s).

So the remaining tens of seconds are unaccounted for and are the thing to find. The SASL/IAM
and plaintext produce/consume checks of the same corpus PASS (for example
kafka.topic-partition-message-order-preserved), which places the cost on what is specific to
the SCRAM path: the per-connection credential read, and whatever the client does between its
FindCoordinator / JoinGroup / SyncGroup / OffsetFetch / Fetch legs on a connection the broker
may be closing under it (`Broker::answer` answers `None` — which ENDS the connection — for an
api key or a version this endpoint does not serve, and for a request made before the path's
authentication completed; a client that reconnects in a loop there pays a TLS handshake and a
SCRAM exchange each time).

Suggested next step: place the leg with the probe technique the sibling reports used — make ONE
broker API answer a distinctive Apache Kafka error and re-replay, so the check reports its own
stage — starting with Fetch, OffsetFetch, OffsetCommit and LeaveGroup, and check whether the
negotiated version of each of those is one `wire::served_apis()` really answers.

Why it matters: this is the service's SASL/SCRAM happy path. A client built against the
emulator cannot tell whether a SCRAM consumer ever reads back what a SCRAM producer wrote.

Traces: kafka.e2e-cluster-scram-auth-produce-consume-teardown,
kafka.topic-retention-config-echoed-over-scram-message-readable.

## Evidence
kafka.e2e-cluster-scram-auth-produce-consume-teardown: `Error: Check timed out after 60.0s` at
`received = {record.value for record in consumer}` (`run#41`).
kafka.topic-retention-config-echoed-over-scram-message-readable: `Error: Check timed out after
60.0s` at `for record in consumer:` (`_consume_from_earliest#20`).
Both are reported with no stack frame beyond that, no HTTP status, no AWS error code and no
Kafka protocol error number.

## Steps to Reproduce
1. Boot the emulator with kafka, ec2, kms and secretsmanager mounted.
2. CreateClusterV2 a provisioned cluster with ClientAuthentication.Sasl.Scram enabled and
   EncryptionInfo.EncryptionInTransit.ClientBroker TLS; poll DescribeClusterV2 to ACTIVE.
3. CreateTopic with base64 Configs (retention.ms 5000, segment.ms 1000, cleanup.policy
   delete); create a KMS key and an AmazonMSK_* secret holding a username/password pair;
   BatchAssociateScramSecret.
4. Read GetBootstrapBrokers.BootstrapBrokerStringSaslScram, then over SASL_SSL /
   SCRAM-SHA-512 produce one record, consume it back from the earliest offset, and read the
   topic's configuration back with the broker's DescribeConfigs.
5. Replay kafka.e2e-cluster-scram-auth-produce-consume-teardown and
   kafka.topic-retention-config-echoed-over-scram-message-readable and confirm each reaches a
   verdict inside the per-check budget.
