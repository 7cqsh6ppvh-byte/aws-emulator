Issue-Source: trace-sweep-divergence
Issue-Trace: s3-object-key-relative-path-segments
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-object-key-relative-path-segments s3-get-object-if-range-validators-and-extreme-byte-ranges s3-range-header-outside-object-reads s3-replication-metrics-status-outside-enum-refused
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|CopyObject|2xx->4xx|$.CopyObjectResult
Issue-Key: s3|CopyObject|2xx->4xx|$headers.x-amz-server-side-encryption
Issue-Key: s3|CopyObject|2xx->4xx|status
Issue-Key: s3|ListObjectsV2|2xx->2xx|$.ListBucketResult.CommonPrefixes
Issue-Key: s3|GetObject|2xx->2xx|status
Issue-Key: s3|GetObjectAttributes|4xx->2xx|$.Error
Issue-Key: s3|GetObjectAttributes|4xx->2xx|status
Issue-Key: s3|PutBucketReplication|4xx->4xx|$.Error.ArgumentName
Issue-Related: 20261127T075544Z-s3-bucket-object-index-is-inconsistent-for-a.md
Issue-Related: 20261128T022809Z-s3-bucket-policy-and-replication-documents-are-stored.md
Issue-Commit: 1d56c0b2a1fcc0ac3135989448c383b29a745d79

# s3: 5 net-new causes — object keys are path-normalized, an unhonorable Range answers 206, partNumber is ignored on GetObjectAttributes, and a replication refusal names the wrong rule

> _Note: this issue was identified against the code base at commit `1d56c0b2a1fcc0ac3135989448c383b29a745d79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CopyObject

## Description
Five net-new wire divergences on the s3 emulator, all reached by requests whose recorded AWS answers differ from what the emulator serves. They share one shape of fault: a request parameter AWS gives a defined meaning (an object key's literal bytes, a Range it cannot honor, a partNumber it does not accept, a replication member it names in its refusal) is reinterpreted or ignored by the emulator, so its answer diverges. Each cause below is independent and must be closed on its own; FIVE causes in total.

Cause 1 of 5: CopyObject cannot address an object whose key contains relative path segments.
AWS: an S3 object key is an opaque sequence of UTF-8 characters; AWS never normalizes it, so a key containing `.`, `..` or empty path segments (e.g. `videos/./clip.wmv`, `a//b`, `x/../y`) is stored and addressed under exactly the characters supplied. Smithy: CopyObject.Key -> ObjectKey (@length min 1), CopyObject.CopySource -> CopySource @pattern ^\/?.+\/.+$ (the pattern permits any such key), modeled error ObjectNotInActiveTierError only — the operation has no notion of key normalization. A copy naming an existing source key answers 200 with a <CopyObjectResult> carrying LastModified/ETag (plus the checksum members when the source carries a checksum) and the destination's x-amz-server-side-encryption header.
Emulator: answers 404 and no body — the CopyObjectResult element and the x-amz-server-side-encryption response header are absent — because the source key it looks up is not the key that was stored. Hypothesis: the request path (or the x-amz-copy-source header) is resolved as a filesystem/URL path and its `.`/`..`/empty segments are collapsed, so a key written under its literal form is indexed under a different name (or vice versa).
Why: a client that uses dot segments inside a key — common for keys mirroring a local directory layout, or keys built by string concatenation — finds that objects it successfully wrote cannot be copied, and that copies silently 404 as though the data were never there. Key identity stops being byte-exact, which is the one guarantee S3 keys make.
Fix: object-key handling in the s3 crate's request routing/key-decoding path plus the object index in its state — keys must be stored and matched verbatim, with no path normalization on either the URI key label or the x-amz-copy-source value.
Traces: s3-object-key-relative-path-segments#task#8 (CopyObject, expected 200, got 404).

Cause 2 of 5: ListObjectsV2 does not report objects whose keys contain relative path segments.
AWS: Smithy ListObjectsV2 (http GET /{Bucket}?list-type=2, output xmlName ListBucketResult) returns Contents entries for every key matching Prefix, CommonPrefixes for the distinct prefixes rolled up by Delimiter, and KeyCount as the number of Contents plus CommonPrefixes returned. Keys with dot or empty segments are ordinary keys and are listed under their literal names.
Emulator: returns KeyCount 0 with neither Contents nor CommonPrefixes for a bucket that holds such objects — the recorded listing returns one key plus one rolled-up prefix (KeyCount 2) and the emulator returns an empty page.
Why: a client cannot enumerate data it successfully wrote; listing is how S3 consumers discover objects, so an empty page reads as an empty bucket and drives deletes, syncs and inventory jobs to the wrong conclusion. Same underlying normalization as Cause 1, but a separate code path (the listing/prefix-rollup) and separately observable, so it must be confirmed separately.
Fix: the ListObjectsV2 handler's prefix/delimiter scan over the bucket's object index — it must match and emit keys verbatim.
Traces: s3-object-key-relative-path-segments#task#11 (ListObjectsV2, 200 but KeyCount 0 vs 2, Contents and CommonPrefixes missing).

