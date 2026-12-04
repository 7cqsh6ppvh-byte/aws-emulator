Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__logs.runtime-delivery-source-duplicate-resource-log-type-conflict bedrock-agentcore-control__logs.runtime-delivery-source-round-trips-service-and-log-type bedrock-agentcore-control__logs.runtime-delivery-source-survives-runtime-deletion
Issue-Key: bedrock-agentcore-control__logs.runtime-delivery-source-duplicate-resource-log-type-conflict|run#15|AssertionError|assert logs.get_delivery_source(name=first)["deliverySource"] == one, "the first source changed"
Issue-Key: bedrock-agentcore-control__logs.runtime-delivery-source-round-trips-service-and-log-type|run#5|AssertionError|assert got == src, f"GetDeliverySource {got!r} != PutDeliverySource {src!r}"
Issue-Key: bedrock-agentcore-control__logs.runtime-delivery-source-survives-runtime-deletion|run#14|AssertionError|assert after == src, f"after the runtime delete the source reads {after!r}, before {src!r}"
Issue-Commit: 53da0fc4e7b5ccee037c96b684784441ac1a24bb

# logs PutDeliverySource omits the DeliverySource `status` member, so its answer does not match GetDeliverySource/DescribeDeliverySources for the same source

> _Note: this issue was identified against the code base at commit `53da0fc4e7b5ccee037c96b684784441ac1a24bb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutDeliverySource

## Description
Cause 1 of 1: PutDeliverySource renders the stored delivery source with a different (shorter) representation than every read path, dropping the modeled `status` member.

AWS:      CloudWatch Logs models ONE output structure for all delivery-source paths — `PutDeliverySource$deliverySource`, `GetDeliverySource$deliverySource` and `DescribeDeliverySources$deliverySources[]` all target `com.amazonaws.cloudwatchlogs#DeliverySource`. Smithy: DeliverySource members = name, arn, resourceArns, service, logType, tags, deliverySourceConfiguration, status (enum DeliverySourceStatus, doc: "The status of the delivery source. A delivery source can have the status ACTIVE or INACTIVE."), statusReason (enum DeliverySourceStatusReason). Because it is the same shape populated from the same record, a create/update and an immediately following read of that source return the SAME member set: a source PutDeliverySource has just created reads back `status` = `ACTIVE`, and the create answer carries that same `status`. Recorded behavior: the checks compare the PutDeliverySource answer to GetDeliverySource and to the DescribeDeliverySources entry for the same name and require them to be identical records.

Emulator: PutDeliverySource answers a `deliverySource` WITHOUT `status`, while GetDeliverySource for the same name answers the identical record PLUS `status: ACTIVE`. Replay output for runtime-delivery-source-round-trips-service-and-log-type: GetDeliverySource {... 'logType': 'APPLICATION_LOGS', 'deliverySourceConfiguration': {}, 'status': 'ACTIVE'} != PutDeliverySource {... 'logType': 'APPLICATION_LOGS', 'deliverySourceConfiguration': {}} — every other member (name, arn, resourceArns, service='bedrock-agentcore', logType, deliverySourceConfiguration) agrees; only `status` is missing from the Put answer. The same single difference fails the other two checks: runtime-delivery-source-survives-runtime-deletion compares the pre-delete Put answer with the post-delete Get answer and reports "after the runtime delete the source reads {...,'status': 'ACTIVE'}, before {...}" (i.e. the source did NOT change — only the Put rendering lacked status), and runtime-delivery-source-duplicate-resource-log-type-conflict fails its final "the first source changed" assertion for the same reason (its ConflictException code/message and the ResourceNotFoundException for the refused name are correct; only the Put-vs-Get record comparison diverges). The two renderings come from two different helpers: PutDeliverySource builds its output with `crate::state::DeliverySourceRecord::reported` while GetDeliverySource uses `crate::state::DeliverySourceRecord::read`, which is documented in that handler as "the record plus the status the service decides for it".

