Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__deadline__ec2.deploy-deadline-license-endpoint-and-metered-product-round-trip-and-delete cloudformation__deadline__ec2.deploy-deadline-metered-product-unsupported-product-id-rejected-and-rolled-back
Issue-Key: deadline|ListAvailableMeteredProducts|NotImplemented
Issue-Commit: c8579b9dcd88123f8ca3912f27732693d31440ec

# Implement deadline ListAvailableMeteredProducts: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `c8579b9dcd88123f8ca3912f27732693d31440ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAvailableMeteredProducts

## Description
`ListAvailableMeteredProducts` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-deadline-deadline/src/ops/list_available_metered_products.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

2 recorded unit(s) fail on their `ListAvailableMeteredProducts` call, so each one unblocks only when `ListAvailableMeteredProducts` works: `cloudformation__deadline__ec2.deploy-deadline-license-endpoint-and-metered-product-round-trip-and-delete`, `cloudformation__deadline__ec2.deploy-deadline-metered-product-unsupported-product-id-rejected-and-rolled-back`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-deadline-deadline/src/ops/list_available_metered_products.rs`. Replaying the corpus, the emulator refused the `ListAvailableMeteredProducts` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListAvailableMeteredProducts operation: operation ListAvailableMeteredProducts is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the deadline emulator
Call ListAvailableMeteredProducts and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
