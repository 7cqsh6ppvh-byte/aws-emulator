Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__iam__imagebuilder.ibp-delete-resources-referenced-by-a-pipeline-rejected ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle
Issue-Key: ec2__iam__imagebuilder.ibp-delete-resources-referenced-by-a-pipeline-rejected|run#17|AssertionError|assert got == want, f"lookups after the deletes: expected {want!r}, got {got!r}"
Issue-Key: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle|_poll#13|Timeout|time.sleep(interval_s)
Issue-Commit: b82ff5413592da5f1498511c1eacbdc061ec184b

# ec2__iam__imagebuilder: distribution-configuration not-found refusal uses the bare-ARN wording in the pipeline-reference check, and the e2e pipeline-lifecycle check never completes inside the replay budget

> _Note: this issue was identified against the code base at commit `b82ff5413592da5f1498511c1eacbdc061ec184b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionConfiguration

## Description
This issue carries TWO net-new root causes (Cause 1 of 2, Cause 2 of 2) observed on the behavioral corpus simparity-behavioral-aws-v1 under the suite heading `### ec2__iam__imagebuilder`. Neither failing check was marked blocked by an unimplemented scaffold stub, and neither was marked OWNED by an open issue, so neither is covered by anything already filed.

RELATED OPEN ISSUES, named up front so the fixer reconciles rather than flips. Open issue 20261130T191241Z-imagebuilder-image-builder-distribution-configuration-not-found-refusal-uses--r3.md records the SAME requirement as Cause 1 below (the resource-labelled not-found template for a deleted distribution configuration) but carries only the replay keys of the two `imagebuilder` checks create-distribution-configuration-get-roundtrip and update-distribution-configuration-persists-new-region, so it does not carry the check id below and does not cover it. Open issue 20261130T151458Z-imagebuilder-getdistributionconfiguration-not-found-message-uses-the-bare.md records the same requirement from the wire corpus. Open issue 20261125T024626Z-ec2-iam-imagebuilder-image-builder-getdistributionconfiguration-not-found-message-now-uses.md asserts the OPPOSITE wording for this operation from the other check in this very issue. The wording has already been flipped globally twice (resolved issues 20261118T174922Z and 20261125T084656Z), so do not flip the shared formatter a third time: Cause 1 below shows the two templates are required from the SAME check, in the SAME post-delete loop, for two different resource types, which pins the distinction to the call site and not to a global switch.

=== Cause 1 of 2: GetDistributionConfiguration on a deleted ARN answers the bare-ARN not-found text where the check requires AWS's resource-labelled template, while GetInfrastructureConfiguration's bare-ARN text in the same loop is already correct ===
Failing check: ec2__iam__imagebuilder.ibp-delete-resources-referenced-by-a-pipeline-rejected

AWS: recorded behavior only for the message text. Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): GetDistributionConfiguration is GET /GetDistributionConfiguration (success 200) with required httpQuery member distributionConfigurationArn (pattern ^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws):distribution-configuration/[a-z0-9-_]+$); GetInfrastructureConfiguration is GET /GetInfrastructureConfiguration (success 200) with required httpQuery member infrastructureConfigurationArn; GetImageRecipe is the ImageRecipe equivalent. ResourceNotFoundException is NOT bound to any of these three operations in the model (where the service does bind it, e.g. StartImagePipelineExecution, its httpError is 404), so the model states nothing about this refusal and the requirement comes from the recording. The recording requires, after the referencing pipeline is deleted and each referenced resource is deleted, error code ResourceNotFoundException with these messages per resource type:
  - DistributionConfiguration: "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'." — fixed text "The following required resource '", the resource label DistributionConfiguration, "' cannot be found: '" and "'."; the only variable part is the ARN echoed from the request.
  - ImageRecipe: the same labelled template with label ImageRecipe and the request's imageRecipeArn.
  - InfrastructureConfiguration: the bare-ARN template "The resource ARN '<infrastructureConfigurationArn>' was not found." — fixed text "The resource ARN '" and "' was not found.", variable part the request's ARN.
The region, 12-digit account id, generated resource name and semantic version inside any recorded ARN are per-run values filling these templates and are not part of the requirement.

Emulator: the error code is correct (ResourceNotFoundException) on all three, and the InfrastructureConfiguration and ImageRecipe messages match. For the distribution configuration the emulator serves the bare-ARN template instead of the labelled one: message "The resource ARN '<distributionConfigurationArn>' was not found." So the emulator applies the bare-ARN wording to the distribution-configuration read while this same call site requires the labelled wording, and it applies the labelled wording correctly to ImageRecipe — i.e. the per-resource-type table it uses disagrees with the recording for exactly one entry.

