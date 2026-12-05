Issue-Source: trace-sweep-divergence
Issue-Trace: cloudwatchomni-telemetry-query-result-paging-by-max-results
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudwatchomni-telemetry-query-result-paging-by-max-results cloudwatchomni-telemetry-query-results-and-stop-refusals cloudwatchomni-telemetry-query-validation-and-session-termination
Issue-Shape-Id: com.amazonaws.cloudwatchomni#CloudWatchOmniFrontend
Issue-Key: cloudwatchomni|GetTelemetryQueryResults|2xx->2xx|$.rows[*]
Issue-Key: cloudwatchomni|GetTelemetryQueryResults|2xx->2xx|$.statistics.recordsMatched
Issue-Key: cloudwatchomni|GetTelemetryQueryResults|2xx->2xx|$.nextToken
Issue-Commit: d2984a87a201b7836aef6ce7dde001992451cf52

# cloudwatchomni telemetry query runs report no result rows and zero matched records

> _Note: this issue was identified against the code base at commit `d2984a87a201b7836aef6ce7dde001992451cf52`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTelemetryQueryResults

## Description
Four causes, all in the CloudWatch Omni telemetry-query data plane and all reached through StartTelemetryQuery + GetTelemetryQueryResults. A query is accepted, reported status 'Complete' with HTTP 200, and then answers an EMPTY result set with statistics that say nothing was matched. No open issue carries the replay keys for these wire steps: the closest open issue, 20261204T134230Z-cloudwatchomni-a-completed-telemetry-query-answers-no-rows.md, is a BEHAVIORAL finding about the same evaluation gap stated in behavioral-check vocabulary (and it does not mention statistics.recordsMatched or the paging token at all), and 20261204T000000Z-cloudwatchomni-starttelemetryquery-unbounded-time-range-refusal-wording.md is about refusal wording. These four causes must be closed on their own fixture steps.

Cause 1 of 4: a completed query answers no rows where the recording answers the projected rows.
AWS: Smithy GetTelemetryQueryResults.output — status (QueryStatus, required, one of Running|Failed|Complete|Cancelled), rows (RowList, a list of Row string->string maps), nextToken, statistics (QueryStatistics); the operation is @paginated{inputToken:nextToken, outputToken:nextToken, pageSize:maxResults, items:rows}. The model does not describe the query dialect's evaluation, so for the row values this is recorded behavior only: a query that groups telemetry into buckets answers HTTP 200 with one Row map per projected result row, each column serialized as a string, in the order the query's ordering clause asks for (the recording: three rows, one per bucket, each carrying the grouping key and its count).
Emulator: HTTP 200, status Complete, and rows is empty — every expected row is reported missing ($.rows[0], $.rows[1], $.rows[2] all 'got None').
Why: a client that runs a telemetry query to read values back gets a successful, complete, EMPTY answer with no error. Every SELECT silently returns no data, so aggregates and groupings appear to work and return nothing; code that reads rows[0] raises an index error against the emulator where it reads a value against AWS.
Fix: the query evaluation in the service's state — the scan that admit_telemetry_query builds and stores on StoredTelemetryQuery.rows, which ops/get_telemetry_query_results.rs then returns verbatim. The parsed statement has to be EVALUATED against the (possibly empty) scan to produce the projected rows before paging, rather than taking the matched records to BE the result rows.
Traces: cloudwatchomni-telemetry-query-result-paging-by-max-results#task#3.

Cause 2 of 4: because no rows exist, a page of a result set never offers the continuation token the operation models.
AWS: Smithy @paginated on GetTelemetryQueryResults declares outputToken=nextToken and pageSize=maxResults, and maxResults carries @range(min:1, max:1000); the output member nextToken is documented 'A token to retrieve the next page of results, or null if there are no more results.' Recorded behavior: a read of a result set larger than maxResults answers HTTP 200 with a full page of rows AND a non-empty nextToken, with statistics.recordsMatched reporting the whole matched set (3), not the page.
Emulator: HTTP 200 with $.nextToken missing, $.rows[0] missing and $.statistics.recordsMatched 0 — the paging code in ops/get_telemetry_query_results.rs only mints a token when rows remain beyond the page, and it is fed an empty row vector, so no token is ever issued.
Why: a paginating client terminates after one empty page and concludes the query returned nothing; result paging can never be exercised at all.
Fix: follows from Cause 1 — once evaluation produces the projected rows, the existing page/token logic in ops/get_telemetry_query_results.rs must mint nextToken while rows remain.
Traces: cloudwatchomni-telemetry-query-result-paging-by-max-results#task#4.

