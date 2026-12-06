Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: pipes.tag-resource-invalid-key-validation-rejected pipes.untag-resource-malformed-key-validation-rejected pipes.update-pipe-desired-state-halts-then-resumes-delivery
Issue-Shape-Id: com.amazonaws.pipes#Pipes
Issue-Key: pipes.tag-resource-invalid-key-validation-rejected|run#7|AssertionError|assert message == expected_message, f"unexpected TagResource message {message!r}"
Issue-Key: pipes.untag-resource-malformed-key-validation-rejected|run#8|AssertionError|assert message == expected_message, f"unexpected UntagResource message {message!r}"
Issue-Key: pipes.update-pipe-desired-state-halts-then-resumes-delivery|_receive_all#19|Timeout|resp = sqs.receive_message(
Issue-Commit: 5b6db355c360c89cbde0c48ca576f23e9c9961e9

# pipes: 3 net-new causes — the TagResource and UntagResource constraint refusals drop AWS's JSON message envelope, and an UpdatePipe DesiredState STOPPED→RUNNING toggle reaches no verdict inside a client-sized budget

> _Note: this issue was identified against the code base at commit `5b6db355c360c89cbde0c48ca576f23e9c9961e9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
THREE net-new root causes, all grounded in failing checks listed under the `pipes` heading of the replay (92/96 passed). The report marks none of the three ALREADY FILED and none OWNED by an open issue; the fourth `pipes` failure (update-pipe-filter-criteria-takes-effect-on-a-running-pipe-and-reverts) IS marked OWNED by 20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md and is deliberately excluded here.

=== Cause 1 of 3: TagResource's tag-key length refusal carries the bare validation sentence instead of AWS's JSON message envelope ===

AWS: Smithy (com-amazonaws-pipes-pipes) binds TagResource to POST /tags/{resourceArn} with `tags` required, target `TagMap` @length(min:1,max:50) whose key is `TagKey` @length(min:1,max:128); the only modeled client errors are NotFoundException (404) and ValidationException (400). The model says nothing about the refusal wording or about a BadRequestException, so for that the requirement is recorded behavior only: the recording shows AWS refusing a tag key longer than 128 characters with error code `BadRequestException` (NOT the modeled ValidationException) whose `Error.Message` is itself a JSON document — the fixed text is exactly
  {"message": "1 validation error detected: Value \'{<KEY>=<VALUE>}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
with literal backslash-escaped single quotes around the rendered value and around the member name. The variable parts are only the rendered tag map `{<KEY>=<VALUE>}` (the keys and values as submitted in the request), the member name `addedTags`, the count `1` (one violation per offending key), and the bounds 128/1 taken from the TagKey @length trait. The 200-character key and the value `v` in the replay are that one run's filler for `<KEY>=<VALUE>`, not part of the requirement.

Emulator: the status and the error code are right, but the message is the INNER sentence only, unwrapped and with plain apostrophes:
  "1 validation error detected: Value '{kkk…kkk=v}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"
The leading `{"message": "`, the trailing `"}` and the backslash-escaped quoting are absent. Everything inside the envelope — the violation count, the rendered map, the member name `addedTags`, the Map-keys clause and the two bounds — already matches.

Why: a client that parses the refusal as AWS serializes it — json.loads(Error.Message)["message"], which is how Pipes' front-door constraint failures are consumed, and how SDK retry/classification wrappers and IaC error matchers key off the field — gets a JSONDecodeError against the emulator instead of the validation sentence, so an oversized tag key becomes an unparseable failure rather than a diagnosable one.

Fix: the serializer for Pipes' front-door constraint refusals on the tagging path — the component in the pipes crate that renders the BadRequestException body for TagResource must emit the message as the JSON envelope, not as the bare sentence.

Traces: pipes.tag-resource-invalid-key-validation-rejected.

=== Cause 2 of 3: UntagResource's tag-key length refusal drops the same JSON message envelope ===

AWS: Smithy binds UntagResource to DELETE /tags/{resourceArn} with `tagKeys` required, target `TagKeyList` @length(min:0,max:50) whose member is `TagKey` @length(min:1,max:128); modeled client errors are NotFoundException (404) and ValidationException (400) only. Recorded behavior only for the wording: a tag key longer than 128 characters is refused with code `BadRequestException` and `Error.Message` equal to the JSON document
  {"message": "1 validation error detected: Value \'[<KEY>]\' at \'removedTagKeys\' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
Fixed text: the envelope, the `1 validation error detected: Value ` prefix, `at 'removedTagKeys' failed to satisfy constraint: Member must satisfy constraint:` and the bracketed bound pair. Variable: the rendered key LIST `[<KEY>]` (the keys as submitted), the member name `removedTagKeys`, the violation count and the 128/1 bounds from TagKey @length. Note this clause is `Member must satisfy constraint` (a list member), not Cause 1's `Map keys must satisfy constraint`.

Emulator: again the right status and code but the bare sentence, unwrapped and unescaped:
  "1 validation error detected: Value '[kkk…kkk]' at 'removedTagKeys' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"

Why: identical client impact to Cause 1 on the other half of the tagging pair — the untag refusal cannot be parsed as AWS serializes it, so tag-cleanup automation cannot tell a malformed key from a transport failure. It is listed as its own cause because it is a second operation and a second message template (list-member clause, `removedTagKeys`), and fixing only TagResource leaves this check failing.

Fix: the same serializer seam for the UntagResource handler's constraint refusal in the pipes crate.

Traces: pipes.untag-resource-malformed-key-validation-rejected.

=== Cause 3 of 3: UpdatePipe toggling DesiredState STOPPED then RUNNING produces none of the observable delivery states, so the halt-then-resume differential is never reached ===

AWS: Smithy binds UpdatePipe to PUT /v1/pipes/{Name} with required `Name` and `RoleArn` and optional `DesiredState` of `RequestedPipeState` (values exactly RUNNING | STOPPED); its output carries `DesiredState` (RequestedPipeState) and `CurrentState` (PipeState, whose values include RUNNING, STOPPED, STARTING, STOPPING, UPDATING). The model states nothing about delivery latency, so for the data plane the requirement is recorded behavior only, and the recording shows: a RUNNING SQS→SQS pipe delivers a freshly sent source message to the target (positive control); after UpdatePipe(DesiredState=STOPPED) DescribePipe settles on CurrentState STOPPED and HOLDS there, and a message sent afterwards is NOT delivered to the target while remaining counted on the source (GetQueueAttributes ApproximateNumberOfMessages == 1); after UpdatePipe(DesiredState=RUNNING) DescribePipe settles on RUNNING and that withheld message is then delivered with its body rendered by the pipe's InputTemplate `<$.body>`, i.e. the source body verbatim. Each of those states becomes observable well inside a client-sized budget.

Emulator: none of those states is observed. The replay ends with `Check timed out after 60.0s`. The control plane is accepted throughout (CreateQueue/GetQueueAttributes, CreateRole/PutRolePolicy, CreatePipe with DesiredState=RUNNING), and the check is then cut off while waiting, so neither the positive control delivery, nor the STOPPED hold with the message withheld and still counted on the source, nor the resumed delivery after DesiredState=RUNNING is ever judged. The 60 s cap is the only diagnosis the report carries; which stage stalls is not distinguishable from it. Hypothesis: the pipe's poller does not reach the awaited state promptly — either CurrentState never settles on RUNNING/STOPPED for an UpdatePipe-driven transition (as opposed to StartPipe/StopPipe), or the poller does not deliver/withhold within the budget.

Why: IaC tools toggle a pipe by UpdatePipe(DesiredState=...) rather than StopPipe/StartPipe. A client therefore cannot pause a pipe and rely on the pause (no leak to the target, the record still on the source) nor resume it and rely on the backlog draining; waits on DescribePipe or on the first post-resume delivery hang instead of succeeding or failing fast.

Fix: the pipes data-plane component that honours a DesiredState change arriving through UpdatePipe — the state-transition path from the UpdatePipe handler into the poller's start/stop, and the poller's SQS-source read and target send that must stop and resume with it. Related, and NOT a substitute: 20261103T175414Z-pipes-updatepipe-re-installing-filtercriteria-on-a-running.md covers UpdatePipe's re-installed FilterCriteria never being applied, and 20261201T103511Z-pipes-sqs-the-filtercriteria-non-delivery-differential-on.md covers an SQS→SQS FilterCriteria differential; neither is the DesiredState halt/resume toggle this check asserts, so closing either does not close this cause.

Traces: pipes.update-pipe-desired-state-halts-then-resumes-delivery.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 175/189 passed (92.6%), 14 mismatched, 0 errored, 0 skipped, 0 unloadable, bootstrap_signal false. Per-service line `pipes 92/96 (96%) 4 failed`; three of those four are [mismatch] and marked neither ALREADY FILED nor OWNED (the fourth, update-pipe-filter-criteria-takes-effect-on-a-running-pipe-and-reverts, is OWNED and excluded).

--- Cause 1: [mismatch] pipes.tag-resource-invalid-key-validation-rejected ---
The check builds an SQS→SQS pipe (DesiredState=STOPPED, CurrentState STOPPED) and calls TagResource(resourceArn=<pipe ARN>, tags={<200-char key>: "v"}). Error.Code is BadRequestException as expected (that assertion passes).
EXPECTED Error.Message (AWS, verbatim text with literal backslash-escaped quotes):
  {"message": "1 validation error detected: Value \'{<KEY>=<VALUE>}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
ACTUAL Error.Message (emulator):
  1 validation error detected: Value '{kkkk…kkkk=v}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]
AssertionError: unexpected TagResource message "1 validation error detected: Value '{kkk…=v}' at 'addedTags' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"
Fixed text = the `{"message": "` … `"}` envelope, the escaped quoting, and every clause shown; variable = the rendered tag map (request values), the member name `addedTags`, the violation count, and the 128/1 bounds (TagKey @length). The 200 `k`s and the value `v` are this run's filler. The check also confirms the effect is absent (the oversized key does not appear in ListTagsForResource) and that a well-formed tag still lands — both of those pass.

--- Cause 2: [mismatch] pipes.untag-resource-malformed-key-validation-rejected ---
Same fixture, plus TagResource(tags={"env": "keep-me"}), then UntagResource(resourceArn=<pipe ARN>, tagKeys=[<200-char key>]). Error.Code is BadRequestException as expected.
EXPECTED Error.Message (AWS):
  {"message": "1 validation error detected: Value \'[<KEY>]\' at \'removedTagKeys\' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}
ACTUAL Error.Message (emulator):
  1 validation error detected: Value '[kkkk…kkkk]' at 'removedTagKeys' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]
AssertionError: unexpected UntagResource message "1 validation error detected: Value '[kkk…]' at 'removedTagKeys' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"
Only the JSON envelope and its escaped quoting diverge; the clause wording (`Member must satisfy constraint`, member `removedTagKeys`) already matches. The surrounding assertions (the `env=keep-me` tag untouched by the rejected call, and untagging with the real key removing it) pass.

--- Cause 3: [mismatch] pipes.update-pipe-desired-state-halts-then-resumes-delivery ---
  Error: Check timed out after 60.0s
Fixture: two SQS queues (source, target) plus an IAM role trusted by pipes.amazonaws.com with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source and sqs:SendMessage on the target; CreatePipe(Name=<p>, RoleArn=<role>, Source=<src ARN>, SourceParameters={SqsQueueParameters:{BatchSize:1}}, Target=<dst ARN>, TargetParameters={InputTemplate:"<$.body>"}, DesiredState="RUNNING", Tags={sim2real:…}).
EXPECTED (AWS), each state observable promptly: (a) DescribePipe CurrentState RUNNING; (b) a control message sent to the source arrives on the target with Body equal to the source body verbatim (InputTemplate `<$.body>`); (c) after UpdatePipe(Name, RoleArn, DesiredState="STOPPED"), DescribePipe reports DesiredState STOPPED, CurrentState settles on STOPPED and stays STOPPED while re-polled; (d) a message sent during the stop never appears on the target over a bounded drain window, and GetQueueAttributes on the source reports ApproximateNumberOfMessages == 1; (e) after UpdatePipe(DesiredState="RUNNING"), DescribePipe reports DesiredState RUNNING, CurrentState RUNNING, and the withheld message is then delivered to the target with the same verbatim body.
ACTUAL (emulator): the replay is killed at the 60 s cap having produced none of (a)–(e) to assert against; the control-plane calls are all accepted. Queue names, role names, the `control-<hex>`/`held-<hex>` markers and message ids are per-run values; the requirement is that each state becomes observable and then matches the shape above.

No Smithy error or shape is implicated on the control plane for Cause 3 (CreateQueue/GetQueueAttributes/SendMessage, CreateRole/PutRolePolicy, CreatePipe/UpdatePipe/DescribePipe are all accepted); what is missing is the data-plane effect of the DesiredState change.

## Steps to Reproduce
0. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1 and re-run exactly the check ids in trace_ids (all under the report heading `pipes`).

Cause 1 — TagResource message envelope:
1. CreateQueue Qsrc and Qdst; read each QueueArn via GetQueueAttributes(AttributeNames=[QueueArn]).
2. CreateRole with a trust policy allowing pipes.amazonaws.com sts:AssumeRole, and PutRolePolicy allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes/SendMessage on "*".
3. CreatePipe(Name=<p>, Source=<Qsrc ARN>, SourceParameters={SqsQueueParameters:{BatchSize:1}}, Target=<Qdst ARN>, RoleArn=<role>, DesiredState="STOPPED"); poll DescribePipe until CurrentState == STOPPED; keep the returned Arn.
4. TagResource(resourceArn=<pipe Arn>, tags={"k"*200: "v"}). Assert Error.Code == "BadRequestException" (passes today) AND Error.Message == {"message": "1 validation error detected: Value \'{<the submitted map>}\' at \'addedTags\' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"} — i.e. the whole sentence wrapped in the JSON envelope with backslash-escaped quotes. Observed: the bare sentence with plain apostrophes and no envelope.
5. ListTagsForResource(resourceArn=<pipe Arn>) and confirm the oversized key is absent; TagResource(tags={"env":"good"}) and confirm it lands (both already correct).

Cause 2 — UntagResource message envelope:
6. On the same pipe, TagResource(tags={"env":"keep-me"}), then UntagResource(resourceArn=<pipe Arn>, tagKeys=["k"*200]). Assert Error.Code == "BadRequestException" AND Error.Message == {"message": "1 validation error detected: Value \'[<the submitted key list>]\' at \'removedTagKeys\' failed to satisfy constraint: Member must satisfy constraint: [Member must have length less than or equal to 128, Member must have length greater than or equal to 1]"}. Observed: the bare, unwrapped sentence.
7. Confirm env=keep-me survives the rejected call and that UntagResource(tagKeys=["env"]) removes it (both already correct).

Cause 3 — UpdatePipe DesiredState halt/resume:
8. CreateQueue Qsrc and Qdst and read their ARNs; CreateRole trusted by pipes.amazonaws.com with PutRolePolicy allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on Qsrc and sqs:SendMessage on Qdst.
9. CreatePipe(Name=<p>, RoleArn=<role>, Source=<Qsrc ARN>, SourceParameters={SqsQueueParameters:{BatchSize:1}}, Target=<Qdst ARN>, TargetParameters={InputTemplate:"<$.body>"}, DesiredState="RUNNING"); poll DescribePipe until CurrentState == RUNNING.
10. SendMessage(Qsrc, Body="control-<hex>") and long-poll ReceiveMessage(Qdst, MaxNumberOfMessages=10, WaitTimeSeconds=5) until a message whose Body is that control string arrives.
11. UpdatePipe(Name=<p>, RoleArn=<role>, DesiredState="STOPPED"); poll DescribePipe until CurrentState == STOPPED and assert DesiredState == "STOPPED"; re-poll across a short hold window asserting CurrentState stays STOPPED.
12. SendMessage(Qsrc, Body="held-<hex>"); drain Qdst over a bounded window and assert that body never appears; poll GetQueueAttributes(Qsrc, [ApproximateNumberOfMessages]) until it reads 1.
13. UpdatePipe(Name=<p>, RoleArn=<role>, DesiredState="RUNNING"); poll DescribePipe until CurrentState == RUNNING and DesiredState == "RUNNING"; long-poll Qdst until the held body is delivered verbatim. Observed: the run is cut off at the 60 s cap before any of steps 10–13 reach a verdict.

## Resolution

Causes 1 and 2 were one defect in one place. The tagging layer that fronts the ARN-addressed
tagging operations does not answer a constraint report as prose: it passes the report on inside a
document of its own, `{"message": "<sentence>"}`, with the apostrophes the sentence quotes a value
and a member name with backslash-escaped inside it, and THAT document — not the bare sentence — is
the whole value of the refusal's `message` member. The pipes crate built the sentence and returned
it as the message (`one_validation_error` in `services/service-com-amazonaws-pipes-pipes/src/state.rs`),
so the framing and the escaping were missing. Every "N validation error detected" sentence this
crate words now goes through one new `validation_document`, which is the only place that framing
lives: it reaches `TagResource`'s `addedTags`, `UntagResource`'s `removedTagKeys` and `CreatePipe`'s
`tags`, whether the handler or the front-door seam in `src/service.rs` is what caught the tag. The
rules the model expresses nowhere — the reserved `aws:` prefix, the documented tag character set —
have no report to pass on and keep their documented sentence, bare. Both replay keys are green.

Cause 3 asked for no behaviour this emulator lacks. Every state the check waits for is produced,
and promptly: driven exactly as "Steps to Reproduce" asks — on the emulator a client STARTS, the
built binary with request authentication on and every call signed over TLS — the pipe reaches
RUNNING, the control message is delivered byte for byte, `UpdatePipe(DesiredState=STOPPED)`
settles on `CurrentState` STOPPED and holds there, a record sent afterwards reaches no target and
stays counted in the source's `ApproximateNumberOfMessages`, and `UpdatePipe(DesiredState=RUNNING)`
delivers exactly that record, after which the source is drained. That is pinned by
`core/router/tests/all/pipes_desired_state_toggle_on_a_started_emulator.rs`, which runs the whole
sequence in about fourteen seconds, and in process by
`services/service-com-amazonaws-pipes-pipes/tests/all/pipe_desired_state.rs` over a table of
batching parameters and backlog sizes. What stays red is the recorded unit's key
(`_receive_all#19|Timeout`): as this filing's predecessor
(`20261130T231051Z-pipes-updatepipe-desiredstate-stopped-then-running-on-a.md`) measured, the check
spends about 85 s inside its own unconditional windows — a re-read of `CurrentState` across the stop
and a drain window that proves a record is NOT delivered — and the harness kills it at 60 s with no
frame, so none of its five assertions is ever evaluated. No server answer shortens a window that is
waiting to see nothing, so no emulator change turns that key green. A later reader should not take
the key as evidence about the data plane.
