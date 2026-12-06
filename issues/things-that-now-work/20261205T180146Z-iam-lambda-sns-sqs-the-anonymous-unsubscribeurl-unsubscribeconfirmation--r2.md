Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms
Issue-Key: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms|_until_listed#29|Timeout|time.sleep(2)
Issue-Commit: d3f379104ca17c54ed37bc435ed058cff9c1a31d

# iam__lambda__sns__sqs: the anonymous-UnsubscribeURL / UnsubscribeConfirmation round trip still never settles — the scenario is cut at the harness ceiling with no status, no XML document and no UnsubscribeConfirmation produced

> _Note: this issue was identified against the code base at commit `d3f379104ca17c54ed37bc435ed058cff9c1a31d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Publish

## Description
Cause 1 of 1 (1 cause in this issue): SNS's outbound http/https delivery path and the front door for the anonymous `?Action=Unsubscribe` URL it announces never settle, so the entire self-service unsubscribe scenario is unobservable. The emulator's answer is 'no answer': the check spins on an awaited step and is terminated by the harness budget. Failing check id: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms (verdict mismatch).

NOTE ON PRIOR FILINGS — this failure is not covered by any of them, and the suite marks it neither 'ALREADY FILED' nor 'OWNED by'. (a) RESOLVED issue 20261204T130848Z-iam-lambda-sns-sqs-the-anonymous-unsubscribeurl-unsubscribeconfirmation.md claimed exactly this check id and exactly this failure mode (a 60 s cut of the same flow); its fix did NOT take effect, because the same check is cut at the same ceiling again on this replay. A resolved issue never covers a live failure, so this is filed. This is NOT a refusal (no error code and no non-2xx is produced at all — the flow simply never settles), so it is not described as a refusal regression. (b) OPEN issue 20261129T182657Z-iam-lambda-sns-sqs-a-delivered-notification-s.md carries this same check id but is grounded in a DIFFERENT observable: there the flow DID reach the UnsubscribeURL fetch and was refused at connect time (requests.exceptions.ConnectionError against the announced authority 127.0.0.1:443, [Errno 111] Connection refused), which is the replay key it carries. On this replay no such connection error is ever produced, so fixing only the announced authority would leave this hang in place and that issue does not cover it. (c) OPEN issue 20261205T080213Z-sns-the-authenticateonunsubscribe-protection-scenario-reaches-no-verdict.md is grounded in a different check id, under service heading `sns`, and covers the AuthenticateOnUnsubscribe protection differential (403 AuthorizationError, ConfirmationWasAuthenticated) layered on top of this flow, not the plain anonymous round trip.

AWS:      Smithy (com.amazonaws.sns#AmazonSimpleNotificationService) models the control-plane calls this scenario uses: Subscribe; ConfirmSubscription (input TopicArn + Token required, optional AuthenticateOnUnsubscribe; output SubscriptionArn); Unsubscribe (input SubscriptionArn required, empty output; modeled refusals include AuthorizationErrorException -> awsQueryError AuthorizationError / HTTP 403 and NotFoundException -> NotFound / 404); Publish (input Message required, output MessageId); ListSubscriptionsByTopic (input TopicArn required, output Subscriptions, paginated on NextToken). The envelope SNS POSTs to an http/https subscriber, and the anonymous `?Action=Unsubscribe` front door it announces, are NOT in the model — recorded behavior only. As recorded, the whole scenario completes promptly and every step is observable: (a) Subscribe with Protocol=https POSTs a SubscriptionConfirmation whose Token ConfirmSubscription accepts, returning that subscription's ARN; (b) Publish POSTs a Notification whose SigningCertURL / SubscribeURL / UnsubscribeURL members all name ONE authority the receiving client can actually reach; (c) an anonymous, unsigned GET of UnsubscribeURL answers HTTP 200 with an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document; (d) exactly ONE UnsubscribeConfirmation is then POSTed for that topic, carrying the headers x-amz-sns-message-type: UnsubscribeConfirmation plus x-amz-sns-message-id, x-amz-sns-topic-arn and x-amz-sns-subscription-arn naming that message, that topic and that subscription; (e) ConfirmSubscription with that envelope's Token re-confirms the just-removed subscription and returns the SAME SubscriptionArn, which ListSubscriptionsByTopic then lists again; (f) by contrast a signed Unsubscribe performed by the subscription owner removes the subscription and POSTs NO UnsubscribeConfirmation at all. The requirements are: the 200 status and the UnsubscribeResponse root element in the http://sns.amazonaws.com/doc/2010-03-31/ namespace; the UnsubscribeConfirmation message type; the set of x-amz-sns-* header NAMES above; the one-POST-for-anonymous / zero-POST-for-signed asymmetry; and the Token re-confirming the same subscription ARN. The host, port, topic and subscription ids, MessageId, Token and Timestamp are per-run values taken from the request and the emulator's own state — they are template slots, never literals from a recording.

Emulator: no verdict is reached. The suite reports, under heading `### iam__lambda__sns__sqs`, for check unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms (verdict mismatch): `Error: Check timed out after 60.0s`. Nothing in the scenario is asserted: no HTTP status code, no XML body, no error code or message, no UnsubscribeConfirmation POST and no re-confirmation are produced. One of the awaited steps — the https POST of the SubscriptionConfirmation, the signed Unsubscribe's removal becoming visible to ListSubscriptionsByTopic, the https POST of the Notification, the anonymous GET of the announced UnsubscribeURL, or the UnsubscribeConfirmation that must follow it — never arrives, and the check spins on its poll until the budget ends. The 60 s figure is the harness ceiling, not a requirement; the defect is that the flow never settles. Hypothesis: the stall is on an awaited OUTBOUND delivery or on the announced front-door route rather than on a control-plane call, since the control-plane calls the check makes (CreateTopic, Subscribe, ConfirmSubscription, Publish, ListSubscriptionsByTopic, Unsubscribe) all return synchronously.

