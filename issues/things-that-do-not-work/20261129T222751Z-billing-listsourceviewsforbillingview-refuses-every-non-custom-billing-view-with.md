Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: billing.disassociate-source-views-from-primary-view-rejected billing.list-source-views-for-nonexistent-billing-view-rejected
Issue-Shape-Id: com.amazonaws.billing#AWSBilling
Issue-Key: billing|ListSourceViewsForBillingView|ValidationException
Issue-Commit: 17124d53c5901cd83b41a816886c64ec967c7339

# ListSourceViewsForBillingView refuses every non-CUSTOM billing view with 400 ValidationException, so the PRIMARY view's source views cannot be read at all

> _Note: this issue was identified against the code base at commit `17124d53c5901cd83b41a816886c64ec967c7339`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSourceViewsForBillingView

## Description
Cause 1 of 1: ListSourceViewsForBillingView treats a managed (non-CUSTOM) billing view as having no readable source-view list and refuses the read, instead of answering 200 with the view's source views. Failing checks: billing.disassociate-source-views-from-primary-view-rejected, billing.list-source-views-for-nonexistent-billing-view-rejected.

AWS: ListSourceViewsForBillingView is modelled @readonly and its documentation is "Lists the source views (managed Amazon Web Services billing views) associated with the billing view." (Smithy: ListSourceViewsForBillingView; input arn: BillingViewArn @required, pattern ^arn:aws[a-z-]*:(billing)::[0-9]{12}:billingview/[a-zA-Z0-9/:_\+=\.\-@]{0,75}[a-zA-Z0-9]$; output sourceViews: BillingViewSourceViewsList @required @length(min:1,max:10); errors AccessDeniedException 403, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400, InternalServerException 500). Neither the operation's doc nor any modelled error restricts the operation to views of billingViewType CUSTOM — the only type-shaped restriction in the model is none at all. Recorded behavior: both checks use the real PRIMARY billing view (the single view ListBillingViews(billingViewTypes=["PRIMARY"]) returns) as a POSITIVE CONTROL and ListSourceViewsForBillingView on that PRIMARY arn succeeds against AWS and returns a sourceViews list (one check asserts isinstance(resp["sourceViews"], list); the other reads it twice to compare before/after). So for a PRIMARY view AWS answers HTTP 200 with a sourceViews list, not a refusal. Hypothesis (not stated by the model or asserted by the recording): the list AWS reports for a managed view is the set of managed billing views that view is composed of, which is why the member's @length min is 1 rather than 0.

Emulator: the handler resolves the ARN, then rejects any view for which crate::state::BillingView::is_managed() holds with the modelled ValidationException, HTTP 400, error code "ValidationException", message "Only custom billing views can have source views listed" (reason = field-level, fieldList = [{name: "arn", message: <same sentence>}]). The whole message is fixed text for the class — it interpolates nothing from the request — so the diverging response is exactly: 400 / ValidationException / "Only custom billing views can have source views listed" where AWS answers 200 with a sourceViews list. botocore surfaces it as botocore.errorfactory.ValidationException: An error occurred (ValidationException) when calling the ListSourceViewsForBillingView operation: Only custom billing views can have source views listed.

Why: a client cannot read the source composition of any view the service maintains on its behalf — the PRIMARY view every account has. Any flow that reads a view's sources before acting (a before/after comparison, a reconciliation, a UI that renders the primary view's composition) fails with a hard 400 instead of getting a list, and a client that catches ValidationException to mean "bad input" is told its well-formed, authorized, existing-ARN request is malformed. The refusal also hides the real behavior under test in billing.disassociate-source-views-from-primary-view-rejected: that check's actual assertion (DisassociateSourceViews on the PRIMARY view must be refused 400 ValidationException "Only custom billing views can have source views disassociated", with sourceViewCount and the source-view list unchanged) is never reached, because the pre-read raises first — so DisassociateSourceViews's own PRIMARY-view behavior is still unverified and must be re-checked once this read answers.

Fix: the ListSourceViewsForBillingView handler's view-kind gate — services/service-com-amazonaws-billing-awsbilling/src/ops/list_source_views_for_billing_view.rs, the `if view.is_managed() { return Err(not_a_custom_view()); }` branch and the NOT_A_CUSTOM_VIEW_MESSAGE/not_a_custom_view() refusal it uses — plus whatever in crate::state must hold a managed view's source list so a PRIMARY view has one to report. The managed-target refusal of the two WRITERS (AssociateSourceViews / DisassociateSourceViews) is correct and must stay; only this @readonly read must stop sharing it. Note that the modelled sourceViews @length(min:1) means the fix cannot be "answer the empty list": the state must carry the managed view's sources.

Traces: billing.disassociate-source-views-from-primary-view-rejected (fails on the first call, list_source_views_for_billing_view(arn=<PRIMARY arn>)), billing.list-source-views-for-nonexistent-billing-view-rejected (its nonexistent-ARN refusal passes — 404 ResourceNotFoundException "[<arn>] is an invalid billing view arn" — and it then fails on the PRIMARY positive control).

Not covered by any open issue: 20261115T030950Z-billing-associatesourceviews-error-response.md is about the sourceViews WRITERS answering 404 instead of 403 for a foreign-account ARN, and 20261128T224320Z-billing-getbillingview-wrong-behavior.md is about derivedViewCount; neither touches this read's view-kind gate.

## Evidence
Expected (AWS, from both recordings' positive control): ListSourceViewsForBillingView(arn=<the account's PRIMARY billing view arn, as returned by ListBillingViews(billingViewTypes=["PRIMARY"])>) -> HTTP 200, body carries sourceViews as a list.

Actual (emulator): HTTP 400, Error.Code = "ValidationException", Error.Message = "Only custom billing views can have source views listed" (entirely fixed text; no request value interpolated), reason = field-level with fieldList [{name:"arn"}]. Raised as botocore.errorfactory.ValidationException: An error occurred (ValidationException) when calling the ListSourceViewsForBillingView operation: Only custom billing views can have source views listed.

Source of the refusal: services/service-com-amazonaws-billing-awsbilling/src/ops/list_source_views_for_billing_view.rs lines 436-438 (`if view.is_managed() { return Err(not_a_custom_view()); }`), message constant at line 202.

Side effect: because the refusal happens on a pre-read, the PRIMARY-view rejection behavior of DisassociateSourceViews (expected: 400 ValidationException "Only custom billing views can have source views disassociated", with sourceViewCount and the listed source views unchanged) is never exercised and remains unverified.

## Steps to Reproduce
1. Boot the emulator and point a botocore billing client at it.
2. primary_arn = billing.list_billing_views(billingViewTypes=["PRIMARY"])["billingViews"][0]["arn"]  (succeeds; exactly one PRIMARY view).
3. billing.list_source_views_for_billing_view(arn=primary_arn).
   Expected: HTTP 200 with a "sourceViews" list.
   Actual: HTTP 400 ValidationException "Only custom billing views can have source views listed".
4. Re-replay checks billing.list-source-views-for-nonexistent-billing-view-rejected and billing.disassociate-source-views-from-primary-view-rejected to confirm; the second one additionally asserts DisassociateSourceViews on primary_arn is refused with ValidationException "Only custom billing views can have source views disassociated" and leaves sourceViewCount and the source-view list unchanged — that assertion is only reached once step 3 answers 200.
