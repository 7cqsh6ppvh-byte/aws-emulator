Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.replication-destination-with-empty-account-rejected s3.put-bucket-replication-empty-destination-account-rejected s3.replication-rule-with-an-empty-owner-account-rejected-and-its-prefix-never-replicates s3.replication-filter-with-two-prefixes-rejected s3.replication-rule-with-both-prefix-and-filter-rejected s3.replication-rule-id-with-non-ascii-characters-rejected s3.replication-tag-filter-with-delete-marker-replication-enabled-rejected s3.replication-v1-overlapping-rule-prefixes-rejected s3.replication-v1-rules-with-overlapping-prefixes-rejected s3.replication-time-control-with-metrics-disabled-rejected s3.replication-time-control-without-metrics-event-threshold-rejected s3.replication-time-enabled-with-metrics-disabled-rejected s3.replication-time-minutes-other-than-fifteen-rejected s3.replication-time-of-sixteen-minutes-rejected s3.replication-time-without-minutes-rejected s3.replication-metrics-event-threshold-of-sixteen-minutes-rejected s3.replication-metrics-event-threshold-other-than-fifteen-minutes-rejected s3.replication-owner-override-without-destination-account-rejected s3.replication-owner-translation-without-account-rejected s3.put-bucket-replication-with-a-role-name-instead-of-an-arn-rejected s3.replication-sse-kms-opt-in-without-replica-key-rejected s3.replication-rule-empty-tag-key-rejected s3.replication-replica-modifications-status-outside-enum-rejected s3.s3-replication-rules-read-back-member-for-member-by-rule-id s3.replication-skips-sse-kms-objects-until-opted-in s3.replication-withholds-sse-kms-objects-until-kms-selection-enabled s3.object-lock-replication-with-get-wildcard-role-carries-legal-hold-to-replica s3.replica-of-a-legal-hold-object-keeps-the-hold-under-a-get-wildcard-role s3.replica-acl-set-directly-is-not-replicated-back-while-source-acl-updates-replicate s3.replication-v1-prefix-rule-replicates-objects-and-user-delete-markers
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.replication-destination-with-empty-account-rejected|_refusal#11|AssertionError|raise AssertionError(f"S3 accepted a configuration it should refuse; answer: {answer!r}")
Issue-Key: s3.put-bucket-replication-empty-destination-account-rejected|_refused#8|AssertionError|raise AssertionError(f"expected a refusal, got a success: {reply!r}")
Issue-Key: s3.replication-rule-with-an-empty-owner-account-rejected-and-its-prefix-never-replicates|_refusal#17|AssertionError|raise AssertionError(f"expected S3 to refuse the call, but it succeeded: {result!r}")
Issue-Key: s3.replication-filter-with-two-prefixes-rejected|_refusal#6|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded and returned {out!r}")
Issue-Key: s3.replication-rule-with-both-prefix-and-filter-rejected|_refusal#9|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.replication-rule-id-with-non-ascii-characters-rejected|_refusal#10|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.replication-tag-filter-with-delete-marker-replication-enabled-rejected|_error#17|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Key: s3.replication-v1-overlapping-rule-prefixes-rejected|_refused#11|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {outcome!r}")
Issue-Key: s3.replication-v1-rules-with-overlapping-prefixes-rejected|_refusal#9|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.replication-time-control-with-metrics-disabled-rejected|_refusal#13|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: s3.replication-time-control-without-metrics-event-threshold-rejected|_refusal#7|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {got!r}")
Issue-Key: s3.replication-time-enabled-with-metrics-disabled-rejected|_refusal#6|AssertionError|raise AssertionError(f"the replication configuration was accepted: {answer.get('ResponseMetadata', {}).get('HTTPStatusCode')!r}")
Issue-Key: s3.replication-time-minutes-other-than-fifteen-rejected|_refusal#13|AssertionError|raise AssertionError(f"the call was accepted, answering {out!r}")
Issue-Key: s3.replication-time-of-sixteen-minutes-rejected|_refusal#7|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {got!r}")
Issue-Key: s3.replication-time-without-minutes-rejected|_refusal#20|AssertionError|raise AssertionError(f"the request was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.replication-metrics-event-threshold-of-sixteen-minutes-rejected|_refusal#7|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {got!r}")
Issue-Key: s3.replication-metrics-event-threshold-other-than-fifteen-minutes-rejected|_refusal#6|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Key: s3.replication-owner-override-without-destination-account-rejected|run#17|AssertionError|assert got == _NO_ACCOUNT, f"owner override with no Account: expected {_NO_ACCOUNT!r}, got {got!r}"
Issue-Key: s3.replication-owner-translation-without-account-rejected|run#13|AssertionError|assert got == want, f"owner translation without Account: expected {want!r}, got {got!r}"
Issue-Key: s3.put-bucket-replication-with-a-role-name-instead-of-an-arn-rejected|run#9|AssertionError|assert got == _BAD_ROLE, f"a bare role name as Role gave {got!r}; expected {_BAD_ROLE!r}"
Issue-Key: s3.replication-sse-kms-opt-in-without-replica-key-rejected|run#17|AssertionError|assert got == ("InvalidRequest", _MISSING_REPLICA_KEY), (
Issue-Key: s3.replication-rule-empty-tag-key-rejected|run#13|AssertionError|assert code == "InvalidRequest", f"an empty tag key answered {code!r} ({msg!r})"
Issue-Key: s3|PutBucketReplication|InvalidRequest
Issue-Key: s3.replication-skips-sse-kms-objects-until-opted-in|run#25|AssertionError|assert arrivals == [], (
Issue-Key: s3.replication-withholds-sse-kms-objects-until-kms-selection-enabled|run#16|AssertionError|assert "ReplicationStatus" not in kms_head, (
Issue-Key: s3|GetObjectLegalHold|NoSuchObjectLockConfiguration
Issue-Key: s3.replica-acl-set-directly-is-not-replicated-back-while-source-acl-updates-replicate|_until#21|AssertionError|raise AssertionError(f"{what} never held; last read {last!r}")
Issue-Key: s3.replication-v1-prefix-rule-replicates-objects-and-user-delete-markers|_wait_for#32|AssertionError|raise AssertionError(f"{what} did not happen before the deadline")
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: PutBucketReplication validation is largely absent, one bogus refusal blocks valid configurations, and replication ignores SSE-KMS opt-in and object-lock state

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketReplication

