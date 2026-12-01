Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected s3.lifecycle-size-filter-with-expired-delete-marker-rejected s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected|_error_of#8|AssertionError|raise AssertionError(f"the call was accepted where a refusal was expected: {out!r}")
Issue-Key: s3.lifecycle-size-filter-with-expired-delete-marker-rejected|_refusal#8|AssertionError|raise AssertionError(f"expected a refusal, the call succeeded: {result!r}")
Issue-Key: s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected|_rejection#21|AssertionError|raise AssertionError(f"the lifecycle put should be refused, it returned {reply!r}")

# s3: three lifecycle refusal sentences differ from the recorded wording

## Operation
PutBucketLifecycleConfiguration

## Description
Split out of
`issues/things-that-now-work/20261129T083755Z-s3-putbucketlifecycleconfiguration-accepts-invalid-rules-and-invents-its.md`,
whose other causes are closed. Each call below is now REFUSED, at the recorded status and in the
recorded error class, and a refused put leaves the bucket's configuration exactly as it was.
What is still open is the SENTENCE the refusal carries: the emulator states the rule in the
sentence family S3 uses for the sibling restrictions whose wording the corpus did reveal, and
the recorded wording of these three is not among them.

Cause 1 of 2: the two refusals of an action a filter's object-size predicate cannot scope.
AWS: a rule whose `Filter` names `ObjectSizeGreaterThan` or `ObjectSizeLessThan` and which
carries `AbortIncompleteMultipartUpload`, or `Expiration/ExpiredObjectDeleteMarker`, is refused
400 — the action acts on something an object's size does not describe.
Emulator: refuses it 400 `InvalidRequest` with
`<action> cannot be specified with ObjectSizeGreaterThan or ObjectSizeLessThan.`, which is the
sentence this crate answers the same check's TAG predicate with, extended to name the size
predicate; the recorded sentence is something else.
Why: a client matching on the message does not see the sentence AWS sends, though it does see
the refusal, its class and its status.
Fix: the `UnscopableAction` sentence in
`services/service-com-amazonaws-s3-amazons3/src/state/lifecycle.rs` (and, if the recorded
sentence turns out to name the tag predicate the same way, the `TAG_PREDICATE` wording beside
it).
Traces: s3.lifecycle-size-filter-with-abort-incomplete-upload-rejected,
s3.lifecycle-size-filter-with-expired-delete-marker-rejected.

Cause 2 of 2: the directory-bucket refusal of an `Expiration` measured from a `Date`.
AWS: "this parameter applies to general purpose buckets only. It is not supported for directory
bucket lifecycle configurations" (`LifecycleExpiration$Date`), so such a put on an S3 Express
One Zone bucket is refused — as a transition rule and a tag filter are, which AWS refuses
`NotImplemented` with `Transition rules are not supported in S3 Express lifecycle
configurations.` and `Tag filters are not supported in S3 Express lifecycle configurations.`
respectively (both recovered from the recording and shipped verbatim).
Emulator: refuses it `NotImplemented` with
`Date based expiration is not supported in S3 Express lifecycle configurations.` — the same
family, with a subject the recording does not confirm.
Fix: `DATE_BASED_EXPIRATION` in
`services/service-com-amazonaws-s3-amazons3/src/state/lifecycle_directory_bucket.rs`. The
`ExpiredObjectDeleteMarker` subject in the same table is unconfirmed for the same reason — the
unit's `Date` step is refused first — so both should be checked once one is known.
Traces: s3.directory-bucket-lifecycle-date-and-delete-marker-expiry-rejected.

## Evidence
Replay of the parent report's units: 22 of 25 pass; these three fail only on their
`(code, message)` comparison. Their fixtures' assertion text prints the ACTUAL tuple and not the
expected one, so the recorded sentence cannot be read out of a replay; eleven wordings were tried
for them (both argument orders, both punctuations, the single-quoted member form, a sentence
naming the tag and the size predicates together, the tag sentence alone, `MalformedXML` with its
published text, `InvalidArgument` with the same text, and five subjects for the `Date` sentence,
plus `MalformedXML` for it).

## Steps to Reproduce
1. `PutBucketLifecycleConfiguration` with a rule whose `Filter` names `ObjectSizeGreaterThan`
   and which carries `AbortIncompleteMultipartUpload`; read the code and message.
2. The same with `Expiration/ExpiredObjectDeleteMarker` instead of the abort action.
3. `PutBucketLifecycleConfiguration` on a `--x-s3` directory bucket with
   `Expiration/Date`; read the code and message, then the same with
   `Expiration/ExpiredObjectDeleteMarker`.