Why:      a client that subscribes an https endpoint gets no usable self-service unsubscribe. The documented one-click flow — follow UnsubscribeURL, receive the UnsubscribeConfirmation, optionally re-confirm with its Token — never happens, and the security-relevant asymmetry (an owner's signed Unsubscribe must emit NO UnsubscribeConfirmation; an anonymous UnsubscribeURL must emit exactly one) cannot be relied on in either direction, so an integration cannot tell a working unsubscribe path from a silently dead one. Worse than a wrong answer, the caller gets no answer at all: anything built on SNS http/https delivery blocks instead of failing fast, and compliance checks that follow UnsubscribeURL hang.

Fix:      SNS's http/https outbound delivery worker and the front-door handler for the anonymous `?Action=Unsubscribe` URL it announces — specifically: the delivery worker that POSTs the SubscriptionConfirmation / Notification / UnsubscribeConfirmation envelopes to a subscriber endpoint (it must complete, not stall); the composition of the envelope's URL members (UnsubscribeURL, SubscribeURL, SigningCertURL) from the authority the emulator is actually reached on, including its port, with that path served by the SNS front door; the Unsubscribe front-door route, which must answer 200 with the UnsubscribeResponse document and then enqueue exactly one UnsubscribeConfirmation delivery; and ConfirmSubscription's acceptance of that envelope's Token so it re-confirms the same subscription, with the subscription's visibility through ListSubscriptionsByTopic kept in step.

Traces:   iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms.

## Evidence
Failing check (verdict mismatch), as listed by the behavioral suite under heading `### iam__lambda__sns__sqs`:

  #### [mismatch] iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms
  Error: Check timed out after 60.0s

This check carries NO 'ALREADY FILED' and NO 'OWNED by' marker in the suite report — it is the only failure of the 175 listed that carries neither.

The steps it never gets through (abridged, from the replayed check source):
  sub_api  = _subscribe_and_confirm(ctx, topics["api"],  endpoint, capture)
  sub_anon = _subscribe_and_confirm(ctx, topics["anon"], endpoint, capture)
  assert _subs(sns, topics["api"]) == [sub_api] and _subs(sns, topics["anon"]) == [sub_anon]
  sns.unsubscribe(SubscriptionArn=sub_api); _until_listed(sns, topics["api"], [])
  sns.publish(TopicArn=topics["anon"], Message=body)
  notes = _captured(ctx, capture, lambda r: any(x["body"].get("Type") == "Notification" ...))
  unsub_url = note["body"]["UnsubscribeURL"]
  resp = requests.get(ctx.endpoint_url(unsub_url), timeout=30, verify=ctx.http_verify, allow_redirects=False)
  assert (resp.status_code, <root tag>) == (200, "{http://sns.amazonaws.com/doc/2010-03-31/}UnsubscribeResponse")
  recs = _captured(ctx, capture, lambda r: any(x["body"].get("Type") == "UnsubscribeConfirmation" ...))
  assert stray == []        # no UnsubscribeConfirmation for the signed-Unsubscribe topic
  assert len(byes) == 1     # exactly one for the anonymous topic
  assert headers == {"x-amz-sns-message-type": "UnsubscribeConfirmation",
                     "x-amz-sns-message-id": <that envelope's MessageId>,
                     "x-amz-sns-topic-arn": <the anon topic ARN>,
                     "x-amz-sns-subscription-arn": <that subscription ARN>}
  assert sns.confirm_subscription(TopicArn=topics["anon"], Token=bye["body"]["Token"])["SubscriptionArn"] == sub_anon
  assert _subs(sns, topics["anon"]) == [sub_anon]

Expected (AWS): every step completes well inside the budget. The anonymous GET of the announced UnsubscribeURL answers HTTP 200 with an UnsubscribeResponse root element in the http://sns.amazonaws.com/doc/2010-03-31/ namespace; exactly one UnsubscribeConfirmation is POSTed for the anonymous topic and none for the topic whose subscription the owner removed with a signed Unsubscribe; its x-amz-sns-message-type / x-amz-sns-message-id / x-amz-sns-topic-arn / x-amz-sns-subscription-arn headers name that message, topic and subscription; and ConfirmSubscription with that envelope's Token returns the SAME SubscriptionArn, which ListSubscriptionsByTopic lists again.

Actual (emulator): the check is cut at the 60 s ceiling having produced none of those observations — no HTTP status, no XML document, no error code or message, no UnsubscribeConfirmation POST and no re-confirmation. The per-run values (host, port, topic/subscription ARNs, MessageId, Token, Timestamp) are not requirements; the defect is that the round trip never settles, so none of the fixed parts of the contract above can be observed at all.

History: resolved issue 20261204T130848Z-iam-lambda-sns-sqs-the-anonymous-unsubscribeurl-unsubscribeconfirmation.md (Issue-Key ...|_until_listed#29|Timeout|time.sleep(2)) was filed for this same check id with this same `Check timed out after 60.0s` observation and was marked fixed; the check still times out, so that fix did not land the behavior. Open issue 20261129T182657Z-iam-lambda-sns-sqs-a-delivered-notification-s.md carries the same check id but a ConnectionError-at-127.0.0.1:443 replay key, a failure mode this replay never reaches.

## Steps to Reproduce
1. Build and boot the emulator from this checkout; note the authority (host:port) its API is actually served on.
2. sns CreateTopic --name t-api and sns CreateTopic --name t-anon.
3. Stand up an https endpoint that records every request POSTed to it (e.g. a Lambda function URL whose handler writes each request's x-amz-sns-* headers and body into an SQS capture queue).
4. For each topic: sns Subscribe --topic-arn <topic> --protocol https --notification-endpoint <endpoint> --return-subscription-arn, wait for the SubscriptionConfirmation POST to appear in the capture queue, then sns ConfirmSubscription --topic-arn <topic> --token <its Token>. Note how long each delivery takes to appear, and whether it appears at all.
5. sns ListSubscriptionsByTopic for each topic: each must list exactly its own subscription ARN.
6. sns Unsubscribe --subscription-arn <t-api subscription> (signed, by the owner), then poll ListSubscriptionsByTopic until t-api lists nothing.
7. sns Publish --topic-arn <t-anon> --message hello and wait for the Notification POST in the capture queue; read the captured body's UnsubscribeURL member.
8. GET that URL as an anonymous, unsigned client with redirects disabled. Against AWS: HTTP 200 and an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document.
9. Wait for the UnsubscribeConfirmation POST. Against AWS exactly one arrives for t-anon, with x-amz-sns-message-type: UnsubscribeConfirmation and x-amz-sns-message-id / x-amz-sns-topic-arn / x-amz-sns-subscription-arn naming that message, topic and subscription — and NONE arrives for t-api, whose subscription the owner removed with a signed Unsubscribe in step 6.
10. sns ConfirmSubscription --topic-arn <t-anon> --token <that envelope's Token>: against AWS it returns the same SubscriptionArn as step 4 and ListSubscriptionsByTopic lists it again.
11. Against the emulator the sequence does not complete: whichever of steps 4/6/7/8/9 is awaited never arrives, and a caller polling for it spins indefinitely — the suite cuts the check at its 60 s ceiling with 'Check timed out after 60.0s', so no status, document or POST is ever produced.
12. Or replay the check id in trace_ids.
