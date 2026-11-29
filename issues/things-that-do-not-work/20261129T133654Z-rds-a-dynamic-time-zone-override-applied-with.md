Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.time-zone-parameter-changes-now-offset-in-new-session
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.time-zone-parameter-changes-now-offset-in-new-session|_poll#16|Timeout|val = fn()
Issue-Commit: f5318194187b1316bf4ccc4d8db4975366e8906e

# rds: a dynamic time_zone override applied with ApplyMethod=immediate never reaches the served MySQL engine, so a new session's NOW() offset never changes (check times out with no verdict)

> _Note: this issue was identified against the code base at commit `f5318194187b1316bf4ccc4d8db4975366e8906e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ModifyDBParameterGroup

## Description
ONE net-new root cause in the rds emulator, surfaced by the behavioral suite. It is the only failing rds check in this replay that is neither OWNED by an open issue nor blocked by an unimplemented scaffold stub.

=== Cause 1 of 1: a dynamic parameter override (time_zone) applied with ApplyMethod=immediate never becomes observable — neither as a user parameter the control plane reports nor as the session time zone of the served MySQL engine ===

AWS: Smithy rds (com.amazonaws.rds#AmazonRDSv19) ModifyDBParameterGroup takes DBParameterGroupName (required) and Parameters (required, ParametersList of Parameter{ParameterName, ParameterValue, ApplyMethod}); ApplyMethod is documented as "Indicates when to apply parameter updates" and models only DBParameterGroupNotFoundFault (404 DBParameterGroupNotFound) and InvalidDBParameterGroupStateFault (400 InvalidDBParameterGroupState) — the success path is recorded behavior only. For a parameter whose DescribeEngineDefaultParameters ApplyType is 'dynamic' (time_zone in the mysql8.x families), ModifyDBParameterGroup with ApplyMethod='immediate' returns 200 and two things then hold: (1) DescribeDBParameters(DBParameterGroupName=<group>, Source='user') reports that ParameterName with the submitted ParameterValue verbatim, and (2) the change propagates to every DB instance associated with the group WITHOUT a reboot, so a brand-new session on the instance's endpoint reads the new global time zone — SELECT TIMEDIFF(NOW(), UTC_TIMESTAMP()) in a NEW session returns the new zone's UTC offset (e.g. 05:00:00 for 'Asia/Karachi'), while a session that was already open when the change was made keeps the offset it connected with, because MySQL copies the global time_zone into the session variable at connect time (MySQL time-zone support: a session's time_zone is initialized from the global value and is not re-read mid-session).

Emulator: the check reaches no assertion at all — the replay reports only 'Error: Check timed out after 60.0s'. The flow it is blocked in is: DescribeDBEngineVersions(DefaultOnly) + DescribeEngineDefaultParameters (asserting time_zone ApplyType='dynamic'), CreateDBParameterGroup, CreateDBInstance(Engine=mysql, that parameter group), poll to 'available', open a native MySQL session, ModifyDBParameterGroup(time_zone=<zone>, ApplyMethod=immediate), then two BOUNDED polls — 120s for DescribeDBParameters(Source='user') to report time_zone=<zone>, and 180s for a brand-new session's TIMEDIFF(NOW(), UTC_TIMESTAMP()) to equal the new zone's offset — around a 10s window asserting the pre-existing session's offset is unchanged. Every other step in that flow is a prompt request/response, and sibling rds mysql data-plane checks provision and dial an instance well inside the same 60s budget, so the run is consumed by one of those two convergence polls never being satisfied. Hypothesis (not a finding): the dynamic override is either not recorded as a 'user'-source parameter by DescribeDBParameters or, more likely, never pushed into the served engine, so the engine's global/session time zone stays at its creation default forever and the 180s poll runs out.

Why: a client cannot change any dynamic engine parameter and observe it. Setting time_zone (or any ApplyMethod=immediate parameter) through a custom parameter group is the documented, reboot-free way to configure an RDS engine; against this emulator the control-plane call appears to succeed while the engine behaviour never follows, so application code and IaC that configure engine behaviour this way are silently unconfigured — timestamps, and anything else a dynamic parameter governs, keep the default. Worse, there is no error to key on: the client sees a 200 and a never-converging instance.

Fix: ModifyDBParameterGroup's handler and the parameter-group state it writes in services/service-com-amazonaws-rds-amazonrdsv19 (recording the override as Source='user' so DescribeDBParameters reports it), plus the propagation path from an associated parameter group to the running engine served for that DB instance — an ApplyMethod='immediate' change to a dynamic parameter must take effect on the served engine without a reboot, must be picked up by sessions opened after the change, and must NOT retroactively alter a session opened before it. Related open issue 20261121T105515Z-rds-5-net-new-behavioral-causes-aurora-cluster.md concerns ModifyDBParameterGroup VALIDATION (an unknown parameter and case-sensitive enum values) and does not carry this check's replay key or this propagation cause.

Traces: rds.time-zone-parameter-changes-now-offset-in-new-session.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 (this replay): 621/752 passed; service rds 356/438 with 82 failures, of which 81 are OWNED by open issues or blocked by unimplemented stubs (ModifyDBProxyEndpoint, DeleteDBProxyEndpoint) and one is this cause.

[mismatch] rds.time-zone-parameter-changes-now-offset-in-new-session
  Error: Check timed out after 60.0s — no assertion reached, so the emulator produced no verdict for the behaviour at all.

Expected (AWS): after ModifyDBParameterGroup(DBParameterGroupName=<group>, Parameters=[{ParameterName='time_zone', ParameterValue='<Olson zone>', ApplyMethod='immediate'}]) on the group attached to an available mysql instance —
  * DescribeDBParameters(DBParameterGroupName=<group>, Source='user') reports time_zone with that exact value (echoed verbatim);
  * a session opened AFTER the change reads SELECT TIMEDIFF(NOW(), UTC_TIMESTAMP()) as that zone's UTC offset (e.g. 05:00:00 for 'Asia/Karachi');
  * a session opened BEFORE the change keeps reading its original offset, both during the 10s steady window and after the change has propagated.
The zone, the offset, the group/instance names and the port are the check's request values, not part of the requirement — the requirement is that the override is reported as a user parameter and that it changes new sessions' offset while leaving an already-open session's offset alone.

Actual (emulator): neither convergence is observable inside the check's bounded waits (120s for the user parameter, 180s for the new session's offset); the check is killed by the 60s replay budget before any assertion runs. No error code or status is returned by the control-plane call — it is accepted and then has no effect.

## Steps to Reproduce
Boot the emulator from this checkout and replay suite simparity-behavioral-aws-v1, check rds.time-zone-parameter-changes-now-offset-in-new-session.

Manually:
1. DescribeDBEngineVersions(Engine='mysql', DefaultOnly=true) -> note EngineVersion and DBParameterGroupFamily; DescribeEngineDefaultParameters(DBParameterGroupFamily=<family>) and confirm time_zone has ApplyType='dynamic'.
2. CreateDBParameterGroup(DBParameterGroupName=<pg>, DBParameterGroupFamily=<family>).
3. CreateDBInstance(Engine='mysql', EngineVersion=<version>, DBInstanceClass=<orderable burstable class>, AllocatedStorage=20, DBName=<db>, MasterUsername/MasterUserPassword, DBParameterGroupName=<pg>, PubliclyAccessible=false, a DB subnet group and a security group admitting the client on 3306); poll DescribeDBInstances until DBInstanceStatus='available'.
4. Open a MySQL session on the published Endpoint.Address/Port and record SELECT TIMEDIFF(NOW(), UTC_TIMESTAMP()).
5. ModifyDBParameterGroup(DBParameterGroupName=<pg>, Parameters=[{ParameterName='time_zone', ParameterValue='Asia/Karachi', ApplyMethod='immediate'}]).
6. Poll DescribeDBParameters(DBParameterGroupName=<pg>, Source='user') for time_zone — expect 'Asia/Karachi'; observe it is not reported.
7. Open a NEW session and run SELECT TIMEDIFF(NOW(), UTC_TIMESTAMP()) — expect 05:00:00; observe the pre-change offset forever. Re-read the same statement on the session from step 4 — it must still return the original offset.
