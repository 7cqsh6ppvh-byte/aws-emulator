Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: emr.spark-partitioned-input-pruned-then-written-back-partitioned
Issue-Shape-Id: com.amazonaws.emr#ElasticMapReduce
Issue-Key: emr.spark-partitioned-input-pruned-then-written-back-partitioned|run#22|AssertionError|assert read_step["Status"]["State"] == "COMPLETED", (
Issue-Commit: 2835a3227943d20c9a5a0ee45d7d8ac443a787b0

# emr: the step runtime's PySpark DataFrame exposes no createOrReplaceTempView, so any spark-submit step that registers a temp view and queries it with spark.sql settles FAILED

> _Note: this issue was identified against the code base at commit `2835a3227943d20c9a5a0ee45d7d8ac443a787b0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStep

## Description
One net-new root cause clustered from this run's `emr` failures. Every other failing `emr` / `emr__glue__s3` check in this replay was marked OWNED by an already-open issue and is not restated here.

=== Cause 1 of 1: the step runtime's PySpark `DataFrame` object has no `createOrReplaceTempView` method, so the Spark application aborts with an AttributeError and the step settles FAILED ===

AWS: recorded behavior only for the step outcome; the API shape is Smithy (com.amazonaws.emr#ElasticMapReduce): DescribeStep -> Step.Status is StepStatus{State: StepState = PENDING|CANCEL_PENDING|RUNNING|COMPLETED|CANCELLED|FAILED|INTERRUPTED, StateChangeReason, FailureDetails{Reason, Message, LogFile}, Timeline}. `createOrReplaceTempView(name)` is part of the stock PySpark `pyspark.sql.DataFrame` API shipped on every `emr-6.x` cluster that has the Spark application installed (it is the documented way to name a DataFrame for `SparkSession.sql`). On AWS a `command-runner.jar spark-submit` step whose driver does `df = spark.read.parquet(<s3 uri>)`, `df.createOrReplaceTempView("rows")`, then `spark.sql("select part, count(1) as n, sum(id) as s from rows group by part")` runs to completion: the driver exits 0, DescribeStep reports Status.State `COMPLETED` and carries NO FailureDetails. The recording shows exactly that — the preceding write step (same script, `write` mode, `df.write.mode("overwrite").partitionBy("part").parquet(...)`) COMPLETES on the emulator too, so Spark is being run and the DataFrame write path exists.

Emulator: the read step settles Status.State `FAILED`, with Status.StateChangeReason.Message and FailureDetails.Reason both the emulator's fixed text `The application the step submitted exited with a non-zero status.` and FailureDetails.Message carrying the driver's traceback line `AttributeError: 'DataFrame' object has no attribute 'createOrReplaceTempView'`. In that message the sentence `AttributeError: 'DataFrame' object has no attribute 'createOrReplaceTempView'` is the Python interpreter's own text for an absent attribute — i.e. the emulator's DataFrame shim simply does not implement the method; the FailureDetails.LogFile value (`s3://<bucket>/logs/<j-...>/steps/<s-...>/stderr.gz`) is a per-run path, not part of the requirement. So the divergence is the terminal state itself: FAILED where AWS answers COMPLETED, plus a FailureDetails block AWS does not emit at all for this job.

Why: temp views are the standard bridge between the DataFrame API and SQL in PySpark, so a very large class of real EMR Spark jobs (read a dataset, register it, aggregate in SQL, write the result back) is unrunnable on the emulator while the control plane accepts the step normally. A client sees a step it submitted unchanged from a working AWS job come back FAILED with a Python AttributeError it cannot act on, and every downstream assertion of the job — the partition-pruned row counts, the absent-partition zero-row read, the derived partitioned OUTPUT dataset, and the report object the driver writes to S3 — never materialises because the driver dies before any of it. The dependency ordering is not the issue: the writer finished first and its dataset was written.

