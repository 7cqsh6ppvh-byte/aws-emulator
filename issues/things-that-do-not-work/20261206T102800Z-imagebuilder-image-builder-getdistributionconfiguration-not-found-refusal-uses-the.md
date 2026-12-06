Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs
Issue-Step: teardown#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs imagebuilder-create-distribution-configuration-rejects-an-unknown-region imagebuilder-distribution-configuration-accepts-an-empty-distribution-list imagebuilder-ibp-traj-cleanup-in-dependency-order imagebuilder-ibp-traj-distribution-config-mistakes
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|GetDistributionConfiguration|4xx->4xx|$.message
Issue-Commit: 5db50cef1cc7b38ed971740b07dc57c48925a46d

# Image Builder GetDistributionConfiguration not-found refusal uses the resource-labelled template instead of AWS's bare-ARN wording

> _Note: this issue was identified against the code base at commit `5db50cef1cc7b38ed971740b07dc57c48925a46d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionConfiguration

## Description
This issue carries ONE net-new root cause (Cause 1 of 1), observed on the wire corpus simparity-wire-aws-v1. The cluster was marked neither blocked by an unimplemented scaffold stub nor OWNED by any open issue, so nothing already filed carries its replay key.

RELATED ISSUES, named up front so the fixer reconciles instead of flipping the shared formatter again:
- 20261117T031907Z-imagebuilder-getdistributionconfiguration-on-a-deleted-distribution-configuration-returns.md is RESOLVED and is what moved this operation from the bare-ARN text to the resource-labelled template. A resolved issue covers no current failure; its change is what this cluster now diverges on, and it must not simply be reverted globally (see below).
- 20261202T193036Z-ec2-iam-imagebuilder-getdistributionconfiguration-on-a-directly-deleted.md (open) records the SAME requirement as this cause (the bare-ARN wording for a directly deleted distribution configuration) but from the behavioral corpus, and carries only that check's replay key — it does not carry any fixture#step of this wire cluster, so it does not cover this failure and this cluster's key has to be filed here to be re-replayed.
- 20261201T123631Z-ec2-iam-imagebuilder-distribution-configuration-not-found-refusal.md (open) requires the OPPOSITE, resource-labelled template for a distribution configuration deleted as a pipeline's referenced resource. Do NOT flip the one global per-resource-type entry a third time: the two templates are required from different call sites, so the choice has to be made per call site.

=== Cause 1 of 1: GetDistributionConfiguration on a distribution-configuration ARN that no longer exists is refused with the resource-labelled "following required resource" template where AWS's recorded wording for this call path is the bare-ARN text ===

AWS: Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): GetDistributionConfiguration is GET /GetDistributionConfiguration, success code 200, with one required httpQuery member distributionConfigurationArn (target DistributionConfigurationArn, pattern ^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws):distribution-configuration/[a-z0-9-_]+$); its modeled errors are CallRateLimitExceededException (429), ClientException (400), ForbiddenException (403), InvalidRequestException (400), ServiceException (500) and ServiceUnavailableException (503). ResourceNotFoundException is NOT bound to this operation, so the model states nothing about this refusal and the message requirement is recorded behavior only. The recording requires, for a read of a distribution-configuration ARN this account created and then deleted directly (the teardown/cleanup read path these fixtures exercise): HTTP 404 with message
  "The resource ARN '<distributionConfigurationArn>' was not found."
Its FIXED text is "The resource ARN '" and "' was not found."; its only VARIABLE part is the distributionConfigurationArn echoed verbatim from the request's httpQuery parameter. The region, 12-digit account id and generated configuration name inside any recorded ARN are per-run values filling that template and are not part of the requirement.

Emulator: the HTTP status is correct (404 expected, 404 served) and only the message body diverges. The emulator answers the resource-labelled template instead:
  "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'."
In that string "The following required resource '", the resource label DistributionConfiguration, "' cannot be found: '" and "'." are fixed text the emulator emits, and the ARN is again the one echoed from the request. The replay reports the divergence at $.message as value_mismatch, on all 6 steps of the cluster, across 5 distinct fixtures — so it is the single global per-resource-type not-found entry for DistributionConfiguration, not a one-fixture artefact.

Why: an HTTP status, an error code and an error message are requirements. A client, deployment tool or operator that matches AWS's fixed not-found text — or that tells "a required reference of another resource is missing" apart from "this plain read missed" by exactly that wording — sees a mismatch on an otherwise correct 404, and any text captured against the emulator is not portable back to real AWS. Because these are teardown and cleanup reads, a cleanup routine that waits for the bare-ARN wording to confirm a delete converged never sees it and either loops or reports the resource as still present.

Fix: the not-found branch of the GetDistributionConfiguration handler in the imagebuilder service crate, and the shared not-found message formatter it calls. Make the template a property of the CALL SITE (an own read of a directly deleted configuration, versus resolution of a required reference belonging to another resource) rather than a single global entry per resource type, so this requirement and the contradicting one in open issue 20261201T123631Z can both hold. File and line citations belong under Traces; no patch and no recorded literal belongs in the fix.

Traces: imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs#teardown#6 (representative), and the same cluster's other members imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs#teardown#7, imagebuilder-create-distribution-configuration-rejects-an-unknown-region#teardown#5, imagebuilder-distribution-configuration-accepts-an-empty-distribution-list#teardown#4, imagebuilder-ibp-traj-cleanup-in-dependency-order#task#19, imagebuilder-ibp-traj-distribution-config-mistakes#teardown#9.

## Evidence
One replay of the wire corpus simparity-wire-aws-v1 against the emulator built from this checkout: 53 fixtures replayed, 479 steps total, 436 passed (91.0%), 38 mismatched, 5 blocked, 0 errored, bootstrap_signal false, emulator_up true ("/__admin/health answered 200 and the :40441 data listener accepts"). The corpus reported 2 divergence clusters; the other one (logs DeleteLogGroup) is marked OWNED by 20261103T165236Z-logs-cloudwatch-logs-deleteloggroup-refuses-an-existing-log-group.md and is not part of this issue. The cluster below is the unowned remainder, and the imagebuilder service answers (its other 400+ steps pass), so this is a fidelity divergence and not a bootstrap gap.

[mismatch] divergence_key service=imagebuilder|GetDistributionConfiguration|status=404->404|keys=$.message
  fixture: imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs
  step:    teardown#6
  status:  expected 404, got 404  <- status agrees; only the message body diverges
  detail:  $.message: value_mismatch

  Expected (recorded AWS): "The resource ARN '<distributionConfigurationArn>' was not found."
  Actual   (emulator):     "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'."

In the expected message the fixed text is "The resource ARN '" + "' was not found." and the ARN is the request's distributionConfigurationArn echoed back; in the actual message the fixed text the emulator emits is "The following required resource '" + the resource label + "' cannot be found: '" + "'.". The ARN printed in the raw replay output (arn:aws:imagebuilder:us-west-2:000000000000:distribution-configuration/sim2real-probe-ib-dist-license-8be3f215) is generated per run: its region, account id and generated name fill the template and are not part of the requirement.

Cluster membership (affected_count 6), all the same operation, status pair and diverging key:
  imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs#teardown#6
  imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs#teardown#7
  imagebuilder-create-distribution-configuration-rejects-an-unknown-region#teardown#5
  imagebuilder-distribution-configuration-accepts-an-empty-distribution-list#teardown#4
  imagebuilder-ibp-traj-cleanup-in-dependency-order#task#19
  imagebuilder-ibp-traj-distribution-config-mistakes#teardown#9

The same wording divergence reproduces on every one of them, including a mid-trajectory cleanup step (task#19) and teardown steps of four unrelated fixtures, which locates it in the shared formatter rather than in any one fixture's setup.

## Steps to Reproduce
1. Build the emulator from this checkout and boot it (the replay reached it on /__admin/health and the data listener).
2. imagebuilder CreateDistributionConfiguration(name=<token>, distributions=[{region: <the emulator's region>, amiDistributionConfiguration: {name: "<token>-{{ imagebuilder:buildDate }}"}}]) and keep the returned distributionConfigurationArn. Do not reference it from any image pipeline.
3. imagebuilder DeleteDistributionConfiguration(distributionConfigurationArn=<that ARN>).
4. imagebuilder GetDistributionConfiguration(distributionConfigurationArn=<that same, now dead, ARN>) — i.e. GET /GetDistributionConfiguration?distributionConfigurationArn=<arn>.
   Expected (this recording): HTTP 404 with message "The resource ARN '<arn>' was not found.", the ARN being the request's own parameter echoed back and the rest of the string fixed text.
   Observed: HTTP 404 (correct) with message "The following required resource 'DistributionConfiguration' cannot be found: '<arn>'."
5. Before changing anything, reconcile with open issue 20261201T123631Z, whose Cause 1 requires the resource-labelled template for a distribution configuration that was deleted as a pipeline's REFERENCED resource, and with open issue 20261202T193036Z, which requires the bare-ARN text on this same own-read path from the behavioral corpus. The wording has already been flipped globally more than once (resolved 20261117T031907Z being the most recent); select the template per call site instead of flipping the shared per-resource-type entry again.
6. Re-replay the wire corpus and confirm all 6 steps of the cluster pass: imagebuilder-create-distribution-configuration-rejects-a-region-entry-with-no-outputs#teardown#6 and #teardown#7, imagebuilder-create-distribution-configuration-rejects-an-unknown-region#teardown#5, imagebuilder-distribution-configuration-accepts-an-empty-distribution-list#teardown#4, imagebuilder-ibp-traj-cleanup-in-dependency-order#task#19, imagebuilder-ibp-traj-distribution-config-mistakes#teardown#9. Confirm also that the pipeline-reference call site named in 20261201T123631Z has not been re-broken.