Cause 3 of 4: the same empty answer for a single-row aggregate projection.
AWS: recorded behavior only — a query whose projection yields one aggregate row answers HTTP 200, status Complete, rows = one Row map carrying the aggregate's alias and its value as a string, and statistics.recordsMatched = 1.
Emulator: HTTP 200 with $.rows[0] missing and $.statistics.recordsMatched 0.
Why: a client reading a single scalar result (a count or a computed total) gets no row to read it from.
Fix: same component as Cause 1 — the evaluation behind StoredTelemetryQuery.rows in the service's state.
Traces: cloudwatchomni-telemetry-query-results-and-stop-refusals#task#3 (cluster also covers that fixture's task#14).

Cause 4 of 4: statistics.recordsMatched does not report what the run matched, independently of the rows.
AWS: Smithy QueryStatistics.recordsMatched (Long) — 'The number of records that matched the query criteria'. Recorded behavior: a completed run reports recordsMatched equal to the number of records its scan matched (1 in this step).
Emulator: HTTP 200 with $.statistics.recordsMatched 0 while the rest of the response matches — ops/get_telemetry_query_results.rs reports StoredTelemetryQuery.records_matched verbatim, and the scan records zero matches for every run.
Why: a client that sizes, bills or gates on the run's statistics reads 0 matched records for a query that matched records, so cost/volume reporting and 'did this query find anything' checks are wrong even where the rows are right.
Fix: the scan statistics written in the service's state when a query is admitted (records_matched/records_scanned/bytes_scanned on StoredTelemetryQuery) must be produced by the run's evaluation.
Traces: cloudwatchomni-telemetry-query-validation-and-session-termination#task#6.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator, GetTelemetryQueryResults, expected vs actual (all steps answered HTTP 200 as expected; the bodies diverge):
- cloudwatchomni-telemetry-query-result-paging-by-max-results#task#3: $.rows[0] expected {'bucket': 'east', 'hits': '40'}, got None; $.rows[1] expected {'bucket': 'north', 'hits': '15'}, got None; $.rows[2] expected {'bucket': 'west', 'hits': '3'}, got None; $.statistics.recordsMatched expected 3, got 0.
- cloudwatchomni-telemetry-query-result-paging-by-max-results#task#4: $.nextToken expected a token (shaped, not asserted), got None; $.rows[0] expected a Row map with the projection's columns, got None; $.statistics.recordsMatched expected 3, got 0.
- cloudwatchomni-telemetry-query-results-and-stop-refusals#task#3 (and #task#14): $.rows[0] expected {'tally': '9'}, got None; $.statistics.recordsMatched expected 1, got 0.
- cloudwatchomni-telemetry-query-validation-and-session-termination#task#6: $.statistics.recordsMatched expected 1, got 0.
Generally: AWS answers a completed telemetry query with one Row map per projected row (values as strings), a nextToken whenever rows remain beyond the requested page, and statistics.recordsMatched equal to the records the run matched. The emulator answers status Complete with an empty rows list, no nextToken, and recordsMatched 0. The concrete bucket names, counts and tokens above are one recording's values, not requirements.

## Steps to Reproduce
1. Point an AWS client at the emulator and call cloudwatchomni StartTelemetryQuerySession to obtain a sessionId.
2. StartTelemetryQuery(sessionId=<id>, queryString=<a query over the account's datastore that bounds a time range and groups telemetry into buckets with a per-bucket count> ) -> queryId, HTTP 200.
3. GetTelemetryQueryResults(queryId=<id>) -> observed {'status': 'Complete', 'rows': [], 'statistics': {'recordsMatched': 0, ...}}; AWS answers status Complete with one row per bucket and recordsMatched equal to the matched record count.
4. Repeat the read with maxResults smaller than the matched row count: AWS answers a full page plus a non-empty nextToken; the emulator answers one empty page with no nextToken.
5. Repeat with a single aggregate projection: AWS answers exactly one row carrying the aggregate alias and recordsMatched 1; the emulator answers no row and recordsMatched 0.
6. Replay fixtures cloudwatchomni-telemetry-query-result-paging-by-max-results (task#3, task#4), cloudwatchomni-telemetry-query-results-and-stop-refusals (task#3, task#14) and cloudwatchomni-telemetry-query-validation-and-session-termination (task#6) to confirm all four causes.
