Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: servicecatalog.provision-name-reserved-by-plan-rejected
Issue-Shape-Id: com.amazonaws.servicecatalog#AWS242ServiceCatalogService
Issue-Key: servicecatalog.provision-name-reserved-by-plan-rejected|run#35|AssertionError|assert code == "InvalidParametersException", (
Issue-Commit: 30b1d90297c61272e81abdea60ecb0297d73a280

# ProvisionProduct refuses a name reserved by a provisioned product plan with DuplicateResourceException instead of InvalidParametersException ("A stack named <name> already exists.")

> _Note: this issue was identified against the code base at commit `30b1d90297c61272e81abdea60ecb0297d73a280`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ProvisionProduct

## Description
Cause 1 of 1: ProvisionProduct uses the wrong error class, and the wrong message, when the requested ProvisionedProductName is already held by a CREATE_SUCCESS provisioned product plan (the pp- record CreateProvisionedProductPlan returns as ProvisionProductId).

AWS: Smithy model com-amazonaws-servicecatalog-aws242servicecatalogservice: ProvisionProduct declares exactly three errors — DuplicateResourceException ("The specified resource is a duplicate."), InvalidParametersException ("One or more parameters provided to the operation are not valid.") and ResourceNotFoundException, all HTTP 400. CreateProvisionedProductPlan returns a ProvisionProductId (pp-<13>) that reserves the ProvisionedProductName; for recorded behavior only, provisioning that same name directly while the plan still exists is refused with HTTP 400, error code InvalidParametersException, and a message whose FIXED text is the template "A stack named " + <name> + " already exists." — the only variable part is <name>, the ProvisionedProductName taken verbatim from the request (the check asserts message.startswith('A stack named ') and message.endswith(' already exists.') and that the request's name appears in it). The refusal is a name/stack-collision report from the underlying CloudFormation stack the plan reserved, not a duplicate-resource report, which is why AWS classifies it under InvalidParametersException. Once the plan is deleted the identical ProvisionProduct request succeeds, and before the deletion DescribeProvisionedProduct(Name=<name>) still resolves to the plan's own ProvisionProductId.

Emulator: the same ProvisionProduct call is refused with error code 'DuplicateResourceException'. The check asserts the code first, so the message text is not yet observed for this path; the code alone diverges, and whatever message accompanies DuplicateResourceException is not AWS's "A stack named <name> already exists." sentence.

Why: a client distinguishes these two classes. InvalidParametersException on this path tells the caller the NAME is taken by an in-flight plan — a condition it clears by deleting or executing the plan and retrying the identical request; its message is parsed for the colliding stack name. DuplicateResourceException is the code AWS uses for a genuinely duplicate resource, so retry/cleanup logic keyed on it takes the wrong branch (or treats the launch as already done) and never releases the plan, and any handler matching the "A stack named ... already exists." sentence sees no match at all.

Fix: the ProvisionProduct handler's name-collision check in the servicecatalog crate (services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice) must separate the two cases: a name held by a provisioned product PLAN reservation raises InvalidParametersException with the message template above (name interpolated from the request), while a name held by an existing provisioned product keeps DuplicateResourceException. The plan reservation must also stay visible to DescribeProvisionedProduct(Name=...) as the plan's own ProvisionProductId until the plan is deleted, and must be released on plan deletion so the retry succeeds.

Note: the open issue 20261029T191224Z-servicecatalog-service-catalog-portfolio-and-product-operations-diverge-from.md covers portfolio/product error messages and metadata; it does not cover the ProvisionProduct/plan name-reservation path, so it does not own this cause.

## Evidence
Failing check: servicecatalog.provision-name-reserved-by-plan-rejected [mismatch]

Assertion from the replay:
  File "check_servicecatalog_provision_name_reserved_by_plan_rejected.py", line 178, in run
    assert code == "InvalidParametersException", (
  AssertionError: provisioning the name a plan holds answered code 'DuplicateResourceException'

Expected (AWS): HTTP 400, Error.Code = "InvalidParametersException", Error.Message = "A stack named <ProvisionedProductName> already exists." — fixed text "A stack named " / " already exists.", variable part the ProvisionedProductName from the ProvisionProduct request.
Actual (emulator): HTTP 400 with Error.Code = "DuplicateResourceException".

Model citation: Smithy ProvisionProduct errors = [DuplicateResourceException, InvalidParametersException, ResourceNotFoundException] (all client, httpError 400); InvalidParametersException doc "One or more parameters provided to the operation are not valid."; DuplicateResourceException doc "The specified resource is a duplicate.". CreateProvisionedProductPlan output carries ProvisionProductId (Id) and ProvisionedProductName.

## Steps to Reproduce
1. Create an S3 object holding a minimal CloudFormation template and CreateProduct with ProvisioningArtifactParameters.Info.LoadTemplateFromURL pointing at it; CreatePortfolio, AssociateProductWithPortfolio, AssociatePrincipalWithPortfolio, then ListLaunchPaths to get PathId.
2. CreateProvisionedProductPlan(PlanName=<plan>, PlanType="CLOUDFORMATION", PathId, ProductId, ProvisioningArtifactId, ProvisionedProductName=<name>, IdempotencyToken=<uuid>); note the returned PlanId (plan-<13>) and ProvisionProductId (pp-<13>). Poll DescribeProvisionedProductPlan until Status == "CREATE_SUCCESS".
3. Call ProvisionProduct(ProductId, ProvisioningArtifactId, PathId, ProvisionedProductName=<name>, ProvisionToken=<uuid>).
   Expected: ClientError with Code "InvalidParametersException" and Message "A stack named <name> already exists.".
   Observed: ClientError with Code "DuplicateResourceException".
4. DescribeProvisionedProduct(Name=<name>) should resolve to the plan's ProvisionProductId from step 2.
5. DeleteProvisionedProductPlan(PlanId) and poll until it is gone, then repeat step 3: the identical request must now be accepted and return a RecordDetail with a pp-<13> ProvisionedProductId.

Replay: run_behavioral_suite and re-run check servicecatalog.provision-name-reserved-by-plan-rejected.
