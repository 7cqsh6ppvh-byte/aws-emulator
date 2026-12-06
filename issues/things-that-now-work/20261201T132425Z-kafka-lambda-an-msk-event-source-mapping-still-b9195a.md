Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka__lambda.msk-lambda-event-source-mapping-disabled-delivers-nothing-then-reenabled-delivers-the-missed-records
Issue-Key: kafka__lambda.msk-lambda-event-source-mapping-disabled-delivers-nothing-then-reenabled-delivers-the-missed-records|_poll#3|Timeout|time.sleep(interval_s)
Issue-Commit: 6aa747a6324eaf01fc1d38d8379da81029c44300

# kafka__lambda: an MSK event source mapping still delivers no record, so the disabled/re-enabled catch-up contract reaches no verdict

> _Note: this issue was identified against the code base at commit `6aa747a6324eaf01fc1d38d8379da81029c44300`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an MSK-sourced Lambda event source mapping never delivers a record to its function, so the disabled/re-enabled catch-up contract spends the whole harness budget without grading anything. This is the only failure under the '### kafka__lambda' heading that the suite marked neither ALREADY FILED nor OWNED by an open issue.
AWS: recorded behavior only for the trajectory (the Lambda ESM poller's delivery is not expressed in the Smithy model beyond CreateEventSourceMapping/UpdateEventSourceMapping/GetEventSourceMapping and the mapping's State/StateTransitionReason). The recording brings up an MSK cluster with SASL/IAM in a private network, creates a 3-partition topic over the native Kafka admin protocol, creates an event source mapping on the cluster ARN for a sink function and polls it to 'Enabled', and then observes: a DISABLED mapping delivers nothing to the function and freezes its consumer group's committed offsets while records keep landing; after UpdateEventSourceMapping re-enables it, exactly the records produced while it was disabled are delivered, byte for byte as produced (keys, values containing NUL and 0xff, and repeated binary headers, the header values rendered as JSON arrays of signed Java bytes); an enabled twin mapping on a second topic is the positive control, and a native consumer in another group still reads every record.
Emulator: the check is killed by the harness at its cap with the single diagnostic 'Error: Check timed out after 60.0s' — no assertion is evaluated, the DynamoDB sink table stays empty and no consumer-group offset is ever committed. Hypothesis (the replay output names no frame): either the MSK cluster's advertised bootstrap endpoint never serves the native Kafka protocol, or the mapping reports 'Enabled' and never polls; no refusal or error response is produced either way.
Why: no MSK-triggered Lambda ever runs. The disabled-means-silent guarantee, the offset freeze, the post-enable catch-up and the byte-exact record/header rendering are all unobservable, and a client wiring an MSK ESM sees a mapping that claims to be Enabled while nothing is ever delivered — a silent data-loss shape rather than a reported failure.
Fix: the Lambda event-source-mapping poller for MSK/Kafka sources (fetch from the cluster, honour Enabled/Disabled, invoke the function, commit group offsets, render keys/values/headers) together with whatever leaves the cluster's advertised bootstrap endpoint unable to serve the Kafka protocol.
Note on an OPEN issue the suite did NOT report as owning this failure: 20261130T221842Z-kafka-lambda-an-msk-event-source-mapping-still.md lists this check id in its Issue-Trace-Ids under a different replay key (_poll#3); the resolved 20261125T165255Z-kafka-lambda-an-msk-event-source-mapping-never-8a3845.md claimed it earlier and the behavior is unchanged. A fixer closing this must re-replay this check id explicitly rather than assume those cover it.
Traces: kafka__lambda.msk-lambda-event-source-mapping-disabled-delivers-nothing-then-reenabled-delivers-the-missed-records.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (branch issues/finder-wi-b01ee7aec4b649d2a6028b04a0ad1e05-1796129336635): 196/239 passed (82.0%); kafka__lambda 1/2 (50%), 1 failed.
kafka__lambda.msk-lambda-event-source-mapping-disabled-delivers-nothing-then-reenabled-delivers-the-missed-records [mismatch]: 'Error: Check timed out after 60.0s' — no HTTP status, no error code, no traceback frame; the check never reached an assertion.
Expected: after the bring-up (MSK cluster + SASL/IAM, 3-partition topic over the native admin protocol, sink Lambda + DynamoDB sink table, CreateEventSourceMapping polled to 'Enabled'), 30 produced records are delivered or withheld according to the mapping's Enabled/Disabled state, with the group's committed offsets frozen while disabled and the 10 records produced during the disabled window delivered after re-enable, each with its key, its value (containing 0x00 and 0xff) and both 'trace' headers intact; the enabled twin mapping on the second topic receives its record as the positive control.
Actual: the sink table holds nothing, no offsets are committed, and the run is killed at the harness cap.
Per-run values (generated topic/group/function/table names, ARNs, account id, region, host/port, timestamps) are not requirements; the requirement is that an enabled MSK event source mapping delivers the produced records and a disabled one delivers none while committing none.

## Steps to Reproduce
1. Create an MSK cluster with SASL/IAM in the run's private network and wait for its bootstrap endpoint to serve.
2. Create a 3-partition topic (and a 1-partition twin topic) through the native Kafka admin protocol over that endpoint.
3. Deploy a sink Lambda that writes each received record (topic, partition, offset, key, value, headers) to a DynamoDB table.
4. CreateEventSourceMapping on the cluster ARN for the sink function with a batch size of 10 and its own consumer group; poll GetEventSourceMapping until State == 'Enabled'. Create the enabled twin mapping on the twin topic as the positive control.
5. Produce 30 records round-robined across the partitions with acks=all, each with a binary key, a value containing NUL and 0xff, and two 'trace' headers; poll the sink table until it holds 30 distinct (partition, offset) coordinates — today it never holds any and the 60 s budget is consumed.
6. UpdateEventSourceMapping to Enabled=false, poll to 'Disabled', produce 10 more records, and assert nothing new reaches the sink and the group's committed offsets do not advance.
7. Re-enable the mapping and assert exactly those 10 records are delivered, byte for byte as produced, and that a native consumer in another group reads all 40.
