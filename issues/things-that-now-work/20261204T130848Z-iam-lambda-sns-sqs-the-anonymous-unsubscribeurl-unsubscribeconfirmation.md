Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms
Issue-Key: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms|_until_listed#29|Timeout|time.sleep(2)
Issue-Commit: eef7e438d6fe5ce2abe7e5bf3c10533c5189d77b

# iam__lambda__sns__sqs: the anonymous-UnsubscribeURL / UnsubscribeConfirmation scenario now reaches no verdict at all — the check is cut at the 60 s ceiling before the unsubscribe round trip completes

> _Note: this issue was identified against the code base at commit `eef7e438d6fe5ce2abe7e5bf3c10533c5189d77b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Publish

## Description
Cause 1 of 1: SNS's outbound http/https delivery and self-service unsubscribe path never settles, so the whole UnsubscribeURL / UnsubscribeConfirmation scenario is unobservable — the check is cut at the harness ceiling with no step of the round trip having completed.

NOT COVERED BY, BUT RELATED TO, open issue 20261129T182657Z-iam-lambda-sns-sqs-a-delivered-notification-s.md. That issue carries this same check id, but it is grounded in a DIFFERENT observable failure mode: there the check got as far as fetching the delivered envelope's UnsubscribeURL and was refused at connect time (requests.exceptions.ConnectionError, HTTPSConnectionPool(host='127.0.0.1', port=443) ... [Errno 111] Connection refused), which is why its replay key names ConnectionError and the `requests.get(ctx.endpoint_url(unsub_url), ...)` statement. On this replay the check never produces that connection error at all: it is terminated by the harness budget, so the emulator's behaviour is now 'no answer' rather than 'wrong address', and the suite does not treat that open issue as owning this failure. The port-addressing fix described there would not close this: a hang before the fetch leaves the fetch unreached.

AWS:      recorded behavior only for the delivered document — the HTTP/S notification envelope SNS POSTs to a subscriber is not in the Smithy model (com.amazonaws.sns#AmazonSimpleNotificationService models Subscribe / ConfirmSubscription (input TopicArn+Token required, output SubscriptionArn) / Unsubscribe (input SubscriptionArn required, empty output) / Publish, not the POSTed body). Against AWS the whole scenario completes promptly and each step is observable: (a) Subscribe with Protocol https POSTs a SubscriptionConfirmation whose Token ConfirmSubscription accepts; (b) Publish POSTs a Notification carrying SigningCertURL / SubscribeURL / UnsubscribeURL members, all on an authority the client can actually reach; (c) an anonymous GET of UnsubscribeURL answers HTTP 200 with an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document; (d) exactly ONE UnsubscribeConfirmation is then POSTed for that topic, carrying x-amz-sns-message-type: UnsubscribeConfirmation plus x-amz-sns-message-id, x-amz-sns-topic-arn and x-amz-sns-subscription-arn naming that message, topic and subscription; (e) ConfirmSubscription with that envelope's Token re-confirms the just-removed subscription and ListSubscriptionsByTopic lists it again; (f) by contrast a signed Unsubscribe performed by the subscription owner POSTs no UnsubscribeConfirmation at all. The fixed parts of that contract are the 200 + UnsubscribeResponse document in the http://sns.amazonaws.com/doc/2010-03-31/ namespace, the message type, the set of x-amz-sns-* header names, and the one-POST-for-anonymous / zero-POST-for-signed asymmetry. The host, port, topic/subscription ids, MessageId, Token and Timestamp are per-run values taken from the request and the emulator's own state, never literals from a recording.

Emulator: the check produces no verdict. The replay reports, for check iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms (verdict mismatch): `Error: Check timed out after 60.0s`. Nothing in the scenario is asserted: no status code, no XML document, no UnsubscribeConfirmation POST and no re-confirmation are ever produced, because one of the awaited steps (the https delivery of the SubscriptionConfirmation / Notification, the GET of the announced UnsubscribeURL, or the UnsubscribeConfirmation POST that must follow it) never arrives and the check spins on its poll until the run budget ends. Hypothesis: the hang is on an awaited outbound delivery rather than on a control-plane call, since the control-plane calls the check makes (CreateTopic, Subscribe, Publish, ListSubscriptionsByTopic, Unsubscribe) all return synchronously.

Why:      a client that subscribes an https endpoint gets no usable self-service unsubscribe. The documented one-click flow (follow UnsubscribeURL, receive the UnsubscribeConfirmation, optionally re-confirm with its Token) simply never happens, and the security-relevant asymmetry — an owner's signed Unsubscribe must NOT emit an UnsubscribeConfirmation, an anonymous UnsubscribeURL must emit exactly one — cannot be relied on in either direction. Worse than a wrong answer, the caller gets no answer: anything built on SNS http/https delivery hangs instead of failing fast.

Fix:      SNS's http/https delivery path and the front-door handler for the anonymous ?Action=Unsubscribe URL it announces: the outbound delivery worker that POSTs SubscriptionConfirmation / Notification / UnsubscribeConfirmation envelopes, the composition of the envelope's URL members from the authority the emulator is actually reached on (including its port), and the Unsubscribe front-door route that must answer 200 with the UnsubscribeResponse document and then enqueue exactly one UnsubscribeConfirmation delivery whose Token ConfirmSubscription accepts.

Traces:   iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms.

## Evidence
Failing check (verdict mismatch) iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms, as reported by the behavioral suite:

  Error: Check timed out after 60.0s

The check body it never gets through (abridged, from the replayed check source):
  sub_api  = _subscribe_and_confirm(ctx, topics["api"],  endpoint, capture)
  sub_anon = _subscribe_and_confirm(ctx, topics["anon"], endpoint, capture)
  sns.unsubscribe(SubscriptionArn=sub_api); _until_listed(sns, topics["api"], [])
  sns.publish(TopicArn=topics["anon"], Message=body)
  notes = _captured(ctx, capture, lambda r: any(x["body"].get("Type") == "Notification" ...))
  unsub_url = note["body"]["UnsubscribeURL"]
  resp = requests.get(ctx.endpoint_url(unsub_url), timeout=30, verify=ctx.http_verify, allow_redirects=False)
  assert (resp.status_code, <root tag>) == (200, "{http://sns.amazonaws.com/doc/2010-03-31/}UnsubscribeResponse")
  recs  = _captured(ctx, capture, lambda r: any(x["body"].get("Type") == "UnsubscribeConfirmation" ...))
  assert len(byes) == 1
  assert headers == {"x-amz-sns-message-type": "UnsubscribeConfirmation",
                     "x-amz-sns-message-id": <that envelope's MessageId>,
                     "x-amz-sns-topic-arn": <the anon topic ARN>,
                     "x-amz-sns-subscription-arn": <that subscription ARN>}
  assert sns.confirm_subscription(TopicArn=topics["anon"], Token=bye["body"]["Token"])["SubscriptionArn"] == sub_anon

Expected (AWS): every one of those steps completes well inside the budget — GET of the announced UnsubscribeURL answers HTTP 200 with an UnsubscribeResponse document in the http://sns.amazonaws.com/doc/2010-03-31/ namespace; exactly one UnsubscribeConfirmation is POSTed for the anonymous topic and none for the topic whose subscription the owner removed with a signed Unsubscribe; the x-amz-sns-* headers name that message, topic and subscription; and ConfirmSubscription with the envelope's Token re-confirms the same subscription ARN, which ListSubscriptionsByTopic then lists again.

Actual (emulator): the check is cut at the 60 s ceiling having produced none of those observations — no HTTP status, no XML body, no UnsubscribeConfirmation POST, no re-confirmation. The 60 s figure is the harness ceiling, not a requirement; the defect is that the scenario never settles.

Difference from the open issue that names the same check id (20261129T182657Z-iam-lambda-sns-sqs-a-delivered-notification-s.md): that issue's recorded emulator behaviour is a fast, concrete refusal at the UnsubscribeURL fetch (ConnectionError against authority 127.0.0.1:443 — "Failed to establish a new connection: [Errno 111] Connection refused"), which is the replay key it carries. This replay never reaches that statement's exception; it ends on the budget instead.

## Steps to Reproduce
1. Build and boot the emulator from this checkout; note the authority (host:port) its API is served on.
2. sns CreateTopic --name t-api and sns CreateTopic --name t-anon.
3. Stand up an https endpoint that records every request POSTed to it (e.g. a Lambda function URL that writes each request's x-amz-sns-* headers and body into an SQS capture queue).
4. For each topic: sns Subscribe --topic-arn <topic> --protocol https --notification-endpoint <endpoint> --return-subscription-arn, wait for the SubscriptionConfirmation POST, and sns ConfirmSubscription --topic-arn <topic> --token <Token>. Observe how long each delivery takes to appear.
5. sns Unsubscribe --subscription-arn <t-api subscription> (signed, by the owner) and poll ListSubscriptionsByTopic until t-api lists nothing.
6. sns Publish --topic-arn <t-anon> --message hello and wait for the Notification POST in the capture queue.
7. Read the captured body's UnsubscribeURL member and GET it as an anonymous client with redirects disabled. Against AWS: HTTP 200 and an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document.
8. Wait for the UnsubscribeConfirmation POST. Against AWS exactly one arrives for t-anon, with x-amz-sns-message-type: UnsubscribeConfirmation and x-amz-sns-message-id / x-amz-sns-topic-arn / x-amz-sns-subscription-arn naming that message, topic and subscription, and NONE arrives for t-api.
9. sns ConfirmSubscription --topic-arn <t-anon> --token <that envelope's Token>: against AWS it returns the same SubscriptionArn as step 4 and ListSubscriptionsByTopic lists it again.
10. Against the emulator the sequence does not complete: whichever of steps 4/6/7/8 is awaited never arrives, and a caller polling for it spins indefinitely (the suite cuts the check at 60 s with 'Check timed out after 60.0s').
11. Or replay the check id in trace_ids.
