Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: billing.get-resource-policy-not-found-when-unshared
Issue-Shape-Id: com.amazonaws.billing#AWSBilling
Issue-Key: billing.get-resource-policy-not-found-when-unshared|_client_error#3|AssertionError|raise AssertionError(
Issue-Commit: 572ad11dcf70b54d8f545de267093e98d075c7f6

# GetResourcePolicy answers 200 for the account's PRIMARY (managed) billing view instead of refusing 404 ResourceNotFoundException "The custom billing view does not exist."

> _Note: this issue was identified against the code base at commit `572ad11dcf70b54d8f545de267093e98d075c7f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetResourcePolicy

## Description
Cause 1 of 1: GetResourcePolicy treats "the ARN resolves to a billing view this account holds" as sufficient for a 200, so the PRIMARY (managed) billing view — a view that can never carry a resource policy — is answered a success with no `policy` member instead of the resource-not-found refusal AWS serves for it. Failing check: billing.get-resource-policy-not-found-when-unshared.

AWS: only CUSTOM billing views are addressable by the resource-policy surface; the PRIMARY view is not a resource-policy resource at all, so GetResourcePolicy on it is refused with HTTP 404 `ResourceNotFoundException` and the message "The custom billing view does not exist." (fixed text in full — this message has NO variable parts interpolated from the request or from state; the ARN is reported separately in the error's resourceId/resourceType members, not in the sentence). Smithy (services/service-com-amazonaws-billing-awsbilling/smithy-model/com-amazonaws-billing-awsbilling.json): GetResourcePolicy.resourceArn is @required with pattern ^arn:aws[a-z-]*:(billing)::[0-9]{12}:...$; modelled errors include ResourceNotFoundException @httpError 404 ("The specified ARN in the request doesn't exist."), AccessDeniedException 403, ValidationException 400. The model does not state which view types are policy-addressable, so the PRIMARY-view verdict is recorded behavior only: the recording shows the same ARN resolving fine through GetBillingView (200, billingView.arn == the PRIMARY arn) while GetResourcePolicy on it is refused 404 ResourceNotFoundException with that sentence — i.e. the refusal is about the resource-policy resource, not about the ARN being unresolvable.

Emulator: the call SUCCEEDS. Replay shows HTTP 200 with body {'resourceArn': 'arn:aws:billing::<account>:billingview/primary'} and no `policy` member, on the ARN returned by ListBillingViews(billingViewTypes=['PRIMARY']). The handler resolves the ARN against the store, computes `!view.is_managed()` only to decide whether to LOOK UP a document, and then unconditionally returns Ok(...) with `policy` elided for a managed view (see Traces for the lines).

Why: a client that uses GetResourcePolicy to decide whether an ARN is a policy-bearing resource is told "yes, and it has no policy" for the PRIMARY view, where AWS says "that custom billing view does not exist". Code paths that branch on ClientError/ResourceNotFoundException (import/sync tools that enumerate views and read each one's policy, IaC drift detection, permission auditors) never take their not-applicable branch; they instead record the PRIMARY view as a shareable resource with an empty policy and may go on to attempt a policy write against it. Negative-path tests written against AWS fail against the emulator.

This is the overshoot of the fix for the resolved issue 20261129T124400Z-billing-getresourcepolicy-error-response.md ("GetResourcePolicy answers the 'ARN doesn't exist' 404 for a custom billing view that DOES exist but has no policy attached"), which also recommended dropping the 404 for case (b), the MANAGED/PRIMARY view. The CUSTOM-view-with-no-policy part of that change is correct and is NOT being disputed here: only the managed-view case must go back to the 404 refusal. See also the resolved 20261123T074606Z-billing-getresourcepolicy-event-propagation.md. The call here is not refused, it succeeds, so this is a new divergence rather than a left-refused fix.

Fix: the GetResourcePolicy handler's existence/eligibility decision (services/service-com-amazonaws-billing-awsbilling/src/ops/get_resource_policy.rs). The managed-view case must branch to the modelled ResourceNotFoundException carrying AWS's fixed sentence (the same payload the handler already builds for a policy-ineligible view), while a CUSTOM view with no attached document keeps answering 200 with `policy` omitted.

## Evidence
Check billing.get-resource-policy-not-found-when-unshared asserts: code == "ResourceNotFoundException" and Message == "The custom billing view does not exist.", with a positive control that GetBillingView resolves the same ARN.

Expected (AWS): GetResourcePolicy(resourceArn=<PRIMARY view arn>) -> HTTP 404, Error.Code = "ResourceNotFoundException", Error.Message = "The custom billing view does not exist." (fixed text, no interpolated values). GetBillingView(arn=<same arn>) -> 200 with billingView.arn == that arn.

Actual (emulator): GetResourcePolicy(resourceArn=<PRIMARY view arn>) -> HTTP 200, body {'resourceArn': 'arn:aws:billing::000000000000:billingview/primary'} (account id and ARN are per-environment values, not part of the requirement), content-type application/x-amz-json-1.1, no `policy` member. Harness verdict:
  AssertionError: expected GetResourcePolicy to be rejected, but it SUCCEEDED and returned {'resourceArn': 'arn:aws:billing::000000000000:billingview/primary', 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}

Emulator source (services/service-com-amazonaws-billing-awsbilling/src/ops/get_resource_policy.rs:212-239): the only 404 is raised when the ARN resolves to no stored view at all (lines 218-222); a resolved MANAGED view sets addresses_custom_view = false (line 223), which merely skips the document lookup (lines 232-234), and the handler then returns Ok(GetResourcePolicyOutput { resource_arn, policy: None }) (lines 236-239). The in-code comment states EXISTENCE is "the only thing the modelled 404 reports", which is what makes the PRIMARY view a 200.

## Steps to Reproduce
1. Call ListBillingViews(billingViewTypes=["PRIMARY"]) and take the single returned billingViews[0].arn (the account's PRIMARY billing view).
2. Call GetResourcePolicy(resourceArn=<that PRIMARY arn>).
3. Observe HTTP 200 with a body carrying only resourceArn and no policy. AWS refuses this call with HTTP 404 ResourceNotFoundException and the message "The custom billing view does not exist.".
4. Positive control, which passes in both: call GetBillingView(arn=<the same PRIMARY arn>) and observe 200 with billingView.arn equal to that ARN — the ARN is resolvable, but it is not a resource-policy resource.
