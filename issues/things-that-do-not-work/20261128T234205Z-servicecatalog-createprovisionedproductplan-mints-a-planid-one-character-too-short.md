Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: servicecatalog.execute-plan-again-rejected-after-plan-executed
Issue-Shape-Id: com.amazonaws.servicecatalog#AWS242ServiceCatalogService
Issue-Key: servicecatalog.execute-plan-again-rejected-after-plan-executed|run#25|AssertionError|assert re.fullmatch(r"plan-[a-z0-9]{13}", plan_id), (
Issue-Commit: 0d81c5239850955747c083e71821fbe804944907

# CreateProvisionedProductPlan mints a PlanId one character too short (plan-<12> instead of plan-<13>), blocking plan execution checks

> _Note: this issue was identified against the code base at commit `0d81c5239850955747c083e71821fbe804944907`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateProvisionedProductPlan

## Description
One net-new root cause in the emulated AWS Service Catalog service (sdkId servicecatalog, crate service-com-amazonaws-servicecatalog-aws242servicecatalogservice), reached by one behavioral check.

Cause 1 of 1: the PlanId that CreateProvisionedProductPlan returns is one character too short for the shape AWS's Service Catalog plan ids have, so a client that validates or parses a plan id against AWS's shape rejects every plan the emulator creates. Failing check id: servicecatalog.execute-plan-again-rejected-after-plan-executed.

AWS: recorded behavior only for the SHAPE. Smithy: CreateProvisionedProductPlan.PlanId (and ProvisionProductId) target com.amazonaws.servicecatalog#Id = string, @length 1..100, @pattern ^[a-zA-Z0-9_\-]*$ — so the model constrains the id only loosely and does not state its shape. The recorded AWS behavior is that a Service Catalog plan id is the fixed type prefix `plan`, a dash, and exactly THIRTEEN lowercase alphanumeric characters — `plan-[a-z0-9]{13}`, 18 characters total — and the planned provisioned-product id is `pp-[a-z0-9]{13}` and the execution record id is `rec-[a-z0-9]{13}` by the same rule. The fixed part of the template is the prefix, the dash and the LENGTH of the random part; the 13 characters themselves are random per call and no single recorded id value is a requirement.

Emulator: CreateProvisionedProductPlan returns a PlanId of `plan-` plus only TWELVE characters — 17 characters total — so the check fails with `AssertionError: the new plan id is 17 characters and not of the form plan-<13>` on the PlanId read from the CreateProvisionedProductPlan reply. The check aborts there, before it can reach the behavior it exists to verify (that executing an already-executed plan is refused with InvalidParametersException / "Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS" and opens no second provisioning record), so that refusal is still unverified against the emulator.

Why: a client that pattern-matches, length-checks, fixed-width-stores or round-trips a Service Catalog plan id against AWS's shape rejects every id the emulator mints even though the create succeeded — any regex, schema or database column written against real plan ids fails. The same one-character shortfall applies to the pp- and rec- ids the same flow returns, so a caller that keys state by minted id sees ids of a width AWS never emits throughout the plan lifecycle.

Fix: the shared id-minting routine in this service's state (the `mint_id` helper and the 12-character encoder it calls, reached from the `next_*_id` methods behind the plan, provisioned-product and record ids) must emit 13 characters after the prefix instead of 12; the CreateProvisionedProductPlan handler mints through that routine and needs no logic change of its own. Note: the open issue 20261127T111818Z-servicecatalog-service-catalog-minted-ids-have-the-wrong-shape.md describes the same minting routine from CreateProduct's `prod-` id (and additionally asserts a base-32 [a-z2-7] alphabet); it does NOT carry this check's replay key, and this check asserts the plan id specifically, with alphabet [a-z0-9]. Whoever fixes either must satisfy both: 13 characters after the prefix, for every id kind, including PlanId.

Traces: servicecatalog.execute-plan-again-rejected-after-plan-executed (verdict mismatch; aborts at the PlanId assertion in its plan-creation step).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replay against the built emulator: 14/29 passed (48.3%); under the service heading `### servicecatalog`, 9/16 (56%) with 7 failed. Six of those seven are marked ALREADY FILED or OWNED; this one carries no marker:

  [mismatch] servicecatalog.execute-plan-again-rejected-after-plan-executed
    File "check_servicecatalog_execute_plan_again_rejected_after_plan_executed.py", line 166, in run
      assert re.fullmatch(r"plan-[a-z0-9]{13}", plan_id), (
          f"the new plan id is {len(plan_id)} characters and not of the form plan-<13>")
    AssertionError: the new plan id is 17 characters and not of the form plan-<13>

Expected: PlanId matches `plan-[a-z0-9]{13}` (18 characters: the fixed prefix `plan-` plus 13 random lowercase alphanumeric characters).
Actual: PlanId is 17 characters, i.e. `plan-` plus only 12 characters.

The value asserted comes straight from the reply of
  sc.create_provisioned_product_plan(PlanName=..., PlanType='CLOUDFORMATION', PathId=..., ProductId=..., ProvisioningArtifactId=..., ProvisionedProductName=..., IdempotencyToken=..., ProvisioningParameters=[{'Key':'Colour','Value':'amber'}])['PlanId']
and the same check asserts `pp-[a-z0-9]{13}` for ProvisionProductId and `rec-[a-z0-9]{13}` for the execution RecordDetail.RecordId by the same rule.

Model evidence (services/service-com-amazonaws-servicecatalog-aws242servicecatalogservice/smithy-model/com-amazonaws-servicecatalog-aws242servicecatalogservice.json): CreateProvisionedProductPlanOutput.PlanId and .ProvisionProductId both target com.amazonaws.servicecatalog#Id (string, @length 1..100, @pattern ^[a-zA-Z0-9_\-]*$). The model therefore does not state the 13-character shape; it is recorded AWS behavior, which the emulator's 12 characters violate on length.

Downstream, still unverified because the check aborts: executing the plan a second time after it reads EXECUTE_SUCCESS must be refused with error code InvalidParametersException and message "Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS" (fixed text apart from the plan's current state, which is taken from emulator state), and the provisioned product's record history must be unchanged.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator (servicecatalog is stood up: get_bootstrap_status() reports service-com-amazonaws-servicecatalog-aws242servicecatalogservice under bootstrapped and pending is empty).
2. Create a product (CreateProduct with ProductType='CLOUD_FORMATION_TEMPLATE' and ProvisioningArtifactParameters.Info.LoadTemplateFromURL pointing at any CloudFormation template object), create a portfolio, AssociateProductWithPortfolio, AssociatePrincipalWithPortfolio for a launching role, and read a launch path with ListLaunchPaths.
3. Call CreateProvisionedProductPlan with PlanName=<unique>, PlanType='CLOUDFORMATION', the PathId, ProductId, ProvisioningArtifactId, a fresh ProvisionedProductName and IdempotencyToken, and ProvisioningParameters=[{'Key':'Colour','Value':'amber'}].
4. Read PlanId from the response: it is 17 characters (`plan-` + 12), so re.fullmatch(r'plan-[a-z0-9]{13}', plan_id) is None against the emulator and matches against AWS. ProvisionProductId shows the same one-character shortfall for `pp-`, as does a subsequent ExecuteProvisionedProductPlan's RecordDetail.RecordId for `rec-`.
5. Re-replay servicecatalog.execute-plan-again-rejected-after-plan-executed to confirm a fix; it currently stops at the PlanId assertion, so the second-execution refusal (InvalidParametersException, "Cannot execute ProvisionProduct Plan. Plan is in Invalid State EXECUTE_SUCCESS") and the unchanged record history it checks afterwards are still unexercised.
