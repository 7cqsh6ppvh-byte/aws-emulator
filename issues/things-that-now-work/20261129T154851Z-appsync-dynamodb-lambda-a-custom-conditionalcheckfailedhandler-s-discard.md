Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb__lambda.condition-failure-differing-put-goes-to-custom-handler-rejected
Issue-Key: appsync__dynamodb__lambda.condition-failure-differing-put-goes-to-custom-handler-rejected|run#32|AssertionError|assert (status, quiet) == (200, {"data": {"claim": {"id": card, "label": "owner"}}}), (
Issue-Commit: 1c1f067ee86bec7cf35d912f4a838ae39e6553af

# appsync__dynamodb__lambda: a Custom conditionalCheckFailedHandler's "discard" verdict is not honoured — the condition failure is surfaced instead of answering the stored item

> _Note: this issue was identified against the code base at commit `1c1f067ee86bec7cf35d912f4a838ae39e6553af`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateResolver

## Description
One net-new root cause. This check is not marked ALREADY FILED or OWNED in this replay: the open issue issues/things-that-do-not-work/20261127T132819Z-appsync-dynamodb-lambda-a-lambda-conflict-handler-is.md lists it among its Issue-Trace-Ids, but its replay key is the earlier `run#25` assertion (an identical repeat being refused) and that leg now passes, as does the handler's `reject` leg — the check now fails further on, at the `discard` verdict, which that issue's causes do not describe. Naming it here so a fixer can see the lineage.

Cause 1 of 1: the `discard` verdict of a Custom `conditionalCheckFailedHandler` is treated as a refusal.
AWS: recorded behavior only for the request object's `condition.conditionalCheckFailedHandler` block (it is data-plane; the appsync Smithy model's ConflictHandlerType enum covers only OPTIMISTIC_CONCURRENCY/LAMBDA/AUTOMERGE/NONE, so this handler is not that member) — documented under aws-appsync-resolver-mapping-template-reference-dynamodb-condition-expressions. When a PutItem's condition fails and the stored item genuinely differs from the attempted write, AppSync invokes the named Lambda; a returned `{"action": "discard"}` makes the mutation report SUCCESS and answer the STORED item, HTTP 200 with no errors array and DynamoDB left unchanged. A returned `{"action": "reject"}` is what produces HTTP 200 with exactly one error, errorType `DynamoDB:ConditionalCheckFailedException`, message `The conditional request failed` (fixed sentence; AWS appends a parenthesised service detail carrying a per-run request id).
Emulator: for the discard case it answers the reject shape instead — HTTP 200 `{'data': {'claim': None}, 'errors': [{'path': ['claim'], 'message': 'The conditional request failed', 'errorType': 'DynamoDB:ConditionalCheckFailedException'}]}` — i.e. the handler's verdict is not distinguished: `discard` is served as if it were `reject`. The preceding legs of the same check pass, so the handler IS now invoked and `reject` IS honoured; only the discard verdict is lost. (The stored item is correctly left unchanged in both cases.)
Why: `discard` is how a client makes a losing concurrent write a no-op while still reading back the winning row. A client that relies on it sees a hard GraphQL error and a null field where AWS reports success with the stored item, so an optimistic-write client retries or surfaces a failure for a case AWS treats as settled.
Fix: the conflict/condition-failure verdict handling in the AppSync DynamoDB resolver — the branch that maps the handler's returned `action` onto the response must implement `discard` (success envelope carrying the stored item, no errors) separately from `reject`.
Traces: appsync__dynamodb__lambda.condition-failure-differing-put-goes-to-custom-handler-rejected.

## Evidence
AssertionError: `the handler's discard must answer with the stored card; got HTTP 200: {'data': {'claim': None}, 'errors': [{'path': ['claim'], 'message': 'The conditional request failed', 'errorType': 'DynamoDB:ConditionalCheckFailedException'}]}`.
Expected: HTTP 200, `{'data': {'claim': {'id': <the card's id>, 'label': <the stored label>}}}`, no errors array (ids/labels are that run's values; the envelope shape is the requirement).
The same check's earlier legs passed: an identical repeat of the stored item succeeded without the handler, and the handler's `reject` verdict produced exactly the 200/one-error ConditionalCheckFailedException envelope — so only the discard verdict diverges.

## Steps to Reproduce
1. Create a DynamoDB table (hash key `id`), a Lambda returning `{"action": "discard"}` for labels starting `quiet-` and `{"action": "reject"}` otherwise, and an AppSync service role granting PutItem/GetItem on the table plus lambda:InvokeFunction on the function.
2. Create an API_KEY GraphQL API with an AMAZON_DYNAMODB data source and a VTL resolver whose request template is a PutItem with `"condition": {"expression": "attribute_not_exists(id)", "conditionalCheckFailedHandler": {"strategy": "Custom", "lambdaArn": "<fn>"}}`.
3. Run `claim(id: X, label: "owner")` (creates the row), then `claim(id: X, label: "intruder")` — refused by the handler's reject, correct today.
4. Run `claim(id: X, label: "quiet-intruder")` — the handler returns discard; AWS answers 200 `{"data":{"claim":{"id":X,"label":"owner"}}}` with no errors, the emulator answers the ConditionalCheckFailedException error envelope with data null. The stored row stays `owner` in both.
