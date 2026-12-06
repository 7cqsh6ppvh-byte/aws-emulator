Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__sqs.stage-fifo-send-without-group-id-rejected-as-400-nothing-enqueued
Issue-Key: apigateway__sqs.stage-fifo-send-without-group-id-rejected-as-400-nothing-enqueued|run#32|AssertionError|assert err == want, f"the stage's 400 carried {err!r}, expected {want!r}"
Issue-Commit: 09186d3293151cd634f4407b201881fa6ccfef8e

# apigateway__sqs: a FIFO SendMessage without MessageGroupId relayed through a REST stage AWS integration answers 400 with a body that is not SQS's ErrorResponse XML

> _Note: this issue was identified against the code base at commit `09186d3293151cd634f4407b201881fa6ccfef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendMessage

## Description
Cause 1 of 1: an AWS-integration POST from a deployed REST stage to sqs:SendMessage on a .fifo queue, with MessageGroupId omitted from the rendered form body, is refused with HTTP 400 but the body served to the caller is not SQS's query-protocol ErrorResponse document, so the refusal carries no Type, Code or Message.

AWS: MissingParameter is not modeled — Smithy (sqs) lists SendMessage's errors as InvalidAddress, InvalidMessageContents, InvalidSecurity, KMS.* , AWS.SimpleQueueService.NonExistentQueue, RequestThrottled and AWS.SimpleQueueService.UnsupportedOperation, and MessageGroupId is an optional SendMessageRequest member (required only for FIFO queues). Recorded behavior: a form-urlencoded `Action=SendMessage&MessageBody=...` request (AWS query protocol, Content-Type application/x-www-form-urlencoded) against a FIFO queue with no MessageGroupId parameter is answered HTTP 400 with an `ErrorResponse` XML document whose `Type` is `Sender`, whose `Code` is `MissingParameter` and whose `Message` is "The request must contain the parameter MessageGroupId." — that sentence is fixed text except for the parameter name, which is the missing required parameter taken from the request. A REST stage with an integration response for 400 (selectionPattern "400") and no response template relays that backend body through unchanged, so the caller sees the same ErrorResponse document on the stage's 400.

Emulator: the stage does answer 400, but the relayed body is not an SQS ErrorResponse document — parsed as XML it either fails to parse or its root element is not `ErrorResponse`, so no (Type, Code, Message) can be read from it: `AssertionError: the stage's 400 carried None, expected ('Sender', 'MissingParameter', 'The request must contain the parameter MessageGroupId.')`. Either SQS's query/form-urlencoded path does not serialize this refusal as the query-protocol ErrorResponse envelope, or the API Gateway AWS-integration relay substitutes its own body for the backend's error body.

Why: a client that parses SQS's error document to learn WHY its FIFO send was refused gets nothing — no error Type, no Code, no human-readable Message — so retry/branch logic keyed on MissingParameter never fires and operators see a bare 400. It also breaks integration-response mappings that select or re-map on the backend error's code or message text, the standard way a REST API surfaces an SQS refusal to its own clients.

Fix: SQS's AWS-query (form-urlencoded) error serialization for SendMessage's missing-MessageGroupId refusal on a FIFO queue — it must emit the ErrorResponse envelope with Type/Code/Message — and the REST stage's AWS-integration relay, which must pass the backend's error body through unmodified to the selected 400 integration response rather than authoring its own.

Traces: apigateway__sqs.stage-fifo-send-without-group-id-rejected-as-400-nothing-enqueued

## Evidence
Failing check apigateway__sqs.stage-fifo-send-without-group-id-rejected-as-400-nothing-enqueued [mismatch]:
  File "check_apigateway__sqs_stage_fifo_send_without_group_id_rejected_as_400_nothing_enqueued.py", line 189, in run
    assert err == want, f"the stage's 400 carried {err!r}, expected {want!r}"
  AssertionError: the stage's 400 carried None, expected ('Sender', 'MissingParameter', 'The request must contain the parameter MessageGroupId.')

Expected (AWS): HTTP 400 with an ErrorResponse XML document — Type=Sender, Code=MissingParameter, Message="The request must contain the parameter MessageGroupId." (fixed text; the variable part is the parameter name of the omitted required FIFO parameter).
Actual (emulator): HTTP 400 whose body is not an ErrorResponse document at all (it does not parse as one), so Type/Code/Message are absent.

## Steps to Reproduce
1. CreateQueue '<name>.fifo' with Attributes FifoQueue=true, ContentBasedDeduplication=true; read its QueueArn.
2. Create an IAM role trusted by apigateway.amazonaws.com with sqs:SendMessage on that queue ARN.
3. CreateRestApi (REGIONAL), add resource /orders, PutMethod POST with authorizationType=AWS_IAM and an optional request header x-order-group.
4. PutIntegration type=AWS, integrationHttpMethod=POST, credentials=<role arn>, uri=arn:aws:apigateway:<region>:sqs:path/<account>/<queue>.fifo, passthroughBehavior=NEVER, integration.request.header.Content-Type='application/x-www-form-urlencoded', and a text/plain request template rendering Action=SendMessage&MessageBody=$util.urlEncode($input.body) plus &MessageGroupId=... only when the x-order-group header is present.
5. PutMethodResponse 200 and 400; PutIntegrationResponse 200, and 400 with selectionPattern "400" (no response template). CreateDeployment with stageName v1.
6. SigV4-sign (execute-api) a POST to <stage-url>/orders with Content-Type text/plain, a plain-text body and NO x-order-group header.
7. Observe the response: status 400 in both cases, but the emulator's body is not SQS's ErrorResponse XML, so Type/Code/Message cannot be read. (The control leg — the same POST WITH x-order-group — returns a SendMessageResponse and only that message is enqueued.)
