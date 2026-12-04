Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iotwireless.fuota-start-rejected-until-role-can-read-image iotwireless.multicast-session-cancel-ends-running-session
Issue-Shape-Id: com.amazonaws.iotwireless#iotwireless
Issue-Key: iotwireless.fuota-start-rejected-until-role-can-read-image|_start_refusal#19|AssertionError|raise AssertionError(f"StartFuotaTask was accepted with an unreadable image: {result!r}")
Issue-Key: iotwireless.multicast-session-cancel-ends-running-session|_poll_group_status#10|AssertionError|raise AssertionError(
Issue-Commit: f43eec9e709325124127682c0bd530a0a6baef05

# iotwireless session scheduling: StartFuotaTask accepts an unreadable firmware image, and a scheduled multicast session never opens (Status stuck at Session_Waiting)

> _Note: this issue was identified against the code base at commit `f43eec9e709325124127682c0bd530a0a6baef05`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartFuotaTask

## Description
Two net-new root causes in iotwireless session scheduling, both now reachable because the date-time body-timestamp parse defect is no longer firing. 2 causes; both must be closed.

NOTE on related open issues: 20261128T053754Z-iotwireless-refuses-timestampformat-date-time-body-timestamps-startmulticastgroupsession.md covers only the request-DESERIALIZATION of LoRaWAN.StartTime / LoRaWAN.SessionStartTime (400 ValidationException "invalid timestamp: failed to parse int"). Both causes below are past that point — the emulator now accepts the date-time body and answers 204 — so they are separate handler/state defects that issue does not cover. The replay keys of the two checks below are not carried by any open issue.

