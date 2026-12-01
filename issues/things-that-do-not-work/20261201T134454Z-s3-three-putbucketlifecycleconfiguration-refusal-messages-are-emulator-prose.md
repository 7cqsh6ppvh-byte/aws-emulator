Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected s3.lifecycle-size-filter-with-expired-delete-marker-rejected s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected|run#9|AssertionError|assert got == (
Issue-Key: s3.lifecycle-size-filter-with-expired-delete-marker-rejected|run#9|AssertionError|assert (code, message) == (
Issue-Key: s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected|run#22|AssertionError|assert (code, message) == (
Issue-Commit: 2a3d9e8ae47e3485f5922bd068c749a47c465559

# s3: three PutBucketLifecycleConfiguration refusal messages are emulator prose, not AWS's wording (now recoverable from the checks)

> _Note: this issue was identified against the code base at commit `2a3d9e8ae47e3485f5922bd068c749a47c465559`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketLifecycleConfiguration

## Description
Three net-new causes, all in PutBucketLifecycleConfiguration's rule validation. In each one the emulator now refuses the call at the right HTTP status and in the right error class, and a refused put correctly leaves the bucket's stored configuration untouched — only the error MESSAGE diverges.

Related open issue: 20261129T083755Z-s3-three-lifecycle-refusal-sentences-differ-from-the-recorded-wording.md describes the same three checks but states the expected sentences "cannot be read out of a replay" and that eleven candidate wordings were guessed. That issue does NOT cover these failures: the suite no longer binds these checks to it (their replay keys moved from the "call was accepted where a refusal was expected" assertion to the (code, message) comparison), and the replay output now carries the checks' own source, which states each expected sentence verbatim. The three required messages are therefore no longer unknown and are given below. File/fix against these.

Cause 1 of 3: an object-size filter paired with AbortIncompleteMultipartUpload.
AWS: a lifecycle rule whose Filter names ObjectSizeGreaterThan or ObjectSizeLessThan and which carries AbortIncompleteMultipartUpload is refused HTTP 400 InvalidRequest with the message `AbortIncompleteMultipartUpload cannot be specified with Object Size.` That sentence is entirely fixed text — it has no variable part taken from the request or from state. (Smithy: PutBucketLifecycleConfiguration, LifecycleRule$Filter / LifecycleRuleFilter$ObjectSizeGreaterThan|ObjectSizeLessThan and LifecycleRule$AbortIncompleteMultipartUpload; the sentence itself is recorded behavior only, asserted verbatim by the check.)
Emulator: refuses it 400 InvalidRequest with `AbortIncompleteMultipartUpload cannot be specified with ObjectSizeGreaterThan or ObjectSizeLessThan.` — the same error class and status, but the emulator names the two size predicates where AWS says `Object Size`.
Why: a client that branches on the refusal text (log scrapers, SDK retry/classification wrappers, IaC tools that surface the message to users, and tests asserting the AWS sentence) sees a message AWS never sends, so its match fails even though the rejection itself was correct.
Fix: the unscopable-action sentence in the PutBucketLifecycleConfiguration rule validation (the S3 lifecycle state/validation module that builds this InvalidRequest).
Traces: s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected.

Cause 2 of 3: an object-size filter paired with Expiration/ExpiredObjectDeleteMarker.
AWS: a rule whose Filter names ObjectSizeGreaterThan or ObjectSizeLessThan and whose Expiration sets ExpiredObjectDeleteMarker is refused HTTP 400 InvalidRequest with `ExpiredObjectDeleteMarker cannot be specified with Object Size.` All fixed text, no request- or state-derived parts. (Smithy: LifecycleExpiration$ExpiredObjectDeleteMarker — "Indicates whether Amazon S3 will remove a delete marker with no noncurrent versions ... This cannot be specified with Days or Date in a Lifecycle Expiration Policy"; the size-filter incompatibility sentence is recorded behavior only, asserted verbatim by the check.)
Emulator: refuses it 400 InvalidRequest with `ExpiredObjectDeleteMarker cannot be specified with ObjectSizeGreaterThan or ObjectSizeLessThan.` — right class and status, wrong subject phrase, same defect as Cause 1 applied to a second action. It is listed separately because it is a second sentence constant, and a fix to one does not close the other unless the table entry is shared.
Why: same as Cause 1 — the message a message-matching client relies on is not AWS's.
Fix: the sibling unscopable-action sentence in the same PutBucketLifecycleConfiguration rule validation.
Traces: s3.lifecycle-size-filter-with-expired-delete-marker-rejected.

