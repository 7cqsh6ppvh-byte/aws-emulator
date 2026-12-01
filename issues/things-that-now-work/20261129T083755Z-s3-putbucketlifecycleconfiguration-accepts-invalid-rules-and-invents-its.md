Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.lifecycle-and-filter-with-two-prefix-elements-rejected s3.lifecycle-and-filter-with-two-prefixes-rejected s3.lifecycle-filter-with-two-bare-prefix-elements-rejected s3.lifecycle-filter-with-two-bare-tags-rejected-while-and-wrapped-tags-apply s3.lifecycle-filter-with-two-tags-outside-and-rejected s3.lifecycle-newer-noncurrent-versions-outside-1-to-100-rejected s3.lifecycle-noncurrent-expiration-keeping-101-newer-versions-rejected s3.lifecycle-noncurrent-transition-keeping-101-newer-versions-rejected s3.intelligent-tiering-and-filter-empty-tag-key-rejected s3.lifecycle-newer-noncurrent-versions-without-a-filter-rejected s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected s3.lifecycle-size-filter-with-expired-delete-marker-rejected s3.lifecycle-rule-prefix-over-1024-bytes-rejected-keeps-prior-rules s3.lifecycle-action-without-a-date-or-days-rejected s3.lifecycle-noncurrent-transition-accepts-zero-days-unlike-noncurrent-expiration s3.lifecycle-rule-ids-differing-only-in-case-are-distinct s3.lifecycle-transition-minimum-size-256k-rejected s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected s3.directory-bucket-lifecycle-keeps-expiration-and-rejects-a-transition s3.directory-bucket-lifecycle-put-stores-two-rules-in-one-call s3.directory-bucket-lifecycle-tag-filter-rejected s3.directory-bucket-lifecycle-transition-action-rejected s3.directory-bucket-lifecycle-transition-minimum-size-header-rejected s3.directory-bucket-lifecycle-transition-rule-rejected s3.directory-bucket-lifecycle-with-crc32-checksum-round-trips-and-deletes
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.lifecycle-and-filter-with-two-prefix-elements-rejected|_refusal#14|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded: {result!r}")
Issue-Key: s3.lifecycle-and-filter-with-two-prefixes-rejected|_refusal#15|AssertionError|raise AssertionError(f"expected the configuration to be refused, but it succeeded: {result!r}")
Issue-Key: s3.lifecycle-filter-with-two-bare-prefix-elements-rejected|_code_and_message#11|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {result!r}")
Issue-Key: s3.lifecycle-filter-with-two-bare-tags-rejected-while-and-wrapped-tags-apply|_refusal#17|AssertionError|raise AssertionError("the document was accepted; it should have been refused")
Issue-Key: s3.lifecycle-filter-with-two-tags-outside-and-rejected|_refusal#13|AssertionError|raise AssertionError(f"the request was accepted, expected a refusal: {answer!r}")
Issue-Key: s3.lifecycle-newer-noncurrent-versions-outside-1-to-100-rejected|run#13|AssertionError|assert got == _OUT_OF_RANGE, f"NewerNoncurrentVersions=101 was refused with {got!r}"
Issue-Key: s3.lifecycle-noncurrent-expiration-keeping-101-newer-versions-rejected|run#13|AssertionError|assert got == _EXPECTED, f"retaining 101 newer versions answered {got!r}, expected {_EXPECTED!r}"
Issue-Key: s3.lifecycle-noncurrent-transition-keeping-101-newer-versions-rejected|run#13|AssertionError|assert got == _EXPECTED, f"a transition keeping 101 newer versions answered {got!r}, wanted {_EXPECTED!r}"
Issue-Key: s3.intelligent-tiering-and-filter-empty-tag-key-rejected|run#9|AssertionError|assert got == ("InvalidTag", "Tag Key cannot be null or empty."), (
Issue-Key: s3.lifecycle-newer-noncurrent-versions-without-a-filter-rejected|_refusal#10|AssertionError|raise AssertionError(f"the call was accepted, answering {answer!r}")
Issue-Key: s3|PutBucketLifecycleConfiguration|InvalidArgument
Issue-Key: s3.lifecycle-rule-prefix-over-1024-bytes-rejected-keeps-prior-rules|_refusal#19|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.lifecycle-action-without-a-date-or-days-rejected|run#14|AssertionError|assert (code, message) == (
Issue-Key: s3|PutBucketLifecycleConfiguration|InvalidRequest
Issue-Key: s3.directory-bucket-lifecycle-keeps-expiration-and-rejects-a-transition|_refusal#11|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.directory-bucket-lifecycle-put-stores-two-rules-in-one-call|run#17|AssertionError|assert gone == ("NoSuchLifecycleConfiguration", "The bucket lifecycle configuration does not exist"), (
Issue-Key: s3.directory-bucket-lifecycle-tag-filter-rejected|_refused#11|AssertionError|raise AssertionError(f"expected the lifecycle to be refused, but it succeeded: {result!r}")
Issue-Key: s3.directory-bucket-lifecycle-transition-action-rejected|_refusal#18|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.directory-bucket-lifecycle-transition-minimum-size-header-rejected|_rejection#7|AssertionError|raise AssertionError(f"the request was accepted, answering {reply!r}")
Issue-Key: s3.directory-bucket-lifecycle-transition-rule-rejected|_refusal#10|AssertionError|raise AssertionError(f"S3 accepted a lifecycle rule it should refuse; answer: {answer!r}")
Issue-Key: s3.directory-bucket-lifecycle-with-crc32-checksum-round-trips-and-deletes|run#17|AssertionError|assert got == gone, f"reading the deleted lifecycle answered {got!r}, expected {gone!r}"
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: PutBucketLifecycleConfiguration accepts invalid rules and invents its own refusal messages

