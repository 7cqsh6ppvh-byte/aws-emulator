Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda.capacity-provider-operator-role-without-ec2-policy-rejected
Issue-Key: iam__lambda.capacity-provider-operator-role-without-ec2-policy-rejected|_delete_provider#35|AssertionError|raise AssertionError(f"capacity provider still present {budget_s}s after its delete")
Issue-Commit: e854819b6d61ecfd629981ebacc420a88c022af7

# iam__lambda: the Lambda capacity-provider lifecycle does not converge — GetCapacityProvider still answers 200 for a provider just deleted, and the create/Active legs consume the whole check budget

> _Note: this issue was identified against the code base at commit `e854819b6d61ecfd629981ebacc420a88c022af7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteCapacityProvider

## Description
One cause. Cause 1 of 1: the capacity-provider lifecycle a caller must be able to drive end to end — create, reach Active, delete, and read back a 404 — does not converge inside the check's budget, and the one observable the check captured is GetCapacityProvider still answering 200 for a provider whose DeleteCapacityProvider has already been accepted.

AWS:      Smithy (com.amazonaws.lambda#AWSGirApiService): DeleteCapacityProvider is DELETE /2025-11-30/capacity-providers/{CapacityProviderName}, @idempotent, success code 202, and it returns the required CapacityProvider member; its modeled errors include ResourceConflictException (409) and ResourceNotFoundException (404). GetCapacityProvider is GET on the same URI, success 200, and models ResourceNotFoundException (404). CapacityProvider.State is required and targets CapacityProviderState, whose values are exactly Pending, Active, Failed, Deleting. So the lifecycle AWS guarantees is: the accepted create settles to Active; DeleteCapacityProvider is accepted 202 and the provider moves to Deleting, during which GetCapacityProvider may still answer 200; it then ceases to exist and GetCapacityProvider answers 404 ResourceNotFoundException. That refusal's message is recorded behavior only; the recording shows the fixed text "Capacity provider not found: " + ". Check that the ARN is correct and the capacity provider exists in this Region." with one variable slot, the provider's own ARN built from the request's region, account and provider name.
Emulator: the check never gets a 404 out of GetCapacityProvider after the delete. It fails with "capacity provider still present -32.4312327990001s after its delete" — the budget it had left for the delete-to-404 wait was already NEGATIVE when the wait started (the check computes it as min(300, time_left - 90)), so the loop raised on its first poll after DeleteCapacityProvider was accepted. Two things are therefore visible: (i) GetCapacityProvider answers 200 for a provider whose delete has been accepted, and (ii) the legs before the delete had already consumed all but ~58 s of the check's budget. A single 200 immediately after the delete is NOT by itself a divergence — AWS allows state Deleting to be readable — so the gradeable defect is that the lifecycle as a whole does not converge within the time the check allots it. Hypothesis (neither the model nor the recording states which leg is slow, because the assertion fired before any delete polling could happen): the preceding create-and-settle-to-Active legs, not the delete, consumed the budget, and the delete-to-404 transition was never given a chance to be observed at all.
Why:      A client cannot drive a capacity provider through its own lifecycle. It cannot tell when a delete has taken effect, because the provider keeps reading back 200 and never reaches the 404 that is the only signal the name is free again; and anything that creates a provider, waits for Active and then tears it down inside a bounded window does not finish. The check this blocks also grades the two refusals on the way in — InvalidParameterValueException for an operator role without the EC2 operator permissions, and the ResourceNotFoundException message above for reading a provider whose create was refused — and those verdicts are lost with it.
Fix:      The lambda service's capacity-provider state machine and its handlers: DeleteCapacityProvider must move the provider to Deleting and then remove it so GetCapacityProvider answers 404 ResourceNotFoundException with the message above, and CreateCapacityProvider must settle an accepted provider to Active promptly rather than holding the caller for the better part of a lifecycle budget. The state transitions belong in the capacity-provider state, the refusal and its message in GetCapacityProvider's handler.
Related, does not cover this: 20261205T160816Z-lambda-createfunction-accepts-a-capacityproviderconfig-naming-an-absent.md (CreateFunction validating a CapacityProviderConfig, not the provider's own lifecycle), 20261025T022656Z-lambda-six-further-causes-aws-lambda-capacityprovider-unknown.md and 20261109T163411Z-cloudformation-ec2-iam-lambda-cloudformation-does-not-recognize-aws-lambda-capacityprovider-so.md (both the CloudFormation AWS::Lambda::CapacityProvider resource type, not the lambda API). None carries this check's replay key.
Traces:   iam__lambda.capacity-provider-operator-role-without-ec2-policy-rejected.

## Evidence
Failing check: [mismatch] iam__lambda.capacity-provider-operator-role-without-ec2-policy-rejected

Replay output:
  File "check_iam__lambda_capacity_provider_operator_role_without_ec2_policy_rejected.py", line 274, in run
    _delete_provider(lam, name, 300.0 if left is None else min(300.0, left - 90))
  File "check_iam__lambda_capacity_provider_operator_role_without_ec2_policy_rejected.py", line 171, in _delete_provider
    raise AssertionError(f"capacity provider still present {budget_s}s after its delete")
  AssertionError: capacity provider still present -32.4312327990001s after its delete

Reading the two facts out of that line:
- The wait budget printed is -32.43 s. The check computes it as min(300.0, ctx.time_left() - 90), so time_left() was about 57.6 s when the delete was reached: the create-and-settle legs had already consumed all but ~58 s of the check's budget.
- Because the budget was already past, _delete_provider's loop raised on its first GetCapacityProvider after DeleteCapacityProvider had been accepted — i.e. that Get answered 200 with the provider rather than 404.

Expected, from the model and the check: DeleteCapacityProvider accepted (202, returning the CapacityProvider), the provider in State "Deleting" (CapacityProviderState is exactly Pending|Active|Failed|Deleting), and GetCapacityProvider then answering HTTP 404 ResourceNotFoundException with the message "Capacity provider not found: arn:aws:lambda:<region>:<account>:capacity-provider:<name>. Check that the ARN is correct and the capacity provider exists in this Region." — fixed text "Capacity provider not found: " and ". Check that the ARN is correct and the capacity provider exists in this Region.", single slot the provider ARN assembled from the request's region, account and provider name. The region/account/name of any one replay fill that slot and are not part of the requirement.

Actual: GetCapacityProvider answers 200 for the deleted provider, and the check has no budget left in which to observe a transition to 404.

The assertions this failure prevents from being reached (they come after the delete in the same check): GetCapacityProvider on the deleted name must answer the ResourceNotFoundException above. The assertions it had already passed: CreateCapacityProvider with an operator role lacking the AWSLambdaManagedEC2ResourceOperator permissions is refused InvalidParameterValueException with "The operator role is invalid or doesn't have sufficient permissions. Verify the role and permissions and try again.", and the refused provider reads back as the same ResourceNotFoundException.

## Steps to Reproduce
1. Create a VPC subnet and security group, and an IAM role trusted by Lambda with the AWSLambdaManagedEC2ResourceOperator statements attached as an inline policy.
2. Call CreateCapacityProvider with that role in PermissionsConfig.CapacityProviderOperatorRoleArn, a VpcConfig naming the subnet and security group, InstanceRequirements.Architectures ["x86_64"] and CapacityProviderScalingConfig.MaxVCpuCount 16.
3. Poll GetCapacityProvider until CapacityProvider.State is Active, timing how long it takes. Expected: it settles promptly. Observed in replay: the create-and-settle legs consume all but ~58 s of a multi-minute check budget.
4. Call DeleteCapacityProvider on that name. Expected: HTTP 202 returning the CapacityProvider, then State "Deleting".
5. Poll GetCapacityProvider on the same name. Expected: it stops answering 200 and answers HTTP 404 ResourceNotFoundException with "Capacity provider not found: arn:aws:lambda:<region>:<account>:capacity-provider:<name>. Check that the ARN is correct and the capacity provider exists in this Region." Actual: it keeps answering 200 with the provider.
6. Re-replay iam__lambda.capacity-provider-operator-role-without-ec2-policy-rejected and confirm it completes, including the final read-back of the deleted provider.
