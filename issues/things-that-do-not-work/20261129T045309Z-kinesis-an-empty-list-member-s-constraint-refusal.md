Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis.disable-enhanced-monitoring-metric-list-bounds-rejected kinesis.put-records-over-500-entries-rejected-and-nothing-stored
Issue-Shape-Id: com.amazonaws.kinesis#Kinesis_20131202
Issue-Key: kinesis.disable-enhanced-monitoring-metric-list-bounds-rejected|run#16|AssertionError|assert got == expected, f"empty list: expected {expected!r}, got {got!r}"
Issue-Key: kinesis.put-records-over-500-entries-rejected-and-nothing-stored|run#13|AssertionError|assert empty == (
Issue-Commit: 298a405c7667b671a63661620a6cbbe65af99521

# kinesis: an EMPTY list member's constraint refusal omits the rendered '[]' value AWS serves (DisableEnhancedMonitoring.ShardLevelMetrics, PutRecords.Records)

> _Note: this issue was identified against the code base at commit `298a405c7667b671a63661620a6cbbe65af99521`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutRecords

## Description
One net-new root cause in Kinesis' constraint-violation message renderer, grounded in two failing behavioral checks. Neither check is marked ALREADY FILED or OWNED in the behavioral report.

=== Cause 1 of 1: the list branch of the constraint-violation renderer drops the rendered value for an empty list ===
AWS: Smithy (com.amazonaws.kinesis#Kinesis_20131202): DisableEnhancedMonitoring.ShardLevelMetrics is @required and targets MetricsNameList (list, @length min 1 max 7); PutRecords.Records is @required and targets PutRecordsRequestEntryList (list, @length min 1 max 500). Neither operation declares a ValidationException in its error list (both bind InvalidArgumentException, ResourceNotFoundException, ...), so the min-length violation is reported by the protocol's shared request-constraint validator: recorded behavior is HTTP 400, error code ValidationException, with the message "1 validation error detected: Value '[]' at '<wire member name>' failed to satisfy constraint: Member must have length greater than or equal to <declared min>". The fixed text is "1 validation error detected: Value '" + "' at '" + "' failed to satisfy constraint: Member must have length greater than or equal to "; the variable parts are the rendered value of the submitted list (for an empty list, the two characters []), the wire member name taken from the request shape ('shardLevelMetrics', 'records') and the declared minimum from the model (1 for both). The rendering of a NON-empty list is already correct in the emulator (the 501-entry PutRecords refusal, which renders every PutRecordsRequestEntry, matched), so only the empty-collection case is wrong.
Emulator: the same status (400), the same code (ValidationException) and the same constraint sentence, but with the whole "'<value>' " segment omitted — "1 validation error detected: Value at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1" and "1 validation error detected: Value at 'records' failed to satisfy constraint: Member must have length greater than or equal to 1". The word "Value" is immediately followed by " at", so the quoted token AWS always serves for an empty list is absent.
Why: the message is the only machine-readable statement of which constraint a request broke, and clients, CLI users and log scrapers match or parse it as a whole; a message missing the quoted value segment never matches AWS', and a consumer that extracts the offending value from between the single quotes finds no value at all and either fails to parse or reads the member name as the value. A client that is correct against AWS reports the wrong diagnostic (or crashes) against the emulator, on an input class (an empty required list) that is a common client bug.
Fix: the list/collection branch of the shared awsJson1_1 request constraint-violation renderer used by Kinesis' input validation — render the submitted collection even when it is empty ('[]') instead of falling back to the value-free form. Open issue 20261128T011804Z-kinesis-10-net-new-causes-in-request-validation.md reports the sibling defect for MAP members in its cause 3 (an empty TagMap renders "Value at 'tags'" where AWS serves "Value '{}' at 'tags'") and does not carry either check or the list members named here; closing that map branch alone leaves these two list members diverging, and the two may well be fixable by one change to the same renderer.
Traces: kinesis.disable-enhanced-monitoring-metric-list-bounds-rejected, kinesis.put-records-over-500-entries-rejected-and-nothing-stored.

## Evidence
Cause 1 — kinesis.disable-enhanced-monitoring-metric-list-bounds-rejected (botocore client with parameter_validation=False, so the empty list reaches the service): DisableEnhancedMonitoring(StreamName=<ACTIVE 1-shard stream>, ShardLevelMetrics=[]).
  expected ('ValidationException', "1 validation error detected: Value '[]' at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1")
  got      ('ValidationException', "1 validation error detected: Value at 'shardLevelMetrics' failed to satisfy constraint: Member must have length greater than or equal to 1")
The earlier assertion in the same check — the 8-entry list refusal "1 validation error detected: Value '[ALL, IncomingBytes, ...]' at 'shardLevelMetrics' failed to satisfy constraint: Member must have length less than or equal to 7" — passed, so the non-empty list rendering is right and only the empty one is value-free.

Cause 1 — kinesis.put-records-over-500-entries-rejected-and-nothing-stored (parameter_validation=False): PutRecords(StreamName=<ACTIVE 1-shard stream>, Records=[]).
  expected ('ValidationException', "1 validation error detected: Value '[]' at 'records' failed to satisfy constraint: Member must have length greater than or equal to 1")
  got      ('ValidationException', "1 validation error detected: Value at 'records' failed to satisfy constraint: Member must have length greater than or equal to 1")
The preceding assertions of that check passed: a 500-entry batch stored with FailedRecordCount 0, and the 501-entry batch was refused ValidationException with the full per-entry rendering AWS serves. The check failed only on the empty-batch message.

## Steps to Reproduce
1. Create a PROVISIONED Kinesis stream with ShardCount=1 and wait for StreamStatus ACTIVE.
2. Build a kinesis client with botocore Config(parameter_validation=False) so the empty list is sent on the wire.
3. Call disable_enhanced_monitoring(StreamName=<stream>, ShardLevelMetrics=[]) and read Error.Code / Error.Message: expect code ValidationException and a message whose "Value " is followed by the quoted empty list "'[]' at 'shardLevelMetrics'"; observe the quoted value missing.
4. Call put_records(StreamName=<stream>, Records=[]) on the same unchecked client and read Error.Message: expect "1 validation error detected: Value '[]' at 'records' failed to satisfy constraint: Member must have length greater than or equal to 1"; observe "Value at 'records' ...".
5. For contrast, send a list that is over the maximum (ShardLevelMetrics of 8 entries, Records of 501 entries) and confirm those refusals DO render the submitted list — the defect is confined to the empty-collection path.
6. Re-replay both check ids in trace_ids.
