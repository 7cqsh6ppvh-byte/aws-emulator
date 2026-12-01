Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.event-source-mapping-concurrent-update-conflict
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.event-source-mapping-concurrent-update-conflict|run#11|AssertionError|raise AssertionError(
Issue-Commit: 82740567b9b1da501a5c6fd7e1a3a968e61ddaaf

# lambda: an event source mapping has no mid-transition conflict window — Update/Delete on a mapping still in Creating is accepted instead of refused ResourceInUseException

> _Note: this issue was identified against the code base at commit `82740567b9b1da501a5c6fd7e1a3a968e61ddaaf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateEventSourceMapping

## Description
One net-new root cause on the lambda service, grounded in behavioral check `lambda.event-source-mapping-concurrent-update-conflict`. One cause, which must be closed before this issue is submitted.

Cause 1 of 1: UpdateEventSourceMapping (and DeleteEventSourceMapping) issued while the mapping is still leaving its transient creation state is served 202/success instead of being refused with ResourceInUseException, because the emulator's CreateEventSourceMapping publishes a mapping that is immediately writable — there is no mid-transition window at all.

AWS: Smithy (com.amazonaws.lambda#AWSGirApiService): `CreateEventSourceMapping` (POST /2015-03-31/event-source-mappings, success code 202) answers an `EventSourceMappingConfiguration` whose `State` passes through a transient creation phase before settling; its modelled error set does NOT include `ResourceInUseException`. `UpdateEventSourceMapping` (PUT /2015-03-31/event-source-mappings/{UUID}, success 202) and `DeleteEventSourceMapping` (DELETE /2015-03-31/event-source-mappings/{UUID}, success 202) BOTH model `ResourceInUseException` (errorKind client, httpError 400) in addition to `ResourceConflictException` (409). The model documents the rule for that error verbatim: ResourceInUseException — "The operation conflicts with the resource's availability. For example, you tried to update an event source mapping in the CREATING state, or you tried to delete an event source mapping currently UPDATING." So while a mapping is in a transient state (Creating / Updating / Deleting), a concurrent Update or Delete is REFUSED; the refusal is 400 with error code `ResourceInUseException`. The message for each is a fixed sentence with no variable part: for an update, `Cannot update the event source mapping because it is in use.`; for a delete, `Cannot delete the event source mapping because it is in use.` (AWS may alternatively classify the same conflict as `ResourceConflictException`/409, which the model also binds to both operations.) Two further requirements follow from the refusal being a refusal: the rejected update must leave the mapping's stored configuration untouched (an independent GetEventSourceMapping still reports the pre-update `BatchSize`), and once the mapping has settled, the identical Update must succeed and take effect.

Emulator: the Update issued immediately after Create is accepted — the check's `_outcome` for `update_event_source_mapping(UUID=..., BatchSize=5)` is `ok`, with no error raised, so no conflict window exists to observe (`AssertionError: the ESM left Creating before the conflicting update landed; the mid-transition conflict window was not observed`). The emulator therefore never produces `ResourceInUseException` (nor `ResourceConflictException`) for a write against a mapping that has not settled; the transient-state precondition is simply absent from the write paths. (Note the inverse-direction defect already open as `20261126T064332Z-lambda-6-net-new-causes-event-source-mapping.md`, where a mapping created with Enabled=false is left reporting State 'Creating' forever. That issue is about the State VALUE served on reads and does not carry this check's replay key or the write-path precondition; whichever way the stored State reads, this emulator accepts the write.)

Why: a client relying on AWS's behavior treats `ResourceInUseException` as the signal to back off and retry a mapping write — every AWS SDK, CDK/CloudFormation ESM resource and hand-rolled provisioning loop built on CreateEventSourceMapping-then-UpdateEventSourceMapping is written around it. Against this emulator that error never arrives, so (a) the retry/back-off branch of the client is never exercised and ships untested, and (b) a concurrency-safety expectation silently disappears: two writers racing a freshly created mapping both succeed where AWS admits exactly one and refuses the other, so code that depends on the service serializing mapping mutations is validated against a looser contract than production has. Negative-path tests that assert the 400 and its error code fail only against real AWS.

Fix: the UpdateEventSourceMapping and DeleteEventSourceMapping handlers' preconditions — before applying any change they must consult the mapping's current state and refuse a mapping in a transient state (Creating / Updating / Deleting) with the modelled `ResourceInUseException` (400) carrying that operation's fixed sentence, changing nothing; and the event-source-mapping state machine in the service's state, which must give a newly created mapping a transient phase that a later write can observe and that then settles so the identical write succeeds.

Traces: behavioral check `lambda.event-source-mapping-concurrent-update-conflict` (verdict: mismatch), listed under suite heading `### lambda`. Handler components: services/service-com-amazonaws-lambda-awsgirapiservice/src/ops/update_event_source_mapping.rs (its module contract, lines 1-40, enumerates the refusals the update enforces — queue-visibility, authorization, MetricsConfig, DestinationConfig — and names no transient-state precondition) and the sibling services/service-com-amazonaws-lambda-awsgirapiservice/src/ops/delete_event_source_mapping.rs / create_event_source_mapping.rs.

