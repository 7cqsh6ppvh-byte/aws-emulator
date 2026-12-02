Issue-Source: trace-sweep-divergence
Issue-Trace: entityresolution-rule-based-matching-job-writes-matches
Issue-Step: task#12
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: entityresolution-rule-based-matching-job-writes-matches
Issue-Shape-Id: com.amazonaws.entityresolution#AWSVeniceService
Issue-Key: s3|ListObjectsV2|2xx->2xx|$.ListBucketResult.Contents.Key
Issue-Commit: 3b5375cf793f9cace174e0dce96299ae576d2d1b

# s3 ListObjectsV2: Entity Resolution matching-job output object key layout diverges from AWS

> _Note: this issue was identified against the code base at commit `3b5375cf793f9cace174e0dce96299ae576d2d1b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListObjectsV2

## Description
ONE cause. ListObjectsV2 over the bucket/prefix that a SUCCEEDED Entity Resolution rule-based matching job wrote returns a Contents entry whose Key does not conform to the key AWS writes that output under. The status matches (200 -> 200); only the listed key diverges.

Cause 1 of 1: the matching job's output table is stored under a key layout the emulator invented, so the listing publishes a key of the wrong shape.
AWS: recorded behavior only — the Smithy model fixes no layout for this object. Smithy: JobOutputSource$outputS3Path is documented only as "The S3 path to which Entity Resolution will write the output table", and ListObjectsV2's Object$Key (com.amazonaws.s3#ObjectKey, @length min 1) is echoed verbatim from whatever key the writer chose, so the listing is faithful and the writer is what diverges. The recorded AWS listing of the workflow's outputS3Path after a successful rule-based job carries ONE Contents entry whose Key the replay harness asserts by SHAPE rather than by literal value (the harness reports the recorded expectation as '<shaped-not-asserted>', i.e. the per-run tokens in it — bucket, workflow name, job id — are normalized and only the key's structure is a requirement), and the emulator's key does not conform to that shape. The requirement is therefore AWS's own object layout under outputS3Path for a matching job's output table, not a layout of the emulator's choosing. Hypothesis (stated by neither the model nor the recorded detail, and to be confirmed against the recording when fixing): AWS lays the successful run's data files out under a per-run status folder below <outputS3Path>/<workflowName>/<jobId>/ (a 'success' folder) and names them with Spark-style part names rather than a bare 'part-00000.csv'; the number of path segments below the prefix and the part-file name are exactly what the shape assertion pins.
Emulator: the run writes exactly one object at <outputS3Path key>/<workflowName>/<jobId>/part-00000.csv, a layout the emulator's own source states it made up: services/service-com-amazonaws-entityresolution-awsveniceservice/src/state/matching_run.rs:521-540 documents output_key as "The run's own two segments are CHOSEN for this emulator — the model fixes no layout", with the part name fixed by OUTPUT_PART_NAME = "part-00000.csv" (same file, line 139). Replay reports $.ListBucketResult.Contents.Key value_mismatch, expected '<shaped-not-asserted>', got 'output/sim2real-probe-er-wf-e4901316/029fadce9e92484e94fd5be07e51602d/part-00000.csv' (prefix 'output', the workflow name and the 32-hex jobId are per-run values from the request and the emulator's state; the diverging part is the structure around them).
Why: a client that locates a finished job's output the documented way — take outputS3Path from GetMatchingWorkflow/GetMatchingJob plus the workflowName and jobId, then list or GetObject the run's folder — reads the run's results at the AWS-shaped key and finds nothing: GetObject/HeadObject answers NoSuchKey, a prefix/delimiter walk sees a different number of directory levels, and anything keyed on the exact object path (a bucket-notification suffix filter, a downstream Glue/Athena table location, an s3:prefix policy condition, a manifest consumer) never matches. The matched records exist but at an address no AWS-targeted consumer looks at.
Fix: the Entity Resolution matching-run output writer's key composition — output_key() in the entityresolution crate's matching_run state module, which the job run calls before write_object(); it must compose the key AWS writes the output table under instead of its own two-segment-plus-fixed-part-name layout. The S3 ListObjectsV2 handler needs no change: it reports the stored key unchanged.
Traces: entityresolution-rule-based-matching-job-writes-matches#task#12.

Not covered elsewhere: no open issue carries this replay key. The fixed issue 20261110T160554Z-s3-listobjectsv2-of-the-appflow-destination-object-diverges concerns the AppFlow flow-run writer's key, not Entity Resolution's; the fixed behavioral issue 20261022T191952Z-entityresolution-rule-based-matching-jobs-never-succeed-no only required that a job reach SUCCEEDED and write matched records at all, not where it writes them; the open s3 ListObjectsV2 issues (Firehose checksum/empty-bucket, zero-byte object) concern other writers and other members.

## Evidence
Replayed step: fixture entityresolution-rule-based-matching-job-writes-matches, step task#12, service s3, operation ListObjectsV2, verdict mismatch, expected_status 200, actual_status 200 — the status matches and the body diverges.

Divergence detail, verbatim from the replay: "$.ListBucketResult.Contents.Key: value_mismatch (expected '<shaped-not-asserted>', got 'output/sim2real-probe-er-wf-e4901316/029fadce9e92484e94fd5be07e51602d/part-00000.csv')". divergence_key: service=s3|ListObjectsV2|status=200->200|keys=$.ListBucketResult.Contents.Key. Cluster members: entityresolution-rule-based-matching-job-writes-matches#task#12.

What is a requirement and what is not: the bucket name, the output prefix ('output'), the workflow name ('sim2real-probe-er-wf-e4901316') and the 32-hex jobId ('029fadce9e92484e94fd5be07e51602d') are per-run values supplied by the request or minted by the service and are NOT requirements — the harness normalizes them, which is why the expected value is reported as shaped rather than literal. The requirement is the SHAPE of the key AWS writes the output table under relative to outputS3Path: how many segments sit below the prefix and what the data file is named. The emulator's shape is '<prefix>/<workflowName>/<jobId>/part-00000.csv'.

Emulator source: services/service-com-amazonaws-entityresolution-awsveniceservice/src/state/matching_run.rs — OUTPUT_PART_NAME = "part-00000.csv" (line 139); output_key(prefix, workflow_name, job_id) building prefix + '/' + workflowName + '/' + jobId + '/' + OUTPUT_PART_NAME (lines 529-540), whose doc comment states the layout is "CHOSEN for this emulator — the model fixes no layout"; the key is handed to write_object() by perform() (line 423).

Smithy citations: com.amazonaws.entityresolution#JobOutputSource$outputS3Path — "The S3 path to which Entity Resolution will write the output table" (no layout stated); com.amazonaws.s3#Object$Key -> ObjectKey (@length min 1) — the listing echoes the stored key.

## Steps to Reproduce
1. Seed an S3 input bucket with the matching-workflow input CSV, create an output bucket, and register a Glue database/table over the input, as fixture entityresolution-rule-based-matching-job-writes-matches does.
2. entityresolution CreateSchemaMapping, then CreateMatchingWorkflow with the Glue table ARN as inputSourceConfig, resolutionTechniques RULE_MATCHING with ruleBasedProperties, and outputSourceConfig outputS3Path s3://<out-bucket>/output.
3. StartMatchingJob on that workflow and poll GetMatchingJob until it reports SUCCEEDED.
4. Call S3 ListObjectsV2 on <out-bucket> with the job's output prefix (fixture entityresolution-rule-based-matching-job-writes-matches, step task#12).
5. Compare the single Contents entry against the recorded response: the emulator lists 'output/<workflowName>/<jobId>/part-00000.csv', which does not conform to the recorded key shape AWS writes the output table under.
6. Re-replay that fixture step to confirm the fix: the Contents.Key must match the recorded AWS key shape below outputS3Path (per-run bucket/workflow/jobId values aside).
