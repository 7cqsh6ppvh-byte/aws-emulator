Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: marketplace-deployment.put-deployment-parameter-tags-exceed-max-rejected
Issue-Shape-Id: com.amazonaws.marketplacedeployment#AWSMPDeploymentParametersService
Issue-Key: marketplace-deployment.put-deployment-parameter-tags-exceed-max-rejected|run#5|AssertionError|assert control_message == (
Issue-Commit: cc7126ec2bc02db39f3fc93eee6730af50729bc7

# PutDeploymentParameter unresolved-target 404 blames ProductId where this recording blames AgreementId, masking the 51-tag BadRequestException

> _Note: this issue was identified against the code base at commit `cc7126ec2bc02db39f3fc93eee6730af50729bc7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutDeploymentParameter

## Description
REOPENS 20261126T125655Z-marketplace-deployment-putdeploymentparameter-blames-productid-instead-of-agreementid-in-resourcenotfoundexception.md: its fix left the call refused. That resolved issue carries this exact check id (marketplace-deployment.put-deployment-parameter-tags-exceed-max-rejected) and this exact refusal, and the check still fails on it: the unresolved-target 404 of PutDeploymentParameter names ProductId where this recording names AgreementId, so the tag-count refusal the check exists to verify is still never reached. This is not a new defect; it is the same member-precedence decision oscillating (see also the fixed 20261106T210945Z, 20261115T000840Z and 20261118T000000Z, and the still-open 20261129T075031Z-marketplace-deployment-putdeploymentparameter-blames-agreementid-where-four-recordings-blame-productid.md, which demands the OPPOSITE member for four OTHER checks and does not carry this check's replay key).

One cause.

Cause 1 of 1: the ResourceNotFoundException message for a PutDeploymentParameter whose (catalog, productId, agreementId) write target is not held names the wrong input member when NEITHER the product nor the agreement resolves. Failing check: marketplace-deployment.put-deployment-parameter-tags-exceed-max-rejected.

AWS: Smithy (services/service-com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice/smithy-model/com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice.json): PutDeploymentParameter is POST /catalogs/{catalog}/products/{productId}/deployment-parameters, catalog and productId are @httpLabel @required (catalog @length 1..64 @pattern ^[a-zA-Z_-]+$, productId @length 1..64 @pattern ^[A-Za-z0-9_/-]+$), agreementId is a @required BODY member, deploymentParameter is @required, tags is TagsMap @length max 50; modelled errors include ResourceNotFoundException (errorKind client, @httpError 404) and ValidationException (@httpError 400). The model fixes the status and the code but says NOTHING about which target segment a 404 blames, so the member choice is recorded behavior only. Message anatomy, agreed by every recording of this service: the fixed text is "<Member>: Request references a resource which does not exist." and the only variable part is <Member>, the PascalCase name of the input member reported unresolved — no request value (productId, agreementId, catalog) and no per-run value appears in it, so no literal id from any single run is part of the requirement. For THIS recording — catalog "AWSMarketplace", a freshly generated never-provisioned productId AND a freshly generated never-provisioned agreementId, deploymentParameter {name: <pattern-valid unique>, secretString: "s3cr3t-value-1"}, tags {"one-tag": "under-the-limit"} — AWS answers HTTP 404, code ResourceNotFoundException, message "AgreementId: Request references a resource which does not exist." Hypothesis: the agreement is what grants the write, so it is resolved and blamed first; products are not independently resolvable resources of this API.

Emulator: same 404 and same ResourceNotFoundException code, but message "ProductId: Request references a resource which does not exist." The state now applies ONE order, product-first, to every request: state.rs unresolved_target returns Some("ProductId") as soon as the catalog holds no such product, and only reports "AgreementId" once the product resolves; target_not_found formats the sentence from that member. The order is stated as intended in the helper's own prose, so it reports ProductId for exactly the state this recording reports AgreementId for.

Corpus contradiction a fixer MUST reconcile rather than invert again: four other recordings (put-deployment-parameter-nonexistent-agreement-not-found, put-deployment-parameter-catalog-validation-rejected, put-deployment-parameter-name-pattern-violation-rejected, put-deployment-parameter-secret-string-too-long-rejected) expect "ProductId: ..." for what their reports describe as the same never-provisioned pair and are the checks the current order satisfies — they are NOT in this run's failing list, and open issue 20261129T075031Z carries them. A bare inversion of unresolved_target has now been shipped twice in each direction and each direction re-files the other half. Establish the discriminator before changing anything: the exact state each recording ran against (did the account hold the product, or hold it under a different agreement?) and the full recorded requests. A branch on whether the request carries a tags map is not a behavior of this service and was rejected in review. If the recordings really encode the same state and differ, that is a non-deterministic per-run choice, the message TEMPLATE alone is the requirement, and both halves must be reconciled in one replay — do not leave either half refused on the wrong member.

Why: a client, operator or runbook that reads the blamed member out of this not-found message is sent to re-resolve the wrong identifier — it regenerates or re-looks-up the product when this recording points at the agreement — so repair logic keyed on the message fixes the wrong field and keeps failing, and any test matching AWS's exact wording fails even though status and code match. It also masks the refusal this check exists for: a tags map of 51 entries (past the modelled @length max 50) must be refused HTTP 400 with code BadRequestException and message "The resultant tag set must not have more than 50 user tags." — fixed text in full, with the limit 50 the one value coming from the model — instead of being truncated or accepted. That assertion is UNREACHED in this run (the control assertion fails first), so it is unverified, not known-good: a fixer must re-replay the whole check, not just the control call.

Fix: the target-resolution step of this operation's state — the single member-precedence decision in state.rs unresolved_target that put_deployment_parameter.rs plan_write consults before anything is minted — together with the precedence unit tests and the helper/handler prose that assert the current product-first order. Do not change the message template, the 404, or the ResourceNotFoundException identity: those already match. Then confirm the 51-tag BadRequestException path in the same replay.

Traces: behavioral check marketplace-deployment.put-deployment-parameter-tags-exceed-max-rejected. Code citations: services/service-com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice/src/state.rs lines 774-811 (unresolved_target, the documented product-first order) and target_not_found (the message template); services/service-com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice/src/ops/put_deployment_parameter.rs (plan_write raising the exception, and its module prose stating the current order as intended).

## Evidence
Check marketplace-deployment.put-deployment-parameter-tags-exceed-max-rejected, control call (botocore client for "marketplace-deployment" pinned to us-east-1):
  md.put_deployment_parameter(catalog="AWSMarketplace", productId=<freshly generated, never provisioned>, agreementId=<freshly generated, never provisioned>, deploymentParameter={"name": <unique, matching [a-zA-Z0-9/_+=.@-]+>, "secretString": "s3cr3t-value-1"}, tags={"one-tag": "under-the-limit"})

Expected (this recording): HTTP 404, Error.Code == "ResourceNotFoundException", Error.Message == "AgreementId: Request references a resource which does not exist."
Actual (emulator):         HTTP 404, Error.Code == "ResourceNotFoundException" (correct), Error.Message == "ProductId: Request references a resource which does not exist."

Suite output:
  File "check_marketplace_deployment_put_deployment_parameter_tags_exceed_max_rejected.py", line 35, in run
    assert control_message == (
  AssertionError: ProductId: Request references a resource which does not exist.
  (the asserted value is "AgreementId: Request references a resource which does not exist.")

Current source of the single order, src/state.rs unresolved_target (lines 804-810):
    if !self.holds_product(catalog, product_id) { return Some("ProductId"); }
    if !self.holds_target(catalog, product_id, agreement_id) { return Some("AgreementId"); }
    None

Not reached because of the above, still required by this check:
  a 51-entry tags map must be refused HTTP 400, Error.Code == "BadRequestException", Error.Message == "The resultant tag set must not have more than 50 user tags." (Smithy: PutDeploymentParameterRequest$tags is TagsMap @length max 50; BadRequestException is NOT in the operation's modelled error list — it comes from the tagging front end).

Contradicting recordings that the current order satisfies and that did NOT fail in this run (owned by open issue 20261129T075031Z): put-deployment-parameter-nonexistent-agreement-not-found, put-deployment-parameter-catalog-validation-rejected, put-deployment-parameter-name-pattern-violation-rejected, put-deployment-parameter-secret-string-too-long-rejected, all expecting "ProductId: Request references a resource which does not exist." for a never-provisioned pair.

## Steps to Reproduce
1. Build and boot the emulator; create a botocore client for "marketplace-deployment" pinned to region us-east-1 (the service serves only us-east-1).
2. Call PutDeploymentParameter with catalog="AWSMarketplace", a productId that was never provisioned, an agreementId that was never provisioned, deploymentParameter={"name": <unique, matching [a-zA-Z0-9/_+=.@-]+>, "secretString": "s3cr3t-value-1"} and tags={"one-tag": "under-the-limit"}.
3. Observe HTTP 404, code ResourceNotFoundException, message "ProductId: Request references a resource which does not exist."; this recording answers "AgreementId: Request references a resource which does not exist."
4. Repeat the same call with a 51-entry tags map ({f"key{i}": f"value{i}" for i in range(51)}) and confirm HTTP 400, code BadRequestException, message "The resultant tag set must not have more than 50 user tags." — the second half of the check, currently unreached and therefore unverified.
5. Replay ALL FIVE unresolved-target checks in ONE run (this one plus the four listed in Evidence) and reconcile them: a bare inversion of unresolved_target makes the other four fail again, so establish the state/request discriminator between the two halves before changing the order.
