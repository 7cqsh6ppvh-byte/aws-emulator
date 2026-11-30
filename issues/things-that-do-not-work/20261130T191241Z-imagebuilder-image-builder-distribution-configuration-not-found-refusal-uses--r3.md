Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: imagebuilder.create-distribution-configuration-get-roundtrip imagebuilder.update-distribution-configuration-persists-new-region
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|GetDistributionConfiguration|ResourceNotFoundException
Issue-Key: imagebuilder.update-distribution-configuration-persists-new-region|run#20|AssertionError|assert message == f"The following required resource 'DistributionConfiguration' cannot be found: '{resp['distributionConfigurationArn']}'.", (
Issue-Commit: bc83987fcdf03d7311a2589b04471b3215da6fcf

# Image Builder distribution-configuration not-found refusal uses the bare-ARN wording where these behavioral checks require AWS's resource-labelled template (Get and Update)

> _Note: this issue was identified against the code base at commit `bc83987fcdf03d7311a2589b04471b3215da6fcf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionConfiguration

## Description
This issue carries ONE net-new root cause (Cause 1 of 1) in the Image Builder emulator's ResourceNotFoundException message on the distribution-configuration read/mutate paths, observed on the behavioral corpus simparity-behavioral-aws-v1. The replay marked neither failing check as blocked by an unimplemented stub nor as owned by any open issue.

CONFLICT HISTORY TO RECONCILE, stated up front. This wording has been flipped back and forth: resolved issue 20261118T174922Z-imagebuilder-image-builder-distribution-configuration-not-found-refusal-uses.md moved it to the resource-labelled template, then resolved issue 20261125T084656Z-imagebuilder-image-builder-distribution-configuration-not-found-refusal-uses--r2.md moved it back to the bare-ARN wording, which is what the emulator serves today and what the two checks below reject. Open issue 20261130T151458Z-imagebuilder-getdistributionconfiguration-not-found-message-uses-the-bare.md records the SAME requirement as this issue (resource-labelled template for GetDistributionConfiguration on a deleted ARN) from the wire corpus, but carries a wire fixture replay key and not these behavioral check ids, so it does not cover them; the two should be fixed together. Open issue 20261125T024626Z-ec2-iam-imagebuilder-image-builder-getdistributionconfiguration-not-found-message-now-uses.md asserts the OPPOSITE for this operation from a different behavioral check (ec2__iam__imagebuilder.ibp-e2e-ec2-image-builder-pipeline-lifecycle, which in this run no longer reaches that assertion — it is OWNED by the IAM AttachRolePolicy issue). Do not flip the formatter blind a third time: choose the template per call site so both recordings hold. Hypothesis (neither the model nor any recording states it): the labelled template is what AWS answers when the ARN names a configuration that WAS created and then deleted in this account (these two checks), while the bare-ARN text appears on an ARN the account never owned; alternatively the labelled template belongs to a required-reference validation and the bare one to an own-read.

Cause 1 of 1: after DeleteDistributionConfiguration, a subsequent GetDistributionConfiguration on the same ARN (and, in the same check, UpdateDistributionConfiguration on that dead ARN) is refused with the right error code but the wrong message text.

AWS: recorded behavior only for the message text. Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): GetDistributionConfiguration is GET /GetDistributionConfiguration (success 200) with required httpQuery member distributionConfigurationArn (pattern ^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws):distribution-configuration/[a-z0-9-_]+$); UpdateDistributionConfiguration is PUT /UpdateDistributionConfiguration (success 200) with required distributionConfigurationArn, distributions and clientToken. ResourceNotFoundException is NOT bound to either operation, so the model states nothing about this refusal and the requirement comes from the recording. The recording requires error code ResourceNotFoundException with message "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'." — fixed text "The following required resource '", the resource label DistributionConfiguration, "' cannot be found: '" and "'." — whose only variable part is the distribution-configuration ARN echoed from the request. The region, 12-digit account id and generated configuration name inside any recorded ARN are per-run values filling that template, not part of the requirement.

Emulator: same error code ResourceNotFoundException, but message "The resource ARN '<distributionConfigurationArn>' was not found." — the bare-ARN template, fixed text "The resource ARN '" ... "' was not found.", again with the request's ARN as its only variable part.

Why: the error message is a requirement. A client, deployment tool or operator that matches AWS's fixed not-found text — or that distinguishes a missing required reference from a plain read miss by that wording — sees a mismatch on an otherwise correct refusal, and text produced against the emulator is not portable back to real AWS. Both checks abort on this assertion, so the rest of what they grade (the post-delete mutation refusal on the dead ARN in the first check) is never reached.

Fix: the not-found branch of the GetDistributionConfiguration and UpdateDistributionConfiguration handlers in the imagebuilder service crate and the shared not-found message formatter they call, selecting the template per call site rather than globally per resource type, so this requirement and the contradicting recording named above can both be satisfied.

Traces: imagebuilder.create-distribution-configuration-get-roundtrip (assert at check line 54, the post-delete Get), imagebuilder.update-distribution-configuration-persists-new-region (assert at check line 66, the post-delete Get).

## Evidence
One replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout: 67/114 passed, 6 mismatched, 41 errored, 0 skipped, bootstrap_signal false. imagebuilder answers (65/84 of its checks pass), so this is a fidelity divergence, not a bootstrap gap.

[mismatch] imagebuilder.create-distribution-configuration-get-roundtrip
  AssertionError: expected message "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'.", got "The resource ARN '<distributionConfigurationArn>' was not found."
  (sequence: CreateDistributionConfiguration -> GetDistributionConfiguration (passes) -> DeleteDistributionConfiguration -> GetDistributionConfiguration; error code ResourceNotFoundException is correct, only the message text diverges. The check then asserts the SAME message for UpdateDistributionConfiguration on the dead ARN, which it never reaches.)

[mismatch] imagebuilder.update-distribution-configuration-persists-new-region
  AssertionError: expected the exact ResourceNotFoundException message AWS returns, got "The resource ARN '<distributionConfigurationArn>' was not found."
  (sequence: CreateDistributionConfiguration -> Get -> UpdateDistributionConfiguration with a second region (both pass) -> DeleteDistributionConfiguration -> GetDistributionConfiguration; code ResourceNotFoundException correct, message text diverges identically.)

In both templates the ARN echoed from the request is the only variable part; its region, account id and generated configuration name are per-run values and are not part of the requirement. The ARNs quoted in the raw replay output (…distribution-configuration/sim2real-ib-dist-8bfa5e0b8468 and …/sim2real-ib-dist-fd0d25eabb33) are generated per run and are examples only.

## Steps to Reproduce
1. Build the emulator from this checkout and boot it.
2. imagebuilder CreateDistributionConfiguration(name=<generated name>, distributions=[{region: <region>, amiDistributionConfiguration: {name: <ami name template>}}], clientToken=<uuid>) and keep the returned distributionConfigurationArn.
3. imagebuilder DeleteDistributionConfiguration(distributionConfigurationArn=<that arn>).
4. imagebuilder GetDistributionConfiguration(distributionConfigurationArn=<that same arn>).
   Expected (these recordings): error code ResourceNotFoundException with message "The following required resource 'DistributionConfiguration' cannot be found: '<that arn>'."
   Observed: error code ResourceNotFoundException with message "The resource ARN '<that arn>' was not found."
5. imagebuilder UpdateDistributionConfiguration(distributionConfigurationArn=<that same arn>, distributions=[...], clientToken=<uuid>) and observe the same wording divergence on the same refusal.
6. Before changing the formatter, reconcile with open issue 20261130T151458Z (same requirement, wire corpus) and open issue 20261125T024626Z (opposite requirement for this operation from another behavioral check), choosing the template per call site.
7. Re-replay imagebuilder.create-distribution-configuration-get-roundtrip and imagebuilder.update-distribution-configuration-persists-new-region, and confirm the check named in 20261125T024626Z has not been re-broken.
