Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.update-object-encryption-error-preconditions s3.update-object-encryption-errors s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.update-object-encryption-error-preconditions|run#20|AssertionError|assert message == MSG_INVALID_KMS_ARN, (
Issue-Key: s3.update-object-encryption-errors|run#14|AssertionError|assert msg2 == MSG_INVALID_KMS_ARN, (
Issue-Key: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority|_never_in_other#14|AssertionError|raise AssertionError(f"{left:.0f}s left cannot hold the {window:.0f}s absence window")
Issue-Commit: bd393192fcbc5a6861d7886e27b8de76cf9a2b9c

# s3: 2 net-new causes — UpdateObjectEncryption's malformed-KMS-ARN InvalidRequest message is emulator-authored, and the disjoint-prefix replication routing check cannot reach its absence window

> _Note: this issue was identified against the code base at commit `bd393192fcbc5a6861d7886e27b8de76cf9a2b9c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateObjectEncryption

## Description
Two independent net-new root causes on the S3 surface, found by replaying simparity-behavioral-aws-v1 against the emulator built from this checkout. Neither was reported ALREADY FILED nor OWNED by an open issue. Each must be closed on its own.

Cause 1 of 2: UpdateObjectEncryption refuses a malformed target KMS key ARN with an emulator-authored sentence instead of AWS's InvalidRequest wording.
AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models UpdateObjectEncryption as PUT /{Bucket}/{Key+}?encryption with errors [AccessDenied httpError 403, InvalidRequest httpError 400, NoSuchKey httpError 404], and its @documentation lists the InvalidRequest reasons, among them "Requests that modify an object's encryption type to SSE-KMS require a valid Amazon Web Services KMS key Amazon Resource Name (ARN)." The wire sentence AWS actually sends for a KMSKeyArn that is not an ARN at all is recorded behaviour: HTTP 400, Code `InvalidRequest`, Message

  Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: <ARN-parse diagnosis>

The fixed text is `Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: `; the part after the colon is the ARN parser's diagnosis of the submitted value — for a value that does not begin with `arn:` it is `Malformed ARN - doesn't start with 'arn:'`. The submitted value itself is NOT echoed. The object's encryption must be left untouched (a following HeadObject still reports ServerSideEncryption None or AES256).
Emulator: the code and status are right but the message is the emulator's own sentence: `Invalid KMS Key ARN format. You must provide the full KMS Key ARN to make an UpdateObjectEncryption request`. It states a different requirement, carries no ARN-parse diagnosis, and matches no AWS wording.
Why: a client that classifies this refusal by message — log triage, retry/no-retry rules, user-facing error surfacing, or any test asserting AWS's documented text — misreads or fails to recognise the refusal, and cannot tell WHY the ARN was rejected because the parser diagnosis AWS appends is missing.
Fix: the UpdateObjectEncryption handler's target-KMS-key-ARN validation in the s3 crate — the well-formedness check that runs before the key is resolved against KMS (the seam around `crate::state::sse_kms::target_key_relay` in services/service-com-amazonaws-s3-amazons3/src/ops/update_object_encryption.rs, where the sibling InvalidRequest sentences are already worded as constants) must emit AWS's sentence with the parser diagnosis appended.
Traces: s3.update-object-encryption-error-preconditions (asserts the message after NoSuchKey passes), s3.update-object-encryption-errors (same assertion, second refusal leg).

Cause 2 of 2: the two-rule, disjoint-prefix replication routing scenario never reaches its stray-object absence window — the pre-replication provisioning plus replication convergence eat enough of the check's own time budget that the check aborts before it can observe that each key stayed out of the other rule's destination.
AWS: recorded behavior (the object layout and timing of replication are not modeled). PutBucketReplication with two Enabled rules whose Filter.Prefix values are disjoint (`east/` and `west/`) and whose Destination buckets differ routes each written object only to the destination its own prefix rule names, whatever the two rules' Priority values are; GetBucketReplication reads the stored Priority values back unchanged; the source object's ReplicationStatus reaches COMPLETED and the replica carries ReplicationStatus REPLICA with byte-identical content. On the recording the setup (an IAM role trusted by s3.amazonaws.com that is immediately assumable, three versioning-enabled buckets) and the first round's replication complete fast enough that the check still holds more than its 45 s reserve when it starts the absence window.
Emulator: the check aborts with `AssertionError: 45s left cannot hold the 10s absence window` — i.e. by the time the first round's two objects had replicated, roughly a quarter of the check's budget was already spent, so its own guard (`left - 45.0 < window`, window = max(10 s, 3x the measured copy latency)) refused to start the 10 s absence window. The measured copy latency was itself under ~3.3 s (the window stayed at its 10 s floor), so the time went into the provisioning chain and the convergence polls ahead of it, not into the copies.
Why: the whole priority-independent prefix-routing behaviour is unobservable — a client cannot confirm that a two-rule replication configuration does not also copy a key into the other rule's destination, and the scenario that proves no cross-destination stray appears can never run. Any S3 replication provisioning sequence that assumes a freshly created replication role is usable at once, and that a small object replicates promptly, spends far longer against the emulator than against AWS.
Fix: the S3 replication path and the provisioning it depends on — the replication engine behind PutBucketReplication/ReplicationStatus (so a put under a matching prefix rule reaches COMPLETED, and the replica appears, on the first convergence poll) and the IAM-role/STS readiness this crate's replication copier waits on (so a just-created role is assumable and honoured immediately rather than after retry backoff).
Traces: s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority.

