Issue-Source: trace-sweep-divergence
Issue-Trace: sns-sqs-subscription-defaults-envelope-then-raw-delivery-queue-policy-cleared-and-not-found
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sns-sqs-subscription-defaults-envelope-then-raw-delivery-queue-policy-cleared-and-not-found
Issue-Shape-Id: com.amazonaws.sns#AmazonSimpleNotificationService
Issue-Key: sqs|ReceiveMessage|2xx->2xx|$.Messages[*].Body
Issue-Commit: 776fcd888c4708c9f16f8c2227c57e3d2c037512

# sqs: the SNS notification delivered into a subscribed queue announces SigningCertURL/UnsubscribeURL at an authority the emulator does not serve

> _Note: this issue was identified against the code base at commit `776fcd888c4708c9f16f8c2227c57e3d2c037512`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ReceiveMessage

## Description
Cause 1 of 1: the SNS Notification envelope delivered into a subscribed SQS queue composes its URL members (SigningCertURL, UnsubscribeURL) from an authority that is NOT the one the emulator is reached on, so every URL the receiving client is handed is unfetchable.

AWS:      recorded behavior only for the delivered document — the POSTed/enqueued notification envelope is not in the Smithy model (com.amazonaws.sns#AmazonSimpleNotificationService models Publish/Subscribe/Unsubscribe, not the envelope; com.amazonaws.sqs#AmazonSQS models ReceiveMessage.Messages[].Body as an opaque string). The SNS Developer Guide ("Parsing message formats" / "Verifying message signatures") defines SigningCertURL as the URL of the certificate used to sign the message and UnsubscribeURL as a URL the recipient can use to unsubscribe the endpoint. As recorded, a default (non-raw) SQS delivery Body is a JSON envelope whose members are Type="Notification", MessageId, TopicArn, Message, Timestamp, SignatureVersion="1", Signature, SigningCertURL and UnsubscribeURL, and whose two URL members name ONE authority that is actually served — the authority at which the client reaches the service (against AWS, the Region's SNS endpoint host sns.<region>.amazonaws.com with no port component; against an emulator, the host:port the emulator itself is reached on). The envelope's fixed text is the member names, Type="Notification", SignatureVersion="1", the SigningCertURL path shape /SimpleNotificationService-<hash>.pem and the UnsubscribeURL query ?Action=Unsubscribe&SubscriptionArn=<subscription ARN>; the variable parts are MessageId, TopicArn, Message, Timestamp, Signature, the certificate hash, the subscription ARN and the authority. The concrete host, port, message id, signature bytes and timestamp of any single run are per-run values and are not themselves requirements — the requirement is that the announced authority is the served one.

Emulator:  the enqueued Body announces both URL members at https://127.0.0.1:40371/ — SigningCertURL https://127.0.0.1:40371/SimpleNotificationService-<hash>.pem and UnsubscribeURL https://127.0.0.1:40371/?Action=Unsubscribe&SubscriptionArn=<arn> — while the emulator serves its data listener on a different (ephemeral) port in this run, :42153. The replay classifies the Body difference host_not_own: the announced authority is not an authority this emulator listens on, so the mismatch is not the usual environment-dependent host rewrite. ReceiveMessage itself answers 200 and the rest of the envelope (Type, MessageId, TopicArn, Message, SignatureVersion, Signature shape, the UnsubscribeURL query string) is well formed; the Timestamp difference in the same step is a per-run clock value and is NOT part of this finding.

Why:      a client that received the notification cannot do either of the two things the URL members exist for. It cannot fetch the signing certificate, so it cannot verify the Signature and must either reject every notification or skip verification entirely; and it cannot perform the documented one-click unsubscribe, because the connect to the announced authority fails before any HTTP status exists. Both are plain connection failures rather than an HTTP answer, so a client gets no actionable error either.

Fix:      in the composition of SNS's outbound delivery envelope for the sqs protocol (the delivery/notification-envelope builder that fills SigningCertURL and UnsubscribeURL, shared with the http/https delivery path), build the authority from the endpoint the emulator is actually reached on, INCLUDING its port, and serve both announced paths (the .pem and the Action=Unsubscribe front door) at that same authority. A single source for the self-authority, consulted by every URL member, is what keeps the three members consistent.

RELATED, NOT COVERING: open issue 20261129T182657Z-iam-lambda-sns-sqs-a-delivered-notification-s.md records the same addressing defect for the https-protocol delivery envelope (loopback host on the default port 443) under a behavioral check id and carries none of this fixture's replay keys. The earlier issues for this exact sqs-delivered envelope — 20261127T085526Z-sqs-a-delivered-sns-notification-envelope-announces-signingcerturl.md and 20261120T082601Z-sqs-the-sns-notification-delivered-into-a-subscribed.md — are RESOLVED, so they do not cover this recurrence.

Traces:   sns-sqs-subscription-defaults-envelope-then-raw-delivery-queue-policy-cleared-and-not-found#task#9 (ReceiveMessage).

## Evidence
Fixture sns-sqs-subscription-defaults-envelope-then-raw-delivery-queue-policy-cleared-and-not-found, step task#9 (sqs ReceiveMessage), verdict mismatch. Status matches (expected 200, got 200); the divergent key is $.Messages[0].Body, classified host_not_own.

Expected (recorded AWS) — envelope URL members on the served SNS authority, no port component:
  "SigningCertURL" : "https://sns.us-west-2.amazonaws.com/SimpleNotificationService-<hash>.pem"
  "UnsubscribeURL" : "https://sns.us-west-2.amazonaws.com/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:<account>:<topic>:<subscription-id>"

Actual (emulator) — both members on an authority the emulator does not serve:
  "SigningCertURL" : "https://127.0.0.1:40371/SimpleNotificationService-<hash>.pem"
  "UnsubscribeURL" : "https://127.0.0.1:40371/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:<account>:<topic>:<subscription-id>"

The replay harness reports the emulator's own listener as "/__admin/health answered 200 and the :42153 data listener accepts" — i.e. the announced port 40371 is neither the recorded AWS authority nor the authority this emulator is reached on, which is why the comparison is host_not_own rather than an accepted host rewrite.

All other asserted members of the Body (Type="Notification", MessageId, TopicArn, Message, SignatureVersion="1", Signature) match. The Timestamp value also differs between recording and replay; that is a per-run clock value and is explicitly not claimed as a defect here.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and note the authority (host:port) its data listener is reached on.
2. sns CreateTopic --name t ; sqs CreateQueue --queue-name q ; grant the topic sqs:SendMessage on q via the queue policy.
3. sns Subscribe --topic-arn <t> --protocol sqs --notification-endpoint <q arn> with default (RawMessageDelivery not set) delivery.
4. sns Publish --topic-arn <t> --message sim2real-probe-message-envelope.
5. sqs ReceiveMessage --queue-url <q> and parse Messages[0].Body as JSON.
6. Read its SigningCertURL and UnsubscribeURL members. Against AWS both name https://sns.<region>.amazonaws.com with no port component; against the emulator both name https://127.0.0.1:40371/, an authority different from the one noted in step 1.
7. Fetch SigningCertURL and GET UnsubscribeURL as a client: against AWS the certificate is served and the unsubscribe answers HTTP 200; against the emulator the announced authority accepts no connection, so neither call reaches an HTTP layer.
8. Or replay fixture sns-sqs-subscription-defaults-envelope-then-raw-delivery-queue-policy-cleared-and-not-found step task#9.