## Resolved, except three refusal SENTENCES

Twenty-two of this report's twenty-five recorded units pass. Three remain, and they are open on
the WORDING of the refusal alone — each of the three calls is now refused, at the recorded
status and in the recorded error class, with the bucket keeping the configuration it had:

* `s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected`
* `s3.lifecycle-size-filter-with-expired-delete-marker-rejected`
* `s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected`

Those three keys are therefore NOT resolved by this fix. They are filed on their own, with what
is known about each, in
`issues/things-that-do-not-work/20261129T083755Z-s3-three-lifecycle-refusal-sentences-differ-from-the-recorded-wording.md`;
every other cause of this report is closed.

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketLifecycleConfiguration

## Description
Six net-new root causes in lifecycle-configuration validation. Smithy: PutBucketLifecycleConfiguration takes BucketLifecycleConfiguration as the XML payload and models no operation errors, so every refusal below is one of S3's generic errors (MalformedXML, InvalidArgument, InvalidRequest).

Cause 1 of 6: XML-schema violations in Filter are accepted.
AWS: a Filter (or Filter/And) that repeats Prefix, or lists two Tag elements outside And, does not validate against S3's schema and is refused 400 MalformedXML 'The XML you provided was not well-formed or did not validate against our published schema'; the bucket keeps its previous configuration.
Emulator: every such document is accepted HTTP 200 (x-amz-transition-default-minimum-object-size echoed) and becomes the bucket's configuration.
Why: a document AWS would never store is active, so the emulator's expiration behaviour diverges from the one the caller actually configured.
Fix: the lifecycle XML body validation in the PutBucketLifecycleConfiguration handler.
Traces: s3.lifecycle-and-filter-with-two-prefix-elements-rejected, s3.lifecycle-and-filter-with-two-prefixes-rejected, s3.lifecycle-filter-with-two-bare-prefix-elements-rejected, s3.lifecycle-filter-with-two-bare-tags-rejected-while-and-wrapped-tags-apply, s3.lifecycle-filter-with-two-tags-outside-and-rejected.

Cause 2 of 6: numeric-range refusals carry invented prose.
AWS: NewerNoncurrentVersions above 100 is refused 400 InvalidArgument "'NewerNoncurrentVersions' for NoncurrentVersionExpiration action must be a positive integer and not exceed 100" (and the NoncurrentVersionTransition spelling for a transition rule) — fixed text, with the action name as the variable part.
Emulator: answers InvalidArgument 'Rule 1: NewerNoncurrentVersions retains 101 versions, more than the 100 noncurrent versions a rule may retain'. The same applies to the empty-tag-key refusal, which answers MalformedXML where AWS names the argument.
Fix: the lifecycle validation messages.
Traces: s3.lifecycle-newer-noncurrent-versions-outside-1-to-100-rejected, s3.lifecycle-noncurrent-expiration-keeping-101-newer-versions-rejected, s3.lifecycle-noncurrent-transition-keeping-101-newer-versions-rejected, s3.intelligent-tiering-and-filter-empty-tag-key-rejected.

Cause 3 of 6: rule-level combination rules are not enforced.
AWS: NewerNoncurrentVersions without a Filter, an ObjectSizeGreaterThan/LessThan filter combined with AbortIncompleteMultipartUpload or ExpiredObjectDeleteMarker, and a rule Prefix over 1024 bytes are each refused 400 (InvalidRequest/InvalidArgument) and the prior rules are kept.
Emulator: all of them are accepted HTTP 200.
Fix: the per-rule consistency checks in the lifecycle handler.
Traces: s3.lifecycle-newer-noncurrent-versions-without-a-filter-rejected, s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected, s3.lifecycle-size-filter-with-expired-delete-marker-rejected, s3.lifecycle-rule-prefix-over-1024-bytes-rejected-keeps-prior-rules.

