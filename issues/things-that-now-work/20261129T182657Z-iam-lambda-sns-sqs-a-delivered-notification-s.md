Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms
Issue-Key: iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms|run#16|ConnectionError|resp = requests.get(ctx.endpoint_url(unsub_url), timeout=30, verify=ctx.http_verify, allow_redirects=False)
Issue-Commit: 351d2c907a2c3341531f1f53ecd485ad66a3a01f

# iam__lambda__sns__sqs: a delivered notification's UnsubscribeURL announces the loopback host on port 443 — an address the emulator does not serve — so the anonymous unsubscribe is refused at connect time

> _Note: this issue was identified against the code base at commit `351d2c907a2c3341531f1f53ecd485ad66a3a01f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Publish

## Description
REOPENS 20261124T193849Z-sns-an-https-subscriber-that-verifies-the-delivery.md: its fix left the call refused.

That resolved issue's remedy was to "announce the certificate under the SAME authority the envelope's SubscribeURL/UnsubscribeURL members use for the message's Region, with no non-default port, and keep the certificate served at that authority". The https delivery path now does reach the subscriber (this check gets its SubscriptionConfirmation, confirms, and captures the Notification — steps that previously never happened), but the URL members it hands the subscriber are now addressed as loopback-host-plus-default-port, and nothing is served there, so the first fetch of one is refused before any HTTP status exists.

Cause 1 of 1: the envelope's UnsubscribeURL names an authority the emulator does not listen on.

AWS:      recorded behavior only for the delivered document — the HTTP/S notification body is not in the Smithy model (com.amazonaws.sns#AmazonSimpleNotificationService models Publish/Subscribe/Unsubscribe, not the POSTed envelope). The AWS Developer Guide ("Parsing message formats") defines UnsubscribeURL as "A URL that you can use to unsubscribe the endpoint from this topic. If you visit this URL, Amazon SNS unsubscribes the endpoint and stops sending notifications to this endpoint." As recorded, a Notification envelope's UnsubscribeURL is https on the Region's SNS endpoint host with no port component (https://sns.<region>.amazonaws.com/?Action=Unsubscribe&SubscriptionArn=<subscription ARN>), an anonymous GET of it answers HTTP 200 with an <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/"> document, and exactly one UnsubscribeConfirmation POST (carrying x-amz-sns-message-type / x-amz-sns-message-id / x-amz-sns-topic-arn / x-amz-sns-subscription-arn and a Token that re-confirms the subscription) follows — while a signed Unsubscribe by the owner POSTs none. The requirement is that every URL member of a delivered envelope names ONE authority that is actually served, namely the authority the client reaches SNS at; the concrete host, port, subscription id, Token and Timestamp are per-run values and are not themselves requirements.

Emulator: the captured Notification's UnsubscribeURL announces the authority 127.0.0.1:443 — the loopback host with the DEFAULT https port — while the emulator serves its API on a different (ephemeral) port, so the GET never reaches an HTTP layer: requests raises ConnectionError, HTTPSConnectionPool(host='127.0.0.1', port=443) ... [Errno 111] Connection refused. The announced query string is otherwise well formed (?Action=Unsubscribe&SubscriptionArn=<arn>).

Why:      a subscriber handed this envelope cannot perform the one self-service action the member exists for: the documented one-click unsubscribe is unreachable, and any client (or compliance check) that follows UnsubscribeURL sees a connection failure rather than SNS's 200/XML answer. Everything behind that GET stays unobservable: that the anonymous flow POSTs exactly one UnsubscribeConfirmation, that its x-amz-sns-* headers name the subscription, that its Token re-confirms the just-removed subscription, and that a signed owner-side Unsubscribe POSTs nothing at all.

Fix:      the URL members of SNS's outbound http/https delivery envelope (UnsubscribeURL, and the sibling SubscribeURL/SigningCertURL built on the same rule) must be composed from the authority the emulator is actually reached on, INCLUDING its port, and that path must be served by the SNS front door and perform the unsubscribe.

RELATED, NOT COVERING: open issue 20261127T085526Z-sqs-a-delivered-sns-notification-envelope-announces-signingcerturl.md records the same addressing defect for the SQS-delivered envelope under service token `sqs` and carries none of this check's ids. Open issue 20261121T105340Z-iam-lambda-sns-sqs-an-sns-https-subscription.md (same service heading) is about the SubscriptionConfirmation POST never arriving — that step now succeeds in this check — so it does not cover this.

Traces:   iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms.

## Evidence
Failing check (verdict error) iam__lambda__sns__sqs.unsubscribe-confirmation-posts-only-for-the-anonymous-flow-and-its-token-reconfirms:

  File "sessions.py", line 784, in send
    r = adapter.send(request, **kwargs)
  File "adapters.py", line 729, in send
    raise ConnectionError(e, request=request)
  requests.exceptions.ConnectionError: HTTPSConnectionPool(host='127.0.0.1', port=443): Max retries exceeded with url: /?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:<account>:sim2real-behav-sns-anonunsc-<id>:<subscription-id> (Caused by NewConnectionError("HTTPSConnection(host='127.0.0.1', port=443): Failed to establish a new connection: [Errno 111] Connection refused"))

The failing statement in the check body is
  resp = requests.get(ctx.endpoint_url(unsub_url), timeout=30, verify=ctx.http_verify, allow_redirects=False)
  assert got == (200, '{http://sns.amazonaws.com/doc/2010-03-31/}UnsubscribeResponse')
where unsub_url is taken verbatim from the captured Notification body's UnsubscribeURL member.

Expected (AWS): the announced UnsubscribeURL is fetchable and answers HTTP 200 with an UnsubscribeResponse document in the http://sns.amazonaws.com/doc/2010-03-31/ namespace, followed by exactly one UnsubscribeConfirmation POST for that topic (and none for the topic whose subscription the owner removed with a signed Unsubscribe).
Actual (emulator): the announced authority 127.0.0.1:443 accepts no connection, so no status, no XML and no UnsubscribeConfirmation exist. The host and port are per-run values; the defect is that the announced authority is not the one the emulator is reached on.

## Steps to Reproduce
1. Build and boot the emulator from this checkout; note the authority (host:port) its API is served on.
2. sns CreateTopic --name t; stand up an https endpoint that records the requests it is POSTed (e.g. a Lambda function URL writing each body+headers into an SQS capture queue).
3. sns Subscribe --topic-arn <t> --protocol https --notification-endpoint <endpoint> --return-subscription-arn, capture the SubscriptionConfirmation POST and ConfirmSubscription with its Token.
4. sns Publish --topic-arn <t> --message hello and capture the Notification POST.
5. Read the captured body's UnsubscribeURL member: against AWS it is https://sns.<region>.amazonaws.com/?Action=Unsubscribe&SubscriptionArn=<arn> with no port component; against the emulator it names 127.0.0.1:443 — the loopback host on the default https port, not the authority from step 1.
6. GET that URL as an anonymous client. Against AWS: HTTP 200 with <UnsubscribeResponse xmlns="http://sns.amazonaws.com/doc/2010-03-31/">, and exactly one UnsubscribeConfirmation POST (x-amz-sns-message-type/x-amz-sns-subscription-arn naming the subscription, Token re-confirming it) arrives at the endpoint. Against the emulator the connection is refused ([Errno 111]).
7. For the control half of the scenario: on a second topic, remove the subscription with a signed sns Unsubscribe and confirm NO UnsubscribeConfirmation is POSTed for it.
8. Or replay the check id in trace_ids.
