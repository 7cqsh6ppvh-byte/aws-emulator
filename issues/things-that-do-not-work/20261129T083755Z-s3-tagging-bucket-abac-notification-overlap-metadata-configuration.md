Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.bucket-tagging-reserved-aws-prefix-rejected-and-tag-set-kept s3.create-bucket-with-reserved-aws-prefixed-tag-rejected-and-not-created s3.create-bucket-tag-with-an-empty-key-rejected-and-bucket-not-created s3.object-tag-limits-count-utf16-units-of-supplementary-letters-rejected s3.put-bucket-tagging-rejected-under-abac-while-get-bucket-tagging-still-lists-tags s3.put-bucket-tagging-rejected-while-bucket-abac-is-enabled s3.bucket-abac-lowercase-status-rejected s3.versionless-delete-object-tagging-behind-a-delete-marker-rejected s3.notification-same-event-to-queue-and-topic-rejected s3.notification-same-prefix-for-nested-event-types-rejected s3.notification-same-prefix-split-by-event-type-routes-each-event-to-its-own-configuration s3.metadata-journal-expiration-disabled-with-days-rejected s3.metadata-journal-expiration-enabled-without-days-rejected s3.metadata-inventory-table-state-outside-enabled-disabled-rejected s3.metadata-table-v1-calls-on-a-v2-configuration-rejected s3.metadata-configuration-unlisted-checksum-algorithm-hint-ignored s3.restore-tier-upgrade-that-changes-days-rejected s3.restore-top-level-tier-rejected-for-an-archive-restore-even-when-listed s3.block-public-policy-verdict-on-userid-ifexists-and-forallvalues-conditions s3.bucket-policy-size-limit-ignores-whitespace-and-rejects-an-oversized-document
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.bucket-tagging-reserved-aws-prefix-rejected-and-tag-set-kept|_refusal#11|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.create-bucket-with-reserved-aws-prefixed-tag-rejected-and-not-created|run#13|AssertionError|assert got == ("InvalidTag", _RESERVED_MESSAGE), (
Issue-Key: s3.create-bucket-tag-with-an-empty-key-rejected-and-bucket-not-created|run#8|AssertionError|assert got == ("InvalidTag", "The TagKey you have provided is invalid"), (
Issue-Key: s3.object-tag-limits-count-utf16-units-of-supplementary-letters-rejected|_refusal#21|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.put-bucket-tagging-rejected-under-abac-while-get-bucket-tagging-still-lists-tags|_refusal#16|AssertionError|raise AssertionError(f"the call was expected to be refused but succeeded: {result!r}")
Issue-Key: s3.put-bucket-tagging-rejected-while-bucket-abac-is-enabled|_refusal#15|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.bucket-abac-lowercase-status-rejected|_fault#21|AssertionError|raise AssertionError(f"the request was expected to be refused but returned {outcome!r}")
Issue-Key: s3.versionless-delete-object-tagging-behind-a-delete-marker-rejected|run#13|AssertionError|assert (code, message) == ("MethodNotAllowed",
Issue-Key: s3.notification-same-event-to-queue-and-topic-rejected|run#15|AssertionError|assert got == ("InvalidArgument", "Configurations overlap. Configurations on the same bucket "
Issue-Key: s3.notification-same-prefix-for-nested-event-types-rejected|run#16|AssertionError|assert got == _OVERLAP, f"nested event types under one prefix were answered {got!r}, expected {_OVERLAP!r}"
Issue-Key: s3.notification-same-prefix-split-by-event-type-routes-each-event-to-its-own-configuration|run#27|AssertionError|assert refused == ("InvalidArgument", _OVERLAP_MESSAGE), (
Issue-Key: s3.metadata-journal-expiration-disabled-with-days-rejected|_refusal#13|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Key: s3.metadata-journal-expiration-enabled-without-days-rejected|_rejection#9|AssertionError|raise AssertionError(f"the call was accepted, expected a refusal: {result!r}")
Issue-Key: s3.metadata-inventory-table-state-outside-enabled-disabled-rejected|run#13|AssertionError|assert got == ("InvalidRequest", "Request invalid"), (
Issue-Key: s3.metadata-table-v1-calls-on-a-v2-configuration-rejected|run#18|AssertionError|assert (status, code) == (405, "V1APIsNotAllowed"), (
Issue-Key: s3.metadata-configuration-unlisted-checksum-algorithm-hint-ignored|run#14|AssertionError|assert code == "BadDigest", f"a mismatched CRC32 beside the unlisted hint answered {code!r} ({msg!r})"
Issue-Key: s3.restore-tier-upgrade-that-changes-days-rejected|_refusal#16|AssertionError|raise AssertionError(f"the request was expected to be refused but was accepted: {out!r}")
Issue-Key: s3.restore-top-level-tier-rejected-for-an-archive-restore-even-when-listed|_refusal#12|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded: {result!r}")
Issue-Key: s3.block-public-policy-verdict-on-userid-ifexists-and-forallvalues-conditions|run#25|AssertionError|assert observed[variant] == want, (
Issue-Key: s3|PutBucketPolicy|MalformedPolicy
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: tagging, bucket-ABAC, notification-overlap, metadata-configuration and restore validation diverge

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketTagging

