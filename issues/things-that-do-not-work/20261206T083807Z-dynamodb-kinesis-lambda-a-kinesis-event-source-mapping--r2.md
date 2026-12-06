Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__kinesis__lambda.xsvc-lambda-2-kinesis-esm-retry-exhaustion-drops-poison-batch-after-two-attempts
Issue-Key: dynamodb__kinesis__lambda.xsvc-lambda-2-kinesis-esm-retry-exhaustion-drops-poison-batch-after-two-attempts|_poll_until#15|Timeout|time.sleep(interval_s)
Issue-Commit: 4244e46840969813395df9c98c44f62e48170853

# dynamodb__kinesis__lambda: a Kinesis event source mapping never exhausts its retries on a poison batch, so the drop and the later records never happen

> _Note: this issue was identified against the code base at commit `4244e46840969813395df9c98c44f62e48170853`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: a Kinesis event source mapping configured with MaximumRetryAttempts=1 never reaches retry exhaustion, so the poison batch is neither dropped nor followed by the records written after it.
AWS: recorded behavior only (the Smithy model states the knobs — CreateEventSourceMapping carries MaximumRetryAttempts, MaximumRecordAgeInSeconds and BisectBatchOnFunctionError — but not the delivery semantics). The recording expects a failing batch to be attempted exactly MaximumRetryAttempts+1 times (here 2), then dropped, after which the shard advances and the records written after the first failed attempt are processed exactly once; MaximumRecordAgeInSeconds is set far beyond the run so the retry bound is the one that fires.
Emulator: the check never reaches that state at all — the replay ends with "Error: Check timed out after 60.0s". No attempt accounting, no drop and no post-poison delivery is observed inside the run budget. Hypothesis: the mapping either never delivers the batch or retries it without the configured bound, so the shard never advances past the poison record.
Why: a client relying on poison-pill handling sees a stream wedged forever — every record behind the failing batch is never delivered, and the bounded-retry contract that makes a Kinesis ESM usable is absent.
Fix: the Kinesis event-source-mapping poller's per-batch attempt accounting and its drop/advance path in the ESM state machine (the same component that must honour MaximumRetryAttempts and MaximumRecordAgeInSeconds).
Traces: dynamodb__kinesis__lambda.xsvc-lambda-2-kinesis-esm-retry-exhaustion-drops-poison-batch-after-two-attempts. The open issue 20261029T180026Z-dynamodb-kinesis-lambda-event-source-mappings-are-created-for-non-existent.md owns the other two failing checks in this group but does not carry this one's replay key.

## Evidence
Expected: the poison batch attempted twice (MaximumRetryAttempts=1), then dropped, with the records written after the first failed attempt each processed exactly once.
Actual: the replay never gets there — "Error: Check timed out after 60.0s" for dynamodb__kinesis__lambda.xsvc-lambda-2-kinesis-esm-retry-exhaustion-drops-poison-batch-after-two-attempts. (The sibling check xsvc-lambda-2-kinesis-esm-bisect-isolates-poison-and-processes-others-once also fails, under the open issue named above.)

## Steps to Reproduce
1. Build and boot the emulator and replay the behavioral suite.
2. Create a Kinesis stream and a function whose handler fails on one designated record.
3. CreateEventSourceMapping for the stream with MaximumRetryAttempts=1 and MaximumRecordAgeInSeconds=3600.
4. Put a batch of three records containing the poison record, wait for the first failed attempt, then put three more records.
5. Observe how many times the poison batch is attempted, whether it is dropped after two attempts, and whether the later records are delivered exactly once.
6. Re-replay dynamodb__kinesis__lambda.xsvc-lambda-2-kinesis-esm-retry-exhaustion-drops-poison-batch-after-two-attempts to confirm.
