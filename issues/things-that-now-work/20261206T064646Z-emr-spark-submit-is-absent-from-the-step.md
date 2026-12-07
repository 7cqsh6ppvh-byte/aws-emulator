Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output
Issue-Shape-Id: com.amazonaws.emr#ElasticMapReduce
Issue-Key: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output|run#49|AssertionError|assert doomed_uri in hits, (
Issue-Commit: 99d395f707ddc0c8ff2b71c121328a22235ed219

# emr: `spark-submit` is absent from the step shell's PATH — a command-runner.jar `bash -c` step that invokes spark-submit exits 127 with `sh: spark-submit: command not found`, so no Spark application runs and the failing job's log never names the unresolvable EMRFS input path

> _Note: this issue was identified against the code base at commit `99d395f707ddc0c8ff2b71c121328a22235ed219`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddJobFlowSteps

## Description
One net-new root cause clustered from this run's `emr` failures. Every other failing `emr` / `emr__glue__s3` check in this replay is marked OWNED by an open issue (20261129T165302Z-emr-4-net-new-causes-a-core-instance.md, 20261127T104806Z-emr-2-net-new-causes-an-invalid-listnotebookexecutions.md, 20261205T054344Z-emr-the-step-runtime-s-pyspark-dataframe-exposes.md, 20261125T181022Z, 20261124T203912Z, 20261126T182550Z, 20261116T230421Z) and is not restated here. The one remaining failure, emr.termination-protection-blocks-terminate-job-flows, is NOT filed: its predecessor report 20261126T220251Z-emr-the-termination-protection-differential-reaches-no-verdict.md was resolved on the arithmetic that the check's own sleeps (>=200 s, including a continuous 180 s absent-effect window) exceed the suite's 60 s per-check ceiling, so it cannot reach a verdict however faithful the emulator is; it is a harness-budget artifact, not an emulator defect.

=== Cause 1 of 1: the EMR step-execution environment exposes no `spark-submit` executable on the step shell's PATH, so a step script that invokes spark-submit (rather than passing `spark-submit` as command-runner.jar's own argv) runs no Spark application at all ===

