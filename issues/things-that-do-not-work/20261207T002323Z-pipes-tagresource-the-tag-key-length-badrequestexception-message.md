Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pipes.tag-resource-invalid-key-rejected
Issue-Shape-Id: com.amazonaws.pipes#Pipes
Issue-Key: pipes.tag-resource-invalid-key-rejected|run#18|AssertionError|assert message == expected_message, f"unexpected TagResource message {message!r}"
Issue-Commit: 754ab7a8e669a5b7bf59104b6c4607779e50b4a2

# pipes TagResource: the tag-key-length BadRequestException message is double-wrapped — Error.Message is a {"message": ...} JSON document instead of the validation sentence

> _Note: this issue was identified against the code base at commit `754ab7a8e669a5b7bf59104b6c4607779e50b4a2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
This issue has 1 cause; it must be closed before submitting.

Cause 1 of 1: TagResource's refusal of a tag key longer than TagKey's 128-character maximum returns the right HTTP status and the right error code, but the value of the refusal's `message` member is no longer the validation sentence — it is a whole JSON document, `{"message": "<sentence with backslash-escaped apostrophes>"}`, carrying that sentence inside it. A client therefore reads a JSON blob where AWS puts prose. Failing check: pipes.tag-resource-invalid-key-rejected.

AWS: Smithy (services/service-com-amazonaws-pipes-pipes/smithy-model/com-amazonaws-pipes-pipes.json) — com.amazonaws.pipes#TagResource, POST /tags/{resourceArn}, success 200 (codeDefaulted), idempotent; input members resourceArn (PipeArn, httpLabel, required) and tags (required, target TagMap @length 1..50, key TagKey @length 1..128, value TagValue @length 0..256); modeled client errors NotFoundException 404 and ValidationException 400 only. The model says nothing about the refusal of an over-long tag KEY or about a BadRequestException, so that part is recorded behavior only: the recording refuses a tag key of 129+ characters with error code `BadRequestException` whose Error.Message is the single validation sentence
  1 validation error detected: Value '{<rendered tags map>}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]
Fixed text: `1 validation error detected: Value `, `' at '`, `' failed to satisfy constraint: Map keys must satisfy constraint: [`, the two `Member must have length ...` clauses and the closing `]`, with PLAIN apostrophes around the echoed value and around the member name. Variable parts, taken from the request, the member and the model: the rendered tags map `{key=value}` (keys and values exactly as submitted), the member name `addedTags`, the violation count `1` (one offending key), and the bounds 128 / 1 which are TagKey's @length max/min. The 129 `k`s and the value `irrelevant` in the replay are one run's filler for the echoed map and are not part of the requirement. The oversized key must also not be persisted and an already-stored valid tag must be untouched — both of those already hold.

