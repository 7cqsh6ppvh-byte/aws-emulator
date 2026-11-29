Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: marketplace-deployment.put-deployment-parameter-nonexistent-agreement-not-found marketplace-deployment.put-deployment-parameter-catalog-validation-rejected marketplace-deployment.put-deployment-parameter-name-pattern-violation-rejected marketplace-deployment.put-deployment-parameter-secret-string-too-long-rejected
Issue-Shape-Id: com.amazonaws.marketplacedeployment#AWSMPDeploymentParametersService
Issue-Key: marketplace-deployment.put-deployment-parameter-nonexistent-agreement-not-found|run#11|AssertionError|assert message == "ProductId: Request references a resource which does not exist.", message
Issue-Key: marketplace-deployment.put-deployment-parameter-catalog-validation-rejected|run#8|AssertionError|assert message == "ProductId: Request references a resource which does not exist.", message
Issue-Key: marketplace-deployment.put-deployment-parameter-name-pattern-violation-rejected|run#7|AssertionError|assert control_message == (
Issue-Key: marketplace-deployment.put-deployment-parameter-secret-string-too-long-rejected|run#7|AssertionError|assert control_message == (
Issue-Commit: 077fbcda6cadcde7ee15f2b975a27d5323ba17d1

# PutDeploymentParameter blames AgreementId where four recordings blame ProductId in the unresolved-target ResourceNotFoundException, masking the catalog, name-pattern and oversized-secret refusals

