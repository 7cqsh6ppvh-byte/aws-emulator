Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__synthetics.cfn-synthetics-canary-properties-and-getatt-read-back-then-resources-removed-on-delete cloudformation__synthetics.cfn-synthetics-group-duplicate-name-rejected-leaving-the-original
Issue-Key: cloudformation__synthetics.cfn-synthetics-canary-properties-and-getatt-read-back-then-resources-removed-on-delete|run#18|AssertionError|assert got == want and want["State"] == "READY", f"GetCanary {got!r}, expected {want!r}"
Issue-Key: cloudformation__synthetics.cfn-synthetics-group-duplicate-name-rejected-leaving-the-original|run#15|AssertionError|assert rows == _REJECTED, f"VALIDATION_ERROR rows {rows!r}, expected {_REJECTED!r}"
Issue-Commit: 55d07398abe58481f2ca297a72acc65ba284e769

# cloudformation__synthetics: 3 net-new causes — GetCanary keeps the s3:// scheme in ArtifactS3Location and echoes rate(0 minute) instead of rate(0 hour), and a duplicate AWS::Synthetics::Group name produces no NAME_CONFLICT_VALIDATION row

> _Note: this issue was identified against the code base at commit `55d07398abe58481f2ca297a72acc65ba284e769`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCanary

## Description
3 net-new causes on the CloudFormation-driven Synthetics surface. The two open synthetics issues (20261030T142023Z DescribeRuntimeVersions, 20261103T072339Z DisassociateResource) cover neither read-back field nor the name-conflict row.

Cause 1 of 3: GetCanary returns ArtifactS3Location with the s3:// scheme the template supplied.
AWS: recorded behavior only — the template declares `ArtifactS3Location: s3://<bucket>`, and Synthetics stores the location without the `s3://` scheme and without a trailing slash, so GetCanary (Smithy: synthetics GetCanary, GET /canary/{Name}, output Canary.ArtifactS3Location, documented as "The location in Amazon S3 where Synthetics stores artifacts") answers `<bucket>` (bucket, plus any key prefix). The requirement is the normalization, not one run's bucket name.
Emulator: GetCanary answers `s3://<bucket>` — the declared value verbatim.
Why: a client that feeds Canary.ArtifactS3Location back into an S3 call, or splits it into bucket and prefix, gets `s3:` as the bucket; comparisons against the value Synthetics stores fail.
Fix: the CreateCanary/UpdateCanary input normalization in the synthetics state (strip the s3:// scheme and any trailing slash when the artifact location is stored), so every read-back serializes AWS's form. Related but distinct from the resolved 20261022T105146Z-synthetics-createcanary-input-validation-incomplete-... (that one is about refusing a malformed location, not normalizing a valid one).

Cause 2 of 3: a run-once canary's Schedule.Expression is echoed as the declared rate(0 minute) rather than stored as rate(0 hour).
AWS: Smithy (synthetics CanaryScheduleOutput.Expression) documents `rate(0 minute)` and `rate(0 hour)` as the one special "run only once when started" value; the recording shows Synthetics storing that zero rate canonically, so a canary created with `rate(0 minute)` reads back as `rate(0 hour)`.
Emulator: GetCanary answers `rate(0 minute)`, the declared spelling.
Why: a client that compares the live schedule with the canonical value, or that round-trips the read-back expression into UpdateCanary, sees a schedule AWS would have rewritten; drift detection on the schedule reports a difference that AWS does not have.
Fix: the canary schedule normalization in the synthetics state (map the zero rate to its canonical `rate(0 hour)` form on create/update), which GetCanary and DescribeCanaries then serialize.

Cause 3 of 3: a stack whose AWS::Synthetics::Group name is already held records no name-conflict validation event.
AWS: recorded behavior only — a second stack creating an AWS::Synthetics::Group under a name Synthetics already holds fails CloudFormation's name-conflict validation: the stack ends ROLLBACK_COMPLETE and DescribeEvents returns one OperationEvents row with EventType VALIDATION_ERROR, LogicalResourceId `Group`, ValidationName `NAME_CONFLICT_VALIDATION`, ValidationStatus `FAILED`, ValidationFailureMode `FAIL`, ValidationPath `/Resources/Group` and ValidationStatusReason `Resource of type 'AWS::Synthetics::Group' with identifier '<name>' already exists.` Fixed text: the whole sentence apart from the quoted type and identifier; variable part: the group name from the request. The first stack's group is left untouched (same Id, Arn, CreatedTime and Tags).
Emulator: the second stack does roll back, but DescribeEvents returns no VALIDATION_ERROR row at all (the graded row list is empty), so the name conflict is never reported as a validation event with its reason, name or path.
Why: a client (and the console) that reads OperationEvents to learn why a stack rolled back gets no diagnosis for a duplicate custom-named resource, and tooling that keys on ValidationName NAME_CONFLICT_VALIDATION never fires.
Fix: CloudFormation's pre-provision name-conflict validation for custom-named resources and the OperationEvents (DescribeEvents) emitter that must record the VALIDATION_ERROR row for AWS::Synthetics::Group.

Traces: cloudformation__synthetics.cfn-synthetics-canary-properties-and-getatt-read-back-then-resources-removed-on-delete (causes 1 and 2), cloudformation__synthetics.cfn-synthetics-group-duplicate-name-rejected-leaving-the-original (cause 3).

## Evidence
Causes 1 and 2 — check cfn-synthetics-canary-properties-and-getatt-read-back-then-resources-removed-on-delete: `AssertionError: GetCanary {... 'ArtifactS3Location': 's3://<bucket>', 'Schedule': 'rate(0 minute)' ...}, expected {... 'ArtifactS3Location': '<bucket>', 'Schedule': 'rate(0 hour)' ...}`; every other graded field (Id, State READY, ExecutionRoleArn, Handler, RuntimeVersion, ProvisionedResourceCleanup) matched.
Cause 3 — check cfn-synthetics-group-duplicate-name-rejected-leaving-the-original: `AssertionError: VALIDATION_ERROR rows [], expected [('Group', 'NAME_CONFLICT_VALIDATION', 'FAILED', 'FAIL', "Resource of type 'AWS::Synthetics::Group' with identifier '<name>' already exists.", '/Resources/Group')]`. Bucket, role, canary and group names and the uuid Id are per-run fillers.

## Steps to Reproduce
Causes 1 and 2: CreateStack (CAPABILITY_NAMED_IAM) with an S3 bucket, a Lambda-trust IAM role and an AWS::Synthetics::Canary whose Properties are Code{Handler: index.handler, Script}, ArtifactS3Location `s3://<bucket>`, Schedule{Expression: 'rate(0 minute)'}, RuntimeVersion syn-nodejs-puppeteer-9.0, StartCanaryAfterCreation false, ProvisionedResourceCleanup AUTOMATIC; after CREATE_COMPLETE call synthetics GetCanary and read Canary.ArtifactS3Location and Canary.Schedule.Expression.
Cause 3: deploy one stack containing an AWS::Synthetics::Group named <name>; deploy a second stack with the same template; after the second stack reaches ROLLBACK_COMPLETE call cloudformation DescribeEvents (OperationEvents) for it and look for the EventType VALIDATION_ERROR row.