Why:      A client that creates a delivery source and keeps the returned structure as the source's state has no `status`. Code that reads `deliverySource['status']` (or a typed SDK accessor) off the create/update answer sees the member absent where AWS supplies ACTIVE, so an idempotent put-then-verify, a configuration differ comparing the create answer against a later Get/Describe, or any CloudFormation-style convergence loop reports a spurious change on a source nothing changed. It also makes PutDeliverySource's "create or update" answer non-authoritative: the only way to learn a just-created source's status is a second call.

Fix:      PutDeliverySource's output serialization in services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/ops/put_delivery_source.rs — it must render the stored record through the same full read rendering the read paths use (the `DeliverySourceRecord::read` rendering in crate::state, which supplies the service-decided `status`) rather than the reduced `DeliverySourceRecord::reported` rendering, so Put, Get and Describe emit one identical DeliverySource representation per stored source. If any member is to be withheld, it must be withheld consistently on all three paths, not on the write path alone.

Traces:   bedrock-agentcore-control__logs.runtime-delivery-source-round-trips-service-and-log-type (the direct Put-vs-Get/Describe round trip), bedrock-agentcore-control__logs.runtime-delivery-source-survives-runtime-deletion, bedrock-agentcore-control__logs.runtime-delivery-source-duplicate-resource-log-type-conflict. Handler citations: services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/ops/put_delivery_source.rs:395-403 (output built via `DeliverySourceRecord::reported`) vs services/service-com-amazonaws-cloudwatchlogs-logs-20140328/src/ops/get_delivery_source.rs:176-181 (output built via `DeliverySourceRecord::read`).

## Evidence
Expected (AWS): PutDeliverySource and GetDeliverySource/DescribeDeliverySources return the same DeliverySource structure for one source, including the modeled `status` member (ACTIVE for a freshly created source).

Actual (emulator), from runtime-delivery-source-round-trips-service-and-log-type:
AssertionError: GetDeliverySource {'name': '<name>', 'arn': 'arn:aws:logs:<region>:<account>:delivery-source:<name>', 'resourceArns': ['arn:aws:bedrock-agentcore:<region>:<account>:runtime/<runtime-id>'], 'service': 'bedrock-agentcore', 'logType': 'APPLICATION_LOGS', 'deliverySourceConfiguration': {}, 'status': 'ACTIVE'} != PutDeliverySource {'name': '<name>', 'arn': 'arn:aws:logs:<region>:<account>:delivery-source:<name>', 'resourceArns': ['arn:aws:bedrock-agentcore:<region>:<account>:runtime/<runtime-id>'], 'service': 'bedrock-agentcore', 'logType': 'APPLICATION_LOGS', 'deliverySourceConfiguration': {}}
(the generated name, ARN, account, region and runtime id above are per-run values, not requirements; the requirement is that the two member sets are equal and both carry `status`.)

From runtime-delivery-source-survives-runtime-deletion:
AssertionError: after the runtime delete the source reads {..., 'status': 'ACTIVE'}, before {...}  — the stored source is unchanged; only the Put rendering lacked `status`.

From runtime-delivery-source-duplicate-resource-log-type-conflict:
AssertionError: the first source changed  — raised by `logs.get_delivery_source(name=first)['deliverySource'] == one` where `one` is the PutDeliverySource answer. The ConflictException code and message ("This ResourceId has already been used in another Delivery Source in this account.") and the ResourceNotFoundException for the refused name both matched; only the Put-vs-Get record comparison failed.

## Steps to Reproduce
1. Call logs PutDeliverySource with a unique `name`, a bedrock-agentcore runtime `resourceArn` (arn:aws:bedrock-agentcore:<region>:<account>:runtime/<id>) and logType=APPLICATION_LOGS (USAGE_LOGS behaves the same). Keep the returned `deliverySource`.
2. Call logs GetDeliverySource with the same `name` and compare the two structures.
3. Observe that the Get answer carries `status: ACTIVE` and the Put answer carries no `status` member at all, while all other members are equal; the same comparison against the DescribeDeliverySources entry for that name diverges identically.
Replay the behavioral checks: bedrock-agentcore-control__logs.runtime-delivery-source-round-trips-service-and-log-type, bedrock-agentcore-control__logs.runtime-delivery-source-survives-runtime-deletion, bedrock-agentcore-control__logs.runtime-delivery-source-duplicate-resource-log-type-conflict.