## Evidence
Replay of suite simparity-behavioral-aws-v1 (2970/3827 passed, 77.6%). One failing check in the report is neither marked "ALREADY FILED" nor "OWNED by" any open issue — this one.

Failing check: [mismatch] lambda.event-source-mapping-concurrent-update-conflict (suite heading: ### lambda)

Replay output:
  Error: File "run.py", line 461, in <lambda>
    body = calls.in_phase(calls.BODY, lambda: fn(ctx))
  File "check_lambda_event_source_mapping_concurrent_update_conflict.py", line 281, in run
    raise AssertionError(
  AssertionError: the ESM left Creating before the conflicting update landed; the mid-transition conflict window was not observed

What the check does (from the replayed check source) and what it expects:
  - Race #1: create an SQS event source mapping (CreateEventSourceMapping, FunctionName=<fn>, EventSourceArn=<queue arn>, Enabled=True), then IMMEDIATELY call UpdateEventSourceMapping(UUID=<uuid>, BatchSize=5).
    Expected: the call is refused with an error code in {ResourceInUseException, ResourceConflictException}; when the code is ResourceInUseException the message is exactly the fixed sentence "Cannot update the event source mapping because it is in use." (no variable part).
    Actual: the update returned success (outcome "ok"), so the emulator applied the change with the mapping not settled; the check raised the AssertionError above at the `if update_outcome == "ok"` branch.
  - The same check further asserts, after a refusal, that an independent GetEventSourceMapping still reports the ORIGINAL BatchSize (rejected update must not mutate state), and that after the mapping settles the identical UpdateEventSourceMapping(BatchSize=5) succeeds and a read-back reports BatchSize=5. Those assertions were never reached.
  - Race #2 (not reached): DeleteEventSourceMapping immediately after Create must likewise be refused with one of the same codes; for ResourceInUseException the fixed sentence is "Cannot delete the event source mapping because it is in use."

Model evidence cited (services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json):
  - UpdateEventSourceMapping: http PUT /2015-03-31/event-source-mappings/{UUID}, success code 202; errors include ResourceInUseException (client, httpError 400) and ResourceConflictException (client, 409).
  - DeleteEventSourceMapping: http DELETE /2015-03-31/event-source-mappings/{UUID}, success code 202; errors include ResourceInUseException (client, httpError 400) and ResourceConflictException (client, 409).
  - CreateEventSourceMapping: http POST /2015-03-31/event-source-mappings, success code 202; errors do NOT include ResourceInUseException — the conflict belongs to the writes against an unsettled mapping, not to the create.
  - ResourceInUseException documentation: "The operation conflicts with the resource's availability. For example, you tried to update an event source mapping in the CREATING state, or you tried to delete an event source mapping currently UPDATING."
  - EventSourceMappingConfiguration member State (String) is the only observable of the transition; UUID/ARNs/timestamps in any single run are per-run values and are not part of the requirement.

## Steps to Reproduce
1. git clone the repository and boot the emulator built from it.
2. Replay the behavioral suite simparity-behavioral-aws-v1 and re-run check `lambda.event-source-mapping-concurrent-update-conflict`.
3. By hand, against the emulator's lambda endpoint:
   a. Create an SQS queue and a function whose execution role may poll it.
   b. POST /2015-03-31/event-source-mappings with {"FunctionName":"<fn>","EventSourceArn":"<queue-arn>","Enabled":true} and note the returned UUID and BatchSize.
   c. WITHOUT waiting, PUT /2015-03-31/event-source-mappings/<UUID> with {"BatchSize":5}.
      Expected (AWS): HTTP 400 with error code ResourceInUseException and Message "Cannot update the event source mapping because it is in use." (or the modelled ResourceConflictException/409), and a following GET /2015-03-31/event-source-mappings/<UUID> still reporting the original BatchSize.
      Observed (emulator): HTTP 202 success — the update is applied; no conflict is reported.
   d. Wait until the mapping's State leaves the transient values, then re-issue the identical PUT: it must now succeed and a read-back must report BatchSize=5.
   e. Repeat with a second queue/mapping and issue DELETE /2015-03-31/event-source-mappings/<UUID> immediately after the create.
      Expected (AWS): HTTP 400 ResourceInUseException with Message "Cannot delete the event source mapping because it is in use." (or ResourceConflictException/409), the mapping still present; after it settles the delete succeeds and later GETs answer ResourceNotFoundException.
      Observed (emulator): the delete is accepted immediately, so the conflict window is never observable.
