Issue-Source: trace-sweep-divergence
Issue-Trace: publish-batch-fifo-entry-without-dedup-id-refuses-the-request
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: publish-batch-fifo-entry-without-dedup-id-refuses-the-request publish-batch-fifo-entry-without-group-id-refuses-the-request
Issue-Shape-Id: com.amazonaws.sns#AmazonSimpleNotificationService
Issue-Key: sns|PublishBatch|4xx->2xx|$.ErrorResponse
Issue-Key: sns|PublishBatch|4xx->2xx|status
Issue-Commit: 58f3c68192d0d68057fa7da6fa67acea00c7995a

# PublishBatch does not refuse a FIFO batch whose entry omits MessageDeduplicationId or MessageGroupId

> _Note: this issue was identified against the code base at commit `58f3c68192d0d68057fa7da6fa67acea00c7995a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishBatch

## Description
Two causes, one shared fault: PublishBatch on a FIFO topic performs no request-level validation of the per-entry FIFO identifiers, so a call AWS refuses outright with a 400 ErrorResponse is answered HTTP 200 and the batch is accepted. Both causes replay in the same wire cluster (service=sns|PublishBatch|status=400->200|keys=$.ErrorResponse,status).

Cause 1 of 2: a FIFO-topic batch entry that omits MessageDeduplicationId on a topic whose ContentBasedDeduplication is not enabled is not refused.
  AWS: Smithy: PublishBatch models InvalidParameterException as a CALL-level error with awsQueryError code `InvalidParameter`, httpResponseCode 400 (and InvalidParameterValueException -> `ParameterValueInvalid`, 400); the only per-entry fault vocabulary in the output shape is PublishBatchResponse.Failed/BatchResultErrorEntryList. Recorded response for this fault class: HTTP 400, text/xml ErrorResponse with Error.Type `Sender`, Error.Code `InvalidParameter`, Error.Message "Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly" and a ResponseMetadata/RequestId. That message is entirely FIXED text for this error class — it names no request value, no entry Id and no limit — apart from the per-run RequestId sibling, which is not asserted. The refusal is request-level: nothing in the batch is published.
  Emulator: the replayed step answers HTTP 200 and the response carries no ErrorResponse element at all (`$.ErrorResponse: missing ... got None`), i.e. a normal PublishBatchResponse is serialized instead of the modeled error. The per-entry wording of this fault is already present in the emulator (see the companion behavioral issue named below), so what diverges is the LEVEL of the refusal, not the sentence.
  Why: a client that catches InvalidParameterException from PublishBatch never sees it, and the batch is not atomic where AWS makes it atomic — the well-formed sibling entries are really published, so a FIFO stream ends up with a hole where the entry AWS would have rejected should have been, and the deduplication guarantee the caller asked for silently does not apply.
  Fix: PublishBatch's handler and its input validation in the SNS service — evaluate the FIFO dedup-id requirement (topic FifoTopic=true and ContentBasedDeduplication=false => every entry must carry MessageDeduplicationId) as a request-level pre-check that aborts the whole call with InvalidParameter/400 through the query-protocol error serializer before any entry is published, sharing the validator with Publish.
  Traces: publish-batch-fifo-entry-without-dedup-id-refuses-the-request#task#2.

Cause 2 of 2: a FIFO-topic batch entry that omits MessageGroupId is likewise not refused.
  AWS: Smithy: PublishBatchRequestEntry.MessageGroupId documents "FIFO topics: ... You must associate a non-empty MessageGroupId with a message. If you do not provide a MessageGroupId, the action fails." PublishBatch models that failure as the call-level InvalidParameterException (awsQueryError `InvalidParameter`, 400). The fixture expects the same shape as cause 1: HTTP 400 with a text/xml ErrorResponse carrying Error.Type `Sender`, Error.Code `InvalidParameter` and the fixed `Invalid parameter: ...` sentence AWS words for a missing required FIFO parameter, plus a RequestId that is not asserted; no entry is published.
  Emulator: both replayed steps of the group-id fixture answer HTTP 200 with no ErrorResponse element, so the batch is accepted without a message group.
  Why: FIFO ordering is defined per message group, so a message accepted with no MessageGroupId belongs to no ordered stream; a client validating that SNS enforces the FIFO contract gets a success and its consumers observe an ordering AWS would never have produced. The missing call-level error also hides the fault from SDK error handling.
  Fix: the same request-level pre-check in PublishBatch's validation — require a non-empty MessageGroupId on every entry when the target topic is FIFO and refuse the whole call with InvalidParameter/400 before publishing.
  Traces: publish-batch-fifo-entry-without-group-id-refuses-the-request#task#2, publish-batch-fifo-entry-without-group-id-refuses-the-request#task#4.

Related but NOT covering this finding: open behavioral issue 20261129T214620Z-sns-sqs-2-net-new-causes-publishbatch-demotes.md describes the same per-entry demotion from the behavioral corpus and carries only behavioral check ids, so it holds no wire replay key for these fixture steps; the replay reports this cluster as unowned. Open issue 20261129T214620Z-sns-4-net-new-causes-publishbatch-answers-200.md likewise names no fixture step for these two FIFO cases.

## Evidence
Fixture publish-batch-fifo-entry-without-dedup-id-refuses-the-request, step task#2 (PublishBatch, service sns):
  expected status 400, got 200
  $.ErrorResponse: missing — expected {'Error': {'Type': 'Sender', 'Code': 'InvalidParameter', 'Message': 'Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly'}, 'RequestId': '<shaped-not-asserted>'}, got None.

Same divergence cluster (service=sns|PublishBatch|status=400->200|keys=$.ErrorResponse,status), 3 affected steps in total:
  publish-batch-fifo-entry-without-dedup-id-refuses-the-request#task#2
  publish-batch-fifo-entry-without-group-id-refuses-the-request#task#2
  publish-batch-fifo-entry-without-group-id-refuses-the-request#task#4
Every one of them expected a 400 text/xml ErrorResponse (Error.Type 'Sender', Error.Code 'InvalidParameter') and received HTTP 200 with no ErrorResponse element.

Model citation: Smithy PublishBatch errors include InvalidParameterException {errorKind: client, httpError: 400, awsQueryError: {code: 'InvalidParameter', httpResponseCode: 400}}; PublishBatchRequestEntry.MessageGroupId doc: "You must associate a non-empty MessageGroupId with a message. If you do not provide a MessageGroupId, the action fails."

## Steps to Reproduce
1. Create a FIFO SNS topic (FifoTopic=true) with ContentBasedDeduplication left disabled.
2. Cause 1: call PublishBatch on that topic with an entry that omits MessageDeduplicationId (alone, and beside a well-formed entry). AWS answers HTTP 400 with a text/xml ErrorResponse: Error.Type 'Sender', Error.Code 'InvalidParameter', Error.Message 'Invalid parameter: The topic should either have ContentBasedDeduplication enabled or MessageDeduplicationId provided explicitly', and publishes nothing. Observe HTTP 200 with no ErrorResponse instead. Replay fixture publish-batch-fifo-entry-without-dedup-id-refuses-the-request, step task#2.
3. Cause 2: call PublishBatch on the FIFO topic with an entry that omits MessageGroupId. AWS answers HTTP 400 InvalidParameter ('Invalid parameter: ...' naming the missing required FIFO parameter) and publishes nothing. Observe HTTP 200 with no ErrorResponse instead. Replay fixture publish-batch-fifo-entry-without-group-id-refuses-the-request, steps task#2 and task#4.
4. In both cases confirm no entry of the batch was published (no sibling message reaches a subscribed FIFO queue).
