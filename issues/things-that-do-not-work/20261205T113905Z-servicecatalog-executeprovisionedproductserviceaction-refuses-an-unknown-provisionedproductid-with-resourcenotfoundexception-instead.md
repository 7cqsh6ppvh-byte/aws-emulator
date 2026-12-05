Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: servicecatalog.execute-service-action-unknown-provisioned-product-rejected
Issue-Shape-Id: com.amazonaws.servicecatalog#AWS242ServiceCatalogService
Issue-Key: servicecatalog.execute-service-action-unknown-provisioned-product-rejected|run#37|AssertionError|assert (code, message) == expected, f"expected {expected!r}, got {(code, message)!r}"
Issue-Commit: 41c94f3a8d1cf126d8526283c768a113011f5281

# ExecuteProvisionedProductServiceAction refuses an unknown ProvisionedProductId with ResourceNotFoundException instead of AWS's ValidationException

> _Note: this issue was identified against the code base at commit `41c94f3a8d1cf126d8526283c768a113011f5281`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteProvisionedProductServiceAction

## Description
Cause 1 of 1: ExecuteProvisionedProductServiceAction classifies a ProvisionedProductId that names no provisioned product in the account as ResourceNotFoundException, where AWS classifies that same refusal as ValidationException. The message text itself already matches; only the error code (and therefore the exception a client catches) diverges.

AWS: recorded behavior only for the error CODE — the Smithy model for ExecuteProvisionedProductServiceAction declares only InvalidParametersException, InvalidStateException and ResourceNotFoundException (all HTTP 400, httpError defaulted), and the service model declares no ValidationException shape; ValidationException is the service-wide AWS JSON error this operation actually uses here. The recording shows a well-formed but non-existent id (matching the modeled Id pattern ^[a-zA-Z0-9_\-]*$ and the pp-<13 base-32 chars> shape, so the refusal is for absence, not format) refused with HTTP 400, error code `ValidationException`, message `Provisioned product not found: <ProvisionedProductId>`. In that message the fixed text is `Provisioned product not found: ` and the variable part is the ProvisionedProductId taken verbatim from the request (the recording's `pp-vqokj52ffl5q2` is just one run's value, not part of the requirement).

Emulator: the same call is refused with error code `ResourceNotFoundException` and message `Provisioned product not found: <ProvisionedProductId>` — correct message, wrong error code/exception shape.

Why: a client that distinguishes "you asked about something that does not exist" (ValidationException, as AWS reports it for this operation) from the other not-found classes catches the wrong exception type: botocore's `ClientError.response["Error"]["Code"]` reads `ResourceNotFoundException`, so a ValidationException branch (and any `except sc.exceptions.?` / code-equality retry or ignore logic written against AWS) never fires, and error handling either crashes or silently falls into a generic handler. Tests and runbooks asserting AWS's code for a ghost provisioned product fail against the emulator.

Fix: the error classification in the operation's handler — the unknown-provisioned-product branch of `handle` in services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/src/ops/execute_provisioned_product_service_action.rs, which routes that case through the file's `not_found(...)` helper (the same helper also serves the unknown-service-action and not-associated cases, which this issue does not change — only the provisioned-product lookup must answer ValidationException). The operation itself is implemented (the stub issue 20261204T001803Z-servicecatalog-executeprovisionedproductserviceaction-stub.md is fixed); this is purely the error code the absent-provisioned-product branch emits. Note the open issue 20261204T230343Z-servicecatalog-executeprovisionedproductserviceaction-does-not-refuse-a-self-service-action.md covers a different cause (the UNDER_CHANGE state refusal) and does not cover this one.

Traces: servicecatalog.execute-service-action-unknown-provisioned-product-rejected.

## Evidence
Check servicecatalog.execute-service-action-unknown-provisioned-product-rejected (mismatch):

AssertionError: expected ('ValidationException', 'Provisioned product not found: pp-vqokj52ffl5q2'), got ('ResourceNotFoundException', 'Provisioned product not found: pp-vqokj52ffl5q2')

Expected (AWS, HTTP 400): Error.Code = ValidationException, Error.Message = "Provisioned product not found: <requested ProvisionedProductId>".
Actual (emulator, HTTP 400): Error.Code = ResourceNotFoundException, same message.

Handler source: services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/src/ops/execute_provisioned_product_service_action.rs lines 183-189 return `not_found(crate::state::not_found_message(KIND_PROVISIONED_PRODUCT, &input.provisioned_product_id))`, and lines 395-402 construct that as `ResourceNotFoundException`.

Smithy (services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/smithy-model/com-amazonaws-servicecatalog-aws242servicecatalogservice.json): ExecuteProvisionedProductServiceAction errors = InvalidParametersException | InvalidStateException | ResourceNotFoundException, each HTTP 400 (defaulted); ProvisionedProductId is required, Id, length 1..100, pattern ^[a-zA-Z0-9_\-]*$. No ValidationException shape is modeled, so the code is grounded in the recording.

## Steps to Reproduce
1. Create a product (CLOUD_FORMATION_TEMPLATE) and a portfolio, associate them, and associate the calling principal with the portfolio.
2. Create an SSM_AUTOMATION self-service action and associate it with the product's provisioning artifact.
3. ProvisionProduct along the product's launch path and wait until the provisioned product is AVAILABLE.
4. Call ExecuteProvisionedProductServiceAction with ServiceActionId = the associated action, a fresh ExecuteToken, and ProvisionedProductId = a made-up id of the same shape (pp- plus 13 characters from [a-z2-7]) that exists in no account state.
5. Inspect the ClientError: AWS gives Error.Code = ValidationException with message "Provisioned product not found: <that id>"; the emulator gives Error.Code = ResourceNotFoundException with the same message.

Replay: servicecatalog.execute-service-action-unknown-provisioned-product-rejected
