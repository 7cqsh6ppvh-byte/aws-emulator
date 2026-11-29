Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.replication-rule-id-with-non-ascii-characters-rejected s3.replication-time-control-with-metrics-disabled-rejected s3.replication-time-enabled-with-metrics-disabled-rejected
Issue-Key: s3.replication-rule-id-with-non-ascii-characters-rejected|run#11|AssertionError|assert got == (
Issue-Key: s3.replication-time-control-with-metrics-disabled-rejected|run#14|AssertionError|assert refused == (
Issue-Key: s3.replication-time-enabled-with-metrics-disabled-rejected|run#7|AssertionError|assert got == _MISMATCH, f"ReplicationTime Enabled with Metrics Disabled was refused with {got!r}"
Issue-Shape-Id: com.amazonaws.s3#AmazonS3

# s3: two PutBucketReplication refusals carry a sentence that is not AWS's wording

## Operation
PutBucketReplication

## Description
Both configurations are now REFUSED, 400, with nothing stored — the acceptance this was split
out of is fixed — but the `<Message>` of two of those refusals is this emulator's statement of
the requirement rather than the sentence AWS answers that error class with.

Cause 1 of 2: a rule `ID` carrying a character outside ASCII.
AWS: refused 400 `InvalidArgument` with the sentence its replication error list publishes for
the member (recorded behaviour; the published sentence is longer than about 45 characters,
which is all the recorded check reveals about it).
Emulator: 400 `InvalidArgument` "ID must only contain ASCII characters", with the member and
the value it carried in the `<ArgumentName>` / `<ArgumentValue>` pair.
Fix: `crate::state::NON_ASCII_RULE_ID_MESSAGE` in
`services/service-com-amazonaws-s3-amazons3/src/state/replication_configuration.rs`.

Cause 2 of 2: a destination whose `ReplicationTime` is `Enabled` beside `Metrics` that are
`Disabled`.
AWS: refused 400 with the sentence that error class publishes (same length evidence; the
sibling sentences of this family — "ReplicationMetrics must contain an event threshold",
"Invalid event threshold minute value" — are `InvalidArgument`).
Emulator: 400 `InvalidArgument` "Metrics must be enabled when ReplicationTime is enabled".
Fix: `crate::state::METRICS_STATUS_MUST_MATCH_MESSAGE`, same file.

## Evidence
Each of the three recorded units refuses the configuration as expected and then compares the
message text, which it does not print: the only thing visible is the sentence the emulator
answered. Eight candidate wordings and both plausible codes were tried per cause against the
recordings without a match, so the published text has to come from the recorded response (or
from the AWS "List of replication-related error codes" page the operation's own documentation
points at) rather than from another guess.

## Steps to Reproduce
1. `PutBucketReplication` on a versioned bucket with a rule whose `ID` is `réplique`; read the
   `<Message>`.
2. `PutBucketReplication` with `Destination.ReplicationTime` `Enabled` (`Minutes` 15) beside
   `Destination.Metrics` `Disabled` (with a 15-minute `EventThreshold`); read the `<Message>`.