Cause 1 of 2: StartFuotaTask does not verify that the task's FirmwareUpdateRole can read the task's FirmwareUpdateImage, so a task whose role has no S3 access is scheduled instead of refused.
AWS: Smithy — StartFuotaTask is PUT /fuota-tasks/{Id}, success 204, input {Id (@httpLabel, required, FuotaTaskId len 0..256), LoRaWAN (LoRaWANStartFuotaTask{StartTime, @timestampFormat date-time})}; modeled errors AccessDeniedException 403, ConflictException 409, InternalServerException 500, ResourceNotFoundException 404, ThrottlingException 429, ValidationException 400. The model does not state the image-access rule, so: recorded behavior only — AWS resolves the task's FirmwareUpdateImage (an s3://<bucket>/<key> URI) by assuming FirmwareUpdateRole, and when that role cannot read the object it refuses the start with HTTP 400, error code ValidationException and the message whose FIXED text is "Unable to find S3 bucket and key, " ... " and key " ... " using IAM role " ... ". Please verify the S3 bucket permissions and the trust relationships configured for the role assigned to the FUOTA task." — i.e. exactly "Unable to find S3 bucket and key, <bucket> and key <key> using IAM role <roleArn>. Please verify the S3 bucket permissions and the trust relationships configured for the role assigned to the FUOTA task.", where <bucket> and <key> are the two parts of the task's own FirmwareUpdateImage URI and <roleArn> is its FirmwareUpdateRole; those three are VALUES from state, not part of the template. The refusal leaves the task unscheduled: GetFuotaTask still reports Status "Pending" (FuotaTaskStatus enum: Pending, FuotaSession_Waiting, In_FuotaSession, FuotaDone, Delete_Waiting) and no LoRaWAN.StartTime. Once an s3:ListBucket/s3:GetObject policy is attached to the role, the same StartFuotaTask is accepted (204) and GetFuotaTask reports Status "FuotaSession_Waiting" with LoRaWAN.StartTime equal to the requested instant. AWS also transiently answers a message beginning "Failed to assume role" while the role's trust policy propagates.
Emulator: StartFuotaTask answers HTTP 204 (empty body) for a task whose role grants no S3 read at all, and schedules the session — it never looks at FirmwareUpdateImage or FirmwareUpdateRole. The handler resolves the task, validates only that StartTime is in the future, rejects a second start with ConflictException, then writes the schedule unconditionally.
Why: a client that relies on StartFuotaTask as the gate on firmware readability gets a success for a task that can never transfer anything. The task moves to FuotaSession_Waiting, callers stop checking permissions, and the authoritative ValidationException that tells an operator exactly which bucket/key/role to fix is never emitted — a whole negative class (misconfigured FUOTA role) is silently reclassified as success.
Fix: the StartFuotaTask handler's validation — resolve the task's stored FirmwareUpdateImage s3 URI against the emulator's S3 state under the task's FirmwareUpdateRole (and that role's IAM policy state) BEFORE calling schedule_session, and refuse with the ValidationException above, leaving status and start_time untouched. Order matters: the image-access check must run before the schedule is written, so a refused start does not set Status/StartTime.
Traces: iotwireless.fuota-start-rejected-until-role-can-read-image — AssertionError "StartFuotaTask was accepted with an unreadable image: {'ResponseMetadata': {'HTTPStatusCode': 204, ...}}". Code sites: services/service-com-amazonaws-iotwireless-iotwireless/src/ops/start_fuota_task.rs lines 142-198 (no image/role check anywhere between the 404 lookup and schedule_session), services/service-com-amazonaws-iotwireless-iotwireless/src/state/sessions.rs lines 115-134 (FuotaTask::schedule_session, FUOTA_TASK_STATUS_SESSION_WAITING).

Cause 2 of 2: an accepted multicast session never opens — the group's Status stays "Session_Waiting" forever and never becomes "In_Session".
AWS: Smithy — StartMulticastGroupSession is PUT /multicast-groups/{Id}/session, success 204, input LoRaWAN of LoRaWANMulticastSession{SessionStartTime (@timestampFormat date-time), SessionTimeout, DlDr, DlFreq}; GetMulticastGroup returns Status of MulticastGroupStatus (a free string, max 256 — the lifecycle values are not enumerated in the model). The transition itself is recorded behavior only: a session accepted into the 3-minutes-to-48-hours window leaves the group at Status "Session_Waiting" until its SessionStartTime is reached, and then the group reports Status "In_Session" (observed within up to 180 s of the requested start time, per the multicast downlink scheduling guide); while In_Session, GetMulticastGroupSession reports that session's SessionStartTime and SessionTimeout and SendDataToMulticastGroup is accepted. CancelMulticastGroupSession then returns the group to "Pending" with its own DefaultSessionParameters, which the emulator already does.
Emulator: the group's status is set once, at schedule time, and never again. MulticastGroup::schedule_session writes MULTICAST_GROUP_STATUS_SESSION_WAITING ("Session_Waiting") and the only other transition is cancel_session back to "Pending"; no "In_Session" value exists anywhere in the service's state and nothing compares the stored session's start_time against the clock on a read. GetMulticastGroup therefore reports "Session_Waiting" indefinitely — observed still 'Session_Waiting' 380 s after a start scheduled 200 s ahead.
Why: the entire running-session half of the multicast lifecycle is unobservable. A client that polls GetMulticastGroup for In_Session before transmitting (the documented pattern) blocks forever, and nothing downstream of the session opening — a session read that reports the live SessionStartTime/SessionTimeout, a downlink into a running session, the session expiring at SessionTimeout — can ever be exercised against the emulator.
Fix: the multicast group's state/read path — derive the reported MulticastGroupStatus from the stored session's start_time and session_timeout at read time (Session_Waiting before the start instant, In_Session from the start instant until start+SessionTimeout, back to Pending/no session after it) rather than storing one status at schedule time, and add the In_Session status constant alongside the existing Pending/Session_Waiting ones.
Traces: iotwireless.multicast-session-cancel-ends-running-session — AssertionError "group Status stayed 'Session_Waiting', never 'In_Session' within 380s". Code sites: services/service-com-amazonaws-iotwireless-iotwireless/src/state/sessions.rs lines 17-113 (schedule_session/cancel_session, MULTICAST_GROUP_STATUS_SESSION_WAITING, no In_Session), services/service-com-amazonaws-iotwireless-iotwireless/src/ops/start_multicast_group_session.rs lines 200-213, and the GetMulticastGroup handler that renders Status.

## Evidence
Cause 1 — StartFuotaTask with an unreadable image:
  setup: S3 bucket+key holding the image; IAM role trusting iotwireless.amazonaws.com with NO s3 policy; CreateFuotaTask(FirmwareUpdateImage=s3://<bucket>/<key>, FirmwareUpdateRole=<roleArn>, LoRaWAN={RfRegion: US915}).
  request: StartFuotaTask(Id=<taskId>, LoRaWAN={StartTime: now+50min})
  expected (AWS): HTTP 400, code ValidationException, message "Unable to find S3 bucket and key, <bucket> and key <key> using IAM role <roleArn>. Please verify the S3 bucket permissions and the trust relationships configured for the role assigned to the FUOTA task." (fixed text as quoted; <bucket>, <key>, <roleArn> taken from the task's FirmwareUpdateImage/FirmwareUpdateRole). GetFuotaTask afterwards: Status "Pending", no LoRaWAN.StartTime.
  actual (emulator): HTTP 204 with an empty body ({'ResponseMetadata': {'HTTPStatusCode': 204, 'HTTPHeaders': {'content-type': 'application/json', 'content-length': '2', ...}}}) and the task scheduled (Status FuotaSession_Waiting, LoRaWAN.StartTime set).
  expected after the read policy is attached (AWS and emulator agree): 204, then Status "FuotaSession_Waiting" with LoRaWAN.StartTime == requested instant.

Cause 2 — a multicast session that should be running:
  CreateMulticastGroup(LoRaWAN={RfRegion: US915, DlClass: ClassC}) -> Id
  StartMulticastGroupSession(Id, LoRaWAN={SessionStartTime: now+200s, SessionTimeout: 1024, DlDr: 8, DlFreq: 923300000}) -> 204 (correct)
  GetMulticastGroup(Id) within 30 s: Status "Session_Waiting", LoRaWAN.DefaultSessionParameters {DlDr: 8, DlFreq: 923300000} (correct)
  expected (AWS): once SessionStartTime passes (within 180 s of it), GetMulticastGroup(Id).Status == "In_Session"
  actual (emulator): Status stayed "Session_Waiting" for the whole 380 s budget; "In_Session" is never reported, and no code path in the service can produce it.

Model: StartFuotaTask PUT /fuota-tasks/{Id} code 204, errors include ValidationException(400)/ConflictException(409)/ResourceNotFoundException(404); FuotaTaskStatus enum = [Pending, FuotaSession_Waiting, In_FuotaSession, FuotaDone, Delete_Waiting]; GetMulticastGroup.Status -> MulticastGroupStatus (string, len 0..256); LoRaWANStartFuotaTask.StartTime -> StartTime @timestampFormat date-time.

## Steps to Reproduce
Cause 1 (iotwireless.fuota-start-rejected-until-role-can-read-image):
1. CreateBucket, PutObject s3://<bucket>/images/update.bin.
2. CreateRole with a trust policy allowing iotwireless.amazonaws.com to sts:AssumeRole, and NO inline S3 policy.
3. CreateFuotaTask(Name=..., FirmwareUpdateImage=s3://<bucket>/images/update.bin, FirmwareUpdateRole=<roleArn>, LoRaWAN={RfRegion: US915}) -> note Id.
4. StartFuotaTask(Id=<id>, LoRaWAN={StartTime: now+50 minutes, whole seconds, UTC}). Emulator answers 204; AWS answers 400 ValidationException "Unable to find S3 bucket and key, <bucket> and key images/update.bin using IAM role <roleArn>. Please verify the S3 bucket permissions and the trust relationships configured for the role assigned to the FUOTA task."
5. GetFuotaTask(Id=<id>): emulator reports Status "FuotaSession_Waiting" with LoRaWAN.StartTime set; AWS reports Status "Pending" with no StartTime.
6. PutRolePolicy granting s3:ListBucket on arn:aws:s3:::<bucket> and s3:GetObject on arn:aws:s3:::<bucket>/images/update.bin, then StartFuotaTask again -> 204 and Status "FuotaSession_Waiting" (both agree).

Cause 2 (iotwireless.multicast-session-cancel-ends-running-session):
1. CreateMulticastGroup(Name=..., LoRaWAN={RfRegion: US915, DlClass: ClassC}) -> note Id.
2. StartMulticastGroupSession(Id=<id>, LoRaWAN={SessionStartTime: now+200s (UTC, whole seconds), SessionTimeout: 1024, DlDr: 8, DlFreq: 923300000}) -> 204.
3. Poll GetMulticastGroup(Id=<id>) — Status reads "Session_Waiting" immediately (correct).
4. Keep polling past the start time for up to 380 s: Status never becomes "In_Session"; AWS reports "In_Session" within 180 s of the start time.
5. CancelMulticastGroupSession(Id=<id>) then GetMulticastGroup: returns to "Pending" with the group's own DefaultSessionParameters (this part already matches).