## Evidence
Behavioral suite replayed against the emulator built from this checkout: 2939/3407 checks passed (86.3%); 389 mismatched, 79 errored. The three s3 failures below were reported neither ALREADY FILED nor OWNED.

Cause 1 — s3.update-object-encryption-error-preconditions (check line 65) and s3.update-object-encryption-errors (check line 105), identical diagnosis:
  AssertionError: expected the InvalidRequest message "Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: Malformed ARN - doesn't start with 'arn:'", got 'Invalid KMS Key ARN format. You must provide the full KMS Key ARN to make an UpdateObjectEncryption request'
  Request: PUT /<bucket>/<key>?encryption with ObjectEncryption={"SSEKMS": {"KMSKeyArn": "not-a-valid-kms-key-arn-string"}} (a value long enough to clear botocore's 20-character KMSKeyArn minimum, so the server judges it).
  Expected: HTTP 400, Code InvalidRequest, Message = fixed text "Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: " + the ARN-parse diagnosis for the submitted value ("Malformed ARN - doesn't start with 'arn:'" when it does not begin with "arn:"), and a following HeadObject still reporting ServerSideEncryption in (None, AES256).
  Actual: HTTP 400, Code InvalidRequest (correct), Message 'Invalid KMS Key ARN format. You must provide the full KMS Key ARN to make an UpdateObjectEncryption request'.
  The bucket name, key and the rejected string are per-run values; the requirement is the sentence template.

Cause 2 — s3.replication-prefix-rules-route-each-object-by-its-filter-whatever-the-priority:
  File "check_s3_replication_prefix_rules_route_each_object_by_its_filter_whatever_the_priority.py", line 265, in run
    _never_in_other(ctx, s3, {key: other for key, (_, other, _, _) in written.items()}, latency)
  File "...", line 203, in _never_in_other
    raise AssertionError(f"{left:.0f}s left cannot hold the {window:.0f}s absence window")
  AssertionError: 45s left cannot hold the 10s absence window
  Expected: after PutBucketReplication with rules east-feed(Priority=1, Filter.Prefix="east/", Destination=east) and west-feed(Priority=2, Filter.Prefix="west/", Destination=west), a put of east/first.txt reaches ReplicationStatus COMPLETED on the source and appears in `east` with ReplicationStatus REPLICA and identical bytes, the same for west/first.txt into `west`, neither key ever appears in the other destination, and the round repeats with the Priority values swapped — finishing with east holding exactly [east/first.txt, east/second.txt] and west exactly [west/first.txt, west/second.txt].
  Actual: the check never reaches the absence observation; ~15 s of its budget was already consumed when the first round's copies had completed (measured copy latency < ~3.3 s, so the 10 s window floor applied), leaving 45 s where the guard requires more than 55 s. The 45/10 numbers are this run's values; the requirement is that the provisioning and replication converge promptly.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay simparity-behavioral-aws-v1, re-running the three check ids in trace_ids.
2. Cause 1: CreateBucket; PutObject a small object (it defaults to SSE-S3); then UpdateObjectEncryption(Bucket=<bucket>, Key=<key>, ObjectEncryption={"SSEKMS": {"KMSKeyArn": "not-a-valid-kms-key-arn-string"}}). Observe HTTP 400 / Code InvalidRequest with Message 'Invalid KMS Key ARN format. You must provide the full KMS Key ARN to make an UpdateObjectEncryption request' instead of "Requests modifying object encryption configuration to SSE-KMS require a valid target kms key arn: Malformed ARN - doesn't start with 'arn:'". HeadObject afterwards (ServerSideEncryption still None/AES256) is already correct.
3. Cause 2: CreateRole with a trust policy allowing s3.amazonaws.com and the account root to sts:AssumeRole, PutRolePolicy granting the replication actions on a source bucket and two destination buckets; create three versioning-enabled buckets; AssumeRole and probe GetBucketVersioning on the source until it is honoured; PutBucketReplication with two Enabled rules filtering on "east/" and "west/" to the two destinations; PutObject east/first.txt and west/first.txt; poll HeadObject(source) ReplicationStatus to COMPLETED and HeadObject(destination) for each. Time the whole sequence: against the emulator it consumes ~15 s before the absence window can begin, where the check needs the elapsed time to stay under ~5 s. Then swap the two Priority values and repeat.
