Issue-Source: trace-sweep-divergence
Issue-Trace: s3-object-key-relative-path-segments
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-object-key-relative-path-segments
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|CopyObject|2xx->4xx|$.CopyObjectResult
Issue-Key: s3|CopyObject|2xx->4xx|$headers.x-amz-server-side-encryption
Issue-Key: s3|CopyObject|2xx->4xx|status
Issue-Key: s3|ListObjectsV2|2xx->2xx|$.ListBucketResult.CommonPrefixes
Issue-Related: 20261201T212701Z-s3-listobjectsv2-reports-keycount-0-and-no-contents--r2.md
Issue-Commit: 6353590dc04a5e0d2aede263e7cff7131c4e1c21

# s3 object keys containing relative path segments are not stored verbatim, so copies and listings miss them

> _Note: this issue was identified against the code base at commit `6353590dc04a5e0d2aede263e7cff7131c4e1c21`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CopyObject

## Description
2 net-new causes, one root fault: an object key that contains relative path segments (dot segments such as `videos/2014/../../video1.wmv`) is not kept as the literal key the request named. A write addressed at such a key answers success, but the object is then neither addressable as a copy source nor enumerable in a listing — consistent with the request URI being path-normalised (RFC 3986 dot-segment removal) before the key is taken, so the key that was stored is not the key the client used.

No open issue carries either step (replay reports owned_by empty and stub_path empty for both). The nearest already-filed work does NOT cover them: 20261201T212701Z-s3-listobjectsv2-reports-keycount-0-and-no-contents--r2.md owns the plain (no-delimiter) listing cluster of a zero-byte object and is bound to a different fixture step, and 20261130T223009Z-s3-the-copyobject-uploadpartcopy-path-never-answers-at.md is about the 5 GiB single-request copy boundary.

=== Cause 1 of 2: CopyObject answers 404 for a source key that contains relative path segments ===
AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models CopyObject as PUT /{Bucket}/{Key+}?x-id=CopyObject with required header CopySource (pattern ^\/?.+\/.+$) and required greedy httpLabel Key -> ObjectKey (a plain string, @length min 1, with no pattern and no excluded characters). An object key is therefore an opaque sequence of characters: `.` and `..` are ordinary name components, S3 performs no path resolution on them, and `videos/2014/../../video1.wmv` names a distinct object from `video1.wmv`. The recording shows the copy succeeding: HTTP 200 with a CopyObjectResult body carrying LastModified, ETag, ChecksumCRC32 and ChecksumType, plus x-amz-server-side-encryption: AES256. The ETag/checksum values in the recording are derived from the source object's bytes, not literals to reproduce; the requirement is that a copy whose x-amz-copy-source names the stored dot-segment key resolves to that object and returns CopyObjectResult.
Emulator: the copy answers HTTP 404 with no CopyObjectResult at all. Replay detail: "status: expected 200, got 404", "$.CopyObjectResult: missing", "$headers.x-amz-server-side-encryption: missing (expected 'AES256', got None)". The source object was written earlier in the fixture without a reported divergence, so the write was accepted under one key and the copy looks for another.
Why: the client gets a 404 for an object it just wrote and can still name, so every copy/rename/archival step keyed on a literal key containing `.`/`..` segments fails permanently; worse, since the write reported success, the client believes the data exists while it is unreachable under the name it used — a silent data-addressing loss rather than a refusal it could retry.
Fix: the key-extraction path shared by the object handlers in services/service-com-amazonaws-s3-amazons3/src/ops/ (copy_object.rs for the x-amz-copy-source parse, and the request routing/label decoding that produces Key from the greedy {Key+} label) — the key must be taken from the raw request target with no dot-segment removal and no path normalisation, both when storing and when resolving a copy source.
Traces: s3-object-key-relative-path-segments#task#8.

