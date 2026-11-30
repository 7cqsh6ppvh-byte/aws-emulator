Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-distribution-config-multi-region
Issue-Step: teardown#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-distribution-config-multi-region
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|GetDistributionConfiguration|4xx->4xx|$.message
Issue-Commit: 6293e94e66eb590c66bb28f62c44d132f1b51feb

# imagebuilder GetDistributionConfiguration not-found message uses the bare-ARN wording where this fixture records the resource-labelled template

> _Note: this issue was identified against the code base at commit `6293e94e66eb590c66bb28f62c44d132f1b51feb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDistributionConfiguration

## Description
ONE net-new root cause (Cause 1 of 1) in the Image Builder distribution-configuration read path's not-found refusal text, observed on the wire corpus simparity-wire-aws-v1. The replay reported this cluster as neither blocked by an unimplemented stub nor owned by any open issue.

CONFLICT TO RECONCILE, stated up front: open issue 20261125T024626Z-ec2-iam-imagebuilder-image-builder-getdistributionconfiguration-not-found-message-now-uses.md asserts the OPPOSITE requirement for this exact operation — that AWS answers the bare-ARN wording and the resource-labelled template is the defect — and it was filed against a behavioral recording. It does not carry this fixture's replay key (it carries a behavioral check id), so it does not cover this step, and the emulator now serves the wording that THIS recording rejects. A fixer must reconcile the two recordings rather than flipping the formatter blind: the hypothesis recorded in that issue is that "The following required resource '<Type>' cannot be found: '<arn>'." is AWS's wording when a resource is validated as a required REFERENCE of another request, while a resource's OWN Get* answers the bare-ARN text — if so, the formatter must be chosen per call site, and this fixture's step says which one this call site needs.

Cause 1 of 1: GetDistributionConfiguration on a distribution-configuration ARN that no longer exists (the fixture's teardown read after the configuration was deleted) is refused with the right status and error code but the wrong message text.

AWS: recorded behavior only for the message text. Smithy (services/service-com-amazonaws-imagebuilder-imagebuilder/smithy-model/com-amazonaws-imagebuilder-imagebuilder.json): GetDistributionConfiguration is a GET with required httpQuery input member distributionConfigurationArn and success 200; ResourceNotFoundException is not bound to the operation, so the model states nothing about this refusal and the requirement comes from the recording. The recorded response is HTTP 404 with message "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'." — fixed text "The following required resource '", the resource label DistributionConfiguration, "' cannot be found: '" and "'." — whose only variable part is the distribution-configuration ARN echoed from the request. The region, 12-digit account id and generated configuration name inside the recorded ARN are per-run values filling that template, not part of the requirement.
Emulator: same HTTP 404 and the same error code, but message "The resource ARN '<distributionConfigurationArn>' was not found." — the bare-ARN template, fixed text "The resource ARN '" ... "' was not found.", again with the ARN as its only variable part.
Why: the error message is a requirement. A client, deployment tool or operator that matches AWS's fixed not-found text — or that distinguishes a missing required reference from a plain read miss by that wording — sees a mismatch on an otherwise correct refusal, and text produced against the emulator is not portable back to real AWS.
Fix: the not-found branch of the GetDistributionConfiguration handler in the imagebuilder service crate and the shared not-found message formatter it calls, choosing the template per call site so that both this fixture's step and the conflicting behavioral recording are satisfied rather than alternating between them.
Traces: imagebuilder-distribution-config-multi-region#teardown#6.

## Evidence
One replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 53 fixtures replayed, 479 steps, 401 passed, 71 mismatched, 0 errored, 7 blocked, score 83.7%, bootstrap_signal false, emulator_up true. imagebuilder answers (other imagebuilder steps pass), so this is a fidelity divergence, not a bootstrap gap.

Divergence cluster service=imagebuilder|GetDistributionConfiguration|status=404->404|keys=$.message
  fixture_id: imagebuilder-distribution-config-multi-region
  step_key:   teardown#6
  verdict:    mismatch — expected_status 404, actual_status 404
  affected:   imagebuilder-distribution-config-multi-region#teardown#6 (1)
  stub_path:  (empty)   owned_by: (empty)
  detail:     $.message: value_mismatch
    Expected (AWS): "The following required resource 'DistributionConfiguration' cannot be found: '<distributionConfigurationArn>'."
    Actual (emulator): "The resource ARN '<distributionConfigurationArn>' was not found."

The status (404) and the error code agree; the entire divergence is the fixed text of the message. In both templates the ARN echoed from the request is the only variable part — the region, account id and generated configuration name inside it are per-run values and are not part of the requirement.

Note the direct contradiction with open issue 20261125T024626Z-ec2-iam-imagebuilder-image-builder-getdistributionconfiguration-not-found-message-now-uses.md, which records the bare-ARN wording as AWS's answer for this same operation from a behavioral check; it carries no wire fixture key, so it does not gate this step.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay the wire corpus simparity-wire-aws-v1.
2. imagebuilder CreateDistributionConfiguration(name='<n>', distributions=[{region:'<regionA>', amiDistributionConfiguration:{...}}, {region:'<regionB>', amiDistributionConfiguration:{...}}]) and keep the returned distributionConfigurationArn.
3. imagebuilder DeleteDistributionConfiguration(distributionConfigurationArn=<that arn>).
4. imagebuilder GetDistributionConfiguration(distributionConfigurationArn=<that same arn>).
   Expected (this recording): HTTP 404, message "The following required resource 'DistributionConfiguration' cannot be found: '<that arn>'."
   Observed: HTTP 404, message "The resource ARN '<that arn>' was not found."
5. Before changing the formatter, reconcile with open issue 20261125T024626Z (which requires the bare-ARN wording for this operation from a behavioral check) — pick the template per call site rather than per resource type, so that a required-reference validation and a resource's own read can differ.
6. Re-replay fixture imagebuilder-distribution-config-multi-region and confirm teardown#6 passes, and re-run the behavioral check named in that issue to confirm it has not been re-broken.
