Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: servicecatalog.execute-plan-already-executed-rejected servicecatalog.execute-plan-again-rejected-after-plan-executed
Issue-Shape-Id: com.amazonaws.servicecatalog#AWS242ServiceCatalogService
Issue-Key: servicecatalog.execute-plan-already-executed-rejected|run#22|AssertionError|assert (code, message) == expected, f"expected {expected!r}, got {(code, message)!r}"
Issue-Key: servicecatalog.execute-plan-again-rejected-after-plan-executed|run#49|AssertionError|assert again == ("InvalidParametersException",
Issue-Commit: 50b219283689a7b37f622dc15ffaa3b4ceca686d

# ExecuteProvisionedProductPlan refuses an already-executed plan with InvalidStateException instead of AWS's InvalidParametersException

> _Note: this issue was identified against the code base at commit `50b219283689a7b37f622dc15ffaa3b4ceca686d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ExecuteProvisionedProductPlan

## Description
Cause 1 of 1: ExecuteProvisionedProductPlan picks the wrong modeled error shape, and the wrong message wording, when the plan named by PlanId has already been executed.

AWS: Smithy (services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/smithy-model/com-amazonaws-servicecatalog-aws242servicecatalogservice.json) models ExecuteProvisionedProductPlan with errors InvalidParametersException, InvalidStateException and ResourceNotFoundException, all client errors at HTTP 400. The recorded AWS behavior for re-executing a plan that already carries an execution is HTTP 400 with error code `InvalidParametersException` and message `Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS`. In that message the fixed text is `Cannot execute ProvisionProduct Plan. Plan is in Invalid State ` followed by the plan's current ProvisionedProductPlanStatus taken from service state (`EXECUTE_SUCCESS` in both recordings); no plan id, no trailing period, and no 'must be in status ...' clause. The model says nothing further about which of the two error shapes covers which state, so this is recorded behavior only: AWS answers InvalidParametersException for an already-executed plan.

Emulator: answers error code `InvalidStateException` with message `Plan plan-4uacajyhxmeql cannot be executed in status EXECUTE_SUCCESS: the plan must be in status CREATE_SUCCESS.` — a different error code, and a message whose fixed text (`Plan <id> cannot be executed in status <status>: the plan must be in status CREATE_SUCCESS.`) is not AWS's wording at all; it additionally interpolates the plan id, which AWS's message does not contain.

Why: a client that keys retry/branch logic on the error code sees InvalidStateException (a transient-looking 'resource is busy, retry later' condition per its own modeled doc) where AWS reports InvalidParametersException (a permanent caller error). Idempotent-execute wrappers and CDK/Terraform-style reconcilers therefore retry a plan that can never succeed, or surface the wrong failure class; code matching on AWS's message text does not match either.

Fix: the error selection and message construction in the already-executed branch of the ExecuteProvisionedProductPlan handler — the `plan.execution.is_some()` paths must raise the InvalidParametersException variant with AWS's sentence rather than the shared `invalid_state`/`not_executable` helpers. The helper wording is shared with the other non-executable statuses, so it should be split so the already-executed case gets its own code and sentence.

Traces: servicecatalog.execute-plan-already-executed-rejected (expected ('InvalidParametersException', 'Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS'), got ('InvalidStateException', 'Plan plan-... cannot be executed in status EXECUTE_SUCCESS: the plan must be in status CREATE_SUCCESS.')); servicecatalog.execute-plan-again-rejected-after-plan-executed (same divergence after a successful provisioning execution of the plan).

## Evidence
Expected (AWS, both checks): HTTP 400, Error.Code = InvalidParametersException, Error.Message = "Cannot execute ProvisionProduct Plan. Plan is in Invalid State <plan status>" (fixed text + the plan's current status from state; recorded as EXECUTE_SUCCESS).

Actual (emulator, both checks): HTTP 400, Error.Code = InvalidStateException, Error.Message = "Plan <planId> cannot be executed in status <status>: the plan must be in status CREATE_SUCCESS."

Suite output:
- servicecatalog.execute-plan-already-executed-rejected: AssertionError: expected ('InvalidParametersException', 'Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS'), got ('InvalidStateException', 'Plan plan-4uacajyhxmeql cannot be executed in status EXECUTE_SUCCESS: the plan must be in status CREATE_SUCCESS.')
- servicecatalog.execute-plan-again-rejected-after-plan-executed: AssertionError: executing the already executed plan answered ('InvalidStateException', 'Plan plan-4uacajyhxmeql cannot be executed in status EXECUTE_SUCCESS: the plan must be in status CREATE_SUCCESS.')

Code path: services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/src/ops/execute_provisioned_product_plan.rs lines 178-190 and 221-230 return `invalid_state(not_executable(...))`; `invalid_state` (line 410) constructs InvalidStateException and `not_executable` (line 421) builds the diverging sentence.

## Steps to Reproduce
1. Create a product/portfolio and a provisioned product plan (CreateProvisionedProductPlan) and wait for it to reach CREATE_SUCCESS.
2. Call ExecuteProvisionedProductPlan(PlanId=<plan>, IdempotencyToken=<uuid-1>) and wait for the resulting record to reach SUCCEEDED and the plan to report EXECUTE_SUCCESS.
3. Call ExecuteProvisionedProductPlan(PlanId=<plan>, IdempotencyToken=<uuid-2>) (a NEW idempotency token, so the idempotent-replay path is not taken).
4. Observe the error code and message: AWS answers InvalidParametersException / "Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS"; the emulator answers InvalidStateException with its own sentence.