Fix: the Spark/PySpark DataFrame engine in the EMR crate's step runtime (the same component as Cause 4 of open issue 20261119T185618Z-emr-5-net-new-root-causes-outside-the.md, which reports the CSV schema-coercion defect in that engine; that issue does not carry this check's replay key and does not describe a missing DataFrame method, so it does not cover this). `DataFrame.createOrReplaceTempView` — and the `SparkSession.sql` resolution of the name it registers, including the catalog lookup used by `select ... from <view> group by ...` and by a `where` filter on a partition column of that view — must be implemented so the driver exits 0 and the step settles COMPLETED. Not the DescribeStep serializer: the StepStatus/FailureDetails shape it emits is already correct, it is reporting a genuine driver crash.

Traces: emr.spark-partitioned-input-pruned-then-written-back-partitioned.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 266/286 passed (93.0%), 20 mismatched, 0 errored, bootstrap_signal false. Service `emr` 209/223. Of the 20 failures, 19 are marked OWNED by an open issue; this is the only net-new one.

Check emr.spark-partitioned-input-pruned-then-written-back-partitioned [mismatch], at check_emr_spark_partitioned_input_pruned_then_written_back_partitioned.py line 474:

  expected: after the two-step cluster settles at StepConcurrencyLevel=1, DescribeStep on the partition-READ step reports Status.State == 'COMPLETED' with no FailureDetails (the write step's COMPLETED assertion immediately above it PASSED, so the partitioned dataset was written).
  actual:   AssertionError: the partition-read step must COMPLETE - a FAILED read here means the partitioned dataset step 1 wrote was not readable. Got 'FAILED' (reason {'Message': 'The application the step submitted exited with a non-zero status.'}, details {'Reason': 'The application the step submitted exited with a non-zero status.', 'Message': "AttributeError: 'DataFrame' object has no attribute 'createOrReplaceTempView'", 'LogFile': 's3://<bucket>/logs/<j-...>/steps/<s-...>/stderr.gz'})

The driver script submitted (one script, two modes, uploaded once, so writer and reader are provably the same bytes) reaches the failure on its third reader statement:

  root = spark.read.parquet(in_uri)          # succeeds far enough to expose .columns/.schema/.inputFiles()
  leaf = sorted(root.inputFiles())[0]
  root.createOrReplaceTempView("rows")       # <-- AttributeError here
  grouped = spark.sql("select part, count(1) as n, sum(id) as s from rows group by part")

Fixed divergence: terminal StepState 'FAILED' where AWS answers 'COMPLETED', and a FailureDetails block (Reason/Message/LogFile) populated where AWS emits none. The attribute name in the message is the method the engine is missing; the bucket, cluster id (j-...), step id (s-...) and log path are per-run values.

## Steps to Reproduce
1. git clone the repo and let the behavioral suite build and boot the emulator from this checkout.
2. Replay check emr.spark-partitioned-input-pruned-then-written-back-partitioned (service `emr`).
3. Minimal shape: RunJobFlow a keep-alive cluster with ReleaseLabel `emr-6.15.0`, Applications=[{Name:Spark}], StepConcurrencyLevel=1, and an EMR service role + EC2 instance profile granting S3 access.
4. Upload one PySpark script to S3 that takes a mode argument. In `write` mode it does spark.range(1, 301).selectExpr("id as id", "concat('<nonce>-', cast(id as string)) as label", "concat('p', cast(id % 3 as string)) as part") then .write.mode("overwrite").partitionBy("part").parquet("s3://<bucket>/input").
5. In `read` mode the same script does root = spark.read.parquet("s3://<bucket>/input"), then root.createOrReplaceTempView("rows"), then spark.sql("select part, count(1) as n, sum(id) as s from rows group by part").collect(), and finally writes a partitioned aggregate back with .partitionBy("part").parquet("s3://<bucket>/output").
6. AddJobFlowSteps both steps (command-runner.jar spark-submit, write first then read), poll DescribeStep on the read step until terminal.
7. Expect the write step COMPLETED and the read step COMPLETED with no FailureDetails. Observe the write step COMPLETED but the read step FAILED, with FailureDetails.Message = "AttributeError: 'DataFrame' object has no attribute 'createOrReplaceTempView'".
