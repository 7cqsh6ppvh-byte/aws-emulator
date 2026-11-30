Issue-Source: trace-sweep-divergence
Issue-Trace: pricing-plan-manager-subscription-mutations-on-unknown-well-formed-arn
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: pricing-plan-manager-subscription-mutations-on-unknown-well-formed-arn
Issue-Shape-Id: com.amazonaws.pricingplanmanager#AWSPricingPlanManager
Issue-Key: pricing-plan-manager|AssociateResourcesToSubscription|4xx->4xx|$.message
Issue-Key: pricing-plan-manager|AssociateResourcesToSubscription|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: pricing-plan-manager|AssociateResourcesToSubscription|4xx->4xx|status
Issue-Commit: 665663e652d2a4cd492ca7e04e35ccf79ed0a046

# AssociateResourcesToSubscription validates resource ARNs before the subscription lookup, returning 400 ValidationException instead of 404 ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `665663e652d2a4cd492ca7e04e35ccf79ed0a046`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateResourcesToSubscription

## Description
One cause.

Cause 1 of 1: a mutation aimed at a well-formed but non-existent subscription ARN is answered as a resource-ARN validation failure instead of a missing-subscription failure, so both the HTTP status and the error shape are wrong.

AWS: Smithy model services/service-com-amazonaws-pricingplanmanager-awspricingplanmanager — AssociateResourcesToSubscription (POST /v1/AssociateResourcesToSubscription) takes `arn` (target SubscriptionArn, required, @length 1..2048, arnReference AWS::PricingPlanManager::Subscription) and `resourceArns` (target ResourceArns, required, @length 1..10). ResourceArns' member targets plain `String` — the model places NO pattern, no service-prefix and no resource-type constraint on an entry, and its doc says only "A list of 1 to 10 resource ARNs to include in the subscription." The operation models ResourceNotFoundException (httpError 404, doc: "The specified subscription was not found. Verify that the ARN is correct and that the subscription belongs to your account.", required members `message` and `resourceId`) alongside ValidationException (httpError 400, doc: "The request failed a business rule validation..."). The recording shows the AWS behavior for a request naming a subscription ARN that resolves to nothing: the subscription is resolved FIRST and the call fails 404 ResourceNotFoundException, with the error message's fixed text "Subscription not found: " and ". Verify the ARN is correct and the subscription exists in your account." wrapped around one variable part — the `arn` value taken verbatim from the request (in the recording, the probe's non-existent subscription ARN; that literal value is fill, not part of the requirement). The x-amzn-errortype header must name ResourceNotFoundException to match that shape.

Emulator: answers HTTP 400 with x-amzn-errortype: ValidationException and the message "Invalid resource ARN: <the first resourceArns entry>" (in the replay, a route53 hostedzone ARN). It therefore (a) applies an unmodeled allow-list/pattern check to `resourceArns` entries, rejecting an ARN of a service the model permits, and (b) runs that check BEFORE resolving `arn`, so the dominant fault — the subscription does not exist — is never reported.

Why: a client relying on AWS's behavior branches on the error shape. It retries or re-resolves on ResourceNotFoundException (the subscription was deleted, or it is in the wrong account/region) and surfaces the subscription ARN from `resourceId` to the caller; on ValidationException it instead treats the REQUEST as malformed and will not retry, and it is told the fault lies in the resource ARN list rather than the subscription. Code that catches ResourceNotFoundException to create-then-associate, or that uses 404 to drive cleanup of stale subscription references, never takes that path against the emulator, and nothing can discover that the subscription is missing. The 400-vs-404 difference also misroutes generic SDK retry/error classification.

Fix: AssociateResourcesToSubscription's handler and its request validation. Resolve the `arn` input against subscription state before validating `resourceArns` members, and raise ResourceNotFoundException (404, x-amzn-errortype: ResourceNotFoundException, `message` built from the fixed text above with the request's `arn` substituted, `resourceId` set to that same ARN) when no subscription matches. Separately, drop the unmodeled per-entry ARN service/resource-type check on `resourceArns`: the model constrains only list length (1..10) and member type String, so a well-formed ARN of any service must be accepted at validation time.

Traces: pricing-plan-manager-subscription-mutations-on-unknown-well-formed-arn step task#3 (AssociateResourcesToSubscription).

Note: the open issue "Hashed eTag and numeric createdAt/updatedAt in ListSubscriptions SubscriptionSummary wire form" (20261114T063405Z-pricing-plan-manager-...) is a different pricing-plan-manager defect (ListSubscriptions serialization) and does not cover this error-ordering/status fault.

## Evidence
Replay of fixture pricing-plan-manager-subscription-mutations-on-unknown-well-formed-arn, step task#3, operation AssociateResourcesToSubscription (verdict: mismatch).

Expected (recorded AWS response):
  status: 404
  $headers.x-amzn-errortype: ResourceNotFoundException (shaped)
  $.message: "Subscription not found: <request arn>. Verify the ARN is correct and the subscription exists in your account."
    - fixed text: "Subscription not found: " and ". Verify the ARN is correct and the subscription exists in your account."
    - variable part: the subscription ARN echoed from the request's `arn` member (recorded run: arn:aws:pricingplanmanager::000000000000:subscription:sub_sim2realprobeabsent01)

Actual (emulator):
  status: 400
  $headers.x-amzn-errortype: "ValidationException"  (shape_mismatch)
  $.message: "Invalid resource ARN: <first resourceArns entry>"  (value_mismatch; recorded run: arn:aws:route53:::hostedzone/SIM2REALPROBEZONEf51bd022)

Diverging keys reported: status (404 -> 400), $.message, $headers.x-amzn-errortype.
Divergence key: service=pricing-plan-manager|AssociateResourcesToSubscription|status=404->400|keys=$.message,$headers.x-amzn-errortype,status
Affected steps in cluster: pricing-plan-manager-subscription-mutations-on-unknown-well-formed-arn#task#3

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Fixture pricing-plan-manager-subscription-mutations-on-unknown-well-formed-arn, step task#3, issues POST /v1/AssociateResourcesToSubscription with: `arn` = a well-formed PricingPlanManager subscription ARN that does not exist in the emulator's state, `resourceArns` = a single-element list holding a well-formed ARN for another service (the recording uses a route53 hostedzone ARN), and the required If-Match header.
3. Observe the emulator answers 400 with x-amzn-errortype: ValidationException and message "Invalid resource ARN: <that resource ARN>".
4. Expected: 404 with x-amzn-errortype: ResourceNotFoundException and message "Subscription not found: <the arn from the request>. Verify the ARN is correct and the subscription exists in your account.", plus `resourceId` naming that subscription ARN.
