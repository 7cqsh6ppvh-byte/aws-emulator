Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output
Issue-Shape-Id: com.amazonaws.emr#ElasticMapReduce
Issue-Key: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output|run#39|AssertionError|assert cat_bytes == b"", (
Issue-Commit: 2e4bbdf68910a1d093c7e9356a1e509e4df98fb0

# emr: a failed `hadoop fs -cat` in a command-runner.jar step writes its diagnostic to STDOUT instead of STDERR, so a redirected read of a deleted EMRFS object yields an error string as payload

> _Note: this issue was identified against the code base at commit `2e4bbdf68910a1d093c7e9356a1e509e4df98fb0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddJobFlowSteps

## Description
Cause 1 of 1: the emulator's EMR step-execution environment runs `hadoop fs` through a shim that emits the failure diagnostic of a read on a non-existent EMRFS (s3://) path on the step shell's STANDARD OUTPUT rather than on standard error, and words that diagnostic as an AWS-SDK exception string rather than as a Hadoop FsShell message. Failing check: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output.

AWS: recorded behavior only — Smithy (com.amazonaws.emr#ElasticMapReduce) models AddJobFlowSteps{JobFlowId, Steps: StepConfigList} and DescribeStep -> Step{Status: StepStatus{State, FailureDetails{Reason, Message, LogFile}}}, and says nothing about the primary node's shell, so the requirement here comes from what the recording shows a real emr-6.15.0 cluster do. On AWS, a step script of the shape `rc=0; hadoop fs -cat s3://<bucket>/<deleted-key> > <file> 2>/dev/null || rc=$?` leaves <file> ZERO bytes long and sets rc non-zero: Hadoop's FsShell writes every error for a path it cannot resolve to standard error (the script sends stderr to /dev/null) and writes to standard output only the object's own bytes, of which a deleted object has none. The diagnostic FsShell puts on stderr is its own, of the fixed form `cat: ` + the path in backquotes + `: No such file or directory` — the fixed text is `cat: ` and `: No such file or directory`, and the only variable part is the s3:// URI taken from the request; it is NOT an AWS-SDK exception rendering. The check asserts exactly this split: a non-zero exit status AND zero bytes on stdout.

Emulator: the exit status is correct (the `rc_cat` assertion passes, so the read is refused and the shell sees a non-zero status), but the object the script captured from standard output is not empty. The report object `report/cat_after_delete.txt` — which is byte-for-byte the step shell's stdout for that one command — contains the single line `-cat: `s3://<bucket>/<key>': An error occurred (NoSuchKey) when calling the GetObject operation: The specified key does not exist.` followed by a newline. Two things diverge in that one line: (a) it is on stdout at all, when every byte of it belongs on stderr; and (b) its wording is a botocore-style rendering of an S3 GetObject error (`An error occurred (NoSuchKey) when calling the GetObject operation: The specified key does not exist.`), prefixed `-cat:` with a leading dash, where Hadoop's FsShell words it `cat: `<uri>': No such file or directory`. Hypothesis: `hadoop fs` on the step node is implemented by a Python/boto3 wrapper that prints the caught ClientError's `str()` on stdout, so the SDK message and the dashed option-style prefix leak through and the stream separation Hadoop guarantees is lost. Per-run values in the observed line (the generated bucket name and the key under it) are not part of the requirement; the stream it is written on, and the fixed text of the message, are.

Why: a client cannot distinguish a failed EMRFS read from a successful one by its captured output. Every ordinary EMR idiom that captures a read — `hadoop fs -cat s3://... > /tmp/payload`, `hadoop fs -cat s3://... | <consumer>`, `$(hadoop fs -cat ...)` — silently ingests the diagnostic text as if it were the object's content, so a downstream parser, checksum or aggregation runs on an error message instead of data and either corrupts the result or fails far from its cause. Scripts that deliberately discard diagnostics with `2>/dev/null` (as a probe for 'did the read produce anything?') get a non-empty answer for a path that does not exist, inverting the test. Conversely, a step that routes stderr to its own log sees nothing there, so the operator loses the diagnostic where they look for it and finds it mixed into their payload instead. The SDK-shaped wording also tells the client the wrong thing about the failure's origin (a GetObject NoSuchKey from an SDK call, rather than Hadoop resolving a path), which misroutes debugging.

Fix: the EMR step-execution environment in the EMR crate — the node-side `hadoop fs` implementation the step runner exposes on the step shell's PATH. It must write all command diagnostics to file descriptor 2 and keep file descriptor 1 reserved for the read's payload bytes (zero bytes when the read fails), and word the not-found diagnostic as Hadoop's FsShell does rather than re-printing an S3 SDK exception string. Not the AddJobFlowSteps/DescribeStep handlers or serializers: the step is accepted, runs, and reports a correct non-zero status, which is precisely how the stdout contents become observable.

Related open issue that does NOT cover this: 20261121T155504Z-emr-the-hadoop-hdfs-cli-is-absent-from.md lists this same check, but for a strictly earlier failure (the mutate step settling FAILED with shell exit 127 because `hadoop`/`hdfs` were absent). The Hadoop CLI now exists and that mutate step COMPLETES — the put, same-step read-back, overwrite-and-reread and delete all now agree with AWS, and the check fails later and on a different assertion (stdout of the failed read must be empty). The suite did not mark this check OWNED for that reason: the replay key moved from `assert mutate_step["Status"]["State"] == "COMPLETED"` to `assert cat_bytes == b""`.

