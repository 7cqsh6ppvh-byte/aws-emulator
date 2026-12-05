Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sns.authenticate-on-unsubscribe-refuses-the-anonymous-unsubscribe-url
Issue-Shape-Id: com.amazonaws.sns#AmazonSimpleNotificationService
Issue-Key: sns.authenticate-on-unsubscribe-refuses-the-anonymous-unsubscribe-url|_until_listed#24|Timeout|time.sleep(2)
Issue-Commit: f9fd4bcb4f68e841c47c6e6730ec655d2aadd9e5

# sns: the AuthenticateOnUnsubscribe protection scenario reaches no verdict — the anonymous UnsubscribeURL 403 refusal, ConfirmationWasAuthenticated and the unprotected twin's 200/UnsubscribeConfirmation are never observable

> _Note: this issue was identified against the code base at commit `f9fd4bcb4f68e841c47c6e6730ec655d2aadd9e5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ConfirmSubscription

## Description
Cause 1 of 1: SNS's https delivery plus its self-service unsubscribe front door never settle for a subscription confirmed with AuthenticateOnUnsubscribe=true, so the entire protection differential is unobservable — the check is cut at the harness ceiling with no status code, no error document and no UnsubscribeConfirmation produced. The emulator's answer is 'no answer'. The 60 s figure is the harness ceiling, not a requirement; the defect is that the flow never settles.

NOT COVERED BY, BUT RELATED TO, open issues 20261204T130848Z-iam-lambda-sns-sqs-the-anonymous-unsubscribeurl-unsubscribeconfirmation.md and 20261129T182657Z-iam-lambda-sns-sqs-a-delivered-notification-s.md. Both carry a DIFFERENT check id, under the iam__lambda__sns__sqs heading, and neither carries this check's replay key, so the suite does not treat either as owning this failure. They are grounded in the plain anonymous-unsubscribe flow (one in a 60 s cut of it, one in a ConnectionError against an announced loopback:443 authority). This check is grounded in the AUTHENTICATED-unsubscribe protection on top of it: ConfirmSubscription's AuthenticateOnUnsubscribe flag, the ConfirmationWasAuthenticated subscription attribute it sets, the 403 AuthorizationError refusal of the anonymous UnsubscribeURL of a protected subscription, the survival of that subscription across the refusal, and the fact that a signed Unsubscribe by the owner still removes it. Fixing the delivery hang or the announced authority alone would not close this: none of the AuthenticateOnUnsubscribe behaviour above is exercised by those issues' checks.

AWS:      Smithy (com.amazonaws.sns#AmazonSimpleNotificationService): ConfirmSubscription input TopicArn + Token required with optional AuthenticateOnUnsubscribe, documented as 'Disallows unauthenticated unsubscribes of the subscription. If the value of this parameter is true and the request has an Amazon Web Services signature, then only the topic owner and the subscription owner can unsubscribe the endpoint. The unsubscribe action requires Amazon Web Services authentication.'; output SubscriptionArn. Its modeled refusal AuthorizationErrorException carries awsQueryError code AuthorizationError with HTTP 403 (the same error is modeled on Unsubscribe and GetSubscriptionAttributes). GetSubscriptionAttributes answers an Attributes map, which for a confirmed subscription includes ConfirmationWasAuthenticated. The POSTed https envelope and the anonymous ?Action=Unsubscribe front door are recorded behavior only (not modeled). Against AWS the whole scenario completes promptly and every step is observable: (a) Subscribe with Protocol https POSTs a SubscriptionConfirmation whose Token ConfirmSubscription accepts, once with AuthenticateOnUnsubscribe=true and once without; (b) GetSubscriptionAttributes then reports ConfirmationWasAuthenticated 'true' for the protected subscription and 'false' for the unprotected twin; (c) Publish POSTs a Notification to each endpoint carrying an UnsubscribeURL on an authority the client can actually reach; (d) an anonymous, unsigned GET of the PROTECTED subscription's UnsubscribeURL is refused HTTP 403 with an SNS query-protocol error document in the http://sns.amazonaws.com/doc/2010-03-31/ namespace whose Error/Code is AuthorizationError and whose Error/Message is the fixed text 'This subscription may only be deleted by an authorized user.' (that message has no variable part), and ListSubscriptionsByTopic still lists that subscription unchanged; (e) the same anonymous GET of the UNPROTECTED twin's UnsubscribeURL answers HTTP 200 with an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document, its topic then lists the subscription as 'Deleted', and exactly ONE UnsubscribeConfirmation is POSTed to the endpoint, with header x-amz-sns-message-type: UnsubscribeConfirmation and a body TopicArn naming that topic and no other; (f) a signed Unsubscribe by the owner still removes the protected subscription, after which its topic lists nothing. The requirements are the 403 + AuthorizationError + that fixed message, the 200 + UnsubscribeResponse document and namespace, the ConfirmationWasAuthenticated true/false asymmetry, the single UnsubscribeConfirmation for the unprotected topic only, and the protected subscription's survival; the host, port, topic/subscription ARNs, MessageId, Token and Timestamp are per-run values from the request and the emulator's own state and are never literals from a recording.
Emulator: the check produces no verdict. The replay reports, for sns.authenticate-on-unsubscribe-refuses-the-anonymous-unsubscribe-url (verdict mismatch): `Error: Check timed out after 60.0s`. Nothing is asserted: no ConfirmationWasAuthenticated pair, no delivered Notification/UnsubscribeURL, no 403 AuthorizationError document, no 200 UnsubscribeResponse, no UnsubscribeConfirmation POST and no final signed Unsubscribe. One awaited step — the https POST of the SubscriptionConfirmation or of the Notification, the anonymous GET of the announced UnsubscribeURL, or the UnsubscribeConfirmation that must follow it — never arrives and the check spins on its poll until the budget ends. Hypothesis: the hang is on an awaited outbound https delivery rather than on a control-plane call, since the control-plane calls the check makes (CreateTopic, Subscribe, ConfirmSubscription, GetSubscriptionAttributes, Publish, ListSubscriptionsByTopic, Unsubscribe) all return synchronously.
Why:      a client gets no self-service unsubscribe and, more seriously, no way to rely on the protection AuthenticateOnUnsubscribe exists to give. The security-relevant asymmetry — a protected subscription MUST refuse the anonymous UnsubscribeURL 403 AuthorizationError and survive it, while an unprotected one MUST yield to it with 200 and exactly one UnsubscribeConfirmation — cannot be verified in either direction, so an integration cannot distinguish 'protected' from 'silently unprotected'. And because the call hangs instead of failing fast, callers block rather than erroring.
Fix:      SNS's http/https outbound delivery path and the front-door handler for the anonymous ?Action=Unsubscribe URL it announces: the delivery worker that POSTs SubscriptionConfirmation / Notification / UnsubscribeConfirmation envelopes, the composition of the envelope's UnsubscribeURL from the authority the emulator is actually reached on, ConfirmSubscription's handling of AuthenticateOnUnsubscribe and the ConfirmationWasAuthenticated attribute it must record for GetSubscriptionAttributes, and the authorization check on that front-door route that must answer 403 AuthorizationError for a protected subscription (leaving it in place) and 200 UnsubscribeResponse plus one UnsubscribeConfirmation delivery otherwise.
Traces:   sns.authenticate-on-unsubscribe-refuses-the-anonymous-unsubscribe-url.

## Evidence
Failing check (verdict mismatch) under the suite heading ### sns:

  [mismatch] sns.authenticate-on-unsubscribe-refuses-the-anonymous-unsubscribe-url
  Error: Check timed out after 60.0s

The steps it never gets through (abridged, from the replayed check source):
  protected, conf_p = _subscribe_and_capture_confirmation(ctx, protected_topic, endpoint, capture)
  unprotected, conf_o = _subscribe_and_capture_confirmation(ctx, open_topic, endpoint, capture)
  sns.confirm_subscription(TopicArn=protected_topic, Token=conf_p["body"]["Token"], AuthenticateOnUnsubscribe="true")
  sns.confirm_subscription(TopicArn=open_topic, Token=conf_o["body"]["Token"])
  assert {name: get_subscription_attributes(...)["Attributes"]["ConfirmationWasAuthenticated"] ...} == {"protected": "true", "unprotected": "false"}
  sns.publish(TopicArn=t, Message=b)   # for both topics; capture each Notification's UnsubscribeURL
  status, xml = _anonymous_get(ctx, unsub_url[protected_topic])
  assert (status, Error/Code, Error/Message) == (403, "AuthorizationError",
          "This subscription may only be deleted by an authorized user.")
  assert _listed(sns, protected_topic) == [protected]          # survives the refused unsubscribe
  status, xml = _anonymous_get(ctx, unsub_url[open_topic])
  assert (status, root tag) == (200, "{http://sns.amazonaws.com/doc/2010-03-31/}UnsubscribeResponse")
  _until_listed(sns, open_topic, ["Deleted"])
  assert [(x["headers"]["x-amz-sns-message-type"], x["body"]["TopicArn"]) for x in byes] == [("UnsubscribeConfirmation", open_topic)]
  sns.unsubscribe(SubscriptionArn=protected); _until_listed(sns, protected_topic, [])

Expected (AWS): all of it completes well inside the budget. The anonymous GET of a protected subscription's UnsubscribeURL answers HTTP 403 with Error/Code AuthorizationError and the fixed message text 'This subscription may only be deleted by an authorized user.' (no variable part), the subscription stays listed; the unprotected twin's URL answers HTTP 200 with an UnsubscribeResponse document in the http://sns.amazonaws.com/doc/2010-03-31/ namespace, its topic reports 'Deleted', and exactly one UnsubscribeConfirmation is POSTed for that topic alone; ConfirmationWasAuthenticated is 'true' for the protected subscription and 'false' for the twin; a signed Unsubscribe then removes the protected subscription.

Actual (emulator): none of those observations is produced. The check is killed at the 60 s ceiling, so the emulator returned no HTTP status, no error code, no error message, no XML document and no UnsubscribeConfirmation for any step of the scenario.

## Steps to Reproduce
1. Build and boot the emulator from this checkout; note the authority (host:port) its API is actually served on.
2. sns CreateTopic --name t-protected and sns CreateTopic --name t-open.
3. Stand up an https endpoint that records every request POSTed to it (e.g. a Lambda function URL writing each request's x-amz-sns-* headers and body into an SQS capture queue).
4. For each topic: sns Subscribe --topic-arn <topic> --protocol https --notification-endpoint <endpoint> --return-subscription-arn, then wait for the SubscriptionConfirmation POST. Observe how long each delivery takes to appear.
5. sns ConfirmSubscription --topic-arn t-protected --token <its Token> --authenticate-on-unsubscribe true, and sns ConfirmSubscription --topic-arn t-open --token <its Token> (no flag).
6. sns GetSubscriptionAttributes for both: against AWS ConfirmationWasAuthenticated is 'true' for the protected subscription and 'false' for the other.
7. sns Publish to each topic and wait for the Notification POSTs; read each captured body's UnsubscribeURL.
8. GET the PROTECTED subscription's UnsubscribeURL anonymously (no SigV4, redirects disabled). Against AWS: HTTP 403 with an SNS query error document whose Error/Code is AuthorizationError and Error/Message is 'This subscription may only be deleted by an authorized user.'; ListSubscriptionsByTopic for t-protected still lists the subscription.
9. GET the UNPROTECTED twin's UnsubscribeURL the same way. Against AWS: HTTP 200 with an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document, ListSubscriptionsByTopic for t-open then shows 'Deleted', and exactly one UnsubscribeConfirmation POST arrives for t-open (header x-amz-sns-message-type: UnsubscribeConfirmation) and none for t-protected.
10. sns Unsubscribe --subscription-arn <protected subscription> (signed, by the owner): against AWS it succeeds and t-protected then lists nothing.
11. Against the emulator the sequence does not complete: whichever of steps 4/7/8/9 is awaited never arrives, and a caller polling for it spins indefinitely (the suite cuts the check at 60 s with 'Check timed out after 60.0s').
12. Or replay the check id in trace_ids.