Why: an HTTP status, an error code and an error message are requirements. A client, deployment tool or operator that matches AWS's fixed not-found text, or that tells a missing required reference apart from a plain read miss by that wording, sees a mismatch on an otherwise correct refusal; text produced against the emulator is not portable back to real AWS. The check aborts on this assertion, so everything it grades after the post-delete lookups is never exercised.

Fix: the not-found branch of the GetDistributionConfiguration handler in the imagebuilder service crate, and the shared not-found message formatter it calls — selecting the template per call site rather than once per resource type, so this requirement and the contradicting recording named in 20261125T024626Z can both hold. File and line citations belong here, not a patch.

Traces: ec2__iam__imagebuilder.ibp-delete-resources-referenced-by-a-pipeline-rejected (assertion at check line 67, the post-delete lookup map: the 'infra' and 'recipe' entries match, the 'dist' entry diverges).

=== Cause 2 of 2: the end-to-end Image Builder pipeline-lifecycle check never reaches a verdict inside the replay budget — the emulator does not advance the state this check polls for ===
Failing check: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle

AWS: recorded behavior only. The check replays, in order, iam CreateRole / AttachRolePolicy / CreateInstanceProfile / AddRoleToInstanceProfile, then imagebuilder CreateComponent, CreateInfrastructureConfiguration, CreateDistributionConfiguration, CreateImageRecipe, CreateImagePipeline, StartImagePipelineExecution (PUT /StartImagePipelineExecution, success 200, required imagePipelineArn + clientToken, returning imageBuildVersionArn), GetImage and GetImagePipeline, over a CloudFormation-deployed VPC/IGW/subnet/SG estate. Against the recording every phase settles: the stack reaches CREATE_COMPLETE, the started build reports state.status BUILDING, GetImagePipeline carries a non-FAILED lastRunStatus and a dateLastRun, ListImagePipelineImages lists exactly the started build, a build instance appears in the deployed VPC, and the scoped reset then cancels and deletes the in-flight build and converges to an empty inventory twice.

Emulator: the check produces no verdict at all — the replay reports "Check timed out after 60.0s". The suite's per-check budget is sized for an emulator that answers each call immediately, while every deadline inside this check is a poll loop with sleeps (stack settle 600 s, instance-appears 180 s at 5 s intervals, instance-and-ENI-drain 600 s at 10 s intervals, instance-profile visibility 180 s). Burning the budget therefore means at least one of those conditions is never reached and the loop sleeps until the harness kills it, rather than any single call being slow. Hypothesis (neither the model nor the recording states which loop): the most likely stall is the poll for a build instance in the deployed VPC — the emulator serves StartImagePipelineExecution but launches no EC2 instance into the infrastructure configuration's subnet, so `_live_instances(vpc)` stays empty for its whole 180 s window — and/or the build state never leaves its initial status so the BUILDING assertion's precondition never holds. The replay output names no operation and no status for this failure, so the stalling call must be identified by re-running the check with per-phase output (the check prints `[phase i/6 <name>]` as it enters each phase and dumps a phase journal on cleanup, which attributes the stall directly).

Why: a client cannot complete an Image Builder pipeline lifecycle against the emulator at all. Everything downstream of the stall — the started build's BUILDING state, the pipeline's lastRunStatus/dateLastRun, ListImagePipelineImages, the build instance's placement in the configured subnet, the cancel-and-delete reset path, and the post-reset not-found refusals — is unverified, and an operator automating a build and waiting on it hangs instead of converging.

Fix: the imagebuilder service crate's image-build state machine and the EC2 side effects of a pipeline execution (StartImagePipelineExecution / GetImage / GetImagePipeline handlers and the state they drive), so a started build advances through its statuses and materialises its build instance in the infrastructure configuration's VPC/subnet without an external clock. Identify the stalled phase from the check's phase journal before changing anything.

Traces: ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle (no assertion reached; verdict is the 60 s harness timeout).

## Evidence
One replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout: 77/114 passed (67.5%), 9 mismatched, 28 errored, 0 skipped, 0 unloadable, bootstrap_signal false. The heading `### ec2__iam__imagebuilder` reports 9/13 (69%) passing, so these services answer and this is a fidelity divergence, not a bootstrap gap. Of its 4 failures, 2 are marked OWNED by open issues (20261124T052905Z, 20261116T091224Z) and are not part of this issue; the 2 below are the unowned remainder.

