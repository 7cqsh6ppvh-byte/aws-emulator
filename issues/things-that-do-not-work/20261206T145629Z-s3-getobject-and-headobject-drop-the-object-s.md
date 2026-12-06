Issue-Source: trace-sweep-divergence
Issue-Trace: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|HeadObject|2xx->2xx|$headers.content-disposition
Issue-Key: s3|HeadObject|2xx->2xx|$headers.x-amz-meta-note
Issue-Key: s3|GetObject|2xx->2xx|$headers.x-amz-meta-note
Issue-Commit: 6353590dc04a5e0d2aede263e7cff7131c4e1c21

# s3 GetObject and HeadObject drop the object's stored x-amz-meta-* metadata and Content-Disposition

> _Note: this issue was identified against the code base at commit `6353590dc04a5e0d2aede263e7cff7131c4e1c21`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
HeadObject

## Description
2 net-new causes, one root fault: an object's user metadata (x-amz-meta-*) and its stored Content-Disposition are accepted on the write but are never served back on the read path. Both reads answer HTTP 200 with the rest of the envelope correct — only the stored, caller-supplied header values are absent. Both causes are observed on the SAME object, one on HeadObject and one on GetObject, so the read path as a whole does not project the object's stored metadata.

No open issue carries either step (replay reports owned_by empty and stub_path empty for both). The nearest already-filed work covers different rules and does NOT cover these: 20261128T022809Z-s3-rejects-signed-requests-whose-header-values-carry.md (the sibling steps of this same fixture, where a signed request whose header values carry raw non-ASCII or tab bytes is refused 403 InvalidAccessKeyId — that is the refusal of the WRITE, not the loss of metadata on a write that succeeded) and 20261202T021008Z-s3-object-metadata-stamped-by-the-s3files-write.md (the shape of s3files-stamped x-amz-meta-file-* values, a different writer and different members).

=== Cause 1 of 2: HeadObject omits x-amz-meta-note and content-disposition for an object stored with them ===
AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models HeadObject as HEAD /{Bucket}/{Key+} with output member Metadata -> Metadata (a map, bound with httpPrefixHeaders "x-amz-meta-") and output member ContentDisposition -> ContentDisposition (httpHeader Content-Disposition). The requirement is the general one those bindings state: every user-metadata entry the object was stored with is returned as one x-amz-meta-<name> response header carrying that entry's value byte-for-byte as supplied, and a Content-Disposition stored with the object is returned in the Content-Disposition response header. The recording shows exactly that: the HEAD answers 200 and carries both the x-amz-meta-note the PUT supplied (an RFC 2047 encoded-word value) and the stored content-disposition. The concrete value in the recording ('=?UTF-8?Q?caf=C3=A9_cr=C3=A8me?=', and a filename parameter) is the value from the request, not a literal to reproduce; the requirement is that whatever the write supplied is echoed unchanged.
Emulator: the HEAD answers 200 but both headers are absent. Replay detail: "$headers.x-amz-meta-note: missing (expected '=?UTF-8?Q?caf=C3=A9_cr=C3=A8me?=', got None)" and "$headers.content-disposition: missing (expected 'attachment; filename=\"résumé.txt\"', got None)".
Why: HeadObject is how clients read an object's metadata without fetching the body. A client that stores application state in x-amz-meta-* (content hashes, upload provenance, encoding hints) reads an object that appears to have no metadata at all, and cannot distinguish that from an object genuinely written without any; downloaders that honour Content-Disposition lose the stored filename/disposition and save the object under its key instead.
Fix: the HeadObject response serializer / its view of object state in services/service-com-amazonaws-s3-amazons3/src/ops/ (head_object.rs) together with whatever drops the caller's x-amz-meta-* map and Content-Disposition on the way into the stored object — the stored metadata map must be emitted as httpPrefixHeaders "x-amz-meta-" and the stored ContentDisposition as its header.
Traces: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab#task#3.

=== Cause 2 of 2: GetObject omits x-amz-meta-note for the same object ===
AWS: Smithy models GetObject as GET /{Bucket}/{Key+}?x-id=GetObject with the same output bindings — Metadata -> Metadata with httpPrefixHeaders "x-amz-meta-" — so a successful GET carries one x-amz-meta-<name> header per stored user-metadata entry, with the stored value unchanged. The recording's GET answers 200 with the body and the x-amz-meta-note the object was written with.
Emulator: the GET answers 200 with the right body and envelope, but no x-amz-meta-note header. Replay detail: "$headers.x-amz-meta-note: missing (expected '=?UTF-8?Q?caf=C3=A9_cr=C3=A8me?=', got None)".
Why: a consumer that fetches an object and reads its metadata from the same response (the normal single-round-trip pattern) sees none, so content-type/encoding hints and application metadata carried in x-amz-meta-* are silently lost; because the status is 200 the loss is undetectable.
Fix: the GetObject response serializer / object-state projection in services/service-com-amazonaws-s3-amazons3/src/ops/ (get_object.rs) — the same stored metadata map that cause 1 needs on HEAD must be emitted on GET. A single fix in the object's stored-metadata representation plausibly closes both causes, but BOTH steps must be re-replayed: the HEAD and the GET are separate clusters.
Traces: s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab#task#7.

## Evidence
Cause 1 — fixture s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab, step task#3, operation HeadObject, service s3, expected 200 / actual 200.
Expected (recorded AWS): response headers include x-amz-meta-note: '=?UTF-8?Q?caf=C3=A9_cr=C3=A8me?=' and content-disposition: 'attachment; filename="résumé.txt"'.
Actual (emulator): both headers absent (None).
Fixed vs variable: the fixed requirement is the presence of one x-amz-meta-<name> header per stored metadata entry and of Content-Disposition when one was stored; the particular note value and filename are values taken from the PUT request, not literals.
Replay cluster key: service=s3|HeadObject|status=200->200|keys=$headers.content-disposition,$headers.x-amz-meta-note; affected_count 1; stub_path empty, owned_by empty.

Cause 2 — same fixture, step task#7, operation GetObject, expected 200 / actual 200.
Expected (recorded AWS): response header x-amz-meta-note: '=?UTF-8?Q?caf=C3=A9_cr=C3=A8me?=' alongside the object body.
Actual (emulator): x-amz-meta-note absent (None).
Replay cluster key: service=s3|GetObject|status=200->200|keys=$headers.x-amz-meta-note; affected_count 1; stub_path empty, owned_by empty.

In both causes the HTTP status, body and the remaining response headers already match AWS; only the stored caller-supplied headers are missing, and those headers are the response.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture s3-object-header-values-sent-as-iso-8859-1-bytes-or-with-an-interior-tab to step task#3 — the object has been written with an x-amz-meta-note header (RFC 2047 encoded-word value) and a Content-Disposition; the step issues HEAD /{Bucket}/{Key}. Observe 200 with neither x-amz-meta-note nor content-disposition in the response headers.
3. Cause 2: continue the same fixture to step task#7 — GET /{Bucket}/{Key} on the same object. Observe 200 with the body but no x-amz-meta-note header.
4. Equivalent minimal repro: PutObject with headers `x-amz-meta-note: =?UTF-8?Q?caf=C3=A9_cr=C3=A8me?=` and `Content-Disposition: attachment; filename="file.txt"`, then HeadObject and GetObject the same key — both responses must echo x-amz-meta-note unchanged and HeadObject must also return content-disposition.
