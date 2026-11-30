Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sqs.esm-filter-criteria-non-matching-not-invoked
Issue-Key: lambda__sqs.esm-filter-criteria-non-matching-not-invoked|_collect#14|Timeout|resp = sqs.receive_message(
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# lambda__sqs: the SQS event-source-mapping FilterCriteria negative scenario still reaches no verdict — no message is ever delivered

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an SQS event source mapping with FilterCriteria delivers nothing at all, so the check can neither confirm that a non-matching record is dropped without invoking the function nor that the matching record reaches the output queue. The resolved issue 20261125T165255Z-lambda-sqs-the-sqs-event-source-mapping-filtercriteria.md claimed this same check; its fix did not restore it — the check still produces no verdict. The open bundle 20261127T143715Z-lambda-sqs-5-causes-in-lambda-s-sqs-surface-fifo.md covers other SQS-ESM causes on this heading but does not carry this check's replay key.

AWS: recorded behavior only for the trajectory. The recording shows a mapping created with FilterCriteria on an input queue: a message whose body does not match the pattern is removed from the queue without the function being invoked (no output message, and the input queue drains), while a matching message is delivered to the function, which writes it to the output queue. Both halves are observable within seconds of the produce.

Emulator: the check is killed by the harness at its cap with the single diagnostic `Check timed out after 60.0s`; the output queue stays empty for the matching control message, so the positive leg that makes the negative leg meaningful never happens and no assertion is graded. Hypothesis: the SQS poller for a mapping carrying FilterCriteria never invokes the function, so the poll for the control message's arrival runs to the deadline.

Why: filter criteria on an SQS mapping are the standard way to keep unwanted messages from invoking a function. A client sees a mapping reported Enabled while neither matching nor non-matching messages are processed — messages are neither delivered nor reported as failing — so a queue silently stops being consumed instead of surfacing an error.

Fix: the Lambda event-source-mapping poller for SQS sources — the stage that evaluates FilterCriteria against a received message and invokes the function for a match (and deletes a non-match).

Traces: lambda__sqs.esm-filter-criteria-non-matching-not-invoked.

## Evidence
Expected: the non-matching message is deleted from the input queue with no invocation (no output message), and the matching message is delivered and relayed to the output queue.
Actual: verdict `mismatch` with the only detail `Error: Check timed out after 60.0s`; the output queue never receives the matching control message.

## Steps to Reproduce
1. Create an input queue (VisibilityTimeout 60) and an output queue.
2. Create a Lambda that relays each received record to the output queue.
3. CreateEventSourceMapping on the input queue with FilterCriteria matching one message body shape; poll it to Enabled.
4. SendMessage with a non-matching body, then with a matching body.
5. Poll the output queue: the matching message never arrives, and the run is killed at the 60 s budget.