## Description
Six net-new root causes in the replication surface. Smithy: PutBucketReplication takes ReplicationConfiguration as a required XML payload and models no operation errors, so AWS's refusals are InvalidRequest/InvalidArgument/MalformedXML.

Cause 1 of 6: invalid replication configurations are stored.
AWS: each of these is refused 400 and the bucket keeps its prior configuration — a Destination/Account that is empty, an AccessControlTranslation owner with no Account, a Filter repeating Prefix, a rule carrying both the V1 Prefix element and a Filter, a rule ID with non-ASCII characters, a Tag filter combined with DeleteMarkerReplication Enabled, and two V1 rules with overlapping prefixes.
Emulator: all are accepted HTTP 200.
Why: a client believes replication is configured as sent; AWS would have refused, so the emulator replicates (or fails to) on terms AWS never allows.
Fix: the PutBucketReplication handler's configuration validation.
Traces: s3.replication-destination-with-empty-account-rejected, s3.put-bucket-replication-empty-destination-account-rejected, s3.replication-rule-with-an-empty-owner-account-rejected-and-its-prefix-never-replicates, s3.replication-filter-with-two-prefixes-rejected, s3.replication-rule-with-both-prefix-and-filter-rejected, s3.replication-rule-id-with-non-ascii-characters-rejected, s3.replication-tag-filter-with-delete-marker-replication-enabled-rejected, s3.replication-v1-overlapping-rule-prefixes-rejected, s3.replication-v1-rules-with-overlapping-prefixes-rejected.

Cause 2 of 6: Replication Time Control and metrics constraints are not enforced.
AWS: ReplicationTime requires Metrics Enabled and an EventThreshold; ReplicationTime/Time/Minutes and Metrics/EventThreshold/Minutes must be 15 — any other value, a missing Minutes, or RTC with metrics disabled, is refused 400 InvalidRequest.
Emulator: all of these are accepted HTTP 200.
Fix: the ReplicationTime/Metrics validation in the same handler.
Traces: s3.replication-time-control-with-metrics-disabled-rejected, s3.replication-time-control-without-metrics-event-threshold-rejected, s3.replication-time-enabled-with-metrics-disabled-rejected, s3.replication-time-minutes-other-than-fifteen-rejected, s3.replication-time-of-sixteen-minutes-rejected, s3.replication-time-without-minutes-rejected, s3.replication-metrics-event-threshold-of-sixteen-minutes-rejected, s3.replication-metrics-event-threshold-other-than-fifteen-minutes-rejected.

Cause 3 of 6: the refusals that do happen carry the wrong message.
AWS: an AccessControlTranslation owner with no Account is refused InvalidRequest 'Account must be specified if the Owner in AccessControlTranslation has a value'; a Role that is not an ARN is refused InvalidArgument 'Invalid Role specified in replication configuration'; SseKmsEncryptedObjects Enabled without a replica key is refused InvalidRequest 'ReplicaKmsKeyID or UseSourceMultiRegionKey must be specified in EncryptionConfiguration when SseKmsEncryptedObjects is enabled.'; an empty tag key is refused naming the argument.
Emulator: answers 'AccessControlTranslation cannot be specified without Account.', 'ReplicationConfiguration.Role must be the ARN of an IAM role (arn:<partition>:iam::<account>:role/<name>), got "<name>"', 'EncryptionConfiguration must be specified when SourceSelectionCriteria is specified.' and MalformedXML respectively — all emulator prose.
Fix: the replication validation messages.
Traces: s3.replication-owner-override-without-destination-account-rejected, s3.replication-owner-translation-without-account-rejected, s3.put-bucket-replication-with-a-role-name-instead-of-an-arn-rejected, s3.replication-sse-kms-opt-in-without-replica-key-rejected, s3.replication-rule-empty-tag-key-rejected.

