Issue-Source: trace-sweep-divergence
Issue-Trace: memorydb-describe-maxresults-bounds
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: memorydb-describe-maxresults-bounds
Issue-Shape-Id: com.amazonaws.memorydb#AmazonMemoryDB
Issue-Key: memorydb|DescribeSnapshots|4xx->2xx|$.__type
Issue-Key: memorydb|DescribeSnapshots|4xx->2xx|$.message
Issue-Key: memorydb|DescribeSnapshots|4xx->2xx|status
Issue-Commit: 4939555d4e019db24168bddd054f9444c1ffb522

# memorydb DescribeSnapshots accepts an out-of-range MaxResults with HTTP 200 instead of InvalidParameterValueException

> _Note: this issue was identified against the code base at commit `4939555d4e019db24168bddd054f9444c1ffb522`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeSnapshots

## Description
Cause 1 of 1 — DescribeSnapshots does not bound-check MaxResults.
AWS: Smithy (com-amazonaws-memorydb-amazonmemorydb): DescribeSnapshots.MaxResults targets IntegerOptional and is the operation's paginated pageSize; the operation models InvalidParameterValueException (awsQueryError code InvalidParameterValue, httpError 400). The model carries no @range for the member, so the limit itself is recorded behavior only: AWS rejects a MaxResults outside the accepted page-size window with HTTP 400, __type `InvalidParameterValueException`, and message `Invalid value for max results. Must be between 1 and 50`. Fixed text: `Invalid value for max results. Must be between ` <min> ` and ` <max>, where the bounds are the service's page-size limits for this operation (1 and 50); the message interpolates no value from the request.
Emulator: the request is served successfully — HTTP 200 with a normal DescribeSnapshots result body, no __type and no message at all. The out-of-range page size is silently honoured instead of refused.
Why: a client that relies on AWS rejecting an invalid page size never sees the error, so its input validation and error handling are never exercised and it ships a request AWS refuses with a 400. Worse, the emulator returns a 200 for a request the real service fails, so the divergence is a behavioural fork rather than a wording nit: pagination code tuned against the emulator (page size derived from config or user input) works locally and then fails in production on the first call.
Fix: the DescribeSnapshots handler's input validation in the memorydb service crate — bound-check MaxResults before listing and raise InvalidParameterValueException (HTTP 400) with AWS's message text when it falls outside the accepted range.
Traces: memorydb-describe-maxresults-bounds#task#7.

Note: this is not covered by the open memorydb issues (CreateSubnetGroup stub, UpdateSubnetGroup no-modifications, RESP data plane, ClusterEndpoint reachability, cloudformation AWS::MemoryDB::User) — none of them touch DescribeSnapshots input validation.

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture memorydb-describe-maxresults-bounds, step task#7 (operation DescribeSnapshots):
  status: expected 400, got 200
  $.__type: missing (expected 'InvalidParameterValueException', got None)
  $.message: missing (expected 'Invalid value for max results. Must be between 1 and 50', got None)
The expected message is entirely fixed text plus the service's own page-size bounds (1 and 50); nothing in it comes from the request or from a per-run value. The emulator emitted a successful result body instead of any error envelope.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Call memorydb DescribeSnapshots with MaxResults set outside the accepted page-size range (the value used by fixture memorydb-describe-maxresults-bounds, step task#7).
3. Observe HTTP 200 with a DescribeSnapshots result body and no __type/message, where AWS answers HTTP 400 InvalidParameterValueException with message 'Invalid value for max results. Must be between 1 and 50'.
4. Re-replay memorydb-describe-maxresults-bounds#task#7 to confirm a fix.
