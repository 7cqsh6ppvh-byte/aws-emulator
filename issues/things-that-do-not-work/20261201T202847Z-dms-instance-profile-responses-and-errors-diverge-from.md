Issue-Source: trace-sweep-divergence
Issue-Trace: instance-profile-and-subnet-group-lifecycle
Issue-Step: task#8
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: instance-profile-and-subnet-group-lifecycle
Issue-Shape-Id: com.amazonaws.databasemigrationservice#AmazonDMSv20160101
Issue-Key: dms|CreateInstanceProfile|2xx->2xx|$.InstanceProfile.InstanceProfileCreationTime
Issue-Key: dms|DescribeInstanceProfiles|2xx->2xx|$.InstanceProfiles[*].InstanceProfileCreationTime
Issue-Key: dms|CreateInstanceProfile|4xx->4xx|$.__type
Issue-Key: dms|CreateInstanceProfile|4xx->4xx|$.message
Issue-Key: dms|DescribeInstanceProfiles|4xx->2xx|$.__type
Issue-Key: dms|DescribeInstanceProfiles|4xx->2xx|$.message
Issue-Key: dms|DescribeInstanceProfiles|4xx->2xx|status
Issue-Commit: 67748de825bc8b357980da42dabaafae6d09346b

# dms instance profile responses and errors diverge from AWS

