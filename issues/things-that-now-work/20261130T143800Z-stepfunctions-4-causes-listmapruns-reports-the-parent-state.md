Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: stepfunctions.map-run-listed-at-start-agrees-with-describe-and-history stepfunctions.jsonata-replace-non-string-argument-fails-execution-rejected stepfunctions.jsonata-string-with-a-string-prettify-fails-signature-rejected stepfunctions.sfn-create-activity-resource-policy-on-future-arn stepfunctions.sfn-create-state-machine-resource-policy-on-future-arn
Issue-Shape-Id: com.amazonaws.sfn#AWSStepFunctions
Issue-Key: stepfunctions.map-run-listed-at-start-agrees-with-describe-and-history|run#21|AssertionError|assert entry["stateMachineArn"].endswith(f":stateMachine:{name}/{_STAGES[0]}"), (
Issue-Key: stepfunctions.jsonata-replace-non-string-argument-fails-execution-rejected|_assert_evaluation_failure#11|AssertionError|assert desc.get("cause") == expected_cause, f"[{label}] unexpected cause {desc.get('cause')!r}"
Issue-Key: stepfunctions.jsonata-string-with-a-string-prettify-fails-signature-rejected|run#5|AssertionError|assert out.get("pretty") == json.dumps(_DOC, indent=2), f"pretty form {out.get('pretty')!r}"
Issue-Key: stepfunctions.sfn-create-activity-resource-policy-on-future-arn|run#25|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Key: stepfunctions.sfn-create-state-machine-resource-policy-on-future-arn|run#26|AssertionError|assert message == expected, f"expected message {expected!r}, got {message!r}"
Issue-Commit: daeccd6501a5adfec414656c50fc68e2a8ca67b7

# stepfunctions: 4 causes — ListMapRuns reports the parent state machine instead of the Distributed Map child workflow, $replace with a non-string replacement raises a signature error instead of yielding undefined, $string(value, true) sorts object members, and CreateActivity/CreateStateMachine AccessDeniedException appends a console authorization trailer

> _Note: this issue was identified against the code base at commit `daeccd6501a5adfec414656c50fc68e2a8ca67b7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListMapRuns

## Description
Four net-new root causes under the suite's `### stepfunctions` heading that no open issue's replay key owns. Each cause carries its own failing check ids; the adjacent open issues are named per cause.

