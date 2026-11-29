Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: comprehend.batch-detect-targeted-sentiment-counts-member-size-in-utf8-bytes-rejected comprehend.batch-detect-targeted-sentiment-results-follow-documents-across-reorder
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|BatchDetectTargetedSentiment|NotImplemented
Issue-Commit: 1c72814831f44db89d7179343f869a19df68fe6f

# Implement comprehend BatchDetectTargetedSentiment: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `1c72814831f44db89d7179343f869a19df68fe6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDetectTargetedSentiment

## Description
`BatchDetectTargetedSentiment` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-comprehend-comprehend-20171127/src/ops/batch_detect_targeted_sentiment.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

2 recorded unit(s) fail on their `BatchDetectTargetedSentiment` call, so each one unblocks only when `BatchDetectTargetedSentiment` works: `comprehend.batch-detect-targeted-sentiment-counts-member-size-in-utf8-bytes-rejected`, `comprehend.batch-detect-targeted-sentiment-results-follow-documents-across-reorder`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-comprehend-comprehend-20171127/src/ops/batch_detect_targeted_sentiment.rs`. Replaying the corpus, the emulator refused the `BatchDetectTargetedSentiment` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the BatchDetectTargetedSentiment operation: operation BatchDetectTargetedSentiment is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the comprehend emulator
Call BatchDetectTargetedSentiment and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