Emulator: status and code agree (Error.Code == "BadRequestException"), but Error.Message is
  {"message": "1 validation error detected: Value \'{kkk…kkk=irrelevant}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
— i.e. the sentence is JSON-encoded, has every apostrophe backslash-escaped, and is then wrapped in a one-member `message` document which becomes the whole value of the error body's own `message` member (a double encoding on the wire: {"message": "{\"message\": \"…\"}"}). Everything INSIDE the envelope — the count, the echoed map, `addedTags`, the Map-keys clause and the two bounds — already matches; only the extra envelope and the apostrophe escaping diverge.

This is a regression introduced by the resolution of the fixed issue 20261201T210032Z-pipes-3-net-new-causes-the-tagresource-and.md, which read the recorded error BODY (`{"message": "<sentence>"}` — the restJson1 error document, from which an SDK extracts Error.Message) as if it were the VALUE of the message member, and added the wrapper for it. The envelope belongs to the error document the protocol already emits, not inside the message. Note for the fixer: pipes' UntagResource constraint-refusal check is green in this run, so do not simply delete the shared helper blind — re-replay both the TagResource and the UntagResource tag-key-length checks after the change.

Why: a client that reads the refusal the way AWS serves it — matching or logging Error.Message, which is prose for every other Pipes constraint refusal — gets a JSON document with escaped quoting instead of a sentence. IaC error matchers and retry/classification wrappers keyed on the validation sentence stop matching, log lines show an escaped blob, and anything that (reasonably) assumes the message is NOT itself JSON cannot recover the diagnosis at all. The refusal is correct; only its text is unusable.

Fix: the pipes crate's wording of a request-validation report on the tagging path — `validation_document` / `one_validation_error` and the `tag_refusal` caller for TagViolation::KeyLength in services/service-com-amazonaws-pipes-pipes/src/state.rs. The sentence must be handed to the error as the message itself, with plain apostrophes; the `{"message": …}` framing is the protocol's error document and must not be produced a second time inside the message member.

Traces: pipes.tag-resource-invalid-key-rejected.

## Evidence
Behavioral suite (simparity-behavioral-aws-v1) replayed against the emulator built from this checkout: Total 182/189 passed (96.3%); Mismatched 7, Errored 0, Skipped 0, Unloadable 0; no bootstrap signal — the emulator was serving (per-service line `pipes 93/96 (97%) 3 failed`, and this check's own SQS CreateQueue/GetQueueAttributes, IAM CreateRole/PutRolePolicy, pipes CreatePipe/DescribePipe/TagResource/ListTagsForResource all answered).

Failing check (not marked ALREADY FILED, not marked OWNED):
  [mismatch] pipes.tag-resource-invalid-key-rejected
  File "check_pipes_tag_resource_invalid_key_rejected.py", line 65, in run
    assert message == expected_message, f"unexpected TagResource message {message!r}"
  AssertionError: unexpected TagResource message '{"message": "1 validation error detected: Value \\\'{kkkkkkkk…kkkk=irrelevant}\\\' at \\\'addedTags\\\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}'

Sequence the check runs: two SQS queues + an IAM role trusting pipes.amazonaws.com (sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source, sqs:SendMessage on the target); CreatePipe(SQS->SQS, DesiredState=STOPPED) polled to CurrentState STOPPED; TagResource(tags={"valid-key":"valid-value"}) and ListTagsForResource confirm the positive control (passes); then TagResource(resourceArn=<pipe ARN>, tags={"k"*129: "irrelevant"}).

EXPECTED Error.Code BadRequestException (passes today) and Error.Message exactly:
  1 validation error detected: Value '{<the submitted map, k=v entries in key order>}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]
ACTUAL Error.Message: the same sentence JSON-encoded with backslash-escaped apostrophes and wrapped as {"message": "<sentence>"}.

Code corroboration: services/service-com-amazonaws-pipes-pipes/src/state.rs — `fn validation_document(sentence)` builds `format!("{{\"message\": {}}}", quoted.replace('\'', "\\'"))`; `fn one_validation_error(clause)` returns `validation_document(&format!("1 validation error detected: {clause}"))`; `pub fn tag_refusal(member, TagViolation::KeyLength, tags_shown)` routes the addedTags Map-keys clause through it (and `tag_key_refusal` routes removedTagKeys through the same helper).

Per-run values that are NOT requirements: the generated queue/role/pipe names and ARNs, the 129-`k` filler key, the value `irrelevant`, hosts, ports, request ids and timestamps.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay the behavioral suite (run_behavioral_suite) and observe [mismatch] pipes.tag-resource-invalid-key-rejected.
2. By hand: CreateQueue Qsrc and Qdst and read each QueueArn via GetQueueAttributes(AttributeNames=[QueueArn]).
3. CreateRole with a trust policy allowing pipes.amazonaws.com sts:AssumeRole; PutRolePolicy allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on Qsrc and sqs:SendMessage on Qdst.
4. CreatePipe(Name=<p>, Source=<Qsrc ARN>, Target=<Qdst ARN>, RoleArn=<role>, DesiredState="STOPPED"); poll DescribePipe until CurrentState == "STOPPED"; keep the returned Arn.
5. TagResource(resourceArn=<pipe Arn>, tags={"valid-key": "valid-value"}) and ListTagsForResource — the tag must be present (already correct).
6. TagResource(resourceArn=<pipe Arn>, tags={"k"*129: "irrelevant"}). Assert Error.Code == "BadRequestException" (already correct) AND Error.Message == "1 validation error detected: Value '{kkk…kkk=irrelevant}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]" — the bare sentence, plain apostrophes, echoing the submitted map. Observed: the sentence JSON-escaped and wrapped in {"message": "…"}.
7. ListTagsForResource again: the oversized key must be absent and valid-key=valid-value unchanged (already correct).
8. Re-replay pipes.tag-resource-invalid-key-rejected AND pipes' UntagResource tag-key-length check (green today, shares state.rs's one_validation_error) to confirm the fix closes one without breaking the other.
