Issue-Severity: MEDIUM
Issue-Commit: 2873291a441e170af173eaa935bd1dfbaa5215fb

# pipes: 2 net-new causes — the TagResource and UntagResource tag-key-length BadRequestException messages lost AWS's {"message": ...} document (regression of the fix for 20261201T210032Z), and for TagResource the suite's two recordings of that refusal disagree

> _Note: this issue was identified against the code base at commit `2873291a441e170af173eaa935bd1dfbaa5215fb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
TWO net-new root causes, both grounded in failing checks listed under the `pipes` heading of this replay (`pipes 92/96 (96%) 4 failed`). Neither is marked ALREADY FILED and neither is marked OWNED. The other two `pipes`/`pipes__sqs` failures in this run ARE marked OWNED (20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md and 20261206T042942Z-pipes-sqs-a-structured-body-filtercriteria-clause-admits.md) and are excluded here; the fourth `pipes` failure, pipes.update-pipe-desired-state-halts-then-resumes-delivery, is NOT filed here — see "Not filed" at the end.

This is a REGRESSION of the resolution of the fixed issue 20261201T210032Z-pipes-3-net-new-causes-the-tagresource-and.md (whose Causes 1 and 2 are exactly these two checks). That resolution added a shared `validation_document` helper that framed the sentence; the later fix for the open issue 20261207T002323Z-pipes-tagresource-the-tag-key-length-badrequestexception-message.md removed it again for BOTH operations, so the two checks named here went red. That issue's own "Note for the fixer" asked for exactly the re-replay that would have caught this. Neither open issue carries these two replay keys, so they are filed here.

=== Cause 1 of 2: UntagResource's tag-key-length refusal no longer carries AWS's JSON message document ===
Failing check: pipes.untag-resource-malformed-key-validation-rejected.

AWS: Smithy (services/service-com-amazonaws-pipes-pipes/smithy-model/com-amazonaws-pipes-pipes.json) — com.amazonaws.pipes#UntagResource, DELETE /tags/{resourceArn}, success 200 (codeDefaulted), idempotent; input `resourceArn` (PipeArn, httpLabel, required, @length 1..1600) and `tagKeys` (httpQuery, required, target TagKeyList @length 0..50 whose member is TagKey @length 1..128); modeled client errors are NotFoundException 404 and ValidationException 400 only. The model says nothing about an over-long tag key or about a BadRequestException, so the refusal is recorded behavior only: a tag key longer than TagKey's 128-character maximum is refused with error code `BadRequestException` whose `Error.Message` is the JSON document
  {"message": "1 validation error detected: Value \'[<KEYS>]\' at \'removedTagKeys\' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
Fixed text: the `{"message": "` … `"}` framing, the backslash-escaped apostrophes around the echoed value and around the member name, `1 validation error detected: Value `, `failed to satisfy constraint: Member must satisfy constraint:` (the LIST-member clause, not the map-key clause of Cause 2) and the bracketed bound pair. Variable, taken from the request and the model: the rendered key list `[<KEYS>]` (the keys exactly as submitted), the member name `removedTagKeys`, the violation count (one clause per offending key) and the bounds 128/1 from TagKey's @length. The 200 `k`s in this run are that run's filler for `<KEYS>` and are not part of the requirement.

Emulator: HTTP status and error code agree (Error.Code == "BadRequestException"); the message is the bare inner sentence with plain apostrophes and no document around it:
  1 validation error detected: Value '[kkkk…kkkk]' at 'removedTagKeys' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]
Everything inside the framing — the count, the echoed key list, `removedTagKeys`, the Member clause and the two bounds — matches; only the framing and the escaping are missing. The effect assertions pass (the pre-existing `env=keep-me` tag survives the rejected call and untagging with the real key removes it).

Why: a client that parses the refusal as the recording serves it — `json.loads(Error.Message)["message"]`, which is how a Pipes front-door constraint failure is consumed, and what IaC error matchers and retry/classification wrappers key off — gets a JSONDecodeError instead of the diagnosis, so a malformed tag key in tag-cleanup automation is indistinguishable from a transport failure.

Fix: the pipes crate's wording of a request-validation report on the tag-REMOVAL path — the helper the UntagResource refusal is worded through, and the framing decision that helper encodes (file and line citations under Traces). Restoring the framing for `removedTagKeys` alone is unambiguous: this replay carries exactly one UntagResource tag-key-length check and it demands the document.

=== Cause 2 of 2: TagResource's tag-key-length refusal lost the same document, and the suite holds two mutually exclusive recordings of this one refusal ===
Failing check: pipes.tag-resource-invalid-key-validation-rejected.

AWS: Smithy — com.amazonaws.pipes#TagResource, POST /tags/{resourceArn}, success 200 (codeDefaulted), idempotent; `resourceArn` (PipeArn, httpLabel, required) and `tags` (required, target TagMap @length 1..50, key TagKey @length 1..128, value TagValue @length 0..256, sensitive); modeled client errors NotFoundException 404 and ValidationException 400 only. Recorded behavior only for the refusal: a tag key past 128 characters is refused with code `BadRequestException` and `Error.Message`
  {"message": "1 validation error detected: Value \'{<KEY>=<VALUE>}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
Fixed text: the `{"message": "` … `"}` framing, the backslash-escaped apostrophes, `1 validation error detected: Value `, `failed to satisfy constraint: Map keys must satisfy constraint:` and the bracketed bound pair. Variable: the rendered tags map `{<KEY>=<VALUE>}` (keys and values as submitted, in key order), the member name `addedTags`, the violation count, and the 128/1 bounds from TagKey's @length. The 200-character key and the value `v` are this run's filler.

Emulator: status and code agree; the message is the bare sentence with plain apostrophes:
  1 validation error detected: Value '{kkkk…kkkk=v}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]

CONTRADICTION the fixer must resolve before changing anything, because a blind revert only moves the failure: the same replay contains a SECOND TagResource tag-key-length check, pipes.tag-resource-invalid-key-rejected, which is GREEN in this run and asserts the OPPOSITE — the bare sentence with plain apostrophes and no document (that is the expectation open issue 20261207T002323Z argued for, and the current code implements it deliberately; see the doc comment on `one_validation_error`). So the two recordings of one refusal disagree on the framing, and restoring the document for `addedTags` the way Cause 1 needs it for `removedTagKeys` will turn pipes.tag-resource-invalid-key-rejected red — the flip-flop this pair has already been through once. The only observable difference between the two requests is the filler: the green check submits a 129-character key with value `irrelevant` on a pipe that already carries `valid-key=valid-value`; the red one submits a 200-character key with value `v`. Neither the model nor either recording states a rule that makes framing depend on key length or on existing tags, so the fixer must either find the request property that actually selects the framing in the recordings (e.g. which layer catches the tag — the handler's own tag check versus the front-door constraint seam) and make the choice follow THAT property, or establish which recording is stale. What is NOT acceptable is leaving either check red, and what is NOT a fix is swapping which one fails.

Why: identical client impact to Cause 1 on the tag-writing half of the pair, plus the churn cost: as long as the two expectations are satisfied by one unconditional branch, every fix of one check reopens the other, and a client cannot rely on either reading of Error.Message for an oversized tag key.

Fix: the single place the pipes crate frames a "N validation error detected" report for the tagging path, and the branch that selects whether the report is prose or a document — it must be driven by whatever distinguishes the two recordings, not by one of them.

Traces: pipes.untag-resource-malformed-key-validation-rejected (Cause 1); pipes.tag-resource-invalid-key-validation-rejected (Cause 2); the green sibling pipes.tag-resource-invalid-key-rejected must be re-replayed with them. Code corroboration: services/service-com-amazonaws-pipes-pipes/src/state.rs lines 326-336 (`fn one_validation_error`, whose doc comment now states the framing belongs to the protocol's error document and must not be rendered here), lines 363-378 (`pub fn tag_refusal` → `TagViolation::KeyLength`, the `addedTags` Map-keys clause) and lines 387-393 (`pub fn tag_key_refusal`, the `removedTagKeys` Member clause) — all three route through `one_validation_error`, which is why one change moved both operations.

Not filed from this run, recorded here so a later reader does not look for it: pipes.update-pipe-desired-state-halts-then-resumes-delivery is red with `Check timed out after 60.0s` and no frame, but the check's own protocol contains unconditional waiting that exceeds the harness cap — a 40 s `_hold_state` re-poll across the stop plus a 45 s `_receive_all` drain window that proves a record is NOT delivered, ~85 s before any later assertion — so it cannot reach a verdict at a 60 s cap no matter what the server answers. The resolution of 20261201T210032Z measured the same thing and pinned the whole STOPPED→RUNNING toggle (control delivery, the STOPPED hold with the record withheld and still counted on the source, the resumed delivery) in `core/router/tests/all/pipes_desired_state_toggle_on_a_started_emulator.rs`. That key says nothing about emulator fidelity and no emulator change turns it green.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: Total 181/189 passed (95.8%); Mismatched 8, Errored 0, Skipped 0, Unloadable 0; bootstrap_signal false — the emulator was serving (this run's per-service line is `pipes 92/96 (96%) 4 failed`, and both checks below drove SQS CreateQueue/GetQueueAttributes/DeleteQueue, IAM CreateRole/PutRolePolicy/DeleteRolePolicy and pipes CreatePipe/DescribePipe/TagResource/UntagResource/ListTagsForResource to real answers).

--- Cause 1: [mismatch] pipes.untag-resource-malformed-key-validation-rejected ---
File "check_pipes_untag_resource_malformed_key_validation_rejected.py", line 33, in run
  assert message == expected_message, f"unexpected UntagResource message {message!r}"
AssertionError: unexpected UntagResource message "1 validation error detected: Value '[kkkk…(200 k's)…kkkk]' at 'removedTagKeys' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"

Sequence: two SQS queues + an IAM role trusting pipes.amazonaws.com (sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes/SendMessage); CreatePipe(SQS→SQS, SourceParameters={SqsQueueParameters:{BatchSize:1}}, DesiredState="STOPPED") polled to CurrentState STOPPED; TagResource(tags={"env":"keep-me"}); then UntagResource(resourceArn=<pipe ARN>, tagKeys=["k"*200]).
EXPECTED Error.Code "BadRequestException" (passes today) and Error.Message EXACTLY the document (shown with the literal backslashes it carries):
  {"message": "1 validation error detected: Value \'[<the submitted key list>]\' at \'removedTagKeys\' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
ACTUAL Error.Message: the same sentence, bare, with plain apostrophes and no framing.
FIXED text = the framing, the escaped apostrophes and every clause quoted; VARIABLE = the echoed key list (request values), the member name `removedTagKeys`, the violation count, and 128/1 (TagKey @length). The 200 `k`s are filler. The surrounding effect assertions pass: `env=keep-me` is untouched by the rejected call and UntagResource(tagKeys=["env"]) removes it.

--- Cause 2: [mismatch] pipes.tag-resource-invalid-key-validation-rejected ---
File "check_pipes_tag_resource_invalid_key_validation_rejected.py", line 31, in run
  assert message == expected_message, f"unexpected TagResource message {message!r}"
AssertionError: unexpected TagResource message "1 validation error detected: Value '{kkkk…(200 k's)…kkkk=v}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"

Same fixture; then TagResource(resourceArn=<pipe ARN>, tags={"k"*200: "v"}).
EXPECTED Error.Code "BadRequestException" (passes today) and Error.Message EXACTLY:
  {"message": "1 validation error detected: Value \'{<the submitted map, k=v entries in key order>}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
ACTUAL Error.Message: the bare sentence with plain apostrophes.
The effect assertions pass: the oversized key is absent from ListTagsForResource and TagResource(tags={"env":"good"}) still lands.

Contradiction evidence (not a failure, the reason a blind revert is not a fix): pipes.tag-resource-invalid-key-rejected is NOT in this run's failing list — it passes against the bare sentence — while 20261207T002323Z records it failing against the document, with the identical operation and constraint. One unconditional branch cannot satisfy both; the two expectations differ only in filler (129-char key/value `irrelevant`/pipe already tagged `valid-key=valid-value` versus 200-char key/value `v`).

Code corroboration: services/service-com-amazonaws-pipes-pipes/src/state.rs:326-336 `fn one_validation_error(clause) -> format!("1 validation error detected: {clause}")`, with a doc comment asserting the `{"message": "…"}` document is the wire protocol's error document and must not be rendered here; :363-378 `tag_refusal(member, TagViolation::KeyLength, tags_shown)` builds the `addedTags` Map-keys clause through it; :387-393 `tag_key_refusal(member, key)` builds the `removedTagKeys` Member clause through it.

Not requirements (per-run values): the generated queue/role/pipe names and ARNs, the `k`-filler keys and the values `v`/`keep-me`/`good`, hosts, ports, request ids and timestamps.

## Steps to Reproduce
0. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1 (run_behavioral_suite) and observe [mismatch] pipes.tag-resource-invalid-key-validation-rejected and [mismatch] pipes.untag-resource-malformed-key-validation-rejected under the `pipes` heading.

Shared fixture (both causes):
1. CreateQueue Qsrc and Qdst; read each QueueArn via GetQueueAttributes(AttributeNames=[QueueArn]).
2. CreateRole with a trust policy allowing pipes.amazonaws.com sts:AssumeRole; PutRolePolicy allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes/SendMessage on "*".
3. CreatePipe(Name=<p>, Source=<Qsrc ARN>, SourceParameters={SqsQueueParameters:{BatchSize:1}}, Target=<Qdst ARN>, RoleArn=<role>, DesiredState="STOPPED"); poll DescribePipe until CurrentState == "STOPPED"; keep the returned Arn.

Cause 1 — UntagResource:
4. TagResource(resourceArn=<pipe Arn>, tags={"env": "keep-me"}).
5. UntagResource(resourceArn=<pipe Arn>, tagKeys=["k"*200]). Assert Error.Code == "BadRequestException" (already correct) AND Error.Message == {"message": "1 validation error detected: Value \'[<the submitted key list>]\' at \'removedTagKeys\' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"} — the whole sentence inside the document, apostrophes backslash-escaped. Observed: the bare sentence, plain apostrophes, no document.
6. ListTagsForResource: `env=keep-me` must still be there; UntagResource(tagKeys=["env"]) must remove it (both already correct).

Cause 2 — TagResource, and the contradiction:
7. TagResource(resourceArn=<pipe Arn>, tags={"k"*200: "v"}). Assert Error.Code == "BadRequestException" (already correct) AND Error.Message == {"message": "1 validation error detected: Value \'{<the submitted map>}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}. Observed: the bare sentence.
8. ListTagsForResource: the oversized key must be absent; TagResource(tags={"env":"good"}) must land (both already correct).
9. On a fresh pipe, reproduce the sibling that currently PASSES: TagResource(tags={"valid-key":"valid-value"}) and confirm it lands, then TagResource(tags={"k"*129: "irrelevant"}) and observe Error.Message as the BARE sentence with plain apostrophes — which is what pipes.tag-resource-invalid-key-rejected asserts. Confirm for yourself that the two expectations cannot both be met by one unconditional branch before choosing a fix.
10. Re-replay ALL THREE check ids together — pipes.untag-resource-malformed-key-validation-rejected, pipes.tag-resource-invalid-key-validation-rejected and pipes.tag-resource-invalid-key-rejected — and require all three green. Two green out of three means the flip-flop has only moved.
