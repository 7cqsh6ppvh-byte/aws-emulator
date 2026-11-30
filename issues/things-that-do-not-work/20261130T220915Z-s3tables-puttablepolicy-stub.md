Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3tables.deploy-table-via-cloudformation-then-policy-enforced
Issue-Shape-Id: com.amazonaws.s3tables#S3TableBuckets
Issue-Key: s3tables|PutTablePolicy|NotImplemented
Issue-Commit: 73fec43205ecca21b147bb0ebb2509d3b4f4091d

# Implement s3tables PutTablePolicy: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `73fec43205ecca21b147bb0ebb2509d3b4f4091d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTablePolicy

## Description
`PutTablePolicy` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/put_table_policy.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `PutTablePolicy` call, so each one unblocks only when `PutTablePolicy` works: `s3tables.deploy-table-via-cloudformation-then-policy-enforced`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-s3tables-s3tablebuckets/src/ops/put_table_policy.rs`. Replaying the corpus, the emulator refused the `PutTablePolicy` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the PutTablePolicy operation: operation PutTablePolicy is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the s3tables emulator
Call PutTablePolicy and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
