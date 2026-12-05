Issue-Source: trace-sweep-divergence
Issue-Trace: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found
Issue-Step: task#14
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found
Issue-Shape-Id: com.amazonaws.firehose#Firehose_20150804
Issue-Key: s3|ListObjectsV2|2xx->2xx|$
Issue-Related: 20261127T075544Z-s3-bucket-object-index-is-inconsistent-for-a.md
Issue-Commit: ab3467798f763a9876204f2484e60bf474729598

# s3 ListObjectsV2 reports an empty bucket after a Firehose ExtendedS3 destination delivers a record

> _Note: this issue was identified against the code base at commit `ab3467798f763a9876204f2484e60bf474729598`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListObjectsV2

## Description
Cause 1 of 1: a bucket that has received a Firehose ExtendedS3 delivery is listed as empty (operation ListObjectsV2, service s3).
AWS: ListObjectsV2 on the destination bucket enumerates the objects the Firehose ExtendedS3 destination has delivered — the response (Smithy: ListObjectsV2 output, xmlName ListBucketResult, members KeyCount, Contents (xmlFlattened ObjectList), IsTruncated, Name, Prefix, MaxKeys) reports KeyCount equal to the number of delivered objects and one Contents entry per object, carrying Key, LastModified, ETag, Size and StorageClass. For a delivered record the recording shows KeyCount '1' and a single Contents entry whose Key sits under the default time-based prefix and is built from the stream name and a delivery timestamp; the concrete bucket name, key, ETag, size and timestamp of that recording are per-run values and not requirements — the requirement is that the delivered object is enumerated at all, with a non-zero KeyCount and a matching Contents entry. That the bucket is non-empty after delivery is recorded behavior only (the S3 model says nothing about Firehose).
Emulator: the same ListObjectsV2, polled 7 times until the 60 s cap, keeps answering 200 with ListBucketResult{IsTruncated 'false', Name, Prefix '', MaxKeys '1000', KeyCount '0'} and no Contents at all (detail: "$.ListBucketResult.KeyCount: value_mismatch (expected '1', got '0')"; "$.ListBucketResult.Contents: missing"; "poll: 0 item(s), not 1 after 7 attempt(s)"). The status is correct; the listing is simply missing the object, so either the delivery never writes it or the bucket's object index does not expose a service-written object to the listing path.
Why: the read-back after delivery is how every client confirms its pipeline works — a consumer that puts records and then lists or gets the delivered object sees an empty bucket forever, so downstream work keyed on the delivered object (crawlers, notification consumers, test assertions on the landed data) never starts, and the emptiness is indistinguishable from a legitimately slow delivery.
Fix: the s3 listing/object-index path for objects written by another service (the ListObjectsV2 handler's view of bucket state), or the Firehose ExtendedS3 delivery writer that should be inserting the object into that state. Related open issues that do not carry this fixture step: 20261127T075544Z-s3-bucket-object-index-is-inconsistent-for-a.md (ListObjectsV2 reports an empty bucket for a service-written object while DeleteBucket refuses it as non-empty), 20261126T124042Z-firehose-delivery-ignores-the-buffering-schedule-2-net.md and 20261117T042544Z-s3-listobjectsv2-reports-checksumalgorithm-crc32-for-a-firehose.md (which asserts on a delivered object that does list, so it is a different state).
Traces: firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found#task#14.

## Evidence
Fixture firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found, step task#14, ListObjectsV2, expected 200 / actual 200: expected ListBucketResult.KeyCount '1' with one Contents entry (Key under the time-based prefix, LastModified shaped-not-asserted, ETag, ChecksumAlgorithm, ChecksumType, Size, StorageClass STANDARD); actual ListBucketResult{IsTruncated 'false', Name, Prefix '', MaxKeys '1000', KeyCount '0'} with Contents absent. Replay polled to the 60 s cap: "poll: 0 item(s), not 1 after 7 attempt(s)". Cluster key service=s3|ListObjectsV2|status=200->200|keys=$,$.ListBucketResult.Contents,$.ListBucketResult.KeyCount; no stub_path and no owned_by in the replay report.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture firehose-extended-s3-explicit-defaults-read-back-tag-change-remove-last-and-not-found through step task#14: create the ExtendedS3-destination delivery stream, put the record, then poll ListObjectsV2 on the destination bucket.
3. Observe the listing stays at KeyCount '0' with no Contents for the whole poll window; it must report the delivered object with a non-zero KeyCount and a matching Contents entry.
