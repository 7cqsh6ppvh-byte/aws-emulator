Issue-Source: trace-sweep-divergence
Issue-Trace: datasync-task-lifecycle-and-tags
Issue-Step: task#14
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: datasync-task-lifecycle-and-tags
Issue-Shape-Id: com.amazonaws.datasync#FmrsService
Issue-Key: datasync|DeleteLocation|4xx->2xx|$
Issue-Key: datasync|DeleteLocation|4xx->2xx|status
Issue-Key: datasync|DeleteLocation|2xx->4xx|status
Issue-Commit: b12c699b39339e6efb8480a7d8d252b13e49c8ec

# DataSync DeleteLocation ignores task references: in-use location deleted instead of LocationInUse (2 causes)

> _Note: this issue was identified against the code base at commit `b12c699b39339e6efb8480a7d8d252b13e49c8ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteLocation

## Description
DataSync's DeleteLocation handler performs no referential check against the tasks that reference the location, and the resulting wrong success corrupts state so that the later, legitimate delete fails. Both causes below are the same missing guard seen from its two sides. 2 causes.

Cause 1 of 2 — DeleteLocation on a location still referenced by a task succeeds instead of failing with LocationInUse (fixture datasync-task-lifecycle-and-tags, step task#14).
AWS: Smithy: DeleteLocation input LocationArn @required (pattern ^arn:...:datasync:<region>:<account>:location/loc-[0-9a-z]{17}$); modeled errors InvalidRequestException (client, httpError 400, "thrown when the client submits a malformed request") and InternalException (500). The model does not enumerate the per-condition errorCode values, so for the in-use condition this is recorded behavior only: the recording shows AWS refusing to delete a location that is still referenced by an existing task, answering HTTP 400 with an InvalidRequestException body whose __type is "InvalidRequestException", whose errorCode and datasyncErrorCode are both "LocationInUse", and whose message is "Location <location-id> is in use." In that message, "Location " and " is in use." are the fixed text; <location-id> is a value taken from the request's LocationArn (the loc-… resource id of the location being deleted) — in this recording it filled in as loc-015495749bfe38055, which is a per-run id and not part of the requirement.
Emulator: answers HTTP 200 with an empty body ({}) and deletes the location, i.e. it treats DeleteLocation as unconditional.
Why: a client that creates a task over a location and then (accidentally or as part of a cleanup ordering check) deletes the location gets no error, so it never learns it must delete the task first. Its error handling for LocationInUse is dead code, and in the emulator the task is left pointing at a location that no longer exists — a state AWS makes unreachable.
Fix: the DeleteLocation handler's validation in the datasync service crate: before removing the location, scan task state for tasks whose SourceLocationArn or DestinationLocationArn equals the requested LocationArn, and on any hit return InvalidRequestException/400 with errorCode and datasyncErrorCode "LocationInUse" and the message template above, leaving the location in state.
Traces: datasync-task-lifecycle-and-tags#task#14 (expected 400 LocationInUse, got 200 empty body).

Cause 2 of 2 — the follow-up teardown DeleteLocation of the same location, which AWS accepts once the task is gone, is refused with 400 (fixture datasync-task-lifecycle-and-tags, step teardown#18).
AWS: Smithy: same operation and error set as above. Recorded behavior: after the referencing task has been deleted, DeleteLocation on that location is a normal success — HTTP 200 with an empty body — and it is idempotent-safe only in the sense that the location genuinely exists at that point.
Emulator: answers HTTP 400 for that same request. Hypothesis: because Cause 1 already removed the location at task#14, the location is absent from state by teardown time and the handler falls through to its not-found/invalid-request path, so the emulator rejects a delete AWS performs.
Why: a client's teardown step fails against the emulator for a location it legitimately still owns, so cleanup scripts and test fixtures abort or report a spurious error at the end of an otherwise valid lifecycle; the divergence is observable only as an ordering-dependent failure, which is the hardest class to diagnose.
Fix: same component — the DeleteLocation handler and the location state in the datasync service crate. With the Cause 1 guard in place the location survives task#14 and this delete must return 200 with an empty body; verify the handler's existence lookup keys on the LocationArn as stored, not on a value mutated by the earlier erroneous delete.
Traces: datasync-task-lifecycle-and-tags#teardown#18 (expected 200, got 400).

Neither cause is covered by an existing open issue: 20261129T030106Z-datasync-location-and-task-read-backs-are-stale.md owns the stale/mis-shaped Describe* read-backs (it owns this run's DescribeLocationAzureBlob clusters) and 20261130T014731Z-datasync-updatetask-option-validation-diverges-enhanced-verifymode-accepted.md owns the UpdateTask option-validation and LogLevel clusters; neither touches DeleteLocation or location/task referential integrity. 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md is about task read settling, not deletion.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (score 91.8%, 194 steps, 16 mismatched):

Cause 1 — fixture datasync-task-lifecycle-and-tags, step task#14, DeleteLocation:
  expected_status 400, actual_status 200
  detail: status: expected 400, got 200
          $: empty_body (expected {'__type': 'InvalidRequestException', 'datasyncErrorCode': 'LocationInUse', 'errorCode': 'LocationInUse', 'message': 'Location loc-015495749bfe38055 is in use.'}, got {})
  Expected: HTTP 400, __type/errorCode/datasyncErrorCode = InvalidRequestException/LocationInUse/LocationInUse, message fixed text "Location " + <loc-id from request LocationArn> + " is in use."
  Actual:   HTTP 200, body {} (location deleted).

Cause 2 — fixture datasync-task-lifecycle-and-tags, step teardown#18, DeleteLocation:
  expected_status 200, actual_status 400
  detail: status: expected 200, got 400
  Expected: HTTP 200, empty body. Actual: HTTP 400.

Model basis: smithy_query(operation="DeleteLocation") on services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json — input LocationArn @required, errors InvalidRequestException (400, client) and InternalException (500); smithy_query(shape="InvalidRequestException") — members message, errorCode, datasyncErrorCode. The model does not name LocationInUse, so that code and its message come from the recording.

## Steps to Reproduce
1. Replay fixture datasync-task-lifecycle-and-tags against the emulator (replay_wire_corpus on this checkout).
2. Cause 1: at step task#14 the fixture calls DeleteLocation with the LocationArn of a location that is still referenced by a task created earlier in the same fixture. The emulator answers HTTP 200 with {} instead of HTTP 400 InvalidRequestException with errorCode/datasyncErrorCode "LocationInUse" and message "Location <loc-id> is in use."
3. Cause 2: continue the fixture to step teardown#18, which deletes the referencing task and then calls DeleteLocation for that same LocationArn. The emulator answers HTTP 400 where AWS answers HTTP 200 with an empty body — the location is already gone because of step 2.
4. Minimal manual repro: CreateLocation* twice, CreateTask over the two locations, DeleteLocation on the source location (must be 400 LocationInUse), DeleteTask, then DeleteLocation again (must be 200).
