Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-media-pipelines.create-media-concatenation-pipeline-sink-bucket-without-policy-rejected
Issue-Shape-Id: com.amazonaws.chimesdkmediapipelines#ChimeSDKMediaPipelinesService
Issue-Key: chime-sdk-media-pipelines.create-media-concatenation-pipeline-sink-bucket-without-policy-rejected|run#12|AssertionError|assert without_policy == ("BadRequestException", "The bucket policy does not exist"), (
Issue-Commit: 27ac608296be658d4eee96666349bca639b96a4f

# Implement chime-sdk-media-pipelines CreateMediaConcatenationPipeline: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `27ac608296be658d4eee96666349bca639b96a4f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMediaConcatenationPipeline

## Description
`CreateMediaConcatenationPipeline` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-chimesdkmediapipelines-chimesdkmediapipelinesservice/src/ops/create_media_concatenation_pipeline.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `CreateMediaConcatenationPipeline` call, so each one unblocks only when `CreateMediaConcatenationPipeline` works: `chime-sdk-media-pipelines.create-media-concatenation-pipeline-sink-bucket-without-policy-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-chimesdkmediapipelines-chimesdkmediapipelinesservice/src/ops/create_media_concatenation_pipeline.rs`. Replaying the corpus, the emulator refused the `CreateMediaConcatenationPipeline` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_chime_sdk_media_pipelines_create_media_concatenation_pipeline_sink_bucket_without_policy_rejected.py", line 77, in run
    assert without_policy == ("BadRequestException", "The bucket policy does not exist"), (
           ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: a sink bucket with no policy was refused with ('NotImplemented', 'operation CreateMediaConcatenationPipeline is scaffolded but not implemented in this emulator')

## Steps to Reproduce
Boot the chime-sdk-media-pipelines emulator
Call CreateMediaConcatenationPipeline and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
