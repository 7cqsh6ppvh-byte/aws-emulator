Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle
Issue-Key: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle|phase#12|AssertionError|raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
Issue-Commit: 106aa382fa1749b8cbcd627a4d42538a3294a5e0

# ec2__iam__imagebuilder: GetDistributionConfiguration on a directly deleted distribution configuration now answers the resource-labelled not-found template where this e2e check requires AWS's bare-ARN wording, aborting the pipeline lifecycle in phase 2 of 6

> _Note: this issue was identified against the code base at commit `106aa382fa1749b8cbcd627a4d42538a3294a5e0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionConfiguration

## Description
This issue carries ONE net-new root cause (Cause 1 of 1), observed on the behavioral corpus simparity-behavioral-aws-v1 under the suite heading `### ec2__iam__imagebuilder`. The failing check was marked neither blocked by an unimplemented scaffold stub nor OWNED by any open issue, so nothing already filed carries its current replay key.

RELATED OPEN ISSUES, named up front so the fixer reconciles instead of flipping the wording a fourth time:
- 20261201T123631Z-ec2-iam-imagebuilder-distribution-configuration-not-found-refusal.md (open) lists this check in its Issue-Trace-Ids, but its key for it is a 60 s TIMEOUT in the solve/post_invoke polling, and its Cause 1 asserts the OPPOSITE template for a distribution configuration (the resource-labelled one) from a different check. Its Cause 2 is also no longer what this check reports: the check now ABORTS in pre_invoke on the assertion below and never reaches the polling loops that used to time out. That issue therefore neither carries this failure's key nor describes it.
- 20261130T191241Z-imagebuilder-image-builder-distribution-configuration-not-found-refusal-uses--r3.md (open) and 20261130T151458Z-imagebuilder-getdistributionconfiguration-not-found-message-uses-the-bare.md (open) both require the resource-labelled template for this operation, from other behavioral checks and from the wire corpus respectively.
The global template has already been flipped repeatedly (resolved 20261118T174922Z -> labelled, resolved 20261125T084656Z -> bare-ARN, and the emulator now serves labelled again). Do NOT flip the shared formatter again: the recordings require BOTH templates for distribution configurations, so the choice has to be made per call site.

=== Cause 1 of 1: a distribution configuration's own Get* on an ARN this account created and then deleted directly is refused with the resource-labelled template instead of the bare-ARN text ===
Failing check: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle

AWS: Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): GetDistributionConfiguration is GET /GetDistributionConfiguration (success 200) with one required httpQuery member distributionConfigurationArn (pattern ^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws):distribution-configuration/[a-z0-9-_]+$); its modeled errors are CallRateLimitExceededException (429), ClientException (400), ForbiddenException (403), InvalidRequestException (400), ServiceException (500) and ServiceUnavailableException (503) — ResourceNotFoundException is NOT bound to it, so the model states nothing about this refusal and the requirement is recorded behavior only. The recording (the check's own measured table: `_IB_TYPE` for pipeline/image/recipe/component versus `_IB_BARE_ARN = ("dist", "infra")`, with the comment "Measured on real AWS: Component, ImageRecipe, ImagePipeline and Image use this typed template; a distribution config's and an infrastructure config's own Get* instead echo the bare ARN") requires, after the resource has been deleted:
  - distribution configuration and infrastructure configuration, read by their OWN Get*: code ResourceNotFoundException with message "The resource ARN '<arn>' was not found." — fixed text "The resource ARN '" and "' was not found.", the ARN echoed from the request being the only variable part.
  - component, image recipe, image pipeline and image: code ResourceNotFoundException with the labelled template "The following required resource '<ResourceType>' cannot be found: '<arn>'." — fixed text "The following required resource '", the resource label, "' cannot be found: '" and "'."
The region, 12-digit account id, generated resource name and semantic version inside any recorded ARN are per-run values filling these templates and are not part of the requirement.

Emulator: the error code is correct (ResourceNotFoundException) and, in the SAME post-reset loop of the SAME check, the component and image-recipe lookups match the labelled template exactly. Only the distribution configuration diverges: the emulator serves the labelled template "The following required resource 'DistributionConfiguration' cannot be found: '<arn>'." where the bare-ARN text is required. So its per-resource-type not-found table now carries the labelled wording for distribution configurations, which contradicts this call site while satisfying the pipeline-reference call site named in 20261201T123631Z.

Hypothesis (neither the model nor any recording states this, so it is not a requirement — only a reading that lets both recordings hold): the labelled "following required resource" template is what AWS answers where the dead ARN is a REQUIRED REFERENCE of another resource being resolved (the pipeline-reference check deletes a pipeline's referenced resources and then reads them), while the bare-ARN text is what a direct own read of a configuration this account created and deleted returns (this check's seeded residue, created and deleted standalone). Selecting per call site rather than per resource type is what this and the related open issues jointly need.

Why: an HTTP status, an error code and an error message are requirements, and a client, deployment tool or operator that matches AWS's fixed not-found text — or that tells a missing required reference apart from a plain read miss by that wording — sees a mismatch on an otherwise correct refusal; text captured against the emulator is not portable back to real AWS. The blast radius here is large: the assertion fires in phase 2 of 6 (pre_invoke), so the whole remainder of the end-to-end Image Builder lifecycle is left unexercised — the scoped reset's convergence on the bystander-scoping assertion, the frozen 12-operation solve trajectory (iam CreateRole/AttachRolePolicy/CreateInstanceProfile/AddRoleToInstanceProfile, imagebuilder CreateComponent/CreateInfrastructureConfiguration/CreateDistributionConfiguration/CreateImageRecipe/CreateImagePipeline/StartImagePipelineExecution/GetImage/GetImagePipeline), the started build reaching BUILDING, the pipeline's lastRunStatus, ListImagePipelineImages, the build instance appearing in the deployed VPC, post_invoke's cancel-and-delete reset, the IAM-untouched assertions, cleanup and destroy.

Fix: the not-found branch of the GetDistributionConfiguration handler in the imagebuilder service crate and the shared not-found message formatter it calls — make the template a property of the call site (own read vs. required-reference resolution) instead of a single global entry per resource type, so this requirement and the contradicting ones in 20261201T123631Z / 20261130T191241Z / 20261130T151458Z can all hold. File and line citations belong under Traces, never a patch.

Traces: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle (assertion at check line 705, inside the pre_invoke post-reset residue loop `for kind, arn in residue.items(): ... assert got == want`, reported through the phase wrapper at check line 328 as "[phase 2/6 pre_invoke]"; the 'component' and 'recipe' entries of that same loop pass, the 'dist' entry diverges).

## Evidence
One replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout: 1094/1300 passed (84.2%), 157 mismatched, 49 errored, 0 skipped, 0 unloadable, bootstrap_signal false. The heading `### ec2__iam__imagebuilder` reports 10/13 (77%) passing, so these services answer and this is a fidelity divergence, not a bootstrap gap. Of its 3 failures, 2 are marked OWNED by open issues (20261124T052905Z, 20261116T091224Z) and are not part of this issue; the one below is the unowned remainder.

[mismatch] ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle
  File "check_ec2__iam__imagebuilder_ibp_e2e_ec2_image_builder_pipeline_lifecycle.py", line 328, in phase
    raise AssertionError(f"[phase {i}/{len(self.phases)} {name}] {exc}") from exc
  AssertionError: [phase 2/6 pre_invoke] the reset left residue dist 'arn:aws:imagebuilder:<region>:<account>:distribution-configuration/<generated-name>-residue' resolvable (got ('ResourceNotFoundException', "The following required resource 'DistributionConfiguration' cannot be found: '<that arn>'."))

Expected (this recording), for each seeded residue resource after the scoped reset deleted it:
  'component': ('ResourceNotFoundException', "The following required resource 'Component' cannot be found: '<componentBuildVersionArn>'.")   <- matches
  'recipe':    ('ResourceNotFoundException', "The following required resource 'ImageRecipe' cannot be found: '<imageRecipeArn>'.")            <- matches
  'dist':      ('ResourceNotFoundException', "The resource ARN '<distributionConfigurationArn>' was not found.")
Observed for 'dist':
  ('ResourceNotFoundException', "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'.")   <- DIVERGES (resource-labelled template served where the bare-ARN wording is required)

The error code is correct on all three; only the distribution-configuration message text diverges, and the two templates are required from the SAME check in the SAME loop — so whatever selects the wording cannot be one global choice per resource type. The ARN quoted in the raw replay output (…:000000000000:distribution-configuration/sim2real-ibp-lc-a3065b1dd052-residue) is generated per run: its region, account id and generated name fill the template and are not part of the requirement.

Note for the fixer: this check previously failed as a 60 s timeout (the key recorded in open issue 20261201T123631Z). It now fails earlier, on this assertion in phase 2 of 6, so the polling-related causes recorded there are no longer reachable from this check and cannot be confirmed from it until this refusal is corrected.

## Steps to Reproduce
1. Build the emulator from this checkout and boot it.
2. imagebuilder CreateComponent(name=<tok>-residue, semanticVersion=1.0.0, platform=Linux, data=<a one-step build document>), then CreateImageRecipe(name=<tok>-residue, semanticVersion=1.0.0, components=[{componentArn: <that component>}], parentImage=arn:aws:imagebuilder:<region>:aws:image/amazon-linux-2-x86/x.x.x), then CreateDistributionConfiguration(name=<tok>-residue, distributions=[{region: <region>, amiDistributionConfiguration: {name: "<tok>-residue-{{ imagebuilder:buildDate }}"}}]). None of the three is referenced by an image pipeline.
3. Delete all three directly: DeleteDistributionConfiguration, DeleteImageRecipe, DeleteComponent (run the delete sweep twice so it is observed to converge).
4. Call GetComponent, GetImageRecipe and GetDistributionConfiguration on the three dead ARNs.
   Expected (this recording): all three refused with code ResourceNotFoundException; the component with "The following required resource 'Component' cannot be found: '<componentBuildVersionArn>'."; the image recipe with "The following required resource 'ImageRecipe' cannot be found: '<imageRecipeArn>'."; the distribution configuration with the bare-ARN wording "The resource ARN '<distributionConfigurationArn>' was not found.".
   Observed: the component and the image recipe match; the distribution configuration is refused with "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'.".
5. Before changing anything, reconcile with open issues 20261201T123631Z (Cause 1 requires the LABELLED template for a distribution configuration deleted as a pipeline's referenced resource), 20261130T191241Z and 20261130T151458Z (both require the labelled template on the create/update round-trip and wire paths). Select the template per call site — an own read of a directly deleted configuration versus resolution of a required reference — instead of flipping the shared formatter again.
6. Re-replay ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle and confirm it now proceeds past phase 2/6 (pre_invoke); confirm also that the checks named in the issues above have not been re-broken.
