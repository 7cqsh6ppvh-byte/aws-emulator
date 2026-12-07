Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: arc-zonal-shift__cloudformation.deploy-arc-zonal-shift-zonal-autoshift-configuration-round-trip-and-delete
Issue-Key: arc-zonal-shift|GetManagedResource|ResourceNotFoundException
Issue-Commit: 3075b3ae6bfd3d9e47fea2ebf7a342b1cc00e085

# arc-zonal-shift GetManagedResource answers 404 ResourceNotFoundException for a resource that is no longer managed, where AWS answers 403 AccessDeniedException "Requested resource is not available."

> _Note: this issue was identified against the code base at commit `3075b3ae6bfd3d9e47fea2ebf7a342b1cc00e085`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetManagedResource

## Description
One net-new root cause.

Cause 1 of 1: GetManagedResource's not-managed error branch returns the wrong error class and the wrong message.

AWS: Smithy (services/service-com-amazonaws-arczonalshift-percdataplane/smithy-model/com-amazonaws-arczonalshift-percdataplane.json) models GetManagedResource as GET /managedresources/{resourceIdentifier} with errors AccessDeniedException (@error client, @httpError 403), ResourceNotFoundException (@httpError 404), ValidationException (400), ThrottlingException (429), InternalServerException (500). For a resourceIdentifier that ARC Zonal Shift does not hold as a managed resource — including an ARN whose underlying resource has since been deleted — the recorded behavior is a refusal with error code AccessDeniedException and the message "Requested resource is not available." That message is entirely fixed text for this error class: it interpolates nothing from the request or from state (no ARN, no resource name, no id). The requirement is therefore the 403 status, the AccessDeniedException error code (and the matching x-amzn-errortype) and that exact sentence. This is the same don't-disclose-existence precedence the already-fixed issue 20261022T030820Z-arc-zonal-shift-zonal-shift-error-paths-return.md established for StartZonalShift/CancelZonalShift/UpdateZonalShift; that issue's scope is those three write operations only and does not reach GetManagedResource, so this is a separate branch that was never corrected. Note also the inverse, already-fixed 20261120T043806Z-arc-zonal-shift-startpracticerun-answers-403-accessdeniedexception-instead.md: StartPracticeRun on an unregistered resource is 404, so the two operations are genuinely different and the fix here must not be applied service-wide by flipping the shared helper.

Emulator: the same call answers error code ResourceNotFoundException with the message "The managed resource was not found." — an emulator-authored sentence, at the modeled 404 status for that shape instead of 403.

Why: a client branches on the error code and on x-amzn-errortype for SDK exception dispatch. It catches ResourceNotFoundException (and the SDK instantiates that exception class) where AWS reports AccessDeniedException, so code that must distinguish "this resource is outside my permissions / not available to me" from "this resource does not exist" takes the wrong path: permission and availability failures are silently reported as a missing resource, retry/alarm logic keyed on AccessDeniedException never fires, and a handler written against AWS's 403 never runs. Message-matching clients also see wholly different fixed text.

Fix: the GetManagedResource handler's error path in the arc-zonal-shift crate — the not-managed/unavailable branch must produce AccessDeniedException (403) with the fixed sentence "Requested resource is not available." instead of falling through from the managed-resource state lookup to ResourceNotFoundException. The preceding steps of this check pass (the CloudFormation-created NLB is registered, reads ENABLED with its practice-run outcome alarm, and goes DISABLED after the configuration-removing update), so only this refusal branch is wrong.

Traces: arc-zonal-shift__cloudformation.deploy-arc-zonal-shift-zonal-autoshift-configuration-round-trip-and-delete, at the final expect_error after the stack delete removes the NLB.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, 28/29 passed; the single mismatch:

### arc-zonal-shift__cloudformation
[mismatch] arc-zonal-shift__cloudformation.deploy-arc-zonal-shift-zonal-autoshift-configuration-round-trip-and-delete
  File "check_arc_zonal_shift__cloudformation_deploy_arc_zonal_shift_zonal_autoshift_configuration_round_trip_and_delete.py", line 248, in run
    expect_error(lambda: arc.get_managed_resource(resourceIdentifier=nlb_arn), *_NOT_MANAGED)
  File ... line 137, in expect_error
    assert got == (code, message), f"expected {(code, message)!r}, got {got!r}"
  AssertionError: expected ('AccessDeniedException', 'Requested resource is not available.'), got ('ResourceNotFoundException', 'The managed resource was not found.')

Expected: HTTP 403, Error.Code = AccessDeniedException, Error.Message = "Requested resource is not available." (fixed text; no variable parts).
Actual:   Error.Code = ResourceNotFoundException (modeled @httpError 404), Error.Message = "The managed resource was not found."

The check's own constant is _NOT_MANAGED = ("AccessDeniedException", "Requested resource is not available.").

All earlier assertions in the same check succeeded: stack CREATE_COMPLETE, ZonalAutoshiftConfiguration Ref == the NLB ARN, GetManagedResource reporting arn/zonalAutoshiftStatus=ENABLED/outcomeAlarms [{type: CLOUDWATCH, alarmIdentifier: <alarm arn>}], and zonalAutoshiftStatus=DISABLED after the update that drops the configuration. Model evidence: GetManagedResource declares both AccessDeniedException (403) and ResourceNotFoundException (404), so the emulator is choosing the wrong one of two modeled errors.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay the behavioral check arc-zonal-shift__cloudformation.deploy-arc-zonal-shift-zonal-autoshift-configuration-round-trip-and-delete.
3. It creates a CloudFormation stack with a VPC, two subnets, an internal network load balancer carrying LoadBalancerAttributes zonal_shift.config.enabled=true, a CloudWatch alarm, and an AWS::ARCZonalShift::ZonalAutoshiftConfiguration on the NLB with ZonalAutoshiftStatus ENABLED and a CLOUDWATCH practice-run outcome alarm; it waits for CREATE_COMPLETE.
4. It updates the stack with the same template minus the ZonalAutoshiftConfiguration resource and waits for UPDATE_COMPLETE (GetManagedResource then reports DISABLED — this passes).
5. It deletes the stack and waits for DELETE_COMPLETE, so the NLB no longer exists.
6. Call GetManagedResource (GET /managedresources/{nlb arn}) with that now-deleted NLB ARN: the emulator answers ResourceNotFoundException "The managed resource was not found."; AWS answers 403 AccessDeniedException "Requested resource is not available."
7. Confirm a fix by re-replaying the check id listed in trace_ids.
