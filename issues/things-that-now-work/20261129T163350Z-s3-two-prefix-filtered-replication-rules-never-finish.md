Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority|_never_in_other#14|AssertionError|raise AssertionError(f"{left:.0f}s left cannot hold the {window:.0f}s absence window")
Issue-Commit: aa52de8489007bacfd71d450e4477d34e82cdde5

# s3: two prefix-filtered replication rules never finish their routing round inside the replay budget — the per-object replication round trip is slow enough that the isolation half of the check can no longer run

> _Note: this issue was identified against the code base at commit `aa52de8489007bacfd71d450e4477d34e82cdde5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketReplication

## Description
One root cause, grounded in 1 failing behavioral check. The replay marked it neither OWNED nor ALREADY FILED. The open 20261129T083755Z-s3-putbucketreplication-validation-is-largely-absent-one-bogus.md and 20261128T022809Z-s3-bucket-policy-and-replication-documents-are-stored.md issues cover PutBucketReplication VALIDATION and document storage and carry no replay key for this check, whose configuration is accepted and stored correctly (the check's Priority read-back assertions pass).

Cause 1 of 1 — the replication round trip for prefix-filtered rules takes so long that the check exhausts its runner budget before it can verify destination isolation.
AWS: recorded behavior only (the S3 Smithy model describes ReplicationConfiguration.Rules[].Filter.Prefix, Priority and DeleteMarkerReplication but not timing). Recorded: a versioned source bucket with two enabled rules — 'east-feed' Filter.Prefix 'east/' to one destination, 'west-feed' Filter.Prefix 'west/' to another, DeleteMarkerReplication Disabled, and the two Priority values swapped between rounds — routes each PutObject to the destination its own prefix filter names and to no other, whatever the priorities. Each object's source HeadObject reaches ReplicationStatus COMPLETED and the replica appears in its destination marked REPLICA with identical bytes within a few seconds, leaving the check ample budget for its negative half: for at least 3x the measured copy latency, neither key is listable or headable in the OTHER destination.
Emulator: the configuration stores and reads back correctly and the copies do land, but the two rounds consume so much of the check's wall clock that when it reaches the absence window only 56s of runner budget remain against a 12s window needing a 45s reserve, and the check fails there — so destination isolation is never verified. The measured copy latency was ~4s per object (the window is 3x it). Hypothesis: the per-object replication state machine (ReplicationStatus reaching COMPLETED on the source and the replica becoming visible in the destination) advances on a coarse schedule rather than promptly, so four copies across two rounds plus the role-usability poll drain the budget where AWS finishes each copy in about a second.
Why: replication fidelity is unobservable to a client on this timescale — a workload that writes an object and waits for ReplicationStatus COMPLETED, or for the replica to be readable, blocks far longer than against AWS, and any test or pipeline with a bounded wait around a replicated write times out even though the data eventually arrives.
Fix: the replication driver in the s3 crate (the component that advances a replicated object's source ReplicationStatus to COMPLETED and materialises the REPLICA in each matching rule's destination) — it should complete a copy promptly after the write rather than on a slow tick, with per-rule prefix matching unchanged.
Traces: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority.

## Evidence
Suite simparity-behavioral-aws-v1, replayed against the emulator booted from this checkout. bootstrap_signal false — s3 answered every call in this check.

[mismatch] s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority
  AssertionError: 56s left cannot hold the 12s absence window   (raised in _never_in_other, which requires ctx.time_left() - 45 >= window, where window = max(10, 3 x the measured copy latency))
  Already satisfied before the failure: three versioned buckets and a copier role; PutBucketReplication accepted; GetBucketReplication reading back {'east-feed': <priority>, 'west-feed': <priority>}; each key's source ReplicationStatus reaching COMPLETED, its replica appearing in the destination its prefix names marked REPLICA with byte-identical content (measured latency ~4s per object, hence the 12s window).
  Expected: both rounds (priorities 1/2 and 2/1) complete with enough budget left to hold the absence window, during which neither 'east/<round>.txt' nor 'west/<round>.txt' is listable or headable in the other destination.
  Actual: only 56s of runner budget remained at that point, so the isolation half could not run. The 56s/12s/4s figures are this run's values; the requirement is that a replication round trip completes promptly enough for the negative half to run at all.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 suite, s3 group.
2. By hand: create three versioned buckets (source, east, west) and a role allowing the copier actions; PutBucketReplication on the source with two enabled rules — ID 'east-feed', Priority 1, Filter {Prefix: 'east/'}, DeleteMarkerReplication Disabled, Destination arn:...:::<east>; ID 'west-feed', Priority 2, Filter {Prefix: 'west/'}, Destination arn:...:::<west>.
3. PutObject 'east/first.txt' and 'west/first.txt'. Time how long each takes to reach ReplicationStatus COMPLETED on the source and how long until HeadObject on the matching destination answers with ReplicationStatus REPLICA and identical bytes. Both should be a small number of seconds.
4. For at least 3x that latency, require each key to be absent (neither in ListObjectsV2 nor HeadObject) from the OTHER destination.
5. Repeat with the Priority values swapped (east 2, west 1) and require identical routing.
6. After the fix, re-replay s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority and require it to pass end to end, i.e. both rounds plus the absence window inside the runner budget; report the measured per-copy latency.
