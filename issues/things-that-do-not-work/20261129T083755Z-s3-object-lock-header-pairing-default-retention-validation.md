Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.put-object-lock-mode-without-retain-until-date-rejected s3.put-object-retain-until-date-without-lock-mode-rejected s3.put-object-with-only-one-lock-retention-header-rejected s3.object-lock-default-retention-of-zero-days-rejected s3.bucket-default-event-hold-places-new-objects-under-hold s3.s3-object-lock-default-retention-with-days-and-years-rejected-and-the-event-hold-default-kept s3.object-lock-replication-with-get-wildcard-role-carries-legal-hold-to-replica s3.replica-of-a-legal-hold-object-keeps-the-hold-under-a-get-wildcard-role
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.put-object-lock-mode-without-retain-until-date-rejected|run#10|AssertionError|assert got == _EXPECTED, f"a mode with no retain-until date gave {got!r}, expected {_EXPECTED!r}"
Issue-Key: s3.put-object-retain-until-date-without-lock-mode-rejected|run#11|AssertionError|assert got == _EXPECTED, f"a retain-until date with no mode gave {got!r}, expected {_EXPECTED!r}"
Issue-Key: s3.put-object-with-only-one-lock-retention-header-rejected|run#12|AssertionError|assert mode_only == ("InvalidArgument", _BOTH_REQUIRED), (
Issue-Key: s3.object-lock-default-retention-of-zero-days-rejected|run#9|AssertionError|assert got == _EXPECTED, f"a zero-day default retention gave {got!r}, expected {_EXPECTED!r}"
Issue-Key: s3|PutObjectLockConfiguration|NotImplemented
Issue-Related: 20261129T083755Z-s3-putbucketreplication-validation-is-largely-absent-one-bogus.md
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: Object Lock header pairing, default retention validation and DefaultEventHold diverge (one path is an unimplemented scaffold)

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObjectLockConfiguration

## Description
Four net-new root causes in the Object Lock surface.

Cause 1 of 4: the retention header pair is refused with a generic message.
AWS: a PutObject that sends x-amz-object-lock-mode without x-amz-object-lock-retain-until-date (or the reverse, or only one of the retention headers) is refused HTTP 400 InvalidArgument 'x-amz-object-lock-retain-until-date and x-amz-object-lock-mode must both be supplied' (fixed text) and nothing is stored.
Emulator: answers InvalidRequest "A parameter or header in your request isn't valid. For details, see the description of this API operation."
Why: a client cannot tell which header it omitted, and the code is InvalidRequest where AWS says InvalidArgument.
Fix: the object-lock header validation in the PutObject handler.
Traces: s3.put-object-lock-mode-without-retain-until-date-rejected, s3.put-object-retain-until-date-without-lock-mode-rejected, s3.put-object-with-only-one-lock-retention-header-rejected.

Cause 2 of 4: a zero-day default retention is answered MalformedXML.
AWS: DefaultRetention/Days = 0 is refused HTTP 400 InvalidArgument 'Default retention period must be a positive integer value.' (fixed text).
Emulator: answers ('MalformedXML', 'The XML you provided was not well-formed or did not validate against our published schema').
Fix: the DefaultRetention validation in PutObjectLockConfiguration.
Traces: s3.object-lock-default-retention-of-zero-days-rejected.

Cause 3 of 4: DefaultEventHold is an unimplemented scaffold, which also blocks the Days+Years refusal.
AWS: PutObjectLockConfiguration with Rule/DefaultRetention/DefaultEventHold is a modelled member: it is stored and new objects land under the hold; a DefaultRetention that sets both Days and Years is refused 400 InvalidArgument while the event-hold default is kept.
Emulator: answers 501 NotImplemented 'operation PutObjectLockConfiguration with Rule.DefaultRetention.DefaultEventHold is scaffolded but not implemented in this emulator', so neither the hold nor the Days+Years refusal can be observed.
Fix: the DefaultEventHold branch of the PutObjectLockConfiguration handler and its state.
Traces: s3.bucket-default-event-hold-places-new-objects-under-hold, s3.s3-object-lock-default-retention-with-days-and-years-rejected-and-the-event-hold-default-kept.

Cause 4 of 4: legal-hold state is not readable where AWS reports it.
AWS: GetObjectLegalHold on an object that carries a hold returns its Status; only an object with no object-lock state answers NoSuchObjectLockConfiguration.
Emulator: answers NoSuchObjectLockConfiguration 'The specified object does not have a ObjectLock configuration' for objects that were put under a hold (observed on replicas).
Fix: the legal-hold state stored by the object write/replication path and read by GetObjectLegalHold.
Traces: s3.object-lock-replication-with-get-wildcard-role-carries-legal-hold-to-replica, s3.replica-of-a-legal-hold-object-keeps-the-hold-under-a-get-wildcard-role.

## Evidence
PutObject with x-amz-object-lock-mode and no retain-until date: got ('InvalidRequest', "A parameter or header in your request isn't valid. For details, see the description of this API operation."), expected ('InvalidArgument', 'x-amz-object-lock-retain-until-date and x-amz-object-lock-mode must both be supplied').
DefaultRetention Days=0: got ('MalformedXML', 'The XML you provided was not well-formed or did not validate against our published schema'), expected ('InvalidArgument', 'Default retention period must be a positive integer value.').
PutObjectLockConfiguration with DefaultEventHold: ClientError (NotImplemented) 'operation PutObjectLockConfiguration with Rule.DefaultRetention.DefaultEventHold is scaffolded but not implemented in this emulator'.
GetObjectLegalHold on a held object: NoSuchObjectLockConfiguration 'The specified object does not have a ObjectLock configuration'.

## Steps to Reproduce
1. PutObject with x-amz-object-lock-mode: GOVERNANCE and no x-amz-object-lock-retain-until-date; then the reverse.
2. PutObjectLockConfiguration with Rule/DefaultRetention/Days = 0.
3. PutObjectLockConfiguration with Rule/DefaultRetention/DefaultEventHold, and with both Days and Years set.
4. Put an object under a legal hold and call GetObjectLegalHold on it (and on its replica).
