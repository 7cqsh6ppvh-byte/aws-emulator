Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appintegrations__cloudformation__kms__s3.deploy-appintegrations-data-integration-with-kms-and-s3-round-trip-and-delete
Issue-Key: appintegrations__cloudformation__kms__s3.deploy-appintegrations-data-integration-with-kms-and-s3-round-trip-and-delete|run#15|AssertionError|assert listed == [(di_arn, f"S3://{bucket_name}")], f"ListDataIntegrations found {listed!r}"
Issue-Commit: 3f50eea047dbf4caff2c3fe1614b6afa953e19ff

# AWS::AppIntegrations::DataIntegration publishes its ARN as the Ref/physical resource id instead of the DataIntegration Id

> _Note: this issue was identified against the code base at commit `3f50eea047dbf4caff2c3fe1614b6afa953e19ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: the identity CloudFormation publishes for a deployed AWS::AppIntegrations::DataIntegration (its physical resource id, i.e. what `Ref` returns) is the data integration's ARN, where AWS publishes the integration's `Id`.

Failing check: appintegrations__cloudformation__kms__s3.deploy-appintegrations-data-integration-with-kms-and-s3-round-trip-and-delete

AWS: recorded behavior only for the CloudFormation return values — the recording composes the integration's ARN itself out of the stack's `Ref` value, as `arn:<partition>:app-integrations:<region>:<account>:data-integration/<Ref>`, and requires that composed ARN to equal both the `Arn` an independent ListDataIntegrations reports for the same `Name` and the stack's own `Fn::GetAtt <logical-id>.DataIntegrationArn`. So on AWS `Ref` returns the bare `Id` of the integration and NOT its ARN; the ARN is reached only through the `DataIntegrationArn` attribute. The AppIntegrations model agrees on the two values being distinct: Smithy `CreateDataIntegrationResponse$Id` is target `UUID` (pattern `^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$`) while `CreateDataIntegrationResponse$Arn` is target `Arn` (pattern `^arn:aws:...`).

Emulator: the stack reaches CREATE_COMPLETE and AppIntegrations itself holds a correct record (ListDataIntegrations reports an `Arn` of the documented `arn:<partition>:app-integrations:<region>:<account>:data-integration/<uuid>` form and the templated `SourceURI`), but the stack publishes the ARN as the resource's identity. Composing the ARN from the stack's `Ref` output therefore yields a doubled value of the form `arn:<partition>:app-integrations:<region>:<account>:data-integration/arn:<partition>:app-integrations:<region>:<account>:data-integration/<uuid>`, which matches neither the listed `Arn` nor `Fn::GetAtt DataIntegrationArn`, and the check fails on the first comparison of the listing against the Ref-derived ARN.

Why: a client that reads the integration's identity out of the stack — `Ref` in an output, or `!Ref` passed to another resource/parameter that expects the `Id` (for example anything that builds the ARN itself, or stores the id) — gets an ARN. Any value derived from it is malformed, and a `Ref` compared against the `Id` that GetDataIntegration/ListDataIntegrations report never matches, even though both the stack and the integration appear healthy.

Note on lineage: this is not a regression of the refusal filed as 20261109T123922Z-appintegrations-cloudformation-kms-s3-aws-appintegrations-dataintegration-is.md (fixed) — the type is now registered and the deploy does reach CREATE_COMPLETE; what diverges is the identity value the deployed resource publishes. It is also distinct from the open 20261109T123922Z-appintegrations-cloudformation-aws-appintegrations-application-eventintegration-are-not.md, which is about the Application and EventIntegration types not being registered at all.

Fix: the AppIntegrations arm of the CloudFormation provisioner — it sets the created resource's `physical_resource_id` to the `Arn` member of CreateDataIntegration's answer; it must be the `Id` member, with the ARN left to the published `DataIntegrationArn`/conventional ARN attributes, and the type's later calls (update/delete/read, whose `Identifier` label accepts either the id or the ARN) addressed by that id. The type is also listed as service-assigned-identity in the template layer's identity catalogue, which must keep agreeing with whichever member is adopted. File and line citations under Traces.

Traces: failing check appintegrations__cloudformation__kms__s3.deploy-appintegrations-data-integration-with-kms-and-s3-round-trip-and-delete; services/service-com-amazonaws-cloudformation-cloudformation/src/state/provisioner/appintegrations_data_integrations.rs lines 200-225 (`physical_resource_id: Some(arn)`) and the module doc at lines 13-20 asserting the ARN is what `Ref` returns; services/service-com-amazonaws-cloudformation-cloudformation/src/state/template.rs around line 3269 (`identity_is_service_assigned` / published-attribute catalogue entry for the type); services/service-com-amazonaws-appintegrations-amazonappintegrationservice/src/ops/create_data_integration.rs lines 371-427 (the service mints `Id` and `Arn` correctly — the AppIntegrations side is not at fault).

## Evidence
Check: appintegrations__cloudformation__kms__s3.deploy-appintegrations-data-integration-with-kms-and-s3-round-trip-and-delete [mismatch]

The check deploys a stack with an AWS::KMS::Key, an AWS::S3::Bucket and an AWS::AppIntegrations::DataIntegration whose SourceURI is `S3://${DiBucket}`, then compares an independent ListDataIntegrations against the ARN it composes from the stack's `Ref` output:

    di_arn = f"arn:{partition}:app-integrations:{ctx.region}:{ctx.account}:data-integration/{out['DiId']}"   # out['DiId'] = Ref of the DataIntegration
    listed = [(d['Arn'], d['SourceURI']) for d in ListDataIntegrations if d['Name'] == di_name]
    assert listed == [(di_arn, f"S3://{bucket_name}")]