> _Note: this issue was identified against the code base at commit `077fbcda6cadcde7ee15f2b975a27d5323ba17d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutDeploymentParameter

## Description
REOPENS 20261118T000000Z-marketplace-deployment-putdeploymentparameter-unresolved-target-blames-opposite-members-in-two-recordings.md: its fix left the call refused. That resolved issue carries these same four check ids (and the two fixes around it, 20261115T000840Z and 20261126T125655Z, moved the member back and forth), yet all four checks still fail on the same refusal: PutDeploymentParameter against a never-provisioned target is refused 404 ResourceNotFoundException naming AgreementId where the recordings name ProductId, so the three refusals those checks exist to verify are never reached.

One cause.

Cause 1 of 1: the ResourceNotFoundException message for a PutDeploymentParameter whose (catalog, productId, agreementId) target is not held names the wrong input member when NEITHER the product nor the agreement resolves. Failing checks: marketplace-deployment.put-deployment-parameter-nonexistent-agreement-not-found, marketplace-deployment.put-deployment-parameter-catalog-validation-rejected, marketplace-deployment.put-deployment-parameter-name-pattern-violation-rejected, marketplace-deployment.put-deployment-parameter-secret-string-too-long-rejected.

AWS: Smithy (services/service-com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice/smithy-model/com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice.json): PutDeploymentParameter is POST /catalogs/{catalog}/products/{productId}/deployment-parameters, catalog and productId are @httpLabel @required (catalog @pattern ^[a-zA-Z_-]+$, @length 1..64), agreementId is a @required body member, deploymentParameter is @required (DeploymentParameterInput$name @pattern ^[a-zA-Z0-9/_+=.@-]+$ @length 1..400, DeploymentParameterInput$secretString @sensitive @length 1..15000); modelled error ResourceNotFoundException, errorKind client, @httpError 404, one @required message member. The model fixes the status and the code and says NOTHING about which target segment a 404 blames, so the member choice is recorded behavior only. The message anatomy is agreed by every recording: the fixed text is "<Member>: Request references a resource which does not exist." and the only variable part is <Member>, the PascalCase name of the input member reported unresolved; no value from the request (product id, agreement id, catalog) and no per-run value appears in it. Four recordings of a request in catalog "AWSMarketplace" carrying a freshly generated, never-provisioned productId AND a freshly generated, never-provisioned agreementId answer HTTP 404, code ResourceNotFoundException, message "ProductId: Request references a resource which does not exist." — i.e. the resource the URI PATH addresses is resolved and blamed first when neither segment is held. Hypothesis: the path labels are resolved before the body, so the product the URI addresses is the first segment reported.

Emulator: answers the same 404 and the same ResourceNotFoundException code, but the message "AgreementId: Request references a resource which does not exist." Its state applies ONE order, agreement-first, to every request: state.rs unresolved_target returns Some("AgreementId") as soon as the catalog/agreement pair is not held, and only reports "ProductId" once the agreement resolves and does not cover the product; target_not_found formats the sentence from that member. That order is deliberate and documented in the handler's own prose, so it reports AgreementId for exactly the state these four recordings report ProductId for.

Corpus contradiction a fixer must handle rather than ignore: one further recording, put-deployment-parameter-tags-exceed-max-rejected, records "AgreementId: ..." for what its report describes as the same never-provisioned pair (its control call additionally carrying a one-entry tags map), and it is the check the current order satisfies — it is NOT in this run's failing list. Four recordings against one therefore point at a product-first order, but simply inverting the order has already been tried twice and re-filed each time. The discriminator to establish before changing it is the state each recording ran against (did the recording account hold the product, or hold it under a different agreement?) and the full recorded requests; a branch on whether the request carries a tags map is not a behavior of this service and was rejected in review. If the two recordings really encode the same state and differ, that is a non-deterministic per-run choice and the template alone is the requirement — say so and close it, but do not leave these four refused on the wrong member.

Why: a client, operator or runbook that reads the blamed member out of this not-found message is sent to re-resolve the wrong identifier — it regenerates or re-looks-up the agreement when AWS points at the product — so repair logic keyed on the message fixes the wrong field and keeps failing; any test matching AWS's exact wording fails even though status and code match. Worse, this refusal sits on the operation's only create path and is the positive control of three other refusals, so those stay unverified until it matches: the catalog allowed-value refusal (ValidationException, message 'Catalog: The provided Catalog is invalid. Provide a valid Catalog. Supported values are ["AWSMarketplace"].' for a pattern-valid catalog other than AWSMarketplace, and the standard '1 validation error detected: Value <value> at <member> failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>' for a catalog breaking ^[a-zA-Z_-]+$), the deploymentParameter.name pattern refusal (ValidationException, the same '1 validation error detected: ...' sentence with member 'deploymentParameter.name' and pattern [a-zA-Z0-9/_+=.@-]+), and the oversized-secret refusal (a 15001-character secretString past the modelled @length max 15000 refused ForbiddenException with the fixed message "Forbidden"). In each of those sentences the fixed text is the quoted frame and the variable parts are the offending value, the member path, the pattern and the supported-value list, taken from the request and the model — never one run's generated id.

Fix: the target-resolution step of this operation's state, i.e. the single member-precedence decision in state.rs unresolved_target that put_deployment_parameter.rs plan_write consults before anything is minted, plus the unresolved_target_precedence tests and the handler prose that assert the current order. Do not change the message template, the 404 or the ResourceNotFoundException identity: those already match.

Traces: behavioral checks marketplace-deployment.put-deployment-parameter-nonexistent-agreement-not-found, marketplace-deployment.put-deployment-parameter-catalog-validation-rejected, marketplace-deployment.put-deployment-parameter-name-pattern-violation-rejected, marketplace-deployment.put-deployment-parameter-secret-string-too-long-rejected. Code citations: services/service-com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice/src/state.rs lines 774-806 (unresolved_target, the documented agreement-first order) and lines 1285-1289 (target_not_found, the message template); services/service-com-amazonaws-marketplacedeployment-awsmpdeploymentparametersservice/src/ops/put_deployment_parameter.rs lines 480-521 (plan_write raising the exception, and the module prose at lines 486-490 stating the inverted order as intended).

## Evidence
All four checks call, with catalog="AWSMarketplace", a never-provisioned productId and a never-provisioned agreementId and no tags member:
  md.put_deployment_parameter(catalog="AWSMarketplace", productId=<unique>, agreementId=<unique>, deploymentParameter={"name": <unique, pattern-valid>, "secretString": "s3cr3t-value-1"})

Expected (AWS, recorded): HTTP 404, Error.Code == "ResourceNotFoundException", Error.Message == "ProductId: Request references a resource which does not exist."
Actual (emulator):        HTTP 404, Error.Code == "ResourceNotFoundException" (correct), Error.Message == "AgreementId: Request references a resource which does not exist."

Suite output, identical diagnosis in all four:
  AssertionError: AgreementId: Request references a resource which does not exist.
  - put-deployment-parameter-nonexistent-agreement-not-found: assert message == "ProductId: Request references a resource which does not exist."
  - put-deployment-parameter-catalog-validation-rejected:     assert message == "ProductId: Request references a resource which does not exist."
  - put-deployment-parameter-name-pattern-violation-rejected: assert control_message == ("ProductId: Request references a resource which does not exist.")
  - put-deployment-parameter-secret-string-too-long-rejected: assert control_message == ("ProductId: Request references a resource which does not exist.")

Source of the single order, src/state.rs unresolved_target (lines 793-806):
    if !self.holds_agreement(catalog, agreement_id) { return Some("AgreementId"); }
    if !self.holds_target(catalog, product_id, agreement_id) { return Some("ProductId"); }
    None

Not reached because of the above, still required by these checks:
  - catalog="AWS Marketplace!" -> 400 ValidationException, message "1 validation error detected: Value 'AWS Marketplace!' at 'catalog' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z_-]+"
  - catalog="NotTheRealMarketplace" (pattern-valid, not supported) -> 400 ValidationException, message 'Catalog: The provided Catalog is invalid. Provide a valid Catalog. Supported values are ["AWSMarketplace"].'
  - deploymentParameter.name="bad name!" -> 400 ValidationException, message "1 validation error detected: Value 'bad name!' at 'deploymentParameter.name' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-zA-Z0-9/_+=.@-]+"
  - secretString of 15001 characters -> ForbiddenException with message "Forbidden"

Contradicting recording, which the current order satisfies and which did NOT fail in this run: put-deployment-parameter-tags-exceed-max-rejected expects "AgreementId: Request references a resource which does not exist." for the same never-provisioned pair, its control call carrying tags={"one-tag": "under-the-limit"}.

## Steps to Reproduce
1. Build and boot the emulator; create a botocore client for "marketplace-deployment" pinned to region us-east-1 (the service serves only us-east-1).
2. Call PutDeploymentParameter with catalog="AWSMarketplace", a productId that was never provisioned, an agreementId that was never provisioned, deploymentParameter={"name": <unique, matching [a-zA-Z0-9/_+=.@-]+>, "secretString": "s3cr3t-value-1"} and no tags member.
3. Observe HTTP 404, code ResourceNotFoundException, message "AgreementId: Request references a resource which does not exist."; these four recordings answer "ProductId: Request references a resource which does not exist."
4. With the control matching, confirm the assertions it currently masks: catalog="AWS Marketplace!" and catalog="NotTheRealMarketplace" must each fail ValidationException with the exact messages quoted in Evidence; deploymentParameter.name="bad name!" must fail ValidationException with the exact pattern message; a 15001-character secretString must fail ForbiddenException with message "Forbidden".
5. Replay all five unresolved-target checks in ONE run (the four above plus put-deployment-parameter-tags-exceed-max-rejected) and reconcile them: a bare inversion of the order makes the fifth fail, so establish the state/request discriminator between the two halves before changing unresolved_target.
