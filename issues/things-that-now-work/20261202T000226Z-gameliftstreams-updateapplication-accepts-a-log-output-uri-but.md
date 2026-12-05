Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: gameliftstreams.update-application-log-settings-disable-round-trip
Issue-Shape-Id: com.amazonaws.gameliftstreams#GameLiftStreams
Issue-Key: gameliftstreams.update-application-log-settings-disable-round-trip|_poll#16|AssertionError|raise AssertionError(f"{label}: not reached in {limit_s:.0f}s, last answer {answer!r}")
Issue-Commit: 27d7fe77f882e5e17a45b9b52ec5ee77c98741ff

# gameliftstreams UpdateApplication accepts a log output URI but never writes the gameliftstreams-logs-access-check object into the destination prefix

> _Note: this issue was identified against the code base at commit `27d7fe77f882e5e17a45b9b52ec5ee77c98741ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateApplication

## Description
One net-new root cause in the gameliftstreams application-log-settings path. It is not covered by the open issues 20261127T103056Z-gameliftstreams-8-control-plane-fidelity-defects-6-character.md (control-plane ids/guards), 20261127T120935Z-gameliftstreams-validationexception-bodies-diverge-from-aws-raw-pattern.md (ValidationException body rendering) or 20261129T030513Z-gameliftstreams-exportstreamsessionfiles-2-defects-terminated-session-refusal-message.md (file export), none of which concerns the object the service writes to a log destination it accepted.

Cause 1 of 1: an accepted log destination leaves no access-check object in the destination.
  AWS: Smithy UpdateApplicationInput$ApplicationLogOutputUri — "An Amazon S3 URI to a bucket where you would like Amazon GameLift Streams to save application logs. Required if you specify one or more ApplicationLogPaths" with the note "The log bucket must have permissions that give Amazon GameLift Streams access to write the log files". The model says nothing further about this object, so: recorded behavior only — in the recording, after UpdateApplication accepted ApplicationLogOutputUri=s3://<bucket>/<prefix>, the service proves it can write there by putting exactly one object under that prefix, named by the fixed text "gameliftstreams-logs-access-check" under the prefix the request supplied (i.e. "<prefix>/gameliftstreams-logs-access-check"); listing the destination prefix returns that single key and nothing else. The bucket and prefix are the variable parts, taken from the request's ApplicationLogOutputUri; the object's name is fixed.
  Emulator: the update is accepted (200, and GetApplication reports the stored ApplicationLogPaths and ApplicationLogOutputUri correctly), but nothing is ever written to the destination: ListObjectsV2 under the prefix keeps returning [] for the whole polling budget. The destination evaluation only READS the bucket policy — state/log_destination.rs calls GetBucketPolicy and returns Writable/Unwritable/Unestablished without ever performing the PutObject the service's own documentation says it performs.
  Why: a client or operator that verifies a newly configured log destination is actually writable — the documented way to confirm the bucket permission template took effect — sees an empty prefix and concludes the configuration failed, although the API reports it stored. Tooling keyed on that object (S3 event notifications, lifecycle rules, readiness gates before starting stream sessions, CI that asserts the destination is live) never fires, and the emulator's "accepted" is indistinguishable from a destination it could never write to.
  Fix: the log-destination path reached from the UpdateApplication handler — crate::state::log_destination::log_destination and its caller in ops/update_application.rs — must, when the destination is judged writable, PutObject the access-check marker at "<prefix>/gameliftstreams-logs-access-check" through the same in-process S3 client it already uses for GetBucketPolicy, rather than only reading the policy.
  Traces: gameliftstreams.update-application-log-settings-disable-round-trip.

## Evidence
Check gameliftstreams.update-application-log-settings-disable-round-trip: a bucket holding a one-file build was created with a policy granting gameliftstreams.amazonaws.com s3:GetObject/s3:ListBucket on build/* and s3:PutObject on applogs/*; a READY application was created from s3://<bucket>/build; UpdateApplication(Identifier=<appArn>, Description=..., ApplicationLogPaths=["logs","$HOME/.local/share/sim2real/run.log"], ApplicationLogOutputUri="s3://<bucket>/applogs") was accepted and GetApplication read both members back unchanged.
  expected (AWS): ListObjectsV2(Bucket=<bucket>, Prefix="applogs/") returns exactly ['applogs/gameliftstreams-logs-access-check'].
  actual (emulator): the prefix stays empty for the entire poll — AssertionError: the service's write to the log destination: not reached in 28s, last answer [] (the 28 s is the runner's remaining budget clipping the check's 120 s window; the listing was [] on every pass).
  Code sites: services/service-com-amazonaws-gameliftstreams-gameliftstreams/src/ops/update_application.rs lines 319-337 (the only destination interaction) and src/state/log_destination.rs lines 91-126 (GetBucketPolicy read only, no write).

## Steps to Reproduce
1. CreateBucket <b>; PutObject <b>/build/run.sh; PutBucketPolicy on <b> granting Principal {Service: gameliftstreams.amazonaws.com} s3:GetObject+s3:ListBucket on arn:aws:s3:::<b> and arn:aws:s3:::<b>/build/*, and s3:PutObject on arn:aws:s3:::<b>/applogs/*, each with Condition aws:SourceAccount=<account>.
2. CreateApplication(RuntimeEnvironment={Type:UBUNTU,Version:22_04_LTS}, ExecutablePath="run.sh", ApplicationSourceUri=s3://<b>/build) and poll GetApplication until Status=READY.
3. Call UpdateApplication(Identifier=<appArn>, ApplicationLogPaths=["logs","$HOME/.local/share/sim2real/run.log"], ApplicationLogOutputUri="s3://<b>/applogs"). It returns 200 and GetApplication reports both members.
4. Poll ListObjectsV2(Bucket=<b>, Prefix="applogs/"). Observe it stays empty; AWS places exactly one object, applogs/gameliftstreams-logs-access-check.
