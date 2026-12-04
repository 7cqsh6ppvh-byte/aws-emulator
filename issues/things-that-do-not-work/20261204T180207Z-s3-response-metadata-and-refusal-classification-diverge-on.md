Issue-Source: trace-sweep-divergence
Issue-Trace: s3-bucket-lifecycle-and-discovery
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-bucket-lifecycle-and-discovery s3-bucket-lifecycle-basics s3-bucket-lifecycle-core s3-bucket-tags-at-create-generic-tagging-versioning-objects-by-version-suspend-and-not-found s3-cfg-us-east-1-location-constraint-mistake s3-create-bucket-namespace-header-and-account-mismatches s3-lsd-invalid-bucket-name-reads-as-missing s3-oc-discover-buckets-then-read-ownership s3-rcsv-bucket-reference-mistakes s3-multipart-part-sizes-and-composite-etag s3-multipart-sha256-checksum-required-at-completion s3-multipart-upload-lifecycle s3-object-copy-and-rename s3-request-payer-requester-from-the-owner-on-a-bucket-without-requester-pays s3-request-payer-requester-from-the-owner-on-a-requester-pays-bucket s3-sse-c-list-parts-on-a-customer-key-multipart-upload s3-upload-part-copy-source-needs-bucket-slash-key s3-upload-part-number-ten-thousand-boundary s3-xml-well-formedness-refusals-leave-stored-state s3w-complete-multipart-composite-crc32-missing-part-checksum-rejected s3w-complete-multipart-full-object-crc64nvme-without-part-checksums s3w-complete-multipart-sha256-two-part-missing-second-part-checksum-rejected s3w-multipart-complete-errors s3w-multipart-entity-too-small s3-b2b-summary-inline-tagging-header-mistakes
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|HeadBucket|2xx->2xx|$headers.content-type
Issue-Key: s3|CompleteMultipartUpload|2xx->2xx|$.CompleteMultipartUploadResult.Location
Issue-Key: s3|PutObject|4xx->4xx|$.Error.ArgumentName
Issue-Key: s3|PutObject|4xx->4xx|$.Error.ArgumentValue
Issue-Key: s3|PutObject|4xx->4xx|$.Error.Code
Issue-Key: s3|PutObject|4xx->4xx|$.Error.Message
Issue-Commit: d88637b76140a11a30662c46103715cfed992ddb

# s3 response metadata and refusal classification diverge on HeadBucket, CompleteMultipartUpload and tagging headers

