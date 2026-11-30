Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka__lambda.msk-lambda-esm-filter-criteria-delivers-only-matching-records-and-a-cleared-filter-releases-the-rest kafka__lambda.msk-lambda-event-source-mapping-disabled-delivers-nothing-then-reenabled-delivers-the-missed-records
Issue-Key: kafka__lambda.msk-lambda-esm-filter-criteria-delivers-only-matching-records-and-a-cleared-filter-releases-the-rest|_poll#5|Timeout|time.sleep(interval_s)
Issue-Key: kafka__lambda.msk-lambda-event-source-mapping-disabled-delivers-nothing-then-reenabled-delivers-the-missed-records|_poll#3|Timeout|return last
Issue-Commit: 16236d0c6ed2eab86aa01d0d4ffbc6574a120d80

# kafka__lambda: an MSK event source mapping still delivers no record, so neither FilterCriteria selection nor the disable/re-enable catch-up reaches a verdict

> _Note: this issue was identified against the code base at commit `16236d0c6ed2eab86aa01d0d4ffbc6574a120d80`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an MSK-sourced Lambda event source mapping never delivers a record to its function, so both MSK ESM delivery-semantics checks run out the harness budget without grading anything. The resolved issue 20261125T165255Z-kafka-lambda-an-msk-event-source-mapping-never-8a3845.md claimed exactly these two checks; its fix did not restore them — they still reach no verdict. Related open issues record the MSK bring-up side of this on the `kafka` heading (e.g. 20261125T225220Z-kafka-msk-bring-up-never-completes-inside-a-client.md, 20261127T020725Z-kafka-msk-bring-up-outlasts-a-client-sized-budget.md); none carries these checks' replay keys and none is this service heading.

AWS: recorded behavior only for the trajectory. The recording brings up a serverless MSK cluster with SASL/IAM, creates a topic over the native admin protocol, creates an event source mapping on the cluster ARN and polls it to Enabled, then produces records and observes (a) with FilterCriteria set, only records whose JSON value matches are delivered to the function while the rest are committed past, and once the filter is cleared a newly produced non-matching record is delivered and none of the discarded records is redelivered; and (b) a Disabled mapping delivers nothing and commits nothing, and on re-enable the records produced while it was disabled are delivered. The mapping's own state is observable throughout, including `StateTransitionReason` when a poller cannot connect.

Emulator: both checks are killed by the harness at its cap with the single diagnostic `Check timed out after 60.0s` — no record ever reaches the sink, no group offset is ever committed, and no refusal or error response is produced. Hypothesis: either the MSK cluster's Kafka data plane never becomes reachable at the published bootstrap endpoint, or the mapping reports Enabled and never polls; the checks' own diagnostics distinguish these, but neither was reached.

Why: no MSK-triggered Lambda ever runs. Filter criteria, offset commits, the disabled/re-enabled catch-up and the poller's error reporting are all unobservable, and a client wiring an MSK ESM sees a mapping that claims to be Enabled while nothing is ever delivered — a silent data-loss shape rather than a reported failure.

Fix: the Lambda event-source-mapping poller for MSK/Kafka sources (fetch from the cluster, apply FilterCriteria, invoke the function, commit group offsets) together with whatever leaves the cluster's advertised bootstrap endpoint unable to serve the Kafka protocol.

Traces: the two checks below, both of which spend the whole budget before any delivery assertion.

## Evidence
Expected: records produced to the topic are fetched by the mapping's poller and delivered to the sink function — matching records only while FilterCriteria is set, all records once it is cleared; and nothing while the mapping is Disabled, with the missed records delivered after re-enable.
Actual: for both checks, verdict `mismatch` with the only detail `Error: Check timed out after 60.0s`; the sink table stays empty and no consumer-group offsets are committed.

## Steps to Reproduce
1. Create a serverless MSK cluster with SASL/IAM in the run's private network and wait for its bootstrap endpoint.
2. Create a topic through the native Kafka admin protocol.
3. CreateEventSourceMapping on the cluster ARN for a sink Lambda, with FilterCriteria for the first check; poll it to Enabled.
4. Produce matching and non-matching records with acks=all.
5. Poll the sink for deliveries and the group coordinator for committed offsets: neither ever advances, and the run is killed at the 60 s budget.
6. For the second check, create the mapping Disabled, produce records, then UpdateEventSourceMapping to Enabled and observe that the missed records are never delivered.