## Description
Seven net-new root causes across the remaining S3 configuration surfaces.

Cause 1 of 7: reserved and empty tag keys are accepted, or refused with the wrong message.
AWS: a user tag key beginning 'aws:' is refused 400 InvalidTag 'User-defined tag keys can\'t start with "aws:". This prefix is reserved for system tags. Remove "aws:" from your tag keys and try again.' (fixed text) and the prior tag set is kept; an empty tag key on CreateBucket is refused 400 InvalidTag and the bucket is not created; tag length limits count UTF-16 units, so a supplementary-plane letter counts as two.
Emulator: PutBucketTagging with an aws:-prefixed key succeeds (HTTP 204); CreateBucket with such a key is refused InvalidTag but with 'System tags cannot be added/updated by requester'; the empty key and the UTF-16 length rule are accepted.
Fix: the shared tag-set validation used by PutBucketTagging/CreateBucket/PutObjectTagging and its messages.
Traces: s3.bucket-tagging-reserved-aws-prefix-rejected-and-tag-set-kept, s3.create-bucket-with-reserved-aws-prefixed-tag-rejected-and-not-created, s3.create-bucket-tag-with-an-empty-key-rejected-and-bucket-not-created, s3.object-tag-limits-count-utf16-units-of-supplementary-letters-rejected.

Cause 2 of 7: bucket ABAC does not gate tagging and its status value is unvalidated.
AWS: while bucket ABAC is enabled, PutBucketTagging is refused (GetBucketTagging keeps listing the existing tags); an ABAC Status outside its enum spelling is refused 400.
Emulator: the tagging writes succeed (HTTP 204) and the lowercase status is accepted (HTTP 204).
Fix: the bucket-ABAC state check in PutBucketTagging and the ABAC configuration validation.
Traces: s3.put-bucket-tagging-rejected-under-abac-while-get-bucket-tagging-still-lists-tags, s3.put-bucket-tagging-rejected-while-bucket-abac-is-enabled, s3.bucket-abac-lowercase-status-rejected.

Cause 3 of 7: a versionless DeleteObjectTagging behind a delete marker answers NoSuchKey.
AWS: the request resolves to the delete marker and is refused 405 MethodNotAllowed 'The specified method is not allowed against this resource.'
Emulator: answers NoSuchKey 'The specified key does not exist.'
Fix: the delete-marker branch of DeleteObjectTagging.
Traces: s3.versionless-delete-object-tagging-behind-a-delete-marker-rejected.

Cause 4 of 7: notification-overlap refusals use the wrong sentence.
AWS: an ambiguous notification configuration is refused 400 InvalidArgument 'Configuration is ambiguously defined. Cannot have overlapping suffixes in two rules if the prefixes are overlapping for the same event type.' (fixed text), and a configuration that is NOT ambiguous (the same prefix split by event type, a queue and a topic on one event) is stored and routes each event to its own configuration.
Emulator: answers InvalidArgument 'Configurations overlap. Configurations on the same bucket cannot share a common event type.' and refuses configurations AWS accepts — including a queue and a topic on the same event type.
Why: a fan-out configuration that AWS supports cannot be created at all.
Fix: the overlap test and message in the PutBucketNotificationConfiguration handler.
Traces: s3.notification-same-event-to-queue-and-topic-rejected, s3.notification-same-prefix-for-nested-event-types-rejected, s3.notification-same-prefix-split-by-event-type-routes-each-event-to-its-own-configuration.

Cause 5 of 7: bucket metadata-configuration validation and the V1 surface.
AWS: a journal expiration with Disabled plus Days, or Enabled without Days, is refused 400; an unknown inventory-table ConfigurationState is refused 400 InvalidRequest; a V1 GetBucketMetadataTableConfiguration against a V2 configuration is refused HTTP 405 V1APIsNotAllowed; an unsupported checksum-algorithm hint is honoured per S3's documented list.
Emulator: the journal-expiration combinations are accepted (HTTP 200); the unknown state answers MalformedXML; the V1 call answers 501 NotImplemented; the checksum hint answers InvalidRequest 'Checksum algorithm provided is unsupported. Please try again with any of the valid types: [CRC32, CRC32C, CRC64NVME, MD5, SHA1, SHA256, SHA512, XXHASH128, XXHASH3, XXHASH64]'.
Fix: the bucket metadata-configuration handlers' validation and the V1 route's error.
Traces: s3.metadata-journal-expiration-disabled-with-days-rejected, s3.metadata-journal-expiration-enabled-without-days-rejected, s3.metadata-inventory-table-state-outside-enabled-disabled-rejected, s3.metadata-table-v1-calls-on-a-v2-configuration-rejected, s3.metadata-configuration-unlisted-checksum-algorithm-hint-ignored.

