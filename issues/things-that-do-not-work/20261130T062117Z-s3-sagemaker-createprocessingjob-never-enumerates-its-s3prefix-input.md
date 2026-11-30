Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__sagemaker.sagemaker-processing-job-missing-s3-list-permission-negative
Issue-Key: s3__sagemaker.sagemaker-processing-job-missing-s3-list-permission-negative|_create_processing_job_with_retry#11|Timeout|time.sleep(5)
Issue-Commit: deab19be3503a9749b5c3a564ef899dfa5aa6ba8

# s3__sagemaker: CreateProcessingJob never enumerates its S3Prefix input with the execution role — a role without s3:ListBucket is not refused with the ValidationException naming the S3 URL and the denied s3:ListBucket, and the positive-control job never reaches Completed

> _Note: this issue was identified against the code base at commit `deab19be3503a9749b5c3a564ef899dfa5aa6ba8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateProcessingJob

## Description
Cause 1 of 1: the SageMaker processing-job input-permission scenario reaches no verdict. CreateProcessingJob with an execution role that can s3:GetObject but NOT s3:ListBucket the bucket behind its S3Prefix input is not refused at all, and the otherwise-identical positive-control job never settles Completed, so the run consumes its whole 60 s budget without an answer. Failing check id: s3__sagemaker.sagemaker-processing-job-missing-s3-list-permission-negative.

AWS: Smithy (com.amazonaws.sagemaker#SageMaker) models CreateProcessingJob with required ProcessingJobName (@length 1..63, @pattern ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$), ProcessingResources, AppSpecification and RoleArn (@length 20..2048, @pattern ^arn:aws[a-z\-]*:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$), plus ProcessingInputs (@length 0..10) and ProcessingOutputConfig; its modeled errors are only ResourceInUse(400), ResourceLimitExceeded(400) and ResourceNotFound(400). The refusal below is therefore recorded behavior only: SageMaker enumerates an S3Input of S3DataType=S3Prefix with the execution role at CreateProcessingJob time, so the control-plane call itself is refused 400 ValidationException with the message 'No S3 objects found under S3 URL "s3://<input-bucket>/<prefix>/" given in input data source. Please ensure that the bucket exists in the selected region (<region>), that objects exist under that S3 prefix, and that the role "<role-arn>" has "s3:ListBucket" permissions on bucket "<input-bucket>". Error message from S3: User: arn:aws:sts::<account>:assumed-role/<role-name>/AnalyticsValidation is not authorized to perform: s3:ListBucket on resource: "arn:aws:s3:::<input-bucket>" because no identity-based policy allows the s3:ListBucket action'. Everything outside the angle brackets is fixed text — including the literal session name AnalyticsValidation and the sts assumed-role form — and the bracketed parts are taken from the request and from the resolved account/region: the S3 URL and bucket from the ProcessingInput's S3Uri, the region from the endpoint, the role ARN and bare role name from RoleArn, the account from the caller. No processing job is created and nothing is written under the output prefix. The positive control — the same request with an additional s3:ListBucket Allow on the input bucket — is accepted and the job reaches ProcessingJobStatus=Completed, having copied the input object byte-for-byte to the declared S3 output prefix.

Emulator: neither half is answered. The replay ends with "Error: Check timed out after 60.0s": no ValidationException is raised for the ListBucket-denied role (so the control-plane call is not refused at all), and the accepted positive-control job never reaches a terminal ProcessingJobStatus, so the wait for Completed is what burns the budget.

Why: a client that relies on the synchronous input-permission check gets neither the refusal nor a completed job. A least-privilege rollout cannot discover that its execution role is missing s3:ListBucket — the mis-scoped job is accepted (or hangs) instead of being rejected with the sentence that names the exact bucket, role and action to grant — and a pipeline that waits on the job's terminal status never proceeds.

Fix: the CreateProcessingJob handler's input-channel validation (resolve each S3Input of S3DataType=S3Prefix against S3 using the execution role and raise the ValidationException above when the enumeration is denied, creating no job), and the processing-job execution/state path that must drive an accepted job to a terminal ProcessingJobStatus and publish its declared S3 output.

Traces: s3__sagemaker.sagemaker-processing-job-missing-s3-list-permission-negative.

Related already-open issues, which the replay report does NOT record as owning this check and which do not cover it: 20261024T160943Z-sagemaker-runs-no-job-work-processing-pipeline-step.md covers processing/pipeline/tuning executions never running, and 20261126T213548Z-s3-sagemaker-2-net-new-causes-a-bin.md covers two entrypoint-shell failures of processing jobs; neither carries the input-enumeration refusal this check grades.

## Evidence
Failing check (replay against the emulator built from this checkout):

[mismatch] s3__sagemaker.sagemaker-processing-job-missing-s3-list-permission-negative
  Error: Check timed out after 60.0s

No status code, error code or message was produced inside the budget.

Expected (as the check grades it):
  error == ('ValidationException', 'No S3 objects found under S3 URL "s3://<bucket_in_neg>/input/" given in input data source. Please ensure that the bucket exists in the selected region (<region>), that objects exist under that S3 prefix, and that the role "<role_neg_arn>" has "s3:ListBucket" permissions on bucket "<bucket_in_neg>". Error message from S3: User: arn:aws:sts::<account>:assumed-role/<role_neg_name>/AnalyticsValidation is not authorized to perform: s3:ListBucket on resource: "arn:aws:s3:::<bucket_in_neg>" because no identity-based policy allows the s3:ListBucket action')
  then DescribeProcessingJob(positive control)['ProcessingJobStatus'] == 'Completed', GetObject(bucket_out_pos, 'output/data.txt') == b'positive-control-input', and ListObjectsV2(bucket_out_neg, Prefix='output/') empty.

Actual: no refusal and no terminal job status — the run times out. The bucket names, role names/ARNs, account id and region in the expected message are per-run request/state values that fill the template; the requirement is the ValidationException code and the fixed wording around them (including the fixed AnalyticsValidation session name), that no job is created for the denied role, and that the ListBucket-bearing control job completes and writes its output object.

## Steps to Reproduce
1. Create four S3 buckets (two input, two output) and PutObject 'input/data.txt' into each input bucket.
2. Create two IAM roles trusting sagemaker.amazonaws.com with CloudWatch Logs permissions, differing only in their S3 policy:
   - positive: s3:GetObject on arn:aws:s3:::<in>/*, s3:ListBucket on arn:aws:s3:::<in>, s3:PutObject on arn:aws:s3:::<out>/*, s3:ListBucket on arn:aws:s3:::<out>.
   - negative: the same WITHOUT s3:ListBucket on the input bucket.
3. CreateProcessingJob with the positive role, AppSpecification pointing at the Region's AWS-owned sagemaker-scikit-learn image, ProcessingInputs=[{InputName:'input-1', S3Input:{S3Uri:'s3://<in>/input/', LocalPath:'/opt/ml/processing/input', S3DataType:'S3Prefix', S3InputMode:'File', S3DataDistributionType:'FullyReplicated'}}], ProcessingOutputConfig with S3Output S3Uri 's3://<out>/output/' and an entrypoint that copies input/data.txt to the output path.
4. CreateProcessingJob with the negative role and the equivalent inputs/outputs. AWS refuses this call synchronously with 400 ValidationException and the 'No S3 objects found under S3 URL ... has "s3:ListBucket" permissions on bucket ...' sentence; the emulator raises nothing.
5. Poll DescribeProcessingJob for the positive job until terminal: AWS reaches Completed and GetObject on 's3://<out>/output/data.txt' returns the input bytes; the emulator never reaches a terminal status inside the budget.
6. ListObjectsV2 under the negative job's output prefix: must be empty.
7. Re-replay to confirm: s3__sagemaker.sagemaker-processing-job-missing-s3-list-permission-negative.
