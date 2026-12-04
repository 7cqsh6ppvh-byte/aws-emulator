Issue-Source: trace-sweep-divergence
Issue-Trace: entityresolution-rule-based-matching-job-writes-matches
Issue-Step: task#12
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: entityresolution-rule-based-matching-job-writes-matches
Issue-Shape-Id: com.amazonaws.entityresolution#AWSVeniceService
Issue-Key: s3|ListObjectsV2|2xx->2xx|$.ListBucketResult.Contents.Key
Issue-Commit: 77dc43250a956b7be2382e4ebe3b53742bd3a239

# s3 ListObjectsV2 lists an Entity Resolution matching-job output key whose layout diverges from the recorded output table

> _Note: this issue was identified against the code base at commit `77dc43250a956b7be2382e4ebe3b53742bd3a239`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListObjectsV2

## Description
1 cause.

Cause 1 of 1: after a rule-based Entity Resolution matching job reaches SUCCEEDED, a ListObjectsV2 of the workflow's output bucket lists an object whose key does not match the key the recording holds for that job's output table. The step's HTTP status is correct (200 expected, 200 served) and the listing is not empty — the divergence is in $.ListBucketResult.Contents.Key, i.e. in the LAYOUT of the key under which the matching run writes its output table.

AWS: recorded behavior only. The Smithy model is silent on the layout below the output path: JobOutputSource$outputS3Path / OutputSource$outputS3Path are documented only as "The S3 path to which Entity Resolution will write the output table" (pattern ^s3://[a-z0-9][\.\-a-z0-9]{1,61}[a-z0-9](/.*)?$), and StartMatchingJob models only jobId (JobId, pattern ^[a-f0-9]{32}$). What the key under that path must look like is therefore fixed by the recording alone: the fixture step asserts the output object's key by SHAPE (the recorded value's generated segments — the workflow-name suffix, the 32-hex jobId and the per-write part-file uuid — are not asserted literally), and the key the emulator lists does not satisfy that shape.

Emulator: the matching run composes exactly one key for the whole output table, '<outputS3Path key prefix>/<workflowName>/<jobId>/success/part-00000-<write-job-uuid>-c000.csv' — on this replay 'output/sim2real-probe-er-wf-f2478a63/0cf5db90e49b47958e4092d368519f52/success/part-00000-058e091d-dd21-4851-8107-88be01f1d1bd-c000.csv' (the workflow name, job id and part uuid in that string are this run's generated values, not requirements; the fixed text is the segment order and the literal segments 'success', 'part-00000' and the '-c000.csv' suffix). The replayed listing therefore serves a 200 whose Contents.Key is a key a client following the recorded output layout never looks under. Hypothesis (not stated by the model or the recording): the diverging part is the invented per-outcome 'success/' folder level and/or the part-file naming, both of which the emulator's own source documents as choices of its own rather than as AWS's layout.

Why: a client that starts a matching job and then reads the job's output table addresses it by the deterministic path AWS writes it under (output path, then workflow, then jobId, then the recorded folder/part naming) — e.g. a GetObject of that key, or a ListObjectsV2 with that prefix, or a Glue/Athena table defined over it. Against the emulator such a read lists or fetches nothing, or finds the object only at an unexpected key, so a pipeline that consumes matched records by path fails even though the job reported SUCCEEDED and the bucket is non-empty.

Fix: the Entity Resolution matching run's output-key composition — the key must be laid out as the recording shows before the object is written through to S3; s3's ListObjectsV2 serializer itself is fine (status, envelope and the other listing members all matched). Re-replay the fixture step below to read the expected key shape back out.

Traces: entityresolution-rule-based-matching-job-writes-matches#task#12 (s3 ListObjectsV2, verdict mismatch, divergence_key service=s3|ListObjectsV2|status=200->200|keys=$.ListBucketResult.Contents.Key).

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture 'entityresolution-rule-based-matching-job-writes-matches', step 'task#12' (s3 ListObjectsV2), verdict=mismatch:

  expected_status 200, actual_status 200
  detail: $.ListBucketResult.Contents.Key: value_mismatch (expected '<shaped-not-asserted>', got 'output/sim2real-probe-er-wf-f2478a63/0cf5db90e49b47958e4092d368519f52/success/part-00000-058e091d-dd21-4851-8107-88be01f1d1bd-c000.csv')

Expected: the listing's Contents.Key is the key AWS writes a SUCCEEDED rule-based matching job's output table under, as the recording's key shape fixes it (its generated segments — workflow-name suffix, 32-hex jobId, part-file uuid — are the only unasserted parts).
Actual: the emulator lists 'output/<workflowName>/<jobId>/success/part-00000-<uuid>-c000.csv', which does not satisfy that shape.

Emulator source composing the key: services/service-com-amazonaws-entityresolution-awsveniceservice/src/state/matching_run.rs:548 (output_key) and :577 (output_part_name), with the 'success' level at :140 (OUTPUT_OUTCOME_FOLDER), 'part-00000' at :144 and '-c000.csv' at :149; it is written through to S3 at :433-441 of the same file. Model citations: smithy_query(shape="JobOutputSource") outputS3Path doc, smithy_query(shape="OutputSource") outputS3Path doc, StartMatchingJob output jobId pattern ^[a-f0-9]{32}$ — none of which states the layout below the path.

Not covered by any open issue: the three existing 's3 ListObjectsV2 ...' issues are about a Firehose-delivered object's ChecksumAlgorithm, an empty bucket after Firehose delivery, and KeyCount 0 for a zero-byte object — none concerns the Entity Resolution output-table key, and no open entityresolution issue covers it either.

## Steps to Reproduce
1. Build and start the emulator from this checkout.
2. Replay fixture 'entityresolution-rule-based-matching-job-writes-matches' from trace set simparity-wire-aws-v1 (replay_wire_corpus()): create the schema mappings, the Glue input table and its objects, create the rule-based MatchingWorkflow with an outputSourceConfig whose outputS3Path is 's3://<bucket>/output', then StartMatchingJob and wait for the job to report SUCCEEDED.
3. At step 'task#12', call s3 ListObjectsV2 on the output bucket.
4. Observe 200 with a single Contents entry whose Key is '<prefix>/<workflowName>/<jobId>/success/part-00000-<uuid>-c000.csv' instead of the key shape the recorded listing carries for the job's output table.
