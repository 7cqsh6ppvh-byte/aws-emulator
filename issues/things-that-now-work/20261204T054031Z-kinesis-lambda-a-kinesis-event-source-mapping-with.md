Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis__lambda.kinesis-esm-parallelization-factor-keeps-each-partition-key-in-order
Issue-Key: kinesis__lambda.kinesis-esm-parallelization-factor-keeps-each-partition-key-in-order|_poll#11|Timeout|time.sleep(interval_s)
Issue-Commit: 0ee56c393aefd1428323ab5cda8f56c9161b074b

# kinesis__lambda: a Kinesis event source mapping with ParallelizationFactor=10 never delivers the shard's records to the function, so the per-partition-key ordering contract reaches no verdict

> _Note: this issue was identified against the code base at commit `0ee56c393aefd1428323ab5cda8f56c9161b074b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
=== Cause 1 of 1: an enabled Kinesis event source mapping created with ParallelizationFactor=10 and BatchSize=1 produces no invocations for the records put on the one-shard source stream ===
AWS: Smithy: CreateEventSourceMapping input ParallelizationFactor -> integer @range min 1 max 10; AWS documents it as the number of batches Lambda processes concurrently from EACH shard, with the guarantee that records sharing a partition key are still delivered to the function in the order they were put (https://docs.aws.amazon.com/lambda/latest/dg/with-kinesis-parallelization.html). Recorded behavior: with ParallelizationFactor=10, BatchSize=1 and StartingPosition=TRIM_HORIZON on a one-shard stream, the mapping echoes ParallelizationFactor 10, reaches State Enabled, and then every record put on the source reaches the function — once each — with the per-partition-key sequence-number order preserved; the handler forwarding each batch to a sink stream therefore shows all 20 records (4 partition keys x 5 records) within the polling window.
Emulator: no verdict is ever produced — the check consumes its whole per-check budget and is cut off ("Check timed out after 60.0s") while polling the sink stream for the forwarded batches. The same scaffolding (stream + execution role + python3.12 function + mapping + sink drain) completes well inside that budget for the kinesis__lambda checks that pass in this same replay, so the stall is on the ParallelizationFactor delivery path: the mapping does not pump the shard's records to the function (or does not reach a pumping state) when ParallelizationFactor is set.
Why: a client that fans a shard out with ParallelizationFactor gets silence — records are never processed, so no downstream effect of the function ever happens, and the ordering guarantee the feature exists to preserve cannot be observed at all. Code proven against the emulator would appear to work only because nothing is asserted about deliveries; against AWS the same mapping delivers, so the emulator hides both the delivery and any ordering regression.
Fix: the Kinesis event-source-mapping poller in the lambda service crate — the per-shard poll loop must honour ParallelizationFactor (1..10 concurrent batches per shard) and keep delivering records keyed by partition key in put order, rather than stalling when the factor is greater than 1. Related but NOT covering this cause: 20261128T011751Z-kinesis-lambda-kinesis-the-lambda-event-source-mapping-leaks-non.md (filter leakage, 6 MiB splitting) and 20261128T011804Z-kinesis-lambda-2-net-new-causes-a-kinesis--r2.md (large-record non-invocation); neither mentions ParallelizationFactor and neither carries this check's replay key.
Traces: kinesis__lambda.kinesis-esm-parallelization-factor-keeps-each-partition-key-in-order.

## Evidence
kinesis__lambda.kinesis-esm-parallelization-factor-keeps-each-partition-key-in-order [mismatch]:
  Error: Check timed out after 60.0s
  The check creates a source stream and a sink stream (both PROVISIONED, 1 shard), an execution role granting kinesis read on the source and kinesis:PutRecord on the sink, a python3.12 function that forwards {pk, seq} of each batch to the sink, and a mapping CreateEventSourceMapping(EventSourceArn=<source>, FunctionName=<fn>, StartingPosition='TRIM_HORIZON', BatchSize=1, ParallelizationFactor=10). It then puts 5 records under each of 4 partition keys and polls the sink for the forwarded batches until every put SequenceNumber has been seen.
  Expected: all 20 sequence numbers appear in the sink's forwarded batches, and per partition key the delivered order equals the put order.
  Observed: no forwarded batch ever appears; the check is cut off at its 60 s budget with no verdict. Other kinesis__lambda checks in this same replay complete the same create-stream/role/function/mapping scaffolding inside that budget, so the budget itself is not the differentiator.

## Steps to Reproduce
1. CreateStream(src, ShardCount=1, PROVISIONED) and CreateStream(sink, ShardCount=1, PROVISIONED); wait both ACTIVE.
2. Create an IAM role assumable by lambda.amazonaws.com with kinesis:DescribeStream/DescribeStreamSummary/GetRecords/GetShardIterator/ListShards/ListStreams on src and kinesis:PutRecord on sink.
3. CreateFunction(Runtime='python3.12', Handler='index.handler', Role=<role>, Environment={'SINK': sink}) whose handler sleeps 0.5 s and PutRecords json {'records':[{'pk': r['kinesis']['partitionKey'], 'seq': r['kinesis']['sequenceNumber']} ...]} onto sink; wait State=Active.
4. CreateEventSourceMapping(EventSourceArn=<src ARN>, FunctionName=<fn>, StartingPosition='TRIM_HORIZON', BatchSize=1, ParallelizationFactor=10); wait State=Enabled and confirm the echoed ParallelizationFactor is 10.
5. PutRecord 5 records under each of the partition keys 'alpha','bravo','charlie','delta' (20 total), keeping the returned SequenceNumbers.
6. Drain sink from TRIM_HORIZON repeatedly: every one of the 20 sequence numbers must show up in a forwarded batch, and for each partition key the order of first appearance must equal the put order. Against the emulator the sink stays empty and the run never reaches the ordering assertion.
