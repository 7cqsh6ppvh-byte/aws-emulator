Issue-Source: trace-sweep-divergence
Issue-Trace: s3-metadata-annotation-table-sse-algorithm-enum-refused
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3-metadata-annotation-table-sse-algorithm-enum-refused
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3|UpdateBucketMetadataAnnotationTableConfiguration|4xx->4xx|$.Error.BucketName
Issue-Key: s3|UpdateBucketMetadataAnnotationTableConfiguration|4xx->4xx|$.Error.Code
Issue-Key: s3|UpdateBucketMetadataAnnotationTableConfiguration|4xx->4xx|$.Error.Message
Issue-Key: s3|UpdateBucketMetadataAnnotationTableConfiguration|4xx->4xx|status
Issue-Commit: 6353590dc04a5e0d2aede263e7cff7131c4e1c21

# s3 UpdateBucketMetadataAnnotationTableConfiguration answers 400 InvalidRequest for a bucket with no metadata configuration

> _Note: this issue was identified against the code base at commit `6353590dc04a5e0d2aede263e7cff7131c4e1c21`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateBucketMetadataAnnotationTableConfiguration

## Description
Cause 1 of 1: UpdateBucketMetadataAnnotationTableConfiguration sent to a bucket that has no metadata configuration at all is refused with the generic HTTP 400 / InvalidRequest / "Request invalid" instead of the not-found refusal AWS gives, and the refusal envelope also omits the BucketName member AWS includes. Status, code, message and envelope members all diverge.

No open issue carries this step (replay reports owned_by empty and stub_path empty). The nearest already-filed work covers different rules of the same operation and does NOT cover this one: 20261204T235753Z-s3-2-net-new-annotation-refusal-wording-causes.md is a behavioural issue about the disable-with-encryption refusal wording (a request against a bucket that DOES have a metadata configuration, refused 400/InvalidRequest correctly), and 20261204T192656Z-s3-createbucketmetadataconfiguration-refuses-an-unrecognised-x-amz-sdk.md is about the checksum-algorithm hint on a different operation. The precondition graded here — no metadata configuration exists yet — is a distinct branch.

AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) models UpdateBucketMetadataAnnotationTableConfiguration as PUT /{Bucket}?metadataAnnotationTable with required httpLabel Bucket and required httpPayload AnnotationTableConfiguration -> AnnotationTableConfigurationUpdates; the operation's modeled error list is EMPTY and there is no MetadataConfigurationNotFound shape in the model, so the refusal is recorded behavior only. The recording shows it precisely: when the addressed bucket holds no metadata configuration, AWS answers HTTP 404 with Error.Code 'MetadataConfigurationNotFound', Error.Message 'The metadata configuration was not found' and Error.BucketName set to the addressed bucket. In that envelope the code and the message are entirely fixed text (the message interpolates nothing), BucketName is the bucket from the request URI, and RequestId/HostId are per-run values. The precondition check is ordered BEFORE payload validation: the request in this recording also carries an out-of-enum SSE algorithm, and AWS still reports the missing configuration rather than the payload fault. The model's own InvalidRequest (client error, httpError 400) documents itself as "A parameter or header in your request isn't valid" — a 400 is the wrong class for a resource that does not exist.
Emulator: the request is refused HTTP 400 with Error.Code 'InvalidRequest' and Error.Message 'Request invalid', and no BucketName member. Replay detail: "status: expected 404, got 400", "$.Error.Code: value_mismatch (expected 'MetadataConfigurationNotFound', got 'InvalidRequest')", "$.Error.Message: value_mismatch (expected 'The metadata configuration was not found', got 'Request invalid')", "$.Error.BucketName: missing".
Why: a client cannot tell 'this bucket has no metadata configuration yet — create one first' from 'your request body is malformed'. The status drives retry and control-flow decisions (404 is a resource state a caller provisions its way out of; 400 says the caller's own request is broken and must be rewritten), the code is what SDK error branches match on, and the missing BucketName removes the only member naming which bucket was at fault in a multi-bucket workflow. Tools asserting AWS's documented refusal see a different error class entirely, and a caller may spend its attempt rewriting a payload that was never the problem.
Fix: the precondition path of UpdateBucketMetadataAnnotationTableConfiguration's handler/validation in services/service-com-amazonaws-s3-amazons3/src/ops/update_bucket_metadata_annotation_table_configuration.rs — the existence of the bucket's metadata configuration must be checked first and, when absent, raise a 404 carrying code MetadataConfigurationNotFound, the fixed message 'The metadata configuration was not found' and the BucketName from the request, ahead of the annotation-payload (SSE algorithm enum) validation that currently answers first.
Traces: s3-metadata-annotation-table-sse-algorithm-enum-refused#task#3.

## Evidence
Fixture s3-metadata-annotation-table-sse-algorithm-enum-refused, step task#3, operation UpdateBucketMetadataAnnotationTableConfiguration, service s3, expected 404 / actual 400.
Expected (recorded AWS): HTTP 404, Error.Code 'MetadataConfigurationNotFound', Error.Message 'The metadata configuration was not found', Error.BucketName = the addressed bucket, with RequestId/HostId shaped-not-asserted.
Actual (emulator): HTTP 400, Error.Code 'InvalidRequest', Error.Message 'Request invalid', no Error.BucketName.
Fixed vs variable: 'MetadataConfigurationNotFound' and the sentence 'The metadata configuration was not found' are fixed text with no interpolation; BucketName is the bucket name taken from the request URI (the recording's 'sim2real-probe-s3-annsse-d87532e5' is a per-run value); RequestId/HostId are per-run and not requirements.
Ordering evidence: the same request also carries an out-of-enum annotation SSE algorithm, yet the recorded AWS answer is the missing-configuration 404 — so the precondition is evaluated before payload validation, which is what the emulator inverts.
Replay cluster key: service=s3|UpdateBucketMetadataAnnotationTableConfiguration|status=404->400|keys=$.Error.BucketName,$.Error.Code,$.Error.Message,status; affected_count 1; stub_path empty and owned_by empty, so nothing already filed carries this step.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture s3-metadata-annotation-table-sse-algorithm-enum-refused through step task#3: a general-purpose bucket is created and NO metadata configuration is created on it, then PUT /{Bucket}?metadataAnnotationTable is sent with an AnnotationTableConfiguration body (whose EncryptionConfiguration carries an out-of-enum SseAlgorithm).
3. Observe HTTP 400 with Error.Code 'InvalidRequest' and Error.Message 'Request invalid' and no Error.BucketName. Expected: HTTP 404 with Error.Code 'MetadataConfigurationNotFound', Error.Message 'The metadata configuration was not found' and Error.BucketName naming the addressed bucket.
4. Equivalent minimal repro: CreateBucket, then immediately call UpdateBucketMetadataAnnotationTableConfiguration with any AnnotationTableConfiguration body — the missing-metadata-configuration 404 must be returned regardless of whether the body would itself validate.
