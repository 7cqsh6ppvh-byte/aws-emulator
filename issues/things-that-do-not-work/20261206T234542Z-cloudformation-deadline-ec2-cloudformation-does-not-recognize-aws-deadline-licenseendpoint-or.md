Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__deadline__ec2.deploy-deadline-license-endpoint-and-metered-product-round-trip-and-delete cloudformation__deadline__ec2.deploy-deadline-metered-product-unsupported-product-id-rejected-and-rolled-back
Issue-Key: cloudformation__deadline__ec2|CreateStack|ValidationError
Issue-Commit: 5702356b82483e5debf93e9ae4a5331bbb049f60

# CloudFormation does not recognize AWS::Deadline::LicenseEndpoint or AWS::Deadline::MeteredProduct, so CreateStack refuses every Deadline template

> _Note: this issue was identified against the code base at commit `5702356b82483e5debf93e9ae4a5331bbb049f60`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: CloudFormation's resource-type registry has no entry for the AWS Deadline Cloud resource types, so a template that declares them is rejected at template-format validation and no stack is ever created.

AWS: CloudFormation supports the resource types AWS::Deadline::LicenseEndpoint and AWS::Deadline::MeteredProduct (AWS Deadline Cloud is a supported CloudFormation provider namespace, and the deadline service itself is modelled in this repo — Smithy sdkId `deadline`). A CreateStack whose Resources declare only supported types is accepted and answers 200 with a StackId; the stack then settles CREATE_COMPLETE (or, for the negative scenario, reaches a CREATE_FAILED/ROLLBACK_COMPLETE caused by the *resource's own* refusal of an unsupported product id, not by template validation). AWS reserves `ValidationError` + `Template format error: Unrecognized resource types: [...]` for types it genuinely does not support; the bracketed list is the only variable part and is filled from the template's unsupported type names.

Emulator: CreateStack answers HTTP 400 `ValidationError` with message `Template format error: Unrecognized resource types: [AWS::Deadline::LicenseEndpoint, AWS::Deadline::MeteredProduct]` (and `[AWS::Deadline::LicenseEndpoint]` for the second template, which declares only that one). The fixed text is `Template format error: Unrecognized resource types: ` and the bracketed list is the request's type names — so the wording itself matches AWS; what diverges is that these types are treated as unsupported at all. No stack id is returned, so both checks abort on the very first call and nothing downstream (round trip, Ref/GetAtt, delete, or the unsupported-product-id rollback path) is exercised.

Why: a client that deploys a Deadline Cloud licence endpoint or metered product through CloudFormation — the normal way those resources are provisioned — cannot create the stack at all. There is no workaround short of abandoning CloudFormation for those resources, and the error is indistinguishable from a genuine typo in the template, so the failure reads to the caller as their own template bug.

Fix: the CloudFormation resource-type registry / template validator (the set of resource types CreateStack accepts) plus the create, read, update and delete provisioning handlers for the two AWS::Deadline::* types, which must drive the corresponding deadline-service state.

Traces: cloudformation__deadline__ec2.deploy-deadline-license-endpoint-and-metered-product-round-trip-and-delete (both types); cloudformation__deadline__ec2.deploy-deadline-metered-product-unsupported-product-id-rejected-and-rolled-back (LicenseEndpoint only).

## Evidence
Expected (AWS): CreateStack returns 200 with a StackId; the stack reaches CREATE_COMPLETE for the round-trip template, and for the negative template reaches a rollback whose decisive event names the MeteredProduct's refusal of the unsupported product id.

Actual (emulator): botocore.exceptions.ClientError: An error occurred (ValidationError) when calling the CreateStack operation: Template format error: Unrecognized resource types: [AWS::Deadline::LicenseEndpoint, AWS::Deadline::MeteredProduct]
and, for the second check: ... Unrecognized resource types: [AWS::Deadline::LicenseEndpoint]

Both checks fail on the first CreateStack call, so no further behaviour was observed.

## Steps to Reproduce
1. Build and boot the emulator.
2. Call cloudformation:CreateStack with a template whose Resources contain an `AWS::Deadline::LicenseEndpoint` (VpcId/SubnetIds/SecurityGroupIds from an EC2 VPC) and an `AWS::Deadline::MeteredProduct` referencing it.
3. Observe HTTP 400 ValidationError `Template format error: Unrecognized resource types: [AWS::Deadline::LicenseEndpoint, AWS::Deadline::MeteredProduct]` instead of a StackId.
4. Repeat with a template declaring only `AWS::Deadline::LicenseEndpoint` plus a MeteredProduct with an unsupported ProductId; the same validation error is returned instead of a stack that rolls back on the product id.