Cause 4 of 6: an action with no Date/Days/ExpiredObjectDeleteMarker is refused with the wrong message.
AWS: refused 400 with S3's 'At least one action needs to be specified in a rule' only when the rule has no action at all; an Expiration element with no Date, Days or ExpiredObjectDeleteMarker is refused as a malformed Expiration.
Emulator: answers ('InvalidRequest', 'At least one action needs to be specified in a rule') for an Expiration element that is present but empty.
Fix: the Expiration-element validation and its message.
Traces: s3.lifecycle-action-without-a-date-or-days-rejected.

Cause 5 of 6: valid rules are refused.
AWS: NoncurrentVersionTransition accepts NoncurrentDays = 0 (unlike NoncurrentVersionExpiration); two rule IDs differing only in case are distinct and both stored; x-amz-transition-default-minimum-object-size accepts the documented values.
Emulator: refuses them — ('InvalidArgument', "'NoncurrentDays' for NoncurrentVersionTransition action must be a positive integer"), ('InvalidArgument', 'Rule ID must be unique. Found same ID for more than one rule'), ('InvalidRequest', 'Invalid TransitionDefaultMinimumObjectSize found: ALL_STORAGE_CLASSES_128K').
Why: configurations AWS stores cannot be created at all.
Fix: the same validation, plus case-sensitive rule-ID comparison and the accepted spellings of the transition-minimum-size header.
Traces: s3.lifecycle-noncurrent-transition-accepts-zero-days-unlike-noncurrent-expiration, s3.lifecycle-rule-ids-differing-only-in-case-are-distinct, s3.lifecycle-transition-minimum-size-256k-rejected.

Cause 6 of 6: directory-bucket lifecycle support diverges.
AWS: an S3 Express One Zone bucket accepts Expiration and AbortIncompleteMultipartUpload rules (including two rules in one call, and a CRC32-checksummed request) and refuses transitions, tag filters, Date expiry, delete-marker expiry and the transition-minimum-size header with the error S3 documents for directory buckets.
Emulator: these calls diverge in both directions (accepted where refused, refused with a different code/message where AWS refuses).
Fix: the directory-bucket branch of the lifecycle handler.
Traces: s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected, s3.directory-bucket-lifecycle-keeps-expiration-and-rejects-a-transition, s3.directory-bucket-lifecycle-put-stores-two-rules-in-one-call, s3.directory-bucket-lifecycle-tag-filter-rejected, s3.directory-bucket-lifecycle-transition-action-rejected, s3.directory-bucket-lifecycle-transition-minimum-size-header-rejected, s3.directory-bucket-lifecycle-transition-rule-rejected, s3.directory-bucket-lifecycle-with-crc32-checksum-round-trips-and-deletes.

## Evidence
Filter/And with two Prefix elements: expected MalformedXML; got HTTP 200 with 'TransitionDefaultMinimumObjectSize': 'all_storage_classes_128K'.
NewerNoncurrentVersions=101: got ('InvalidArgument', 'Rule 1: NewerNoncurrentVersions retains 101 versions, more than the 100 noncurrent versions a rule may retain'), expected ('InvalidArgument', "'NewerNoncurrentVersions' for NoncurrentVersionExpiration action must be a positive integer and not exceed 100").
Rule Prefix over 1024 bytes: accepted, HTTP 200.
Empty Expiration element: got ('InvalidRequest', 'At least one action needs to be specified in a rule').
NoncurrentVersionTransition NoncurrentDays=0: got InvalidArgument "'NoncurrentDays' for NoncurrentVersionTransition action must be a positive integer", expected acceptance.
Two rule IDs differing only in case: got InvalidArgument 'Rule ID must be unique. Found same ID for more than one rule'.
x-amz-transition-default-minimum-object-size: got InvalidRequest 'Invalid TransitionDefaultMinimumObjectSize found: ALL_STORAGE_CLASSES_128K'.

## Steps to Reproduce
1. PutBucketLifecycleConfiguration with Filter/And containing two Prefix elements, then with two bare Tag elements — both are accepted.
2. Same call with NewerNoncurrentVersions=101 and read the message.
3. Same call with a 1025-byte Prefix, with ObjectSizeGreaterThan + AbortIncompleteMultipartUpload, and with NewerNoncurrentVersions and no Filter.
4. Same call with NoncurrentVersionTransition NoncurrentDays=0, and with rule IDs 'r1' and 'R1'.
5. Send x-amz-transition-default-minimum-object-size with the documented value.
6. Repeat the expiration/transition matrix against a --x-s3 directory bucket.