=== Cause 2 of 2: ListObjectsV2 with a delimiter reports KeyCount 0, no Contents and no CommonPrefixes for a bucket holding dot-segment keys ===
AWS: Smithy models ListObjectsV2 as GET /{Bucket}?list-type=2, output shape ListObjectsV2Output (xmlName ListBucketResult) with members KeyCount, Contents (ObjectList, xmlFlattened), CommonPrefixes (CommonPrefixList, xmlFlattened), IsTruncated, Name, Prefix, Delimiter, MaxKeys; the only modeled error is NoSuchBucket (404). The requirement is the general one: KeyCount equals the number of entries on the page, there is one Contents entry per enumerated key carrying Key/LastModified/ETag/Size/StorageClass (plus ChecksumAlgorithm/ChecksumType for an object stored with a checksum), and when a Delimiter is given every group of keys sharing a prefix up to the delimiter is rolled into one CommonPrefixes entry. Keys are enumerated as the literal strings they were stored under, so a key containing `..` is listed verbatim. The recording shows KeyCount '2' with one Contents entry and one CommonPrefixes entry {Prefix: 'videos/'}.
Emulator: the listing answers 200 but reports KeyCount '0' with neither Contents nor CommonPrefixes. Replay detail: "$.ListBucketResult.KeyCount: value_mismatch (expected '2', got '0')", "$.ListBucketResult.Contents: missing", "$.ListBucketResult.CommonPrefixes: missing".
Why: list-after-write is how clients confirm a write landed and how crawlers discover work. An empty listing is indistinguishable from an empty bucket, so paginators terminate immediately, sync and cleanup logic never sees the objects, and the delimiter roll-up that clients use to render folders is absent as well.
Fix: the s3 object index / listing path behind ListObjectsV2 in services/service-com-amazonaws-s3-amazons3/src/ops/ (list_objects_v2.rs and the bucket object index it enumerates) — keys must be indexed under their literal, un-normalised form so they are enumerated, counted in KeyCount and grouped into CommonPrefixes when a delimiter is supplied. Fixing the key handling of cause 1 may close this cluster too, but BOTH steps must be re-replayed: they are separate clusters (and this one additionally grades CommonPrefixes).
Traces: s3-object-key-relative-path-segments#task#11.

## Evidence
Cause 1 — fixture s3-object-key-relative-path-segments, step task#8, operation CopyObject, service s3, expected 200 / actual 404.
Expected (recorded AWS): HTTP 200, body CopyObjectResult {LastModified <shaped-not-asserted>, ETag '"6f648643fcb7942b0320c0edb0b4e5cc"', ChecksumCRC32 'dgzI/Q==', ChecksumType 'FULL_OBJECT'}, header x-amz-server-side-encryption: AES256.
Actual (emulator): HTTP 404, no CopyObjectResult, no x-amz-server-side-encryption.
Fixed vs variable: the fixed requirement is that the copy resolves the literal source key and returns a CopyObjectResult with LastModified/ETag/ChecksumType; the ETag and checksum values are derived from the copied bytes, not literals.
Replay cluster key: service=s3|CopyObject|status=200->404|keys=$.CopyObjectResult,$headers.x-amz-server-side-encryption,status; affected_count 1; stub_path empty, owned_by empty.

Cause 2 — same fixture, step task#11, operation ListObjectsV2, expected 200 / actual 200.
Expected (recorded AWS): ListBucketResult.KeyCount '2' with one Contents entry {Key 'copied.wmv', LastModified <shaped-not-asserted>, ETag '"6f648643fcb7942b0320c0edb0b4e5cc"', ChecksumAlgorithm 'CRC32', ChecksumType 'FULL_OBJECT', Size '8', StorageClass 'STANDARD'} and CommonPrefixes {Prefix: 'videos/'}.
Actual (emulator): KeyCount '0', Contents absent, CommonPrefixes absent.
Fixed vs variable: KeyCount = number of entries on the page and one Contents entry per enumerated key / one CommonPrefixes entry per delimiter group are the requirement; the key names, ETag, size and timestamp come from the objects written earlier in the fixture.
Replay cluster key: service=s3|ListObjectsV2|status=200->200|keys=$.ListBucketResult.CommonPrefixes,$.ListBucketResult.Contents,$.ListBucketResult.KeyCount; affected_count 1; stub_path empty, owned_by empty.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture s3-object-key-relative-path-segments to step task#8 — an object has been written under the literal key `videos/2014/../../video1.wmv`; the step issues PUT /{Bucket}/copied.wmv with x-amz-copy-source naming that key. Observe HTTP 404 instead of 200 with a CopyObjectResult.
3. Cause 2: continue the same fixture to step task#11 — GET /{Bucket}?list-type=2 with a delimiter. Observe 200 with KeyCount '0' and neither Contents nor CommonPrefixes, instead of KeyCount '2' with one Contents entry and CommonPrefixes {Prefix: 'videos/'}.
4. Equivalent minimal repro: PutObject to key `videos/2014/../../video1.wmv` (the raw request target must not be normalised), then (a) CopyObject with x-amz-copy-source=<bucket>/videos/2014/../../video1.wmv and (b) ListObjectsV2 with delimiter=/ — the copy must return 200 with CopyObjectResult and the listing must enumerate the literal key.