Cause 6 of 7: restore-request conflicts are accepted.
AWS: a tier upgrade that also changes Days is refused 409 RestoreAlreadyInProgress/400 InvalidObjectState; a top-level Tier on an archive restore is refused 400 InvalidRequest even when the tier is a listed value; no restore is started.
Emulator: both answer HTTP 202 and start a restore.
Fix: the RestoreObject handler's restore-request reconciliation.
Traces: s3.restore-tier-upgrade-that-changes-days-rejected, s3.restore-top-level-tier-rejected-for-an-archive-restore-even-when-listed.

Cause 7 of 7: bucket-policy publicness verdict and policy-size message.
AWS: with BlockPublicPolicy on, a policy whose principal is open and whose conditions are aws:userid/aws:SourceAccount-ifExists/ForAllValues:aws:SourceVpc is still public, so PutBucketPolicy is refused 403 AccessDenied 'User: <arn> is not authorized to perform: s3:PutBucketPolicy on resource: "<bucket-arn>" because public policies are prevented by the BlockPublicPolicy setting in S3 Block Public Access.'; an oversized policy is refused 400 MalformedPolicy with S3's size message naming the 20 KB limit.
Emulator: those conditional variants are stored with IsPublic False (only the no-condition variant is refused), and the size refusal reads 'Normalized policy document exceeds the maximum allowed size of 20480 bytes'.
Why: a policy AWS treats as public is accepted, so Block Public Access is weaker here than in AWS.
Fix: the publicness evaluation in the bucket-policy handler and the MalformedPolicy message.
Traces: s3.block-public-policy-verdict-on-userid-ifexists-and-forallvalues-conditions, s3.bucket-policy-size-limit-ignores-whitespace-and-rejects-an-oversized-document.

## Evidence
PutBucketTagging with an aws:-prefixed key: accepted, HTTP 204.
CreateBucket with an aws:-prefixed tag: got ('InvalidTag', 'System tags cannot be added/updated by requester'), expected ('InvalidTag', 'User-defined tag keys can\'t start with "aws:". ...').
PutBucketTagging with bucket ABAC enabled: accepted, HTTP 204.
ABAC Status in lowercase: accepted, HTTP 204.
Versionless DeleteObjectTagging behind a delete marker: got 'NoSuchKey': 'The specified key does not exist.'
Queue and topic on one event type: got ('InvalidArgument', 'Configuration is ambiguously defined. ...') where AWS stores it; nested event types under one prefix: got ('InvalidArgument', 'Configurations overlap. Configurations on the same bucket cannot share a common event type.').
Journal expiration Disabled with Days: accepted, HTTP 200.
V1 GetBucketMetadataTableConfiguration on a V2 configuration: 501 NotImplemented, expected 405 V1APIsNotAllowed.
Restore tier upgrade changing Days: HTTP 202.
BlockPublicPolicy with a userid/ifExists/ForAllValues condition: ('stored', {'IsPublic': False}) for four variants; only 'no-condition' was refused.
Oversized policy: MalformedPolicy 'Normalized policy document exceeds the maximum allowed size of 20480 bytes'.

## Steps to Reproduce
1. PutBucketTagging with key 'aws:foo'; CreateBucket with that tag and with an empty tag key; PutObjectTagging with a supplementary-plane character at the length boundary.
2. Enable bucket ABAC, then PutBucketTagging; and put an ABAC configuration with a lowercase Status.
3. Delete a key in a versioned bucket, then DeleteObjectTagging without a version id.
4. PutBucketNotificationConfiguration with a queue and a topic on the same event type; then with nested event types under one prefix; then with the same prefix split by event type.
5. Put a metadata configuration with JournalTableConfiguration expiration Disabled + Days, and Enabled without Days; set an unknown inventory-table ConfigurationState; call the V1 GetBucketMetadataTableConfiguration.
6. RestoreObject twice, upgrading the tier and changing Days; RestoreObject with a top-level Tier.
7. With BlockPublicPolicy on, PutBucketPolicy with an open principal plus an aws:userid condition; then PutBucketPolicy with a document over 20480 bytes after whitespace normalisation.