Cause 1 of 4: ListMapRuns' MapRunListItem.stateMachineArn names the parent state machine instead of the Distributed Map's child workflow.
AWS: Smithy (com.amazonaws.sfn#MapRunListItem) models stateMachineArn as a required Arn (length 1..256) documented "The Amazon Resource Name (ARN) of the executed state machine." For a Distributed Map state, the executed state machine is the map's child workflow, whose ARN is the parent state machine's ARN with the Map state's Label appended after a slash: arn:<partition>:states:<region>:<account>:stateMachine:<parentMachineName>/<MapStateLabel>. The recording shows the listed entry's stateMachineArn ending ":stateMachine:<parentMachineName>/<Label>". The requirement is the shape of that ARN (parent ARN + "/" + the Label declared on the Map state), not any particular generated machine name.
Emulator: ListMapRuns returns an entry whose stateMachineArn is the bare parent ARN — its last segment is just the machine name with no "/<Label>" suffix. Everything else about the entry agreed with DescribeMapRun and the history (mapRunArn, executionArn, startDate, stopDate, status SUCCEEDED, item counts 2 of 2, the single MapRunStarted event), so only this ARN diverges. The call returns 200, so there is no status or error code to compare.
Why: that ARN is how a client identifies and addresses the child workflow a Distributed Map runs — it is the resource child executions are named under and the resource IAM policies scope with the "<parent>/<Label>" form. Collapsing it to the parent ARN makes the map's child workflow indistinguishable from the parent machine, so correlation of child executions and any authorization scoped to the child workflow resolves to the wrong resource.
Fix: the map-run state and the ListMapRuns handler in the Step Functions service — the map-run record must store the child workflow ARN (parent state-machine ARN + "/" + the Map state's Label) and the ListMapRuns serializer must emit it in MapRunListItem.stateMachineArn.
Traces: stepfunctions.map-run-listed-at-start-agrees-with-describe-and-history.

Cause 2 of 4: a JSONata $replace whose replacement argument is not a string raises a signature/type error instead of producing no value, so the execution's cause reports the wrong diagnostic.
AWS: recorded behavior only — DescribeExecution.cause is modeled as SensitiveCause (max 32768 bytes) and the Smithy model says nothing about JSONata evaluation; the reference the check names is https://docs.aws.amazon.com/step-functions/latest/dg/transforming-data.html. The recording shows, for a STANDARD JSONata machine with a single Pass state whose Output is "{% $replace($states.input.text, $states.input.find, $states.input.with) %}": an all-string input SUCCEEDS; a numeric 1st argument FAILS with error 'States.QueryEvaluationError' and cause "<frame> threw an error during evaluation. T0410: Argument 1 of function \"replace\" does not match function signature"; a boolean 2nd argument FAILS the same way with Argument 2 (both of these the emulator already matches). A replacement (3rd argument) that is neither a string nor a function yields no value at all, and the execution FAILS with error 'States.QueryEvaluationError' and a cause whose fixed frame is "An error occurred while executing the state '<state name>' (entered at the event id #<id>). The JSONata expression '<expression>' specified for the field '<field>' returned nothing (undefined)." The variable parts are the state name, the id of that state's own StateEntered event, the expression and the field name, all taken from the definition and this execution's history.
Emulator: for the numeric replacement it fails with the correct status FAILED and the correct error code 'States.QueryEvaluationError', but the cause reads "... specified for the field 'Output' threw an error during evaluation. T0411: Context value is not a compatible type with argument 1 of function \"replace\"" — it reports a context/signature type failure, with a JSONata code (T0411) and an argument index (1) that name neither the offending argument nor the undefined-result condition, where AWS ends the sentence with "returned nothing (undefined)."
Why: the cause text is the only diagnostic a client, a Catch handler's error output, or an operator sees for a failed JSONata field. A client that distinguishes "an argument had the wrong type" from "the expression produced no value" — the two have different fixes — is told the wrong thing, and any assertion or log parse against AWS's wording never matches.
Fix: the $replace implementation in the JSONata function library of the Step Functions execution engine (a 3rd argument that is neither a string nor a function must evaluate to undefined rather than raise a signature error) together with the cause composer that renders an assignment field whose expression returned undefined.
Traces: stepfunctions.jsonata-replace-non-string-argument-fails-execution-rejected.

Cause 3 of 4: the two-argument prettifying form $string(value, true) serializes a JSON object's members in sorted key order instead of the document's own order.
AWS: recorded behavior only; reference https://docs.aws.amazon.com/step-functions/latest/dg/transforming-data.html. $string serializes an object's members in the order the source document carries them, for both the compact one-argument form and the prettified two-argument form; the prettified form is that same member order indented two spaces. Member order in the emitted text is the requirement; the member names and values come from the request's input document.
Emulator: the prettified form re-orders the members alphabetically. For a document whose members are declared sku, qty, tags, it returned '{\n  "qty": 3,\n  "sku": "A-17",\n  "tags": [\n    "x",\n    "y"\n  ]\n}' where the document's order requires sku, then qty, then tags. The execution SUCCEEDS, so only the serialized text diverges.
Why: $string is how a workflow turns structured data into a payload for a downstream call (an SQS body, an SNS message, an HTTP body, a hash or signature input). A client that compares, signs, hashes or diffs that text gets a different string than AWS produces for the same input, and any signature or checksum computed over it will not verify.
Fix: the JSON serializer behind $string in the JSONata function library of the Step Functions execution engine — the prettify path must use the same order-preserving object representation as the compact path, not a sorted map.
Adjacent OPEN issue that does NOT cover this: 20261128T133029Z-stepfunctions-2-causes-string-value-serializes-object-keys.md, Cause 1, reports the identical sorted-key defect on the one-argument COMPACT form of this very check; its recorded replay key points at the compact assertion, which now passes, while the prettify path still sorts. A fixer should close both paths together.
Traces: stepfunctions.jsonata-string-with-a-string-prettify-fails-signature-rejected.

Cause 4 of 4: the AccessDeniedException served for states:CreateActivity and states:CreateStateMachine appends an authorization-details console trailer AWS does not send.
AWS: the refusal is the standard IAM authorization refusal — HTTP 403, error code 'AccessDeniedException', and for an implicit deny the message whose fixed text is "User: <caller-arn> is not authorized to perform: <action> on resource: <resource-arn> because no identity-based policy allows the <action> action", with NOTHING after it. The Step Functions Smithy model declares no AccessDeniedException shape (only KmsAccessDeniedException), so this is the framework's standard denial wording. Variable parts: the signing principal's ARN (here the assumed-role session ARN), the states:-prefixed action, and the ARN the action is authorized against (the activity or state machine named in the request).
Emulator: the status 403, the code, the action and the resource are all correct, then a second sentence is appended: ". Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>". The <authz-id> is minted per request, so the message is not even stable across replays.
Why: the denial message is part of the contract. A client, CLI assertion, log scraper or policy-debugging tool comparing it against AWS's wording never matches; one parsing it to tell an implicit deny from an explicit deny must tolerate an unspecified trailing clause; and because the trailer embeds a per-request id the text changes on every call, breaking any equality or snapshot comparison. The trailer also advertises a GetRequestAuthorizationDetails API and a console page this emulator does not serve.
Fix: the shared denial-message builder in the Step Functions service's IAM authorization/refusal path must terminate the message at the denial sentence and emit no authorization-details trailer, and must not mint an authorization id. The status and error code need no change.
Adjacent OPEN issue that does NOT own these two checks: 20261130T023451Z-stepfunctions-every-identity-based-accessdeniedexception-appends-an-authorization.md describes exactly this trailer and lists these two check ids, but its recorded replay keys name a helper frame (_expect_denied_by_name#20 / #21) while both checks now fail at the assertion in run(), so the suite did not mark them owned by it. They should be closed together with that issue.
Traces: stepfunctions.sfn-create-activity-resource-policy-on-future-arn, stepfunctions.sfn-create-state-machine-resource-policy-on-future-arn.

## Evidence
Cause 1 — stepfunctions.map-run-listed-at-start-agrees-with-describe-and-history:
AssertionError: the listed stateMachineArn should name this machine and its Map label; it ends '<parentMachineName>'
  expected: ListMapRuns(executionArn=<exec>).mapRuns[0].stateMachineArn ends ':stateMachine:<parentMachineName>/<Label>' (the Map state's Label, 'Sweep' in this run)
  actual:   it ends ':stateMachine:<parentMachineName>' — no '/<Label>' segment
All other assertions in the check passed: one listed Map Run, mapRunArn == DescribeMapRun.mapRunArn, executionArn agreement, startDate/stopDate agreement, status SUCCEEDED, itemCounts 2 of 2, one MapRunStarted event naming the same mapRunArn. The generated machine name is a per-run value; the required part is the '/<Label>' suffix.

Cause 2 — stepfunctions.jsonata-replace-non-string-argument-fails-execution-rejected (case "number as the replacement", input {"text": "1-2-1", "find": "1", "with": 7}):
  status FAILED (correct), error 'States.QueryEvaluationError' (correct)
  expected cause: "An error occurred while executing the state 'Rewrite' (entered at the event id #2). The JSONata expression '$replace($states.input.text, $states.input.find, $states.input.with)' specified for the field 'Output' returned nothing (undefined)."
  actual cause:   "An error occurred while executing the state 'Rewrite' (entered at the event id #2). The JSONata expression '$replace($states.input.text, $states.input.find, $states.input.with)' specified for the field 'Output' threw an error during evaluation. T0411: Context value is not a compatible type with argument 1 of function \"replace\""
Fixed text: "An error occurred while executing the state '<name>' (entered at the event id #<id>). The JSONata expression '<expr>' specified for the field '<field>' " then either "returned nothing (undefined)." (undefined result) or "threw an error during evaluation. T0410: Argument <n> of function \"replace\" does not match function signature" (wrong argument type, which the emulator already matches for arguments 1 and 2). Variable: state name, entered-event id, expression, field name.

Cause 3 — stepfunctions.jsonata-string-with-a-string-prettify-fails-signature-rejected:
AssertionError: pretty form '{\n  "qty": 3,\n  "sku": "A-17",\n  "tags": [\n    "x",\n    "y"\n  ]\n}'
  expected: the same members two-space indented in the input document's order — sku, then qty, then tags
  actual:   members sorted alphabetically
Execution SUCCEEDED, so only the text diverges. The member names/values are this run's input document; the requirement is the preserved member order.

Cause 4 — stepfunctions.sfn-create-activity-resource-policy-on-future-arn and stepfunctions.sfn-create-state-machine-resource-policy-on-future-arn: code 'AccessDeniedException' and HTTP 403 are correct; the message differs only by the appended trailer.
  expected: 'User: <session-arn> is not authorized to perform: states:CreateActivity on resource: <activity-arn> because no identity-based policy allows the states:CreateActivity action'
  actual:   the same sentence followed by '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<authz-id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <authz-id>'
  and identically for states:CreateStateMachine on the state-machine ARN.
The <authz-id> is freshly minted per request (two different ids appeared in the two checks), so the message is not reproducible even against itself; those ids and the ARNs are per-run values, not part of the required message.

## Steps to Reproduce
Cause 1:
1. CreateStateMachine (STANDARD) with a single Map state carrying "Label": "Sweep", "ItemsPath": "$.items" and an ItemProcessor whose ProcessorConfig is {"Mode": "DISTRIBUTED", "ExecutionType": "EXPRESS"}.
2. StartExecution with input {"items": ["left", "right"]} and wait for SUCCEEDED.
3. ListMapRuns(executionArn=<exec>): read mapRuns[0].stateMachineArn.
   Expected: '<parent state machine ARN>/Sweep'.
   Actual: the bare parent state machine ARN.

Cause 2:
1. CreateStateMachine with "QueryLanguage": "JSONata" and one Pass state named 'Rewrite' whose Output is "{% $replace($states.input.text, $states.input.find, $states.input.with) %}".
2. StartExecution with input {"text": "1-2-1", "find": "1", "with": 7} (a numeric replacement).
3. DescribeExecution: status FAILED, error 'States.QueryEvaluationError'.
   Expected cause ends "specified for the field 'Output' returned nothing (undefined)."
   Actual cause ends "threw an error during evaluation. T0411: Context value is not a compatible type with argument 1 of function \"replace\"".
4. The wrong-type cases (input {"text": 121, ...} and {"find": true, ...}) already produce the correct T0410 "Argument <n> ... does not match function signature" wording.

Cause 3:
1. CreateStateMachine with "QueryLanguage": "JSONata" and a Pass state whose Output sets "pretty": "{% $string($states.input.doc, true) %}".
2. StartExecution with input whose doc member order is not alphabetical, e.g. {"doc": {"sku": "A-17", "qty": 3, "tags": ["x", "y"]}}.
3. DescribeExecution: status SUCCEEDED; the "pretty" value has its members sorted (qty, sku, tags) instead of the document's order (sku, qty, tags).

Cause 4:
1. Create an IAM role whose policy does not allow states:CreateActivity (and separately states:CreateStateMachine), assume it.
2. Call CreateActivity (resp. CreateStateMachine) as that session and read ClientError.response['Error']['Message'].
   Expected: the message ends '... because no identity-based policy allows the states:CreateActivity action'.
   Actual: an extra sentence follows, '. Go to https://<region>.console.aws.amazon.com/iam/home?region=<region>#/authorization-details/<id> for complete details, or call the GetRequestAuthorizationDetails API with the following authorization id: <id>'.
3. Repeat: the embedded id differs between calls, so the message is not stable.

Or replay the check ids in trace_ids.
