Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: neptunedata.ml-job-unknown-id-rejected-by-get-and-cancel
Issue-Shape-Id: com.amazonaws.neptunedata#AmazonNeptuneDataplane
Issue-Key: neptunedata|ListMLDataProcessingJobs|NotImplemented
Issue-Commit: 973925b793e140d687eb47771c58d3b162cfb59d

# Implement neptunedata ListMLDataProcessingJobs: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `973925b793e140d687eb47771c58d3b162cfb59d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListMLDataProcessingJobs

## Description
`ListMLDataProcessingJobs` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/list_ml_data_processing_jobs.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `ListMLDataProcessingJobs` call, so each one unblocks only when `ListMLDataProcessingJobs` works: `neptunedata.ml-job-unknown-id-rejected-by-get-and-cancel`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-neptunedata-amazonneptunedataplane/src/ops/list_ml_data_processing_jobs.rs`. Replaying the corpus, the emulator refused the `ListMLDataProcessingJobs` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListMLDataProcessingJobs operation: operation ListMLDataProcessingJobs is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the neptunedata emulator
Call ListMLDataProcessingJobs and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
