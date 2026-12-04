Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cleanroomsml.ml-configuration-put-replaces-and-delete-clears
Issue-Shape-Id: com.amazonaws.cleanroomsml#AWSStarkControlService
Issue-Key: cleanroomsml.ml-configuration-put-replaces-and-delete-clears|run#27|AssertionError|assert first == {"membershipIdentifier": mid, "defaultOutputLocation": first_location}, (
Issue-Commit: c4c72331ce9afc9cd2664e1343e328cf7b1f8c1c

# cleanroomsml GetMLConfiguration returns createTime/updateTime, which AWS's response body does not carry

> _Note: this issue was identified against the code base at commit `c4c72331ce9afc9cd2664e1343e328cf7b1f8c1c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMLConfiguration

## Description
Cause 1 of 1: GetMLConfiguration serializes two members AWS does not put on the wire, so the response body a client reads back after PutMLConfiguration is not the body AWS returns.

AWS: recorded behavior only. The recorded AWS response for GetMLConfiguration on a membership whose ML configuration was just assigned by PutMLConfiguration carries exactly two members — `membershipIdentifier` (the membership the configuration belongs to) and `defaultOutputLocation` (verbatim the MLOutputConfiguration the last PutMLConfiguration supplied: its `roleArn`, and `destination.s3Destination.s3Uri` only when the put supplied one). HTTP 200, no error. Note the model disagrees with the recording here and the recording governs: Smithy (com.amazonaws.cleanroomsml#GetMLConfiguration, GET /memberships/{membershipIdentifier}/ml-configurations, 200) declares GetMLConfigurationResponse with createTime and updateTime as @required Timestamps (timestampFormat date-time), yet the recorded AWS body contains neither key. Hypothesis: these members are modeled but not emitted by the live service for this resource.

Emulator: the handler builds the output with all four members, always including `create_time` and `update_time` taken from the stored record, so the read after a put answers `{membershipIdentifier, defaultOutputLocation, createTime, updateTime}` — two keys more than AWS. In the failing replay the two extra keys were present and identical to each other (the put's own clock value), while the membership id and the whole defaultOutputLocation (roleArn and s3Destination.s3Uri) matched AWS exactly. No status or error code diverges: the call is a 200 either way.

Why: a client that round-trips the configuration — comparing the read back to what it put, hashing or diffing the body, re-submitting the read result to PutMLConfiguration, or asserting on the exact member set — sees members AWS never sends and concludes the service mutated or enriched its configuration. Any equality check against the put location fails against the emulator while passing against AWS, which is exactly how this check diverges, and tooling that re-feeds a read body into a put is handed members PutMLConfiguration's input shape does not accept.

Fix: the GetMLConfiguration handler/output construction for this service (services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/ops/get_ml_configuration.rs — see Traces for the lines) must stop populating the createTime/updateTime members of the response, so the serialized body carries only membershipIdentifier and defaultOutputLocation as the recording shows; the stored timestamps may stay in state, they must simply not reach the wire.

Traces: behavioral check cleanroomsml.ml-configuration-put-replaces-and-delete-clears fails at its first read-back assertion (`first == {"membershipIdentifier": mid, "defaultOutputLocation": first_location}`). Handler lines that emit the extra members: get_ml_configuration.rs:165-170 (`create_time: ...from(configuration.create_time)`, `update_time: ...from(configuration.update_time)`). The earlier not-found assertion in the same check passed, so only the success-body member set diverges. Related but distinct open issues on this operation's not-found wording: 20261130T214850Z-cleanroomsml-getmlconfiguration-not-found-message-uses-the-generic.md and 20261201T194553Z-cleanroomsml-not-found-refusals-use-the-wrong-sentence.md — neither covers this response-shape divergence.

## Evidence
Check: cleanroomsml.ml-configuration-put-replaces-and-delete-clears (verdict: mismatch).

Expected (AWS, recorded): body == {"membershipIdentifier": <membership id>, "defaultOutputLocation": {"roleArn": <role arn put>, "destination": {"s3Destination": {"s3Uri": <s3 uri put>}}}} — exactly these keys, HTTP 200.

Actual (emulator): AssertionError: expected the read to carry the membership, the first role and its S3 destination, got {'membershipIdentifier': '7281b017-4841-47e3-8d25-54dae5bfbd89', 'defaultOutputLocation': {'destination': {'s3Destination': {'s3Uri': 's3://sim2real-crml-mlcfg-998189175676/ml-output/'}}, 'roleArn': 'arn:aws:iam::000000000000:role/sim2real-crml-mlcfg-a-e28e1dd04703'}, 'createTime': datetime.datetime(2026, 12, 4, 1, 16, 57, 530483, tzinfo=tzlocal()), 'updateTime': datetime.datetime(2026, 12, 4, 1, 16, 57, 530483, tzinfo=tzlocal())}

The membership id, bucket name, role name and timestamps above are this run's values and are not part of the requirement; the requirement is the member SET: `createTime` and `updateTime` are present in the emulator's 200 body and absent from AWS's.

## Steps to Reproduce
1. cleanrooms: CreateCollaboration (creatorMemberAbilities CAN_QUERY, CAN_RECEIVE_RESULTS) then CreateMembership -> membership id MID.
2. iam: CreateRole + PutRolePolicy granting s3:PutObject on a bucket you created; note the role ARN R.
3. cleanroomsml: PutMLConfiguration(membershipIdentifier=MID, defaultOutputLocation={roleArn: R, destination: {s3Destination: {s3Uri: "s3://<bucket>/ml-output/"}}}).
4. cleanroomsml: GetMLConfiguration(membershipIdentifier=MID) and compare the response body (minus ResponseMetadata) with the location put in step 3.
   Expected: the body has exactly membershipIdentifier and defaultOutputLocation.
   Actual: the body additionally carries createTime and updateTime.
