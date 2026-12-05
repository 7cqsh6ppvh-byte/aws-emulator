Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: servicecatalog.execute-service-action-not-associated-with-artifact-rejected
Issue-Shape-Id: com.amazonaws.servicecatalog#AWS242ServiceCatalogService
Issue-Key: servicecatalog.execute-service-action-not-associated-with-artifact-rejected|run#33|AssertionError|assert (code, message) == expected, f"expected {expected!r}, got {(code, message)!r}"
Issue-Commit: debde4cb60c8c4d647fd3380580b9a00e975ab3c

# Implement servicecatalog ExecuteProvisionedProductServiceAction: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `debde4cb60c8c4d647fd3380580b9a00e975ab3c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteProvisionedProductServiceAction

## Description
`ExecuteProvisionedProductServiceAction` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/src/ops/execute_provisioned_product_service_action.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

1 recorded unit(s) fail on their `ExecuteProvisionedProductServiceAction` call, so each one unblocks only when `ExecuteProvisionedProductServiceAction` works: `servicecatalog.execute-service-action-not-associated-with-artifact-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/src/ops/execute_provisioned_product_service_action.rs`. Replaying the corpus, the emulator refused the `ExecuteProvisionedProductServiceAction` call: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
                                              ^^^^^^^
  File "check_servicecatalog_execute_service_action_not_associated_with_artifact_rejected.py", line 256, in run
    assert (code, message) == expected, f"expected {expected!r}, got {(code, message)!r}"
           ^^^^^^^^^^^^^^^^^^^^^^^^^^^
AssertionError: expected ('ResourceNotFoundException', 'ServiceAction: act-idfjpimeb23ss is not associated with ProvisionedProduct pp-4uacajyhxmeql'), got ('NotImplemented', 'operation ExecuteProvisionedProductServiceAction is scaffolded but not implemented in this emulator')

## Steps to Reproduce
Boot the servicecatalog emulator
Call ExecuteProvisionedProductServiceAction and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