Cause 1 — [mismatch] ec2__iam__imagebuilder.ibp-delete-resources-referenced-by-a-pipeline-rejected
  AssertionError: lookups after the deletes: expected
    'infra':  ('ResourceNotFoundException', "The resource ARN '<infrastructureConfigurationArn>' was not found.")
    'dist':   ('ResourceNotFoundException', "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'.")
    'recipe': ('ResourceNotFoundException', "The following required resource 'ImageRecipe' cannot be found: '<imageRecipeArn>'.")
  got
    'infra':  ('ResourceNotFoundException', "The resource ARN '<infrastructureConfigurationArn>' was not found.")   <- matches
    'dist':   ('ResourceNotFoundException', "The resource ARN '<distributionConfigurationArn>' was not found.")      <- DIVERGES (bare-ARN template served where the labelled one is required)
    'recipe': ('ResourceNotFoundException', "The following required resource 'ImageRecipe' cannot be found: '<imageRecipeArn>'.")  <- matches
  Error code and HTTP refusal are correct on all three; only the distribution-configuration message text diverges. In both templates the ARN echoed from the request is the only variable part. The ARNs printed in the raw replay output (…:000000000000:distribution-configuration/sim2real-ibp-0dea3c897078, …:infrastructure-configuration/sim2real-ibp-06343bb186f2, …:image-recipe/sim2real-ibp-55d5cf269d33/1.0.0) are generated per run and are examples only — the account id, region, generated name and version are not part of the requirement.
  Note that the two templates are required from the SAME check in the SAME loop: whatever selects the wording cannot be a single global choice for all Image Builder resource types.

Cause 2 — [mismatch] ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle
  Error: Check timed out after 60.0s
  No assertion was reached and the report names no operation. The check's six phases are deploy, pre_invoke, solve, post_invoke, cleanup, destroy; its internal waits are poll loops with sleeps (subnet/stack settle 600 s; "a build instance in the deployed VPC" 180 s at 5 s intervals; "no live instance or ENI in the build VPC" 600 s at 10 s intervals; instance-profile visibility 180 s), so exhausting a 60 s budget indicates a polled condition the emulator never reaches, not one slow response. The stalled phase is recoverable from the check's own `[phase i/6 <name>]` output and its cleanup-time phase journal.

## Steps to Reproduce
Cause 1 (GetDistributionConfiguration not-found wording):
1. Build the emulator from this checkout and boot it.
2. Create an Image Builder component, an image recipe over it, an instance profile + infrastructure configuration, and a distribution configuration; then CreateImagePipeline referencing the recipe, the infrastructure configuration and the distribution configuration.
3. DeleteImagePipeline, then delete all three referenced resources: DeleteInfrastructureConfiguration, DeleteDistributionConfiguration, DeleteImageRecipe.
4. Call GetInfrastructureConfiguration, GetDistributionConfiguration and GetImageRecipe on the three dead ARNs.
   Expected (this recording): all three refused with code ResourceNotFoundException; the infrastructure configuration with "The resource ARN '<infrastructureConfigurationArn>' was not found."; the distribution configuration with "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'."; the image recipe with "The following required resource 'ImageRecipe' cannot be found: '<imageRecipeArn>'."
   Observed: the distribution configuration is refused with "The resource ARN '<distributionConfigurationArn>' was not found."; the other two match.
5. Before changing the formatter, reconcile with open issues 20261130T191241Z (same requirement, other behavioral checks), 20261130T151458Z (same requirement, wire corpus) and 20261125T024626Z (opposite requirement for this operation), and select the template per call site.
6. Re-replay ec2__iam__imagebuilder.ibp-delete-resources-referenced-by-a-pipeline-rejected.

Cause 2 (e2e pipeline lifecycle never completes):
1. Build the emulator from this checkout and boot it.
2. Deploy the check's CloudFormation VPC/IGW/subnet/SG estate, then run the fixed trajectory: iam CreateRole, AttachRolePolicy, CreateInstanceProfile, AddRoleToInstanceProfile; imagebuilder CreateComponent, CreateInfrastructureConfiguration (subnet + security group from the deployed stack), CreateDistributionConfiguration (a second region), CreateImageRecipe, CreateImagePipeline, StartImagePipelineExecution.
3. Poll GetImage on the returned imageBuildVersionArn and GetImagePipeline, and poll ec2 DescribeInstances/DescribeNetworkInterfaces for a live instance inside the deployed VPC.
   Expected (this recording): the build reaches state.status BUILDING, GetImagePipeline reports a non-FAILED lastRunStatus plus dateLastRun, ListImagePipelineImages lists exactly that build, and an i-* instance appears in the deployed VPC; the scoped reset then cancels the in-flight build, DeleteImage succeeds once the cancel settles, and the inventory converges empty twice.
   Observed: the check never reaches a verdict and is killed by the 60 s replay budget; a polled condition is never satisfied.
4. Re-run the check and read its `[phase i/6 <name>]` lines and the cleanup-time phase journal to pin which phase and which poll stalls, then fix the build state machine / EC2 side effects behind it.
5. Re-replay ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle.