Traces: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output — AssertionError at check line 517: `the failed EMRFS read must have emitted no bytes at all; it emitted b"-cat: `s3://<bucket>/data/doomed.txt': An error occurred (NoSuchKey) when calling the GetObject operation: The specified key does not exist.\n"`.

## Evidence
Behavioral suite replay against the booted emulator: 262/286 passed, 24 mismatched, 0 errored, 0 skipped, 0 unloadable; bootstrap_signal false. Service `emr`: 205/223. This is the only failing check in the whole run that is neither marked ALREADY FILED nor OWNED by an open issue.

Check: emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output (GROUP=data-plane, SERVICES=[emr]).

Step script (command-runner.jar, Args=["bash","-c",<script>]), the relevant tail:
```
hadoop fs -rm -skipTrash s3://<bucket>/data/doomed.txt;
rc=0; hadoop fs -cat s3://<bucket>/data/doomed.txt > /tmp/cat_after_delete 2>/dev/null || rc=$?;
printf %s "$rc" > /tmp/rc_cat;
for f in impl raw_keep raw_doomed read1 read2 cat_after_delete rc_cat; do aws s3 cp /tmp/$f s3://<bucket>/report/$f.txt --region <region>; done
```
Note stderr is sent to /dev/null, so `report/cat_after_delete.txt` is exactly the command's STANDARD OUTPUT.

Assertions that PASSED on the emulator (so they are not the subject of this issue, and they bound the defect): the mutate step reached COMPLETED; `report/raw_keep.txt` and `report/raw_doomed.txt` equal the written payload (the integers 1..50); `report/read1.txt` == "generation-one" and `report/read2.txt` == "generation-two-longer" (overwrite immediately visible, no stale generation); `report/rc_cat.txt` is numeric and non-zero (the post-delete read IS refused).

Assertion that FAILED:
```
File "check_emr_scaling_emrfs_read_of_a_deleted_object_is_rejected_and_writes_no_output.py", line 517, in run
    assert cat_bytes == b"", (
AssertionError: the failed EMRFS read must have emitted no bytes at all; it emitted b"-cat: `s3://sim2real-behav-emrdv-0947ca658162/data/doomed.txt': An error occurred (NoSuchKey) when calling the GetObject operation: The specified key does not exist.\n"
```

Expected (AWS): `GetObject(Bucket=<bucket>, Key="report/cat_after_delete.txt")` returns b"" — zero bytes — because Hadoop's FsShell wrote `cat: `s3://<bucket>/data/doomed.txt': No such file or directory` to stderr (discarded by `2>/dev/null`) and nothing to stdout.
Actual (emulator): that object holds 1 line of diagnostic text on stdout, worded as a botocore S3 exception and prefixed `-cat:`.

The bucket name `sim2real-behav-emrdv-0947ca658162` and the key `data/doomed.txt` are this run's generated values; the requirement is the empty stdout and the FsShell wording, with the URI taken from the request.

## Steps to Reproduce
Boot the emulator and replay emr.scaling-emrfs-read-of-a-deleted-object-is-rejected-and-writes-no-output (service `emr`). Minimal shape:
1. Create an S3 bucket <B>. RunJobFlow a keep-alive cluster with ReleaseLabel=emr-6.15.0, Applications=[{Name:"Hadoop"},{Name:"Spark"}], one MASTER and one CORE m5.xlarge instance group, a LogUri, a valid service role and EC2 instance profile; wait for the cluster to reach WAITING.
2. AddJobFlowSteps one step with HadoopJarStep={Jar:"command-runner.jar", Args:["bash","-c", "set -eu; seq 1 50 > /tmp/nums; hadoop fs -mkdir -p s3://<B>/data; hadoop fs -put /tmp/nums s3://<B>/data/doomed.txt; hadoop fs -rm -skipTrash s3://<B>/data/doomed.txt; set +e; rc=0; hadoop fs -cat s3://<B>/data/doomed.txt > /tmp/out 2>/dev/null || rc=$?; printf %s \"$rc\" > /tmp/rc; aws s3 cp /tmp/out s3://<B>/report/out.txt; aws s3 cp /tmp/rc s3://<B>/report/rc.txt"]}.
3. Poll DescribeStep until terminal; the step reaches COMPLETED.
4. GetObject(Bucket=<B>, Key="report/rc.txt") — expected and actual agree: a non-zero status.
5. GetObject(Bucket=<B>, Key="report/out.txt").
   Expected (AWS): b"" — the failed `hadoop fs -cat` put no bytes on stdout; its `cat: `s3://<B>/data/doomed.txt': No such file or directory` went to stderr and was discarded.
   Actual (emulator): b"-cat: `s3://<B>/data/doomed.txt': An error occurred (NoSuchKey) when calling the GetObject operation: The specified key does not exist.\n".
6. To see the stream error on its own, rerun the step with `2>/tmp/err` instead of `2>/dev/null` and upload both: on AWS /tmp/out is empty and /tmp/err holds the diagnostic; on the emulator /tmp/out holds the diagnostic and /tmp/err is empty.
