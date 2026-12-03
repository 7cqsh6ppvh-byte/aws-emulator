Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__firehose__s3.eventbridge-put-events-triggers-firehose-to-s3
Issue-Key: events__firehose__s3.eventbridge-put-events-triggers-firehose-to-s3|_warm_up_delivery#9|AssertionError|raise AssertionError(
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# events__firehose__s3: an EventBridge rule whose target is a Firehose delivery stream delivers nothing to S3

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Cause 1 of 1: a rule with a Firehose delivery-stream target never forwards the matched event, so no object is ever written to the stream's S3 destination.
AWS: PutEvents against a bus with an enabled rule whose Targets name a Firehose delivery stream ARN delivers the matched event to that stream; the stream buffers and writes the record to its S3 destination within its buffering interval, and the object's body contains the event JSON (source, detail-type, detail as sent).
Emulator: the events are accepted by PutEvents (they are visible in the check's event list, ids 18ec...0001..0006) but no object appears under the delivery stream's S3 prefix for the whole 180 s warm-up window — the EventBridge-to-Firehose target invocation never happens, so the pipeline produces nothing.
Why: any pipeline that fans events into Firehose for archival (the standard EventBridge archive pattern) silently stores nothing; a consumer reading the bucket sees an empty prefix rather than the delivered events.
Fix: the EventBridge rule-target dispatch for the Firehose target type (the component that calls Firehose PutRecord/PutRecordBatch on a match), and/or the Firehose delivery stream's S3 flush for records arriving from that path.
Traces: events__firehose__s3.eventbridge-put-events-triggers-firehose-to-s3.

## Evidence
AssertionError: warmup event never delivered to S3 via Firehose within 180.0s. Last result: [{'version': '0', 'id': '18ec7553-f05a-46e7-0000-000000000001', 'detail-type': 'sim2real.test.warmup', 'source': 'sim2real-evfh-src-<id>', 'account': '<account>', 'time': '...', 'region': 'us-west-2', 'resources': [], 'detail': {'marker': 'warmup-<id>'}}, ... six warm-up events accepted, no S3 object].

## Steps to Reproduce
1. Create a bucket and a Firehose delivery stream with that bucket as its S3 destination.
2. Create an EventBridge rule matching a custom source and add the delivery stream ARN as its target (with the role that allows firehose:PutRecord).
3. PutEvents with that source repeatedly for up to 180 s.
4. List the bucket under the stream's prefix: no object is ever written.