Cause 3 of 3: a directory bucket's lifecycle Expiration measured from a Date.
AWS: LifecycleExpiration$Date is documented "This parameter applies to general purpose buckets only. It is not supported for directory bucket lifecycle configurations" (Smithy: com.amazonaws.s3#LifecycleExpiration member Date), so a PutBucketLifecycleConfiguration on an S3 Express One Zone (`--<zone-id>--x-s3`) directory bucket carrying Expiration/Date is refused NotImplemented with `Expiration based on Date is not supported in S3 Express lifecycle configurations.` — fixed text throughout, the same sentence family as the already-correct `Transition rules are not supported in S3 Express lifecycle configurations.` and `Tag filters are not supported in S3 Express lifecycle configurations.`
Emulator: refuses it NotImplemented with `Date based expiration is not supported in S3 Express lifecycle configurations.` — right class, right family, wrong subject (`Date based expiration` instead of `Expiration based on Date`).
Also in this cause, and reachable only once the Date sentence is corrected: the same check's next step asserts that Expiration/ExpiredObjectDeleteMarker on a directory bucket is refused NotImplemented with `Noncurrent version and delete marker expiration rules are not supported in S3 Express lifecycle configurations.` (Smithy: LifecycleExpiration$ExpiredObjectDeleteMarker carries the same directory-bucket note). The step never ran because the Date assertion fired first, so that subject must be corrected in the same table or the check will fail again on the next line.
Why: a client reading the NotImplemented message to tell WHICH unsupported S3 Express feature it tripped over gets a sentence AWS does not send, and cannot distinguish the Date restriction from the delete-marker one.
Fix: the directory-bucket (S3 Express) lifecycle unsupported-feature sentence table used by PutBucketLifecycleConfiguration — the DATE_BASED_EXPIRATION entry and the delete-marker/noncurrent-version entry beside it.
Traces: s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected.

## Evidence
Behavioral suite replay, service heading `### s3` (2814/3407 overall). These three were the only failing checks in the whole run not already marked OWNED or ALREADY FILED.

Cause 1 — s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected [mismatch]:
  AssertionError: size filter on an abort-incomplete-upload rule answered ('InvalidRequest', 'AbortIncompleteMultipartUpload cannot be specified with ObjectSizeGreaterThan or ObjectSizeLessThan.')
  Expected (asserted by the check): ('InvalidRequest', 'AbortIncompleteMultipartUpload cannot be specified with Object Size.')

Cause 2 — s3.lifecycle-size-filter-with-expired-delete-marker-rejected [mismatch]:
  AssertionError: size filter with ExpiredObjectDeleteMarker answered ('InvalidRequest', 'ExpiredObjectDeleteMarker cannot be specified with ObjectSizeGreaterThan or ObjectSizeLessThan.')
  Expected (asserted by the check): ('InvalidRequest', 'ExpiredObjectDeleteMarker cannot be specified with Object Size.')

Cause 3 — s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected [mismatch]:
  AssertionError: an Expiration by Date on a directory bucket gave ('NotImplemented', 'Date based expiration is not supported in S3 Express lifecycle configurations.')
  Expected (asserted by the check): ('NotImplemented', 'Expiration based on Date is not supported in S3 Express lifecycle configurations.')
  Unreached follow-on assertion in the same check: ('NotImplemented', 'Noncurrent version and delete marker expiration rules are not supported in S3 Express lifecycle configurations.') for Expiration/ExpiredObjectDeleteMarker on the same directory bucket.

In all three the status and error code already match AWS, and each check's convergence re-read confirms the refused put left the previously stored rules unchanged — the divergence is confined to the message text.

Smithy support: com.amazonaws.s3#LifecycleExpiration$Date — "This parameter applies to general purpose buckets only. It is not supported for directory bucket lifecycle configurations." com.amazonaws.s3#LifecycleExpiration$ExpiredObjectDeleteMarker — same directory-bucket note, plus "This cannot be specified with Days or Date in a Lifecycle Expiration Policy."

## Steps to Reproduce
Cause 1:
1. CreateBucket a general purpose bucket in the test Region.
2. PutBucketLifecycleConfiguration with one rule: ID=expire-small, Status=Enabled, Filter={ObjectSizeLessThan: 1048576}, Expiration={Days: 45}. It is accepted.
3. PutBucketLifecycleConfiguration with that rule plus ID=abort-small, Status=Enabled, Filter={ObjectSizeLessThan: 1048576}, AbortIncompleteMultipartUpload={DaysAfterInitiation: 3}.
4. Read the error code and message. Expect 400 InvalidRequest / "AbortIncompleteMultipartUpload cannot be specified with Object Size."; the emulator answers "... cannot be specified with ObjectSizeGreaterThan or ObjectSizeLessThan."

Cause 2:
1. CreateBucket a general purpose bucket.
2. PutBucketLifecycleConfiguration with ID=expire-large, Status=Enabled, Filter={ObjectSizeGreaterThan: 2048}, Expiration={Days: 30}. It is accepted.
3. PutBucketLifecycleConfiguration with that rule plus ID=markers-large, Status=Enabled, Filter={ObjectSizeGreaterThan: 2048}, Expiration={ExpiredObjectDeleteMarker: true}.
4. Read the error code and message. Expect 400 InvalidRequest / "ExpiredObjectDeleteMarker cannot be specified with Object Size."

Cause 3:
1. CreateBucket a directory bucket named <stem>--<zone-id>--x-s3 with CreateBucketConfiguration={Location:{Type:AvailabilityZone,Name:<zone-id>}, Bucket:{DataRedundancy:SingleAvailabilityZone, Type:Directory}}.
2. PutBucketLifecycleConfiguration with ID=by-days, Status=Enabled, Filter={Prefix:"tmp/"}, Expiration={Days:7}. It is accepted and reads back.
3. PutBucketLifecycleConfiguration with ID=by-date, Status=Enabled, Filter={Prefix:"tmp/"}, Expiration={Date:<any midnight-UTC date>}.
4. Read the error code and message. Expect NotImplemented / "Expiration based on Date is not supported in S3 Express lifecycle configurations."; the emulator answers "Date based expiration is not supported in S3 Express lifecycle configurations."
5. Repeat step 3 with Expiration={ExpiredObjectDeleteMarker:true}. Expect NotImplemented / "Noncurrent version and delete marker expiration rules are not supported in S3 Express lifecycle configurations."
6. In every case re-read GetBucketLifecycleConfiguration and confirm the previously stored rule survived (it already does).