> _Note: this issue was identified against the code base at commit `67748de825bc8b357980da42dabaafae6d09346b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateInstanceProfile

## Description
The emulator's DMS instance-profile surface diverges from AWS in four distinct ways: the InstanceProfileCreationTime timestamp is serialized in the wrong wire form (on both the create and the describe path), the duplicate-name rejection uses the wrong error shape and message, and a filtered describe that matches nothing returns success instead of the modeled not-found fault. This issue bundles FOUR causes; all four must be fixed before closing.

Cause 1 of 4: CreateInstanceProfile serializes InstanceProfileCreationTime as an epoch number instead of an ISO-8601 date-time string.
AWS: Smithy model services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101 — shape InstanceProfile, member InstanceProfileCreationTime targets Iso8601DateTime and carries @timestampFormat("date-time"), so despite the service's awsJson1_1 default of epoch-seconds this member is serialized as an RFC3339/ISO-8601 string (e.g. "<yyyy-mm-dd>T<hh:mm:ss>.<millis>Z"), which is what the recorded AWS response shows (shape-asserted string).
Emulator: returns $.InstanceProfile.InstanceProfileCreationTime as a bare JSON number of epoch seconds with a fractional part (recorded run showed 1796156786.072 — that run's clock value, not a requirement; the requirement is the ISO-8601 string form of the creation instant).
Why: SDK clients deserialize this member with a date-time parser because the model pins @timestampFormat date-time; a bare number either fails to parse or yields a nonsense instant, so callers cannot read when the profile was created, and any client that renders or compares the creation time breaks.
Fix: the DMS CreateInstanceProfile response serializer / the shared timestamp serialization for members targeting Iso8601DateTime — honor the member's @timestampFormat("date-time") rather than falling back to the protocol's epoch-seconds default.
Traces: instance-profile-and-subnet-group-lifecycle#task#8.

Cause 2 of 4: DescribeInstanceProfiles serializes InstanceProfileCreationTime the same wrong way.
AWS: same model facts as Cause 1 — DescribeInstanceProfiles output member InstanceProfiles is an InstanceProfileList of the same InstanceProfile shape, so $.InstanceProfiles[*].InstanceProfileCreationTime is an ISO-8601 date-time string.
Emulator: returns $.InstanceProfiles[0].InstanceProfileCreationTime as an epoch-seconds number (recorded run: 1796156786.072 — a per-run clock value, not part of the requirement).
Why: the read path is where clients normally observe the field, so listing instance profiles yields an unparsable creation time; a fix applied only to the create path leaves this one diverging.
Fix: the DMS DescribeInstanceProfiles response serializer, or better the shared InstanceProfile structure serializer so both paths agree.
Traces: instance-profile-and-subnet-group-lifecycle#task#9.

Cause 3 of 4: CreateInstanceProfile with an already-used name raises the wrong error shape and message.
AWS: recorded behavior only for the error selection — the model binds ResourceAlreadyExistsFault to CreateInstanceProfile, but the recorded AWS response for a duplicate instance-profile name is HTTP 400 with __type "InvalidParameterValueException" and message "An instance profile with the provided name already exists. Enter a different name." That message is entirely fixed text: it has no variable parts (AWS does not interpolate the name or ARN here).
Emulator: HTTP 400 (status matches) with __type "ResourceAlreadyExistsFault" and message "instance profile <name> already exists as <arn>" (recorded run: "instance profile sim2real-probe-dms-ip-bc9d98d3a1 already exists as arn:aws:dms:us-west-2:000000000000:instance-profile:SOA1DFDGDM2YF3110U9G1P3V5D" — the name and ARN are per-run values; the defect is the wording and the error code, not those values).
Why: clients branch on the error code, and retry/idempotency wrappers around CreateInstanceProfile match InvalidParameterValueException for the name-collision case; receiving ResourceAlreadyExistsFault sends them down a different branch (or into an unhandled-error path), and the non-AWS message text breaks assertions and user-facing surfacing.
Fix: the CreateInstanceProfile handler's duplicate-name validation — emit InvalidParameterValueException carrying AWS's fixed message instead of constructing a ResourceAlreadyExistsFault from emulator state.
Traces: instance-profile-and-subnet-group-lifecycle#task#11.

Cause 4 of 4: DescribeInstanceProfiles returns 200 with an empty list when the filters match nothing, instead of the modeled not-found fault.
AWS: Smithy model binds ResourceNotFoundFault (errorKind client, httpError 400) to DescribeInstanceProfiles, documented "The resource could not be found."; the recorded AWS response for a filter that matches no instance profile is HTTP 400 with __type "ResourceNotFoundFault" and message "DMS can't find Instance Profiles that match the provided filters. Change the filter values, and try again." — all fixed text, no per-request values interpolated.
Emulator: HTTP 200 with no __type and no message (an empty/absent InstanceProfiles result).
Why: a client that deletes a profile and then asserts it is gone, or that resolves a profile by filter, relies on the 400 ResourceNotFoundFault to detect absence; a 200 with an empty list is read as "lookup succeeded", so deletion/absence checks silently pass and error-handling paths are never exercised.
Fix: the DescribeInstanceProfiles handler's filter resolution — when a filter is supplied and selects no instance profile, raise ResourceNotFoundFault (400) with AWS's message instead of returning an empty success body.
Traces: instance-profile-and-subnet-group-lifecycle#task#14 (same cause also at instance-profile-and-subnet-group-lifecycle#task#16).

Note: the open issue 20261128T152946Z-dms-createreplicationsubnetgroup-omits-replicationsubnetgrouparn-from-its-response.md already owns the CreateReplicationSubnetGroup ARN divergence seen in the same fixture; it is not re-filed here.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200):

Cause 1 — instance-profile-and-subnet-group-lifecycle#task#8, CreateInstanceProfile, expected 200 / actual 200:
  $.InstanceProfile.InstanceProfileCreationTime: value_mismatch (expected ISO-8601 date-time string [shape-asserted], got 1796156786.072)

Cause 2 — instance-profile-and-subnet-group-lifecycle#task#9, DescribeInstanceProfiles, expected 200 / actual 200:
  $.InstanceProfiles[0].InstanceProfileCreationTime: value_mismatch (expected ISO-8601 date-time string [shape-asserted], got 1796156786.072)

Cause 3 — instance-profile-and-subnet-group-lifecycle#task#11, CreateInstanceProfile, expected 400 / actual 400:
  $.__type: expected 'InvalidParameterValueException', got 'ResourceAlreadyExistsFault'
  $.message: expected 'An instance profile with the provided name already exists. Enter a different name.', got 'instance profile <name> already exists as <arn>'

Cause 4 — instance-profile-and-subnet-group-lifecycle#task#14 (also task#16), DescribeInstanceProfiles:
  status: expected 400, got 200
  $.__type: expected 'ResourceNotFoundFault', got None
  $.message: expected "DMS can't find Instance Profiles that match the provided filters. Change the filter values, and try again.", got None

Model evidence: InstanceProfile.InstanceProfileCreationTime -> Iso8601DateTime, @timestampFormat "date-time"; DescribeInstanceProfiles errors include ResourceNotFoundFault (client, 400); CreateInstanceProfile errors include ResourceAlreadyExistsFault (client, 400) while AWS actually answers the duplicate-name case with InvalidParameterValueException.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture instance-profile-and-subnet-group-lifecycle from trace set simparity-wire-aws-v1.
2. Cause 1: step task#8 — CreateInstanceProfile with a fresh InstanceProfileName; inspect $.InstanceProfile.InstanceProfileCreationTime. It is a JSON number (epoch seconds) instead of an ISO-8601 date-time string.
3. Cause 2: step task#9 — DescribeInstanceProfiles; inspect $.InstanceProfiles[0].InstanceProfileCreationTime. Same epoch-number form.
4. Cause 3: step task#11 — CreateInstanceProfile again with the SAME InstanceProfileName. Emulator answers 400 ResourceAlreadyExistsFault with a state-derived message; AWS answers 400 InvalidParameterValueException with "An instance profile with the provided name already exists. Enter a different name."
5. Cause 4: steps task#14 and task#16 — DescribeInstanceProfiles with a Filters entry selecting a profile that does not exist. Emulator answers 200 with an empty result; AWS answers 400 ResourceNotFoundFault with "DMS can't find Instance Profiles that match the provided filters. Change the filter values, and try again."