Cause 4 of 6: a SourceSelectionCriteria carrying only ReplicaModifications is refused outright.
AWS: SourceSelectionCriteria may carry ReplicaModifications alone; EncryptionConfiguration is required only when SseKmsEncryptedObjects is Enabled. The configuration is stored and reads back member for member by rule id.
Emulator: answers 400 InvalidRequest 'EncryptionConfiguration must be specified when SourceSelectionCriteria is specified.', so the rule can never be created and its read-back cannot be exercised.
Why: a valid, documented replication configuration is impossible to create.
Fix: the SourceSelectionCriteria branch of the replication validation.
Traces: s3.replication-replica-modifications-status-outside-enum-rejected, s3.s3-replication-rules-read-back-member-for-member-by-rule-id.

Cause 5 of 6: SSE-KMS objects are replicated without the KMS opt-in.
AWS: a rule without SourceSelectionCriteria/SseKmsEncryptedObjects Enabled does not replicate SSE-KMS objects at all — their x-amz-replication-status stays absent and no REPLICA appears in the destination until the rule opts in.
Emulator: the SSE-KMS objects reach the destination (four REPLICA objects) and are marked PENDING under a rule that never opted in.
Why: a client reasoning about which objects cross an account/region boundary gets the opposite answer; data leaves where AWS withholds it.
Fix: the replication engine's source-selection filter.
Traces: s3.replication-skips-sse-kms-objects-until-opted-in, s3.replication-withholds-sse-kms-objects-until-kms-selection-enabled.

Cause 6 of 6: replicas lose object-lock state, replica ACLs and user delete markers.
AWS: a replica of an object under a legal hold carries the hold (GetObjectLegalHold on the replica returns its status); a replica ACL set directly is not replicated back while source ACL updates are; a V1 prefix rule replicates objects and the user's delete markers.
Emulator: GetObjectLegalHold on the replica raises NoSuchObjectLockConfiguration 'The specified object does not have a ObjectLock configuration'; the delete marker never reaches the destination within the wait.
Fix: the replication engine's propagation of object-lock state, ACLs and delete markers.
Traces: s3.object-lock-replication-with-get-wildcard-role-carries-legal-hold-to-replica, s3.replica-of-a-legal-hold-object-keeps-the-hold-under-a-get-wildcard-role, s3.replica-acl-set-directly-is-not-replicated-back-while-source-acl-updates-replicate, s3.replication-v1-prefix-rule-replicates-objects-and-user-delete-markers.

## Evidence
Destination/Account empty: expected a refusal; got HTTP 200.
ReplicationTime Minutes=16 and Metrics disabled: got HTTP 200 for every variant.
AccessControlTranslation without Account: got ('InvalidRequest', 'AccessControlTranslation cannot be specified without Account.'), expected ('InvalidRequest', 'Account must be specified if the Owner in AccessControlTranslation has a value').
Role as a bare name: got InvalidArgument 'ReplicationConfiguration.Role must be the ARN of an IAM role (arn:<partition>:iam::<account>:role/<name>), got "<name>"', expected ('InvalidArgument', 'Invalid Role specified in replication configuration').
SourceSelectionCriteria with ReplicaModifications only: got InvalidRequest 'EncryptionConfiguration must be specified when SourceSelectionCriteria is specified.' where AWS stores the rule.
SSE-KMS objects under a rule with no SseKmsEncryptedObjects: destination held ['REPLICA','REPLICA','REPLICA','REPLICA']; expected none.
GetObjectLegalHold on a replica: NoSuchObjectLockConfiguration 'The specified object does not have a ObjectLock configuration'.

## Steps to Reproduce
1. PutBucketReplication with Destination/Account empty, then with a Filter repeating Prefix, then with both Prefix and Filter, then with a non-ASCII rule ID — all are accepted.
2. PutBucketReplication with ReplicationTime Enabled and Metrics Disabled, and with Minutes=16.
3. PutBucketReplication with AccessControlTranslation and no Account; with Role as a bare name; with SseKmsEncryptedObjects Enabled and no ReplicaKmsKeyID — read each message.
4. PutBucketReplication with SourceSelectionCriteria carrying only ReplicaModifications.
5. Put an SSE-KMS object under a rule without SseKmsEncryptedObjects and list the destination bucket.
6. Put an object under a legal hold, wait for the replica and call GetObjectLegalHold on it.
