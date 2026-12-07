Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority|_never_in_other#14|AssertionError|raise AssertionError(f"{left:.0f}s left cannot hold the {window:.0f}s absence window")
Issue-Commit: 3d90268d0049b87ab90e11a45a5baa798cc5ca02

# S3 replication: the role-usability wait plus the replication round trip consume the whole check budget, so prefix-rule routing is never verified

> _Note: this issue was identified against the code base at commit `3d90268d0049b87ab90e11a45a5baa798cc5ca02`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketReplication

## Description
One net-new root cause, grounded in the failing behavioral check listed under `### s3`.

Cause 1 of 1: the emulator's replication path settles so slowly that a check which only creates three versioned buckets, a replication role, two replication rules and two 25-byte objects has burned ~15 s of its 60 s budget by the time the first round's copies are COMPLETED — leaving 45 s, less than the check needs to hold its absence window. The disjoint-prefix routing contract (each rule copies only its own keys, and swapping Priority changes nothing) is therefore never reached.

AWS: recorded behavior only — no Smithy member or modeled error governs replication latency. What the model and the recording do establish, and what the emulator got RIGHT here, is the functional contract: GetBucketReplication reads back both rules with the Priority values submitted, the source object's ReplicationStatus settles COMPLETED, the replica appears in the destination its Prefix filter names with ReplicationStatus REPLICA, and the replica bytes are identical. The recording shows this whole sequence completing fast enough for the check to then watch the other destination for `max(10 s, 3x the measured copy latency)` and still leave its 45 s cleanup reserve — i.e. the put-through-to-replica round trip, including the preceding AssumeRole-and-probe wait on the newly created replication role, has to land well inside the first few seconds.

Emulator: it does not. The check aborts with `AssertionError: 45s left cannot hold the 10s absence window` raised before the first absence window, so the measured copy latency was under 3.4 s but roughly 15 s of wall clock had already gone into bucket/role setup, the role-usability probe (AssumeRole plus GetBucketVersioning, retried with 1/2/4/8 s backoff on AccessDenied or InvalidClientTokenId) and the 2 s-interval polls of ReplicationStatus on the source and HeadObject on the destination. Nothing was refused and no value was wrong; the time was spent inside emulator calls, and the second round and the final `east/first.txt, east/second.txt` / `west/first.txt, west/second.txt` assertions never ran.

Hypothesis (not stated by the model or the recording): the cost is in asynchronous settling — ReplicationStatus and the destination object only become observable after a background pass, so each of the four waits pays at least one 2 s poll interval, and/or a freshly created role is briefly refused by the authorizer so the usability probe pays a backoff step.

Why: a client cannot observe replication promptly after a write, and any caller that polls for ReplicationStatus/the replica pays multiples of the emulator's settling delay. Here it costs the suite the entire prefix-routing and Priority-independence contract: a regression that mis-routed an object to the other rule's destination would not be caught, because the check that would catch it never gets to look.

Fix: the S3 replication engine's completion path (how quickly a PUT's ReplicationStatus settles to COMPLETED and the replica becomes readable in the destination with ReplicationStatus REPLICA), and the freshly-created-role path the usability probe waits on (AssumeRole plus a first authorized call on a brand-new role should not need backoff).

Traces: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority.

## Evidence
Expected (AWS/recording): after PutBucketReplication with two prefix rules (`east/` -> east bucket, `west/` -> west bucket, Priorities 1/2 then 2/1), each PUT replicates to the destination its filter names fast enough that the check can then watch the other destination for a 10 s absence window and still keep its 45 s cleanup reserve; the check ends with east holding exactly ['east/first.txt', 'east/second.txt'] and west exactly ['west/first.txt', 'west/second.txt'].

Actual (emulator): File "check_s3_replication_prefix_rules_route_each_object_by_its_filter_whatever_the_priority.py", line 265, in run -> _never_in_other(...) -> line 203: AssertionError: 45s left cannot hold the 10s absence window. The preceding steps all succeeded (stored priorities matched, source ReplicationStatus COMPLETED, replica present and marked REPLICA, replica bytes identical), so the failure is purely the elapsed time -- about 15 s of the 60 s budget consumed before the first absence window. (The exact seconds are per-run; the requirement is that the put-to-replica round trip and the new-role usability probe complete promptly, not the literal numbers.)

## Steps to Reproduce
1. Create three versioning-enabled buckets (source, east, west) and an IAM role S3 may assume with the replication grants (GetReplicationConfiguration/ListBucket/GetBucketVersioning on the source, GetObjectVersion* on its objects, ReplicateObject/ReplicateDelete/ReplicateTags on both destinations).
2. sts.AssumeRole that role and call GetBucketVersioning on the source with the vended credentials; time how many backoff retries it takes before the call is authorized.
3. PutBucketReplication on the source with two Enabled rules: ID 'east-feed' Filter.Prefix 'east/' -> east bucket, ID 'west-feed' Filter.Prefix 'west/' -> west bucket, DeleteMarkerReplication Disabled.
4. PutObject 'east/first.txt' and 'west/first.txt' and time (a) how long HeadObject on the source takes to report ReplicationStatus COMPLETED and (b) how long the replica takes to become readable in its destination with ReplicationStatus REPLICA.
5. On AWS/the recording the whole of 1-4 leaves enough of the 60 s check budget to then watch the opposite destination for 10 s; on the emulator only ~45 s remain and the check aborts with the assertion above.
Replay: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority
