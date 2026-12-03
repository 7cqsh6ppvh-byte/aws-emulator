Issue-Source: trace-sweep-divergence
Issue-Trace: datasync-azure-blob-location-update
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: datasync-azure-blob-location-update datasync-s3-enhanced-task-verify-mode-lifecycle
Issue-Shape-Id: com.amazonaws.datasync#FmrsService
Issue-Key: datasync|DescribeLocationAzureBlob|2xx->2xx|$.AccessTier
Issue-Key: datasync|DescribeLocationAzureBlob|2xx->2xx|$.CreationTime
Issue-Key: datasync|DescribeLocationAzureBlob|2xx->2xx|$.LocationUri
Issue-Key: datasync|DescribeLocationAzureBlob|2xx->2xx|$.ManagedSecretConfig.SecretArn
Issue-Key: datasync|DescribeLocationAzureBlob|2xx->2xx|$.AuthenticationType
Issue-Key: datasync|DescribeLocationAzureBlob|2xx->2xx|$.ManagedSecretConfig
Issue-Key: datasync|DescribeTask|2xx->2xx|$.CreationTime
Issue-Related: 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md
Issue-Commit: 0fe04ee0963d1471235c742b1c66ed96c148a0f1

# DataSync location and task read-backs are stale and mis-shaped after an update (6 causes)

> _Note: this issue was identified against the code base at commit `0fe04ee0963d1471235c742b1c66ed96c148a0f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLocationAzureBlob

## Description
SIX root causes on the successful (HTTP 200) read-back surface: an update to an Azure Blob location never reaches the stored location, the managed-secret ARN the describe reports is not shaped like a Secrets Manager secret ARN, every Time member is serialized at host-clock precision, the POSIX/SMB metadata Options of an object-store-to-object-store task are reported at their file-system defaults instead of NONE, a renamed ENHANCED task reads back under its old name, and the two always-present network-interface lists are omitted. Status is 200 on both sides in all six — the divergence is in the body. Model consulted: services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json (UpdateLocationAzureBlob input Subdirectory/AuthenticationType/SasConfiguration/FederatedIdentity/BlobType/AccessTier/AgentArns/CmkSecretConfig/CustomSecretConfig with an EMPTY output; DescribeLocationAzureBlob output LocationUri/AuthenticationType/BlobType/AccessTier/AgentArns/CreationTime:Time/ManagedSecretConfig; DescribeTask output Name/Options/CreationTime:Time/SourceNetworkInterfaceArns/DestinationNetworkInterfaceArns; the SecretArn pattern's secretsmanager ARN form). Host names, container paths, generated ids, task names and clock values quoted below are the recordings' request/state values filling a template, never requirements.

=== Cause 1 of 6: UpdateLocationAzureBlob's edits never reach the stored location, so every later describe reports the location as created ===
AWS: UpdateLocationAzureBlob modifies the stored Azure Blob transfer location (empty output), and the next DescribeLocationAzureBlob reports the NEW configuration: the new Subdirectory as the trailing path of LocationUri, the new AccessTier, the new AuthenticationType, and — when the new authentication type carries no DataSync-held credential (AuthenticationType NONE, i.e. no SasConfiguration) — NO ManagedSecretConfig member at all, because there is no managed secret left to report.
Emulator: the read-back is the creation-time configuration throughout. After an update that set AccessTier=COOL and a new Subdirectory: $.AccessTier 'HOT' (the created value) where 'COOL' was set, and $.LocationUri still ending in the created subdirectory ('.../backups/nightly/') instead of the updated one ('.../backups/weekly/'). After a second update that switched authentication off: $.AuthenticationType 'SAS' where 'NONE' was set, and $.ManagedSecretConfig still present ({'SecretArn': ...}) where the recording has no such member. The reason is in this checkout: src/ops/update_location_azure_blob.rs line 182 still returns crate::scaffolded::Scaffolded::not_implemented("UpdateLocationAzureBlob"), so no edit is ever stored and the describe can only report what the create wrote.
Why: a client reconfigures a location and reads it back to confirm — the documented pattern for re-pointing a location at another container path, changing its access tier or rotating off a SAS token. Against the emulator the location keeps its old configuration while reporting success, so a transfer runs against the wrong container path/tier, and a client that believes it removed a credential still sees one attached.
Fix: implement the UpdateLocationAzureBlob handler over crate::state::AzureBlobLocationConfig (state.rs lines 369-380) — apply Subdirectory (into container_url), AuthenticationType, BlobType, AccessTier, AgentArns and the secret configuration to the stored location, and clear the held managed secret when the new authentication type carries no credential (state::carries_credential already encodes that question), refusing an ARN that resolves to no location with this service's existing location-not-found wording.
Traces: datasync-azure-blob-location-update#task#3 (AccessTier, LocationUri) and datasync-azure-blob-location-update#task#7 (AuthenticationType, ManagedSecretConfig, AccessTier, LocationUri).

=== Cause 2 of 6: the DataSync-managed secret ARN is not shaped like a Secrets Manager secret ARN ===
AWS: ManagedSecretConfig.SecretArn addresses a secret in Secrets Manager, whose ARN form is arn:<partition>:secretsmanager:<region>:<account>:secret:<name>-<6 random characters> — Secrets Manager appends a six-character random suffix to the name in every secret ARN it hands out, and that suffix is part of the ARN clients parse and pass back. The fixture asserts this member BY SHAPE ('<shaped-not-asserted>') precisely so no per-run id is required; the emulator's value fails that shape.
Emulator: 'arn:aws:secretsmanager:<region>:<account>:secret:datasync-<17 hex digits>' — state::mint_managed_secret_arn (state.rs lines 946-955) formats the secret name from a monotonic counter and appends no suffix, so the resource segment has the wrong form however the counter happens to land.
Why: a client that resolves the reported ARN against Secrets Manager, or that strips the documented six-character suffix to recover the secret's name, gets a malformed identifier — and the emulator's own Secrets Manager surface cannot be handed an ARN of a form it would never mint.
Fix: the managed-secret ARN minting in the service state (state::mint_managed_secret_arn) — mint the secret name DataSync uses and append a six-character suffix, so every location that reports a managed secret reports a well-shaped secret ARN.
Traces: datasync-azure-blob-location-update#task#3 ($.ManagedSecretConfig.SecretArn).

=== Cause 3 of 6: every Time member is serialized at raw host-clock precision ===
AWS: the modelled Time members — DescribeLocationAzureBlob.CreationTime and DescribeTask.CreationTime here — serialize under awsJson1_1 as epoch seconds at millisecond granularity. Both fixtures assert these members by shape ('<shaped-not-asserted>'), so no wall-clock value is being required: the divergence is the FORM of the number.
Emulator: the value is the raw f64 host clock with sub-millisecond (microsecond) fractional digits — $.CreationTime reported as e.g. 1795920640.2700317 / 1795920687.299689 (seven fractional digits) — produced by crate::state::as_timestamp (state.rs lines 1351-1356: DateTime::from_secs_f64 of the full duration since the epoch), which every Time projection in this service shares.
Why: a client that formats or compares an epoch-seconds timestamp assuming at most millisecond precision mis-renders or truncates the value, and round-tripping it through a client that re-serializes at millisecond granularity no longer equals what the service reported.
Fix: the shared timestamp conversion in the service state (state::as_timestamp) — emit the granularity DataSync reports, so every operation's Time members (location CreationTime, task CreationTime, and the execution timestamps) are shaped alike.
Traces: datasync-azure-blob-location-update#task#3, datasync-azure-blob-location-update#task#7, datasync-s3-enhanced-task-verify-mode-lifecycle#task#7, datasync-s3-enhanced-task-verify-mode-lifecycle#task#12.

=== Cause 4 of 6: a task between two object stores reports its POSIX/SMB metadata Options at file-system defaults instead of NONE ===
AWS: Options.Uid, Options.Gid and Options.PosixPermissions name POSIX file ownership and mode, and Options.SecurityDescriptorCopyFlags names components of an SMB security descriptor — none of which an S3-to-S3 transfer has at either end (and which an ENHANCED mode task does not carry). DescribeTask on such a task reports all four as 'NONE', which is what the recording shows for the enhanced S3-to-S3 task both before and after it is updated.
Emulator: DescribeTask reports the file-system defaults instead — $.Options.Uid 'INT_VALUE', $.Options.Gid 'INT_VALUE', $.Options.PosixPermissions 'PRESERVE', $.Options.SecurityDescriptorCopyFlags 'OWNER_DACL' (expected 'NONE' for each). The service already holds the right reading for an EXECUTION — crate::state::applied_options (state.rs lines 1736-1760) resolves exactly these four members to NONE when neither end is a file system and the pair does not carry SMB security descriptors — but CreateTask stores, and DescribeTask reports, the unresolved configured options (create_task.rs line 299 stores `options`; the describe projects them verbatim).
Why: a client reads back Options to learn what the task will actually do with metadata. Against the emulator a task between two object stores claims it preserves POSIX ownership, permissions and an SMB owner/DACL that cannot exist at either end, so the configuration a client reports or asserts on is not the one any run can apply.
Fix: the task-read projection (and the options CreateTask stores) in the DescribeTask handler/state — resolve the metadata members against the kinds of the task's two locations the way state::applied_options already does for an execution, so a task read reports NONE for metadata neither end carries.
Traces: datasync-s3-enhanced-task-verify-mode-lifecycle#task#7 (cluster also covers task#9) and datasync-s3-enhanced-task-verify-mode-lifecycle#task#12.

=== Cause 5 of 6: a renamed ENHANCED task reads back under its pre-update name ===
AWS: UpdateTask applies the Name it is given to the stored task, and the next DescribeTask reports the NEW name.
Emulator: DescribeTask after the rename still reports the name the task was created with ($.Name value_mismatch: expected the renamed value, got the created one). src/ops/update_task.rs is still an unimplemented scaffold, so the edit is accepted and dropped.
Why: a client that renames a task and then reads it back — or lists tasks by name — never sees the change, so a provisioner that reconciles on name loops or reports drift that it cannot clear.
Fix: the UpdateTask handler and the task state it writes (apply Name and every other supplied member to the stored task). NOTE: the same root cause is described for other fixtures in the open issues named below, but the replay records THIS cluster as owned by nothing, so the enhanced-task rename must be re-replayed before it is called closed.
Traces: datasync-s3-enhanced-task-verify-mode-lifecycle#task#12.

=== Cause 6 of 6: DescribeTask omits SourceNetworkInterfaceArns and DestinationNetworkInterfaceArns instead of serializing them empty ===
AWS: DescribeTask always serializes both network-interface list members; a task with no network interfaces (an agentless S3-to-S3 transfer) reports them as EMPTY arrays, not as absent members.
Emulator: both are absent from the body ($.SourceNetworkInterfaceArns and $.DestinationNetworkInterfaceArns: missing, expected []) — the task-read serializer skips unset/empty collections.
Why: SDKs surface an omitted list as null/None rather than an empty list, so client code that iterates or measures either member — safe against AWS, where it is always present — fails against the emulator, and a task with no interfaces is indistinguishable from one whose interfaces failed to load.
Fix: the DescribeTask serializer — emit both list members unconditionally, as empty arrays when the task holds no interfaces (the same treatment DescribeTaskExecution already gives Includes/Excludes at describe_task_execution.rs lines 319-324). NOTE: as with Cause 5, the identical defect is described in the open issues below for other fixtures while these two clusters are owned by nothing, so re-replay the enhanced-task fixture before closing.
Traces: datasync-s3-enhanced-task-verify-mode-lifecycle#task#7, datasync-s3-enhanced-task-verify-mode-lifecycle#task#12.

Related open issues, none of which the replay records as owning any cluster above: 20261029T180920Z-datasync-task-reads-never-settle-to-available-omit.md (task Status settlement, the omitted interface lists and discarded Options for the basic-mode fixtures, UpdateTask persistence) and 20261124T074558Z-datasync-task-read-back-diverges-updatetask-edits-dropped.md (the execution timestamps' shape and UpdateTask edits) overlap Causes 3, 5 and 6 in DESCRIPTION but carry different replay keys; the UpdateLocationAzureBlob and UpdateTask scaffolds' 501s are tracked by their own stub issues, which say nothing about these read-back bodies.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (emulator_up=true, score_pct=83.5, steps_total=194, steps_passed=162, steps_mismatched=32, divergence_count=14). Four verdict=mismatch clusters, all expected_status 200 / actual_status 200, none carrying stub_path or owned_by:

1) datasync-azure-blob-location-update#task#3, DescribeLocationAzureBlob — Causes 1, 2, 3:
   $.AccessTier: value_mismatch (expected 'COOL', got 'HOT')
   $.LocationUri: value_mismatch (expected the updated subdirectory '.../backups/weekly/', got the created '.../backups/nightly/')
   $.CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795920640.2700317)
   $.ManagedSecretConfig.SecretArn: value_mismatch (expected '<shaped-not-asserted>', got 'arn:aws:secretsmanager:us-west-2:000000000000:secret:datasync-00000000000000001')
   divergence_key: service=datasync|DescribeLocationAzureBlob|status=200->200|keys=$.AccessTier,$.CreationTime,$.LocationUri,$.ManagedSecretConfig.SecretArn

2) datasync-azure-blob-location-update#task#7, DescribeLocationAzureBlob after the authentication update — Causes 1, 3:
   $.AuthenticationType: value_mismatch (expected 'NONE', got 'SAS')
   $.ManagedSecretConfig: unexpected_present (expected None, got {'SecretArn': 'arn:aws:secretsmanager:...:secret:datasync-00000000000000001'})
   $.AccessTier: expected 'COOL', got 'HOT'; $.LocationUri: expected '.../backups/weekly/', got '.../backups/nightly/'
   $.CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795920640.2700317)
   divergence_key: service=datasync|DescribeLocationAzureBlob|status=200->200|keys=$.AccessTier,$.AuthenticationType,$.CreationTime,$.LocationUri,$.ManagedSecretConfig

3) datasync-s3-enhanced-task-verify-mode-lifecycle#task#7, DescribeTask (cluster also covers task#9) — Causes 3, 4, 6:
   $.Options.Uid / $.Options.Gid: expected 'NONE', got 'INT_VALUE'
   $.Options.PosixPermissions: expected 'NONE', got 'PRESERVE'
   $.Options.SecurityDescriptorCopyFlags: expected 'NONE', got 'OWNER_DACL'
   $.SourceNetworkInterfaceArns / $.DestinationNetworkInterfaceArns: missing (expected [])
   $.CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795920687.299689)
   divergence_key: service=datasync|DescribeTask|status=200->200|keys=$.CreationTime,$.DestinationNetworkInterfaceArns,$.Options.Gid,$.Options.PosixPermissions,$.Options.SecurityDescriptorCopyFlags,$.Options.Uid,$.SourceNetworkInterfaceArns

4) datasync-s3-enhanced-task-verify-mode-lifecycle#task#12, DescribeTask after the rename — Causes 3, 4, 5, 6:
   $.Name: value_mismatch (expected the renamed value '...-renamed-...', got the created '...-task-...')
   $.Options.Uid / $.Options.Gid: expected 'NONE', got 'INT_VALUE'; $.Options.PosixPermissions: expected 'NONE', got 'PRESERVE'
   $.Options.SecurityDescriptorCopyFlags: expected 'NONE', got 'OWNER_DACL'
   $.SourceNetworkInterfaceArns / $.DestinationNetworkInterfaceArns: missing (expected [])
   $.CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795920687.299689)
   divergence_key: service=datasync|DescribeTask|status=200->200|keys=$.CreationTime,$.DestinationNetworkInterfaceArns,$.Name,$.Options.Gid,$.Options.PosixPermissions,$.Options.SecurityDescriptorCopyFlags,$.Options.Uid,$.SourceNetworkInterfaceArns

Code read from this checkout: src/ops/update_location_azure_blob.rs:165-183 (handle returns Scaffolded::not_implemented("UpdateLocationAzureBlob")); src/state.rs:367-380 (AzureBlobLocationConfig: container_url, authentication_type, access_tier, secret); src/state.rs:946-955 (mint_managed_secret_arn: 'secret:datasync-<17 hex>', no suffix); src/state.rs:1351-1356 (as_timestamp = DateTime::from_secs_f64 of the full host clock); src/state.rs:1736-1760 (applied_options: Uid/Gid/PosixPermissions/SecurityDescriptorCopyFlags -> NONE when neither end is a file system / the pair carries no SMB descriptors) vs src/ops/create_task.rs:299 (stores the unresolved configured options); src/ops/describe_task_execution.rs:319-324 (the always-serialize treatment the task read's interface lists lack). Model facts from smithy_query on services/service-com-amazonaws-datasync-fmrsservice/smithy-model/com-amazonaws-datasync-fmrsservice.json.

## Steps to Reproduce
Boot the emulator from this checkout and replay the simparity-wire-aws-v1 datasync fixtures.

Cause 1: CreateLocationAzureBlob (SAS authentication, AccessTier HOT, some subdirectory), then UpdateLocationAzureBlob setting AccessTier=COOL and a different Subdirectory, then DescribeLocationAzureBlob. Observe the created AccessTier and subdirectory still reported. Then UpdateLocationAzureBlob setting AuthenticationType=NONE and describe again: observe AuthenticationType still 'SAS' and ManagedSecretConfig still present. Replay: datasync-azure-blob-location-update#task#3 and #task#7

Cause 2: DescribeLocationAzureBlob on a location created with a SAS token. Observe ManagedSecretConfig.SecretArn as ':secret:datasync-<17 hex digits>' — no six-character Secrets Manager suffix. Replay: datasync-azure-blob-location-update#task#3

Cause 3: any DescribeLocationAzureBlob or DescribeTask. Observe CreationTime as epoch seconds with microsecond fractional digits. Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#task#7

Cause 4: create two S3 locations and CreateTask with TaskMode=ENHANCED, then DescribeTask. Observe Options.Uid/Gid 'INT_VALUE', Options.PosixPermissions 'PRESERVE' and Options.SecurityDescriptorCopyFlags 'OWNER_DACL' instead of 'NONE' for a transfer between two object stores. Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#task#7

Cause 5: UpdateTask the same ENHANCED task with a new Name, then DescribeTask. Observe the pre-update Name. Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#task#12

Cause 6: DescribeTask on that agentless task. Observe SourceNetworkInterfaceArns and DestinationNetworkInterfaceArns absent from the body instead of present as []. Replay: datasync-s3-enhanced-task-verify-mode-lifecycle#task#7 and #task#12
