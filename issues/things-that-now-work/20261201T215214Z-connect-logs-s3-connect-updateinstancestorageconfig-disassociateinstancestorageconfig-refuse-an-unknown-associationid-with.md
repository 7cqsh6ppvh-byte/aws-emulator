Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connect__logs__s3.storage-config-disassociation-refuses-further-reads
Issue-Key: connect|UpdateInstanceStorageConfig|ResourceNotFoundException
Issue-Commit: d843627bb81931d4a37be761a0cdd89c22d4e694

# connect UpdateInstanceStorageConfig/DisassociateInstanceStorageConfig refuse an unknown AssociationId with the generic 'Resource not found' instead of AWS's 'Storage Config not found'

> _Note: this issue was identified against the code base at commit `d843627bb81931d4a37be761a0cdd89c22d4e694`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateInstanceStorageConfig

## Description
One net-new root cause in the Amazon Connect instance-storage-config refusal path.

Cause 1 of 1: the storage-config lookup failure on UpdateInstanceStorageConfig and DisassociateInstanceStorageConfig reuses the service's generic resource-not-found sentence, so the AssociationId-specific refusal message is lost. Failing check: connect__logs__s3.storage-config-disassociation-refuses-further-reads.

AWS:      Smithy (services/service-com-amazonaws-connect-amazonconnectservice/smithy-model/com-amazonaws-connect-amazonconnectservice.json): UpdateInstanceStorageConfig (POST /instance/{InstanceId}/storage-config/{AssociationId}) and DisassociateInstanceStorageConfig (DELETE, same URI) both model ResourceNotFoundException with @httpError 404, documented "The specified resource was not found." The model does not state the message text, so the message is recorded behavior only: AWS distinguishes the two lookups behind the same URI. Reading the association back — DescribeInstanceStorageConfig (GET, same URI) — is refused 404 ResourceNotFoundException with message "Resource not found", but MUTATING an association the instance does not hold (never associated, or already disassociated) is refused 404 ResourceNotFoundException with message "Storage Config not found". Both messages are entirely FIXED text: neither interpolates the InstanceId, the AssociationId, the ResourceType or any other request or state value, so there is no per-run part to template.

Emulator: for an AssociationId the instance does not hold, UpdateInstanceStorageConfig answers 404 ResourceNotFoundException with message "Resource not found" — the Describe wording — instead of "Storage Config not found". The replay fails on exactly that: `AssertionError: expected message 'Storage Config not found', got 'Resource not found'`. The same single sentence is emitted by DisassociateInstanceStorageConfig for the same lookup (the check asserts "Storage Config not found" there too, but never reached that call because the Update assertion aborted the check first). The Describe leg of the same check, which genuinely wants "Resource not found", passes — so the defect is that all three operations share one message where AWS words the mutating pair differently.

Why:      a client that routes on the refusal text cannot tell "this instance has no such storage configuration" from the generic resource miss. Connect returns the same HTTP status and error code for both, so the message is the only discriminator; retry/branch logic, log-based alerting and generated test fixtures keyed on AWS's "Storage Config not found" all mis-classify the mutation refusal, and a caller exercising the documented disassociate-then-update sequence sees a message AWS never emits for it.

Fix:      the storage-config lookup refusal in the two mutating handlers' validation path — they must raise a storage-config-specific ResourceNotFoundException message rather than the shared service-wide one. Note the instance-level lookup in those same handlers (an InstanceId the account does not hold) is a different resource and keeps the generic sentence; only the association lookup changes.

Traces:   connect__logs__s3.storage-config-disassociation-refuses-further-reads (mismatch). The check creates a CONNECT_MANAGED instance, associates a CALL_RECORDINGS S3 storage config, updates it, disassociates it, confirms Describe is refused "Resource not found", then asserts Update and Disassociate on an unknown (random UUID) AssociationId are refused "Storage Config not found". Supporting file/line citations: services/service-com-amazonaws-connect-amazonconnectservice/src/ops/update_instance_storage_config.rs lines 196-202 and services/service-com-amazonaws-connect-amazonconnectservice/src/ops/disassociate_instance_storage_config.rs lines 214-220 both build the association-miss refusal from crate::state::resource_not_found(), and their own comments state the choice to use "ONE not-found sentence for every resource". No existing open issue covers this: the Connect issues already filed are the UntagResource, GetMetricData and ListIntegrationAssociations stubs, the TagResource reserved-aws-prefix acceptance, and the deleted-instance-id refusal — none touch the instance-storage-config message.

## Evidence
Expected (AWS): UpdateInstanceStorageConfig(InstanceId=<live instance>, AssociationId=<unknown uuid>, ResourceType=CALL_RECORDINGS, StorageConfig={S3...}) -> HTTP 404, Error.Code = "ResourceNotFoundException", Error.Message = "Storage Config not found" (fixed text, no interpolated values). Same for DisassociateInstanceStorageConfig with an unknown AssociationId. DescribeInstanceStorageConfig with an unknown or already-disassociated AssociationId -> HTTP 404, "ResourceNotFoundException", "Resource not found".

Actual (emulator): UpdateInstanceStorageConfig -> HTTP 404, Error.Code = "ResourceNotFoundException" (correct), Error.Message = "Resource not found" (wrong). Replay output:
  File "check_connect__logs__s3_storage_config_disassociation_refuses_further_reads.py", line 207, in run
    expect_error(...)
  AssertionError: expected message 'Storage Config not found', got 'Resource not found'
The error code matched, so only the message diverges. DisassociateInstanceStorageConfig is unreached by the replay but emits the same shared sentence in source.

## Steps to Reproduce
1. connect.create_instance(IdentityManagementType='CONNECT_MANAGED', InstanceAlias=<unique>, InboundCallsEnabled=True, OutboundCallsEnabled=True); poll describe_instance until InstanceStatus == 'ACTIVE'.
2. s3.create_bucket(Bucket=<unique>) in the client's region.
3. connect.associate_instance_storage_config(InstanceId=<id>, ResourceType='CALL_RECORDINGS', StorageConfig={'StorageType':'S3','S3Config':{'BucketName':<bucket>,'BucketPrefix':'recordings'}}) -> AssociationId.
4. connect.disassociate_instance_storage_config(InstanceId=<id>, AssociationId=<AssociationId>, ResourceType='CALL_RECORDINGS').
5. connect.describe_instance_storage_config(InstanceId=<id>, AssociationId=<AssociationId>, ResourceType='CALL_RECORDINGS') -> expect 404 ResourceNotFoundException 'Resource not found' (this leg passes today).
6. connect.update_instance_storage_config(InstanceId=<id>, AssociationId=str(uuid.uuid4()), ResourceType='CALL_RECORDINGS', StorageConfig={'StorageType':'S3','S3Config':{'BucketName':<bucket>,'BucketPrefix':'recordings'}}) -> AWS: 404 ResourceNotFoundException 'Storage Config not found'; emulator: 404 ResourceNotFoundException 'Resource not found'.
7. connect.disassociate_instance_storage_config(InstanceId=<id>, AssociationId=<that same unknown uuid>, ResourceType='CALL_RECORDINGS') -> AWS: 404 ResourceNotFoundException 'Storage Config not found'; emulator emits the same shared 'Resource not found' sentence.