AWS: recorded behavior only for the node-side shell — Smithy (com.amazonaws.emr#ElasticMapReduce) models AddJobFlowSteps{JobFlowId: XmlStringMaxLen256 @required, Steps: StepConfigList @required} -> StepIds and DescribeStep{ClusterId, StepId} -> Step{Status: StepStatus{State, FailureDetails{Reason, Message, LogFile}}}, and says nothing about the primary node's PATH, so the requirement comes from what a real emr-6.15.0 cluster with Applications=[Hadoop, Spark] does. On such a cluster `spark-submit` is a real executable on the PATH of the shell a `command-runner.jar` step runs (`["bash", "-c", <script>]`), exactly like `hadoop`, `hdfs` and `aws` are. A script of the shape `rc=0; spark-submit --deploy-mode client /tmp/consume.py <in-uri> <out-uri> > /tmp/log 2>&1 || rc=$?` therefore (a) over an EXISTING EMRFS input runs the PySpark driver (`SparkSession.builder.getOrCreate()`, `sc.textFile(in_uri).map(...).collect()`, `sc.parallelize([...], 1).saveAsTextFile(out_uri)`), exits 0, and leaves the output prefix holding a `part-00000` object and a `_SUCCESS` marker; and (b) over a DELETED input fails the `collect()` action and exits non-zero while writing nothing under the output prefix, and the driver's own captured log NAMES the input URI it could not resolve — Hadoop's input-format resolution raises `org.apache.hadoop.mapred.InvalidInputException: Input path does not exist: <s3 uri>` (surfaced through `py4j.protocol.Py4JJavaError`), whose fixed text is `Input path does not exist: ` with the s3:// URI taken verbatim from the job's argv. In both arms the wrapping shell step itself still settles StepState COMPLETED, because the script swallows the exit status.

Emulator: neither spark-submit invocation runs anything. Both exit 127 and the only bytes in the captured log are the shell's own `sh: spark-submit: command not found`. The non-zero-status and empty-output assertions for the negative arm therefore pass VACUOUSLY (127 is non-zero and a command that never started writes no output), and the check fails on the one assertion that distinguishes a rejected Spark job from an absent one: a grep of the failing job's log for the input URI produces `''`, with the log tail `'sh: spark-submit: command not found'`. The positive control in the SAME step on the same cluster is broken the same way (it also exits 127 and commits no `_SUCCESS`/`part-*`), so the emulator cannot run this class of job at all. Note the diagnostic's prefix is `sh:` although the step's HadoopJarStep.Args ask for `bash -c`, i.e. the script is interpreted by a shell that does not identify itself as bash; the `hadoop`/`hdfs`/`aws`/`seq`/`printf` commands of the preceding step in the same check do resolve, so the gap is specific to spark-submit. Hypothesis: the step runner special-cases `spark-submit` only when it is the first element of command-runner.jar's own Args (open issue 20261205T054344Z-emr-the-step-runtime-s-pyspark-dataframe-exposes.md shows that argv form does start a PySpark driver) and installs no corresponding executable on the shell's PATH.

Why: wrapping spark-submit in a shell script is the standard EMR idiom whenever a step must stage a script, chain several submits, branch on an exit status, or capture a driver log — every such step is a silent no-op on the emulator while AddJobFlowSteps/DescribeStep report it COMPLETED. A client sees a COMPLETED step that produced no Spark output, no `_SUCCESS` marker and no driver diagnostic; it cannot tell a Spark job that was correctly rejected (missing input) from one that never started, which inverts any negative test built on "the job failed and wrote nothing", and any pipeline that reads the driver log to find the path or class that failed gets a shell `command not found` instead.

Fix: the EMR step-execution environment in the EMR crate — the node-side command surface the step runner exposes on the step shell's PATH. `spark-submit` (and the `--deploy-mode client` form) must be resolvable as an executable from inside a `command-runner.jar ["bash","-c",...]` script and drive the same PySpark runtime the argv form already drives, propagating the driver's exit status to the shell and writing the driver's diagnostics (including `Input path does not exist: <uri>`) to the captured streams. Not the AddJobFlowSteps/DescribeStep handlers or serializers: the step is accepted, runs and reports a correct terminal state. The same component is named by open issue 20261204T230936Z-emr-a-failed-hadoop-fs-cat-in-a.md (stdout/stderr split of `hadoop fs -cat`) for this same check — that issue's replay key is the earlier `assert cat_bytes == b""` assertion, which now PASSES, so it does not cover this later failure.

Traces: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 270/286 passed (94.4%), 16 mismatched, 0 errored, 0 skipped, 0 unloadable; bootstrap_signal false. Service `emr` 212/223 (11 failed). Of the 16 failures, 14 are marked OWNED by an open issue and one (emr.termination-protection-blocks-terminate-job-flows) is a harness-budget artifact closed on evidence by 20261126T220251Z; this is the only net-new emulator defect.

Failing check: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output (GROUP=data-plane, SERVICES=[emr]), verdict `mismatch`, at check line 545:

  AssertionError: the failing job's own log must name the input path it could not resolve; grep for 's3://<bucket>/data/doomed.txt' produced ''. Tail of the log: 'sh: spark-submit: command not found'

The step whose shell produced that log (HadoopJarStep={Jar:"command-runner.jar", Args:["bash","-c",<script>]}), with the two submits of ONE uploaded PySpark script differing only in the input URI:

  set -u; aws s3 cp s3://<bucket>/job/consume.py /tmp/consume.py --region <region>;
  rc_keep=0; rc_doomed=0;
  spark-submit --deploy-mode client /tmp/consume.py s3://<bucket>/data/keep.txt   s3://<bucket>/out/keep   > /tmp/keep_log   2>&1 || rc_keep=$?;
  spark-submit --deploy-mode client /tmp/consume.py s3://<bucket>/data/doomed.txt s3://<bucket>/out/doomed > /tmp/doomed_log 2>&1 || rc_doomed=$?;
  grep -F 's3://<bucket>/data/doomed.txt' /tmp/doomed_log | head -3 > /tmp/doomed_hits || true;
  tail -c 3000 /tmp/doomed_log > /tmp/doomed_tail;
  (the four report files are then uploaded under s3://<bucket>/report/)

consume.py (verbatim, both URIs arrive on argv):
  import sys; from pyspark.sql import SparkSession
  in_uri = sys.argv[1]; out_uri = sys.argv[2]
  spark = SparkSession.builder.appName("sim2real-emrfs-consume").getOrCreate(); sc = spark.sparkContext
  rows = sc.textFile(in_uri).map(lambda line: int(line.strip())).collect()
  sc.parallelize(["%d %d" % (len(rows), sum(rows))], 1).saveAsTextFile(out_uri); spark.stop()

Assertions that PASSED and so bound the defect: both steps settled COMPLETED; the EMRFS mutate step's put / read-back / overwrite-and-reread / selective delete all agree with AWS (report/raw_keep.txt and raw_doomed.txt hold the integers 1..50, read1=='generation-one', read2=='generation-two-longer', fs.s3.impl=='com.amazon.ws.emr.hadoop.fs.EmrFileSystem', the post-delete read is refused with a non-zero status AND now emits no bytes on stdout — the assertion open issue 20261204T230936Z was filed on); report/rc_doomed.txt is numeric and non-zero; the doomed output prefix is empty.

Assertion that FAILED (expected vs actual):
  expected (AWS): report/doomed_hits.txt contains at least one line naming the input URI — Hadoop's `InvalidInputException: Input path does not exist: s3://<bucket>/data/doomed.txt` as rendered into the driver's combined stdout+stderr; and (next assertion) report/rc_keep.txt == '0' with out/keep/_SUCCESS plus a part-* object committed by the identical submit over the surviving input.
  actual (emulator): report/doomed_hits.txt is empty and report/doomed_tail.txt is exactly `sh: spark-submit: command not found`, i.e. exit status 127 from the shell, no Spark driver, no output and no diagnostic naming the path. The positive control is identically broken (127, no _SUCCESS), it is simply asserted later.

The bucket name, the generated key prefix, the region, the cluster/step ids and the log paths are per-run values. The requirements are: `spark-submit` resolving as an executable in the step shell, the driver's exit status reaching the shell (0 for the resolvable input, non-zero for the deleted one), the committed `_SUCCESS` + `part-*` objects for the successful arm, and the fixed diagnostic text `Input path does not exist: ` carrying the request's s3:// URI for the failing arm.

## Steps to Reproduce
1. git clone the repo and let the behavioral suite build and boot the emulator from this checkout.
2. Replay check emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output (service `emr`).

Minimal shape by hand:
3. Create an EMR service role (trust elasticmapreduce.amazonaws.com, AmazonElasticMapReduceRole) and an EC2 role + instance profile (trust ec2.amazonaws.com, AmazonElasticMapReduceforEC2Role). Create an S3 bucket <B> and a subnet.
4. PutObject <B>/job/consume.py with the PySpark consumer above (argv: in-uri, out-uri; textFile().collect() then saveAsTextFile()). PutObject <B>/data/keep.txt with the integers 1..50, one per line.
5. emr.run_job_flow(ReleaseLabel="emr-6.15.0", Applications=[{Name:"Hadoop"},{Name:"Spark"}], LogUri="s3://<B>/logs/", one MASTER + one CORE m5.xlarge, KeepJobFlowAliveWhenNoSteps=true, StepConcurrencyLevel=1, ServiceRole/JobFlowRole from step 3); wait for Cluster.Status.State WAITING.
6. emr.add_job_flow_steps one step: HadoopJarStep={Jar:"command-runner.jar", Args:["bash","-c", "set -u; aws s3 cp s3://<B>/job/consume.py /tmp/consume.py --region <R>; rc=0; spark-submit --deploy-mode client /tmp/consume.py s3://<B>/data/keep.txt s3://<B>/out/keep > /tmp/log 2>&1 || rc=$?; printf %s \"$rc\" > /tmp/rc; aws s3 cp /tmp/rc s3://<B>/report/rc.txt --region <R>; aws s3 cp /tmp/log s3://<B>/report/log.txt --region <R>"]}.
7. Poll emr.describe_step until terminal: the step reaches COMPLETED on both AWS and the emulator.
8. GetObject <B>/report/rc.txt and <B>/report/log.txt.
   Expected (AWS): rc.txt == "0", log.txt holds the Spark driver's output, and ListObjectsV2(Prefix="out/keep/") reports out/keep/_SUCCESS plus an out/keep/part-00000 object whose content is "50 1275".
   Actual (emulator): rc.txt == "127", log.txt == "sh: spark-submit: command not found", and out/keep/ is empty.
9. Repeat step 6 with an input URI that does not exist (e.g. s3://<B>/data/doomed.txt, after `hadoop fs -rm -skipTrash` of it).
   Expected (AWS): rc.txt non-zero, out/doomed/ empty, and log.txt containing a line naming the URI: `... org.apache.hadoop.mapred.InvalidInputException: Input path does not exist: s3://<B>/data/doomed.txt`.
   Actual (emulator): rc.txt == "127" and log.txt == "sh: spark-submit: command not found" — the URI is never named, so the rejection is indistinguishable from the command being absent.
10. Re-replay the check in trace_ids to confirm the fix.