Cause 3 of 5: GetObject answers 206 Partial Content where AWS serves the whole object with 200.
AWS: Smithy GetObject binds Range to the `Range` header and declares no If-Range member, i.e. the operation's contract covers only the single-byte-range forms S3 honors. When the Range header cannot be honored as such a range — a syntactically unparsable range, a multi-range specification, or a range whose precondition validator does not match — S3 ignores it and returns the complete object: HTTP 200 with the full Body and no Content-Range, not a partial response. 206 is reserved for a Range S3 actually applied.
Emulator: answers 206 for such a request, i.e. it treats a Range it should have ignored as a satisfied partial read.
Why: a client distinguishes a partial from a complete read by the status code. A 206 tells it the body is a fragment, so it will stitch, retry the remainder, or reject the response as short — while the emulator may actually have sent the whole object. Range handling is the basis of every resumable/multipart download path.
Fix: Range parsing and precondition evaluation in the GetObject handler — a Range that is not an honorable single byte range must be dropped and the response status left at 200 with no Content-Range.
Traces: s3-get-object-if-range-validators-and-extreme-byte-ranges#task#12 (GetObject, expected 200, got 206).

Cause 4 of 5: GetObjectAttributes accepts a partNumber query parameter that AWS refuses.
AWS: Smithy GetObjectAttributes (http GET /{Bucket}/{Key+}?attributes) has NO PartNumber member — its part view is driven by the x-amz-max-parts / x-amz-part-number-marker headers — so partNumber is not a parameter of this operation and the request is refused 400 with the S3 argument envelope: <Error> Code `InvalidArgument`, Message `This operation does not accept partNumber`, plus the <ArgumentName>/<ArgumentValue> pair identifying the offending query argument (ArgumentName is the fixed argument name `partNumber`; ArgumentValue is the value the recording shows AWS echoes for this error, also `partNumber`). The fixed text here is the whole sentence `This operation does not accept partNumber`; the variable parts are the ArgumentName/ArgumentValue members, taken from the request's query string. RequestId/HostId are per-run and not requirements.
Emulator: answers 200 with the normal attributes document and no <Error> element at all — the unaccepted argument is silently ignored.
Why: a client that mistakenly carries partNumber over from GetObject gets a whole-object attributes answer that it reads as a per-part answer, with no signal that the parameter was dropped. The refusal is the only thing that tells a caller the parameter is not supported here.
Fix: GetObjectAttributes' request validation — reject unaccepted query arguments with S3's InvalidArgument envelope (Code/Message/ArgumentName/ArgumentValue) before the handler runs.
Traces: s3-range-header-outside-object-reads#task#7 (GetObjectAttributes, expected 400 InvalidArgument, got 200).

Cause 5 of 5: PutBucketReplication refuses a destination whose Metrics carry no event threshold with the wrong rule's message and no ArgumentName.
AWS: Smithy PutBucketReplication takes ReplicationConfiguration as its httpPayload; its destination-level ReplicationTime/Metrics members are validated against S3's replication error list. A destination whose ReplicationMetrics does not carry an event threshold is refused 400 with Message `ReplicationMetrics must contain an event threshold` and <ArgumentName> naming the member at fault, `ReplicationMetrics`. The fixed text is that sentence; the variable part is the ArgumentName member, taken from the offending element of the submitted configuration.
Emulator: refuses 400 but answers the message of a different rule — `Metrics must be enabled when ReplicationTime is enabled` — and omits <ArgumentName> entirely. It is diagnosing the ReplicationTime/Metrics-status pairing instead of the missing event threshold.
Why: the message and ArgumentName are what tell a client which element of a multi-rule replication document to correct; naming the wrong rule and dropping ArgumentName sends the caller to edit a member that is already correct. The open issue 20261129T100000Z-s3-two-putbucketreplication-refusal-sentences-are-not-aws-wording covers the WORDING of the metrics-status sentence itself (a behavioral finding) and does not cover this cause: here the wrong rule fires and the argument member is missing on a configuration whose fault is the absent event threshold.
Fix: the replication-configuration validation in the s3 crate's state (the destination ReplicationTime/Metrics checks) — select the missing-event-threshold refusal for this case and populate ArgumentName from the offending member.
Traces: s3-replication-metrics-status-outside-enum-refused#task#9 (PutBucketReplication, 400 but wrong Message and missing ArgumentName).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up true, bootstrap_signal false, 4363 steps, 4205 passed, score 96.4%). Five divergence clusters carried neither a stub_path nor an owned_by, i.e. they are net-new:

