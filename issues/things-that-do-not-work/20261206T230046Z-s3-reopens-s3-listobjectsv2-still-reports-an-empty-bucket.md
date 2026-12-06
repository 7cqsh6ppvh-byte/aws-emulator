Issue-Source: trace-sweep-divergence
Issue-Trace: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found
Issue-Step: task#14
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found
Issue-Shape-Id: com.amazonaws.firehose#Firehose_20150804
Issue-Key: s3|ListObjectsV2|2xx->2xx|$
Issue-Related: 20261201T212701Z-s3-listobjectsv2-reports-keycount-0-and-no-contents--r2.md
Issue-Commit: c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8

# REOPENS s3 ListObjectsV2 still reports an empty bucket after a Firehose ExtendedS3 delivery

> _Note: this issue was identified against the code base at commit `c1d6f750c4dc793339c9fc0621bf0c4345f4c3f8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListObjectsV2

## Description
Cause 1 of 1: a bucket that has received a Firehose ExtendedS3 delivery is enumerated as empty by ListObjectsV2 for the whole poll window (operation ListObjectsV2, service s3).

AWS: ListObjectsV2 enumerates every key the bucket currently holds inside the request's Prefix/StartAfter/Delimiter window, including keys written by another AWS service into that bucket. Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json): ListObjectsV2, GET /{Bucket}?list-type=2, success code 200, output shape ListObjectsV2Output with xmlName ListBucketResult, members KeyCount, Contents (target ObjectList, xmlFlattened), IsTruncated, Name, Prefix, MaxKeys, CommonPrefixes, NextContinuationToken; the only modeled error is NoSuchBucket (404). The requirement is the general one: KeyCount equals the number of keys returned on the page, and there is exactly one Contents entry per enumerated key carrying Key, LastModified, ETag, Size and StorageClass (plus ChecksumAlgorithm/ChecksumType for an object stored with a checksum). That a Firehose ExtendedS3 destination makes the delivered record appear in the destination bucket under the stream's time-based prefix is recorded behavior only — the S3 model says nothing about Firehose — and the recording for this step shows it plainly: after the record is put and the stream's tags are changed, the listing reports KeyCount '1' with one Contents entry whose Key sits under a yyyy/MM/dd/HH prefix and is built from the stream name, a sequence number and a delivery timestamp. The bucket name, key text, ETag, Size and LastModified in that recording are per-run values and are not requirements; the requirement is that a delivered object is enumerated at all, with a non-zero KeyCount and a matching Contents entry.

Emulator: the same ListObjectsV2 answers 200 but keeps reporting ListBucketResult{IsTruncated 'false', Name, Prefix '', MaxKeys '1000', KeyCount '0'} with no Contents element at all, through 19 polling attempts up to the 180 s cap (replay detail: "$.ListBucketResult.KeyCount: value_mismatch (expected '1', got '0')", "$.ListBucketResult.Contents: missing (... got None)", "$.ListBucketResult.Contents: poll: 0 item(s), not 1 after 19 attempt(s)", "$: poll capped at 180s"). The status and the envelope are right; the object is simply never enumerated, so either the ExtendedS3 delivery writer never inserts the object into bucket state or the listing path does not see a service-written object. Hypothesis: the delivery side never materialises the object, since the surrounding firehose control-plane steps of this fixture pass and no other S3 listing in this fixture diverges.

Why: the read-back after delivery is how every client confirms a pipeline works. A consumer that puts records and then lists (or paginates) the destination bucket sees an empty bucket forever, so crawlers, notification consumers, prefix-scoped jobs and test assertions on the landed data never start, and an empty listing is indistinguishable from a bucket that legitimately holds nothing — the client has no way to detect the fault, it just waits.

Fix: the Firehose ExtendedS3 delivery writer that should insert the delivered object into S3 bucket state, and/or the s3 ListObjectsV2 handler's view of that state (the object index it enumerates) for objects written by another service. This is a REGRESSION: issue 20261130T063207Z-s3-listobjectsv2-reports-an-empty-bucket-after-a.md carried exactly this fixture and step and is now in the resolved folder, as are 20261117T165539Z-s3-listobjectsv2-never-lists-the-object-an-explicit.md, 20261118T173242Z-s3-listobjectsv2-lists-no-object-for-an-explicit.md and 20261127T075544Z-s3-bucket-object-index-is-inconsistent-for-a.md; the replay reports no owned_by and no stub_path for this cluster, so nothing open covers it. Related open issues that do NOT carry this step: 20261201T212701Z-s3-listobjectsv2-reports-keycount-0-and-no-contents--r2.md (same empty-listing symptom for a zero-byte probe key) and 20261117T042544Z-s3-listobjectsv2-reports-checksumalgorithm-crc32-for-a-firehose.md (asserts on a delivered object that does list, a different state).

Traces: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found#task#14.

## Evidence
Fixture firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found, step task#14, operation ListObjectsV2, service s3, expected 200 / actual 200.
Expected (recorded): ListBucketResult{Name <destination bucket>, Prefix '', KeyCount '1', MaxKeys '1000', IsTruncated 'false', Contents{Key '<yyyy/MM/dd/HH>/<stream-name>-1-<delivery timestamp>-<uuid>', LastModified <shaped-not-asserted>, ETag, ChecksumAlgorithm 'CRC32', ChecksumType 'FULL_OBJECT', Size '31', StorageClass 'STANDARD'}}.
Actual: ListBucketResult{IsTruncated 'false', Name <destination bucket>, Prefix '', MaxKeys '1000', KeyCount '0'} — Contents absent (None), KeyCount '0'. Replay polled 19 times and was capped at 180 s: "poll: 0 item(s), not 1 after 19 attempt(s)".
Fixed vs variable: the fixed requirement is KeyCount = number of enumerated keys with one Contents entry per key carrying Key/LastModified/ETag/Size/StorageClass (plus the checksum members for a checksummed object); the bucket name, key text, ETag value, Size 31 and LastModified in the recording are state/request-derived per-run values, not literals to reproduce.
Replay cluster key: service=s3|ListObjectsV2|status=200->200|keys=$,$.ListBucketResult.Contents,$.ListBucketResult.KeyCount; affected_count 1 (this step only); stub_path empty and owned_by empty in the replay report.
Regression evidence: resolved issue 20261130T063207Z-s3-listobjectsv2-reports-an-empty-bucket-after-a.md carries Issue-Trace: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found and Issue-Step: task#14 — the identical binding — and the step diverges again at the current commit.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found through step task#14: create the ExtendedS3-destination DirectPut delivery stream with explicitly-stated default buffering, put the record, change and read back the stream's tags, then poll ListObjectsV2 (GET /{Bucket}?list-type=2) on the destination bucket.
3. Observe the listing stays at KeyCount '0' with no Contents element for the entire poll window (19 attempts, capped at 180 s).
4. Expected: once the stream's buffering window elapses, ListObjectsV2 reports a non-zero KeyCount and one Contents entry for the delivered object, under the stream's time-based key prefix, with Key/LastModified/ETag/Size/StorageClass (and the checksum members) populated.