Expected (AWS, from the recording): the single listed entry is `(arn:<partition>:app-integrations:<region>:<account>:data-integration/<Ref>, S3://<bucket-name>)` — i.e. the ARN composed from `Ref` IS the listed ARN, because `Ref` is the integration's `Id`.

Actual (emulator): AssertionError: ListDataIntegrations found [('arn:aws:app-integrations:us-west-2:000000000000:data-integration/d29ad8af-6d1a-4af5-aae6-08022e079d51', 'S3://sim2real-appint-di-bucket-5f5c0dd2b5b6')]

The listed row itself is well formed — the ARN's partition/region/account/resource path and the SourceURI all match the template. The comparison fails because `Ref` returned the ARN rather than the uuid `Id`, so the Ref-derived ARN carries a whole ARN in its resource-id position. (The uuid, bucket name, region and account above are one run's values filling the templates, not requirements.)

No HTTP status or error code diverges here: every call in the leg answered 2xx. The divergence is purely the value published as the resource's identity.

## Steps to Reproduce
1. CreateStack with a template declaring an AWS::KMS::Key, an AWS::S3::Bucket, and an AWS::AppIntegrations::DataIntegration with `Name`, `KmsKey: {Fn::GetAtt: [DiKey, Arn]}` and `SourceURI: {Fn::Sub: 'S3://${DiBucket}'}`, plus outputs `DiId: {Ref: Di}` and `DiArn: {Fn::GetAtt: [Di, DataIntegrationArn]}`.
2. Wait for CREATE_COMPLETE and read DescribeStacks Outputs.
3. Observe that the `Ref` output (`DiId`) is the integration's full ARN `arn:<partition>:app-integrations:<region>:<account>:data-integration/<uuid>` and equals the `DataIntegrationArn` attribute, instead of being the bare `<uuid>` `Id`.
4. Call appintegrations ListDataIntegrations (or GetDataIntegration) and compare: its `Id` is the uuid and its `Arn` is the ARN, so `arn:<partition>:app-integrations:<region>:<account>:data-integration/<DiId>` does not equal the reported `Arn`.
5. Also visible via DescribeStackResources/ListStackResources: the resource's PhysicalResourceId is the ARN.
6. Re-replay the check in trace_ids.
