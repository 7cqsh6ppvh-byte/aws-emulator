Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: servicecatalog.service-action-rejected-while-provisioned-product-under-change
Issue-Shape-Id: com.amazonaws.servicecatalog#AWS242ServiceCatalogService
Issue-Key: servicecatalog.service-action-rejected-while-provisioned-product-under-change|run#43|AssertionError|assert code == "ValidationException", (
Issue-Commit: fa6ee489a523c03184216b14a3b168d38ed223c0

# ExecuteProvisionedProductServiceAction does not refuse a self-service action on an UNDER_CHANGE provisioned product (answers NotImplemented)

> _Note: this issue was identified against the code base at commit `fa6ee489a523c03184216b14a3b168d38ed223c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteProvisionedProductServiceAction

## Description
Cause 1 of 1: Service Catalog's self-service-action execution path has no state-aware behavior at all — both the refusal while the provisioned product is UNDER_CHANGE and the accepted execution once it is AVAILABLE answer the scaffold's NotImplemented. Failing check: servicecatalog.service-action-rejected-while-provisioned-product-under-change.

Related, but NOT covering this check: open issue 20261204T001803Z-servicecatalog-executeprovisionedproductserviceaction-stub.md asks for the operation to be implemented, but its Issue-Trace-Ids carries only servicecatalog.execute-service-action-not-associated-with-artifact-rejected, so the UNDER_CHANGE rejection class and the accepted-execution contract below are not recorded anywhere and would not be re-replayed by a fixer closing that issue.

AWS: a self-service action executed against a provisioned product whose Status is UNDER_CHANGE is refused with HTTP 400 and error code 'ValidationException', message 'Can't execute action <...> because it's still under change or its status does not allow Actions.' — the fixed text is the prefix "Can't execute action " and the suffix " because it's still under change or its status does not allow Actions."; the part between them is a value taken from the request/state (the action being executed), never a literal from one run. Smithy: ExecuteProvisionedProductServiceAction input requires ProvisionedProductId, ServiceActionId and ExecuteToken (Id @length 1..100 @pattern ^[a-zA-Z0-9_\-]*$); its modeled errors are InvalidParametersException, InvalidStateException and ResourceNotFoundException, all httpError 400 — 'ValidationException' is not in the model, so for the code/message this is recorded behavior only. The refusal is also side-effect free: the product stays UNDER_CHANGE and its ListRecordHistory keeps only the PROVISION_PRODUCT record (no EXECUTE_PROVISIONED_PRODUCT_ACTION row). Once the product settles to AVAILABLE, the identical request succeeds and returns RecordDetail with RecordType 'EXECUTE_PROVISIONED_PRODUCT_ACTION' and a RecordId of the form rec-<13 lowercase alphanumerics>; the record settles SUCCEEDED, its RecordOutputs carry ProvisionedProductActionId = the executed ServiceActionId, the SSM_AUTOMATION runbook runs exactly once to Success, and a TARGET-typed runbook parameter resolves to the physical id of the targeted stack resource. Exactly one EXECUTE_PROVISIONED_PRODUCT_ACTION record exists afterwards.

Emulator: the call answers error code 'NotImplemented' with message 'operation ExecuteProvisionedProductServiceAction is scaffolded but not implemented in this emulator' (HTTP 501) and persists nothing, so the check fails at the first assertion: "executing the action on an UNDER_CHANGE product answered code 'NotImplemented'". Every assertion past it (no-op semantics of the refusal, the accepted record, the runbook run, the record history) is unreachable.

Why: a client that gates a self-service action on the product's lifecycle sees an unmodeled 'NotImplemented' instead of the modeled 400/ValidationException, so its error handling never matches; and because no record is ever opened, nothing that drives work off EXECUTE_PROVISIONED_PRODUCT_ACTION records (or off the SSM Automation execution the action launches) can run against the emulator.

Fix: the ExecuteProvisionedProductServiceAction handler, its state-guard validation (refuse when the provisioned product's Status is not one that allows actions) and the record/state writes that back the accepted path and ListRecordHistory.

Traces: servicecatalog.service-action-rejected-while-provisioned-product-under-change.

## Evidence
Check servicecatalog.service-action-rejected-while-provisioned-product-under-change [mismatch]:

  File "check_servicecatalog_service_action_rejected_while_provisioned_product_under_change.py", line 246, in run
    assert code == "ValidationException", (
  AssertionError: executing the action on an UNDER_CHANGE product answered code 'NotImplemented'

Expected (AWS): HTTP 400, Error.Code 'ValidationException', Error.Message starting with "Can't execute action " and ending with " because it's still under change or its status does not allow Actions."; the product remains UNDER_CHANGE and ListRecordHistory for it holds only its PROVISION_PRODUCT record.
Actual (emulator): HTTP 501, Error.Code 'NotImplemented', Error.Message 'operation ExecuteProvisionedProductServiceAction is scaffolded but not implemented in this emulator'.

Also unverifiable because of the same refusal (the accepted path after the product becomes AVAILABLE): RecordDetail.RecordType == 'EXECUTE_PROVISIONED_PRODUCT_ACTION', RecordId matching rec-[a-z0-9]{13}, record Status SUCCEEDED, RecordOutputs['ProvisionedProductActionId'] == the ServiceActionId, exactly one Success Automation execution of the action's runbook, and a TARGET parameter resolved to the targeted resource's physical id.

Smithy (com.amazonaws.servicecatalog#AWS242ServiceCatalogService): ExecuteProvisionedProductServiceAction errors = InvalidParametersException, InvalidStateException, ResourceNotFoundException (httpError 400 each); 'ValidationException' is unmodeled — recorded behavior only.

## Steps to Reproduce
1. Boot the emulator and create a Service Catalog product whose provisioning artifact template holds at an AWS::CloudFormation::WaitCondition, a portfolio, associate the product and a launch principal, and create an SSM_AUTOMATION service action associated with the provisioning artifact.
2. ProvisionProduct the product; while its CloudFormation stack is still waiting on the WaitCondition, confirm DescribeProvisionedProduct reports Status 'UNDER_CHANGE'.
3. Call ExecuteProvisionedProductServiceAction(ProvisionedProductId=<pp-id>, ServiceActionId=<act-id>, ExecuteToken=<uuid>).
4. Observe HTTP 501 / Error.Code 'NotImplemented' instead of HTTP 400 / 'ValidationException' with the "...because it's still under change or its status does not allow Actions." message, and no record history entry either way.
5. Signal the WaitCondition, wait for the product to reach AVAILABLE, and repeat the same call: it is still refused with 'NotImplemented' instead of opening an EXECUTE_PROVISIONED_PRODUCT_ACTION record.
6. Replay: servicecatalog.service-action-rejected-while-provisioned-product-under-change.
