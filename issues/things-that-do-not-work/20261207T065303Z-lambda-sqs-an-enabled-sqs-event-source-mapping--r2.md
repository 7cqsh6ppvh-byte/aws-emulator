Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sqs.esm-filter-criteria-non-matching-not-invoked
Issue-Key: lambda__sqs.esm-filter-criteria-non-matching-not-invoked|_collect#14|Timeout|resp = sqs.receive_message(
Issue-Commit: 995c1eca1f2d052925d7d7ce52a4a15085b12588

# lambda__sqs: an enabled SQS event source mapping with FilterCriteria still delivers nothing — the matching positive-control record never reaches the function, so the filter-suppression scenario reaches no verdict (times out at 60 s)

> _Note: this issue was identified against the code base at commit `995c1eca1f2d052925d7d7ce52a4a15085b12588`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
One root cause, grounded in one failing behavioral check.

Cause 1 of 1: an Enabled SQS event source mapping carrying FilterCriteria never delivers its matching record, so no leg of the filter contract can be observed.

AWS: CreateEventSourceMapping with EventSourceArn = an SQS queue ARN, FunctionName, BatchSize 10 and FilterCriteria {Filters: [{Pattern: "{\"body\": {\"kind\": [\"wanted\"]}}"}]} (Smithy: lambda FilterCriteria -> Filters: FilterList of Filter; Filter.Pattern @length 0..4096, pattern ^[\s\S]*$) reports State Enabled and then polls the queue continuously. A record whose body matches the pattern is handed to the function in an SQS record batch within seconds of SendMessage; a record that does NOT match is DELETED from the source queue without invoking the function, so ApproximateNumberOfMessages drains to 0 either way.

Emulator: nothing is delivered. The matching record (body {"kind": "wanted", "marker": "control"}) never reaches the function, so the handler never forwards it to the output queue, the check's positive control never settles and the harness aborts the check at its cap: "Check timed out after 60.0s". Because the control never arrives, neither of the scenario's two negatives is reached either — that the non-matching record was never handed to the function, and that the filtered-out record is nonetheless consumed from the source queue (an emulator that "filters" by simply not reading the message would leave it stuck at depth 1).

Why: a client relying on AWS's behavior wires an SQS queue to a function through an ESM and expects matching messages to be processed and non-matching ones to be dropped, both promptly. Here an Enabled mapping is reported but no message is ever processed, so the queue grows unboundedly and no event-driven application works; the FilterCriteria semantics are not merely wrong, they are unobservable.

Fix: the SQS event-source-mapping poller/driver in the lambda event-source component — poll the wired queue for an Enabled mapping, evaluate each Filter.Pattern against the record, invoke the function with the matching records, and delete the non-matching records from the source queue. Not the CreateEventSourceMapping validation path, which already accepts the mapping and reports Enabled.

Recurrence note: this exact scenario was filed before and marked fixed as 20261125T165255Z-lambda-sqs-the-sqs-event-source-mapping-filtercriteria.md and 20261118T000000Z-lambda-sqs-the-filter-criteria-check-reaches-no-verdict.md; it again reaches no verdict. Neighbouring open issues cover other services' mappings (20261206T152830Z-dynamodb-lambda-sqs-2-causes-a-dynamodb-stream.md for the DynamoDB-stream ESM, 20261205T022742Z-lambda-pipes-sqs-a-cloudformation-deployed-aws-pipes--r4.md for Pipes) and do not cover this SQS-ESM delivery path.

Traces: lambda__sqs.esm-filter-criteria-non-matching-not-invoked.

## Evidence
Check lambda__sqs.esm-filter-criteria-non-matching-not-invoked [mismatch]: "Error: Check timed out after 60.0s".
The check creates an input and an output queue, a Python function permitted sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the input queue and sqs:SendMessage on the output queue, polls CreateEventSourceMapping past IAM propagation (BatchSize 10, FilterCriteria pattern {"body": {"kind": ["wanted"]}}), waits for State Enabled, then sends {"kind": "unwanted", "marker": "suppressed"} and {"kind": "wanted", "marker": "control"}.
Expected: the control body appears on the output queue (its own wait allows 150 s), no "suppressed" body ever appears, and the input queue's ApproximateNumberOfMessages reaches "0".
Actual: the run never gets past the control wait — no record is forwarded at all — and the harness cap ends the check before any of the three assertions is evaluated. Queue names, function name and message ids are per-run; the requirement is prompt delivery of the matching record and consumption of the filtered-out one.

## Steps to Reproduce
1. CreateQueue two SQS queues (input with VisibilityTimeout 60). 2. CreateFunction a python handler that forwards each event Record body to the output queue, with an execution role granting sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the input queue and sqs:SendMessage on the output queue. 3. CreateEventSourceMapping(EventSourceArn=<input queue ARN>, FunctionName=<fn>, BatchSize=10, FilterCriteria={"Filters":[{"Pattern":"{\"body\": {\"kind\": [\"wanted\"]}}"}]}) and wait for State Enabled. 4. SendMessage {"kind":"unwanted","marker":"suppressed"} then {"kind":"wanted","marker":"control"}. 5. ReceiveMessage on the output queue: the control body never arrives; GetQueueAttributes on the input queue never drains to 0. Replay the check in trace_ids.
