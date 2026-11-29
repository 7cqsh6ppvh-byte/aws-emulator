Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__s3.cfn-changeset-template-url-deleted-or-unknown-version-rejected cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected
Issue-Key: cloudformation__s3.cfn-changeset-template-url-deleted-or-unknown-version-rejected|run#10|AssertionError|assert got == ("ValidationError", message), f"{url!r}: expected {message!r}, got {got!r}"
Issue-Key: cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected|_settle#10|AssertionError|assert status == goal, f"stack stopped at {status!r}, expected {goal!r}"
Issue-Commit: aa52de8489007bacfd71d450e4477d34e82cdde5

# cloudformation__s3: 2 net-new causes — an unknown S3 versionId in a change set's TemplateURL is refused with the wrong S3 sentence, and an out-of-enum AWS::S3::Bucket BlockedEncryptionTypes value is accepted so the update reaches UPDATE_COMPLETE

> _Note: this issue was identified against the code base at commit `aa52de8489007bacfd71d450e4477d34e82cdde5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateChangeSet

## Description
This issue reports 2 distinct root causes in the cloudformation service (both exercised against an S3-hosted template / an AWS::S3::Bucket resource), grounded in 2 failing behavioral checks. A fixer must close BOTH before submitting. Neither check was marked OWNED or ALREADY FILED by the replay, and no open issue carries a replay key for either: the open 20261127T225047Z-cloudformation-s3-8-net-new-causes-bucket-property.md and 20261117T143723Z-cloudformation-s3-4-net-new-causes-aws-s3.md describe other AWS::S3::Bucket property causes, and the open 20261110T232635Z / 20261111T003921Z issues about an unsolicited BlockedEncryptionTypes on the CDK staging bucket are about a value the emulator INVENTS on a bucket it creates, not about validating the value a template declares.

Cause 1 of 2 — a change set whose TemplateURL pins a well-formed but unknown S3 versionId is refused with the wrong S3 error sentence.
AWS: recorded behavior only (the CloudFormation Smithy model declares CreateChangeSet's refusal as the service-common ValidationError and says nothing about the template-fetch sentence). Recorded: on a versioned bucket, CreateChangeSet with TemplateURL="<s3-url>?versionId=<unknown>" — a version id that is well formed (same alphabet and length as a live one) but names no version — is refused HTTP 400 with Code ValidationError and Message "S3 error: Access Denied\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html". Fixed text: the whole sentence, including the literal "S3 error: " prefix, the error phrase "Access Denied", the newline and the "For more information check <url>" trailer; there is no variable part — the bucket, key and version id are NOT named. (The neighbouring case in the same check — a key whose current version is a delete marker, refused as "S3 object does not exist. Bucket: <bucket>, Key: <key>. Error: NoSuchKey" — already matches, so only the unknown-version branch diverges.)
Emulator: HTTP 400 ValidationError with Message "S3 error: Invalid version id specified\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html" — the right code and shape, but it reports the S3 error phrase "Invalid version id specified" where AWS reports "Access Denied". AWS's refusal is an authorization verdict (an unknown version is not distinguished from one the caller may not read); the emulator leaks the existence check instead.
Why: a client (and the CDK/CLI wrappers around it) that matches or logs the template-fetch refusal sees a sentence AWS never sends, so an operator cannot tell a permissions problem from a version problem the way AWS presents it, and any error-classification keyed on AWS's wording misroutes this refusal.
Fix: the change-set/stack template fetcher in the cloudformation crate — the branch of the S3 TemplateURL resolver that maps a versioned GetObject failure onto the "S3 error: …" ValidationError sentence; it must answer "Access Denied" for a versionId that resolves to no version, and keep the existing NoSuchKey sentence for a key whose current version is a delete marker.
Traces: cloudformation__s3.cfn-changeset-template-url-deleted-or-unknown-version-rejected.

Cause 2 of 2 — an AWS::S3::Bucket BucketEncryption rule whose BlockedEncryptionTypes.EncryptionType is outside the resource schema's enum is accepted, so the stack update succeeds instead of rolling back.
AWS: recorded behavior only for the resource-schema enum (the S3 Smithy model's wire enum for this member is not the CloudFormation template schema). Recorded: AWS::S3::Bucket BucketEncryption.ServerSideEncryptionConfiguration[].BlockedEncryptionTypes.EncryptionType takes only NONE or SSE-C. An UpdateStack whose only change is that value becoming "SSE-KMS" is refused during template/resource validation BEFORE the bucket resource is touched: the stack settles at UPDATE_ROLLBACK_COMPLETE, DescribeStackEvents shows NO UPDATE_* resource status for the bucket's logical id at all, GetBucketEncryption still reports the previously blocked type, and the following update to the legal value NONE then reaches UPDATE_COMPLETE and applies.
Emulator: the same UpdateStack is accepted — the stack settles at UPDATE_COMPLETE, i.e. the out-of-enum value passes validation and the update is applied rather than rolled back.
Why: a stack that AWS refuses deploys here. A template carrying an illegal blocked-encryption-type is reported as a successful update, so CI that treats UPDATE_COMPLETE as "this template is valid against AWS" ships a template real AWS rejects, and the bucket's encryption posture in the emulator reflects a value no AWS bucket can hold — silently, since no event records a problem.
Fix: the AWS::S3::Bucket resource provider's property validation in the cloudformation crate (the BucketEncryption → ServerSideEncryptionConfiguration → BlockedEncryptionTypes.EncryptionType enum check), applied on create AND update before the resource is mutated, so a violation fails the update at validation time and leaves the resource untouched.
Traces: cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected.

## Evidence
Suite simparity-behavioral-aws-v1, replayed against the emulator booted from this checkout. Overall 2763/3407 passed (81.1%); bootstrap_signal false — cloudformation and s3 answered every call below. Service heading cloudformation__s3: 65/125 (52%), 56 failed; 54 of those were marked OWNED/ALREADY FILED and skipped, leaving the two causes below.

Cause 1 — [mismatch] cloudformation__s3.cfn-changeset-template-url-deleted-or-unknown-version-rejected:
  AssertionError: '<s3-url>/templates/stack.json?versionId=<unknown>': expected 'S3 error: Access Denied\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html', got ('ValidationError', 'S3 error: Invalid version id specified\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html')
  Expected: ('ValidationError', 'S3 error: Access Denied\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html'), and no stack created.
  Actual:   ('ValidationError', 'S3 error: Invalid version id specified\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html').
  The bucket name, key and version id in the run's URL are per-run values; the requirement is the sentence, which names none of them.

Cause 2 — [mismatch] cloudformation__s3.cfn-s3-bucket-blocked-encryption-type-outside-none-and-sse-c-rejected:
  AssertionError: stack stopped at 'UPDATE_COMPLETE', expected 'UPDATE_ROLLBACK_COMPLETE'
  The check had already created the stack with BlockedEncryptionTypes {EncryptionType: [SSE-C]} (CREATE_COMPLETE, GetBucketEncryption reporting ['SSE-C']), then called UpdateStack with the same template carrying 'SSE-KMS'.
  Expected: UPDATE_ROLLBACK_COMPLETE, no UPDATE_* event for the bucket's logical resource, GetBucketEncryption still ['SSE-C'], and a following update to 'NONE' reaching UPDATE_COMPLETE with GetBucketEncryption ['NONE'].
  Actual:   UPDATE_COMPLETE — the out-of-enum value was accepted and applied.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the simparity-behavioral-aws-v1 suite, cloudformation__s3 group.
2. Cause 1 — create a versioned bucket; PutObject a valid template at templates/stack.json (keep its VersionId v1); DeleteObject the key (leaving a delete marker). Call CreateChangeSet with TemplateURL=<https s3 url for that key> and confirm the already-correct refusal ('ValidationError', 'S3 object does not exist. Bucket: <b>, Key: <k>. Error: NoSuchKey'). Then call CreateChangeSet with TemplateURL=<same url>?versionId=<v1 reversed> (well formed, names no version): require ('ValidationError', 'S3 error: Access Denied\nFor more information check http://docs.aws.amazon.com/AmazonS3/latest/API/ErrorResponses.html') and that no stack was created. Finally confirm the control still works: the same URL pinned to ?versionId=v1 creates and executes a change set to CREATE_COMPLETE deploying the old version.
3. Cause 2 — CreateStack with an AWS::S3::Bucket whose Properties.BucketEncryption.ServerSideEncryptionConfiguration is [{ServerSideEncryptionByDefault:{SSEAlgorithm:AES256}, BlockedEncryptionTypes:{EncryptionType:['SSE-C']}}]; wait for CREATE_COMPLETE and confirm GetBucketEncryption reports BlockedEncryptionTypes ['SSE-C']. Call UpdateStack with the same template but 'SSE-KMS': require the stack to settle at UPDATE_ROLLBACK_COMPLETE, DescribeStackEvents to hold no UPDATE_* status for that logical id, and GetBucketEncryption to still report ['SSE-C']. Then UpdateStack with 'NONE' and require UPDATE_COMPLETE with GetBucketEncryption ['NONE'].
4. After the fix, re-replay both check ids in trace_ids end to end.