Cause 1 — fixture s3-object-key-relative-path-segments, step task#8, CopyObject: expected status 200, got 404; $.CopyObjectResult missing (expected LastModified/ETag/ChecksumCRC32/ChecksumType, got None); $headers.x-amz-server-side-encryption missing (expected 'AES256', got None).

Cause 2 — fixture s3-object-key-relative-path-segments, step task#11, ListObjectsV2: $.ListBucketResult.KeyCount value_mismatch (expected '2', got '0'); $.ListBucketResult.Contents missing (expected the copied key entry, got None); $.ListBucketResult.CommonPrefixes missing (expected {'Prefix': 'videos/'}, got None). Status 200 both sides.

Cause 3 — fixture s3-get-object-if-range-validators-and-extreme-byte-ranges, step task#12, GetObject: status expected 200, got 206 (the only diverging key: divergence_key service=s3|GetObject|status=200->206|keys=status).

Cause 4 — fixture s3-range-header-outside-object-reads, step task#7, GetObjectAttributes: status expected 400, got 200; $.Error missing — expected {'Code': 'InvalidArgument', 'Message': 'This operation does not accept partNumber', 'ArgumentName': 'partNumber', 'ArgumentValue': 'partNumber', RequestId/HostId shaped-not-asserted}, got None.

Cause 5 — fixture s3-replication-metrics-status-outside-enum-refused, step task#9, PutBucketReplication: status 400 on both sides; $.Error.Message value_mismatch (expected 'ReplicationMetrics must contain an event threshold', got 'Metrics must be enabled when ReplicationTime is enabled'); $.Error.ArgumentName missing (expected 'ReplicationMetrics', got None).

Model evidence used: Smithy com.amazonaws.s3#AmazonS3 — CopyObject(Key->ObjectKey @length min 1, CopySource @pattern ^\/?.+\/.+$, output CopyObjectResult httpPayload + x-amz-server-side-encryption header); ListObjectsV2(output xmlName ListBucketResult with Contents/CommonPrefixes/KeyCount, GET /{Bucket}?list-type=2); GetObject(Range bound to the Range header, no If-Range member, http code 200); GetObjectAttributes(GET /{Bucket}/{Key+}?attributes, members MaxParts/PartNumberMarker only — no PartNumber); PutBucketReplication(ReplicationConfiguration httpPayload, PUT /{Bucket}?replication).

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it, then replay trace set simparity-wire-aws-v1.
2. Cause 1/2: replay fixture s3-object-key-relative-path-segments — write objects whose keys contain relative path segments (dot, dot-dot or empty segments), then CopyObject with x-amz-copy-source naming one of those literal keys (step task#8: expect 200 + CopyObjectResult, observe 404) and ListObjectsV2 with the prefix/delimiter covering them (step task#11: expect KeyCount 2 with one Contents entry and CommonPrefixes 'videos/', observe KeyCount 0 and neither element).
3. Cause 3: replay fixture s3-get-object-if-range-validators-and-extreme-byte-ranges step task#12 — GET the object with the recorded Range/precondition header combination that AWS cannot honor as a single byte range; expect 200 with the complete object, observe 206.
4. Cause 4: replay fixture s3-range-header-outside-object-reads step task#7 — GET /{Bucket}/{Key}?attributes with x-amz-object-attributes set and a partNumber query argument; expect 400 InvalidArgument 'This operation does not accept partNumber' with ArgumentName/ArgumentValue, observe 200 with the attributes document.
5. Cause 5: replay fixture s3-replication-metrics-status-outside-enum-refused step task#9 — PutBucketReplication with a destination whose ReplicationMetrics carries no event threshold; expect 400 with Message 'ReplicationMetrics must contain an event threshold' and ArgumentName 'ReplicationMetrics', observe 400 with 'Metrics must be enabled when ReplicationTime is enabled' and no ArgumentName.