> _Note: this issue was identified against the code base at commit `d88637b76140a11a30662c46103715cfed992ddb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteMultipartUpload

## Description
3 net-new causes sharing ONE fault: the operation reaches the right outcome but the metadata it puts on the wire is not what AWS puts there — a missing response header, an unusable URL, and a refusal filed under the wrong error class. Model: services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json.

Cause 1 of 3 — HeadBucket's 200 carries no content-type. AWS: HeadBucket (Smithy: HEAD /{Bucket}, code 200, output members are all httpHeader bindings) answers with content-type 'application/xml' like every other S3 bucket response; a HEAD has no body but the header is still present. Recorded behavior for the header value. Emulator: 200 with the content-type header absent entirely. Why: a client (or proxy/SDK layer) that keys its response handling off content-type sees an untyped response from a bucket-existence probe and cannot treat it uniformly with the rest of the S3 surface. Fix: the HeadBucket handler's response serializer (the common S3 response header set, not the body writer, since HEAD writes none).

Cause 2 of 3 — CompleteMultipartUpload publishes a Location whose host cannot be reached. AWS: Smithy CompleteMultipartUploadOutput.Location is a URL addressing the assembled object; in virtual-hosted style it is https://<bucket>.s3.<region>.amazonaws.com/<key>, i.e. the bucket is prefixed to a DNS NAME. Emulator: it prefixes the bucket to its own authority including the IP literal and port, producing a host of the form <bucket>.<ip>:<port> that resolves to nothing, so the URL is unusable. The host and port themselves are environment-specific and are not the requirement; the defect is composing a virtual-hosted host out of a non-DNS authority. The requirement is that Location be a URL a client can actually fetch the completed object from on the endpoint it was served by — i.e. path-style https://<endpoint>/<bucket>/<key> when the authority is not a DNS name. Why: tooling that stores or follows Location after a multipart upload (uploaders, CI publishers) gets a dead reference for every completed upload; 15 steps across 15 fixtures hit it. Fix: the CompleteMultipartUpload response serializer's Location construction.

Cause 3 of 3 — a malformed x-amz-tagging header on PutObject is refused under the wrong error class and without the argument members. AWS: Smithy documents PutObjectRequest.Tagging (httpHeader x-amz-tagging) as 'The tag-set for the object. The tag-set must be encoded as URL Query parameters. (For example, "Key1=Value1")'. A header that is not URL-query encoded (e.g. ';'-separated pairs) is a header-encoding failure, refused 400 with Code 'InvalidArgument', Message "The header 'x-amz-tagging' shall be encoded as UTF-8 then URLEncoded URL query parameters without tag name duplicates." (fixed text; the quoted header name is the member's binding) plus <ArgumentName>x-amz-tagging</ArgumentName> and <ArgumentValue> = the header value as sent. Emulator: 400 but Code 'InvalidTag' with Message 'The TagValue you have provided is invalid', and no ArgumentName/ArgumentValue. Why: the caller is told a tag VALUE is bad when the whole header is mis-encoded, is given no pointer to the offending header, and client code branching on InvalidArgument vs InvalidTag takes the wrong path. Fix: PutObject's tagging-header parse/validation step and its error serializer (the InvalidArgument envelope's contextual members).

Related open issue: 20261102T111455Z-s3-refusal-envelopes-omit-aws-contextual-error-members.md covers omitted ArgumentName/ArgumentValue on other operations; the replay reports this PutObject cluster UNOWNED, and that issue does not carry the wrong-error-code half of Cause 3.

Traces: s3-bucket-lifecycle-and-discovery#task#2 (Cause 1), s3-multipart-part-sizes-and-composite-etag#task#9 (Cause 2), s3-b2b-summary-inline-tagging-header-mistakes#task#4 (Cause 3).

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout.
Cause 1 — representative s3-bucket-lifecycle-and-discovery#task#2 (HeadBucket): status 200 as expected, $headers.content-type missing (expected 'application/xml', got None). Cluster spans 10 steps: s3-bucket-lifecycle-basics#task#2, s3-bucket-lifecycle-core#task#2, s3-bucket-tags-at-create-generic-tagging-versioning-objects-by-version-suspend-and-not-found#task#2, s3-cfg-us-east-1-location-constraint-mistake#task#5, s3-create-bucket-namespace-header-and-account-mismatches#task#5 and #task#7, s3-lsd-invalid-bucket-name-reads-as-missing#task#7, s3-oc-discover-buckets-then-read-ownership#task#7, s3-rcsv-bucket-reference-mistakes#task#6.
Cause 2 — s3-multipart-part-sizes-and-composite-etag#task#9 (CompleteMultipartUpload): $.CompleteMultipartUploadResult.Location host_unresolvable — expected a URL whose host is a resolvable name ('https://<bucket>.s3.us-west-2.amazonaws.com/assembled.bin'), got 'https://<bucket>.127.0.0.1:36585/assembled.bin'. Cluster spans 15 steps including s3-multipart-upload-lifecycle#task#8, s3-object-copy-and-rename#task#7, s3w-multipart-complete-errors#task#8, s3-upload-part-number-ten-thousand-boundary#task#6.
Cause 3 — s3-b2b-summary-inline-tagging-header-mistakes#task#4 (PutObject): status 400 on both sides; $.Error.Code expected 'InvalidArgument', got 'InvalidTag'; $.Error.Message expected "The header 'x-amz-tagging' shall be encoded as UTF-8 then URLEncoded URL query parameters without tag name duplicates.", got 'The TagValue you have provided is invalid'; $.Error.ArgumentName missing (expected 'x-amz-tagging'); $.Error.ArgumentValue missing (expected the header value as sent). Cluster also covers #task#5.

## Steps to Reproduce
1. Replay s3-bucket-lifecycle-and-discovery and assert the HeadBucket at task#2 answers 200 with content-type 'application/xml'.
2. Replay s3-multipart-part-sizes-and-composite-etag and assert the CompleteMultipartUpload at task#9 returns a Location whose host is the endpoint actually serving the request (path-style when the authority is an IP:port), and that fetching that URL returns the assembled object.
3. Replay s3-b2b-summary-inline-tagging-header-mistakes and assert the PutObject at task#4 is 400 InvalidArgument with the x-amz-tagging encoding sentence and with ArgumentName 'x-amz-tagging' / ArgumentValue echoing the header as sent.
