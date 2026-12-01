Issue-Source: trace-sweep-divergence
Issue-Trace: assessment-run-unknown-task-rejected
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: assessment-run-unknown-task-rejected
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: s3|ListObjectsV2|2xx->2xx|$.ListBucketResult.Contents
Issue-Key: s3|ListObjectsV2|2xx->2xx|$.ListBucketResult.KeyCount
Issue-Commit: ab5bf05a1e67185d6e6fb5dcd8b3f8760e7a3159

# s3 ListObjectsV2 reports KeyCount 0 and no Contents for a zero-byte object the bucket already holds

> _Note: this issue was identified against the code base at commit `ab5bf05a1e67185d6e6fb5dcd8b3f8760e7a3159`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListObjectsV2

## Description
Cause 1 of 1: a bucket that holds an object (here a zero-byte access-probe key written before the listing) is enumerated as empty by ListObjectsV2 (operation ListObjectsV2, service s3).

AWS: ListObjectsV2 enumerates every key currently in the bucket that matches the request's Prefix/StartAfter/Delimiter window. Smithy (services/service-com-amazonaws-s3-amazons3): ListObjectsV2, GET /{Bucket}?list-type=2, output shape ListObjectsV2Output with xmlName ListBucketResult, members KeyCount, Contents (target ObjectList, xmlFlattened), IsTruncated, Name, Prefix, MaxKeys, CommonPrefixes; only error NoSuchBucket (404). The requirement is the general one: KeyCount equals the number of keys returned on the page and there is exactly one Contents entry per enumerated key, each carrying Key, LastModified, ETag, Size and StorageClass (plus ChecksumAlgorithm/ChecksumType when the object was stored with a checksum — Smithy PutObject output carries ChecksumCRC64NVME and ChecksumType, so a default-checksum PUT yields CRC64NVME/FULL_OBJECT). A zero-length object is an ordinary object: it is listed with Size '0' and the empty-content ETag, and the recording shows exactly that — KeyCount '1' and one Contents entry for the probe key (Size '0', StorageClass STANDARD, ChecksumAlgorithm CRC64NVME, ChecksumType FULL_OBJECT). The concrete bucket name, key name, ETag and timestamp of that recording are per-run values and not requirements; the requirement is that an object the bucket holds is enumerated at all, with a non-zero KeyCount and a matching Contents entry. That the probe key exists at this step is recorded behavior only (the S3 model says nothing about who wrote it).

Emulator: the same ListObjectsV2 answers 200 with ListBucketResult reporting KeyCount '0' and no Contents element at all (replay detail: "$.ListBucketResult.KeyCount: value_mismatch (expected '1', got '0')" and "$.ListBucketResult.Contents: missing (expected {'Key': 'dms-s3-role-access-test-file', ... 'Size': '0', 'StorageClass': 'STANDARD'}, got None)"). The HTTP status and the envelope are right; the listing simply omits the object, so either the write never reached the bucket's object index or the listing path does not see indexed objects of zero length. Hypothesis: a zero-byte body is treated as 'no object' somewhere between the write and the index, since the cluster's other S3 steps pass.

Why: list-after-write is how every client confirms a write landed and how every pipeline discovers work. A consumer that writes a key and then lists the bucket sees an empty bucket forever, so role/permission probes that write a marker object and list it to confirm access fail, paginators terminate immediately, and sync/crawl/clean-up logic keyed on the listing never processes the object. An empty listing is also indistinguishable from a bucket that legitimately holds nothing, so the client has no way to detect the fault.

Fix: the ListObjectsV2 handler's view of bucket state — the s3 object-index/listing path that enumerates stored keys (and whatever drops a zero-length object on the way into that index). Related open issues that do NOT carry this fixture step and therefore do not cover it: 20261130T063207Z-s3-listobjectsv2-reports-an-empty-bucket-after-a.md (same empty-listing symptom but for a Firehose-delivered object) and 20261127T075544Z-s3-bucket-object-index-is-inconsistent-for-a.md.

Traces: assessment-run-unknown-task-rejected#task#8.

## Evidence
Fixture assessment-run-unknown-task-rejected, step task#8, operation ListObjectsV2, service s3, expected 200 / actual 200.
Expected: ListBucketResult.KeyCount '1' with one Contents entry {Key 'dms-s3-role-access-test-file', LastModified <shaped-not-asserted>, ETag '"d41d8cd98f00b204e9800998ecf8427e"' (the empty-content ETag), ChecksumAlgorithm 'CRC64NVME', ChecksumType 'FULL_OBJECT', Size '0', StorageClass 'STANDARD'}.
Actual: ListBucketResult.KeyCount '0', Contents absent (None).
Fixed vs variable: the fixed requirement is KeyCount = number of enumerated keys and one Contents entry per key with Key/LastModified/ETag/Size/StorageClass; the key name, ETag value and timestamp in the recording are request/state-derived values, not literals to reproduce.
Replay cluster key: service=s3|ListObjectsV2|status=200->200|keys=$.ListBucketResult.Contents,$.ListBucketResult.KeyCount; affected: assessment-run-unknown-task-rejected#task#8 (affected_count 1); stub_path empty and owned_by empty in the replay report, so nothing already filed carries this step.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture assessment-run-unknown-task-rejected through step task#8: the bucket is created and the zero-byte probe key is written, then ListObjectsV2 is issued against the bucket.
3. Observe the response is 200 with ListBucketResult.KeyCount '0' and no Contents element. Expected: KeyCount '1' and one Contents entry for the stored key with Size '0', StorageClass STANDARD and the empty-content ETag.
4. Equivalent minimal repro: PutObject with an empty body to any bucket, then GET /{Bucket}?list-type=2 — the stored key must appear in Contents with KeyCount 1.
