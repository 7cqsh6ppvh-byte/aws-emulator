Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: aiops__cloudformation.cfn-investigation-group-round-trip-then-invalid-rolearn-rejected
Issue-Key: aiops__cloudformation.cfn-investigation-group-round-trip-then-invalid-rolearn-rejected|run#29|AssertionError|assert bad_reason == _SCHEMA_REJECTION_REASON, (
Issue-Commit: e87d0786ab88cd62102e206e71793d5f73941905

# aiops__cloudformation: a template with ONE schema-invalid property (AWS::AIOps::InvestigationGroup RoleArn below minLength) is refused with "Validation failed with 2 error(s)" instead of AWS's 1 — CloudFormation property validation collects extra errors for a single offending property

> _Note: this issue was identified against the code base at commit `e87d0786ab88cd62102e206e71793d5f73941905`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStackEvents

## Description
One net-new root cause, grounded in the single failing check the suite lists under `aiops__cloudformation`.

Cause 1 of 1: CloudFormation's pre-provisioning property validation of an `AWS::AIOps::InvestigationGroup` whose `RoleArn` is shorter than the resource type's schema minimum collects TWO validation errors where AWS collects ONE, so the stack-level CREATE_FAILED aggregate reason reports the wrong error count N. Failing check id for this cause: aiops__cloudformation.cfn-investigation-group-round-trip-then-invalid-rolearn-rejected.

AWS: a stack whose only defect is one property value the registered resource type's JSON schema rejects is refused before any resource is instantiated, and the refusal is reported on two surfaces. (a) DescribeStackEvents records a CREATE_FAILED event whose LogicalResourceId is the STACK name and whose ResourceStatusReason is the fixed aggregate sentence 'Validation failed with N error(s). Call DescribeEvents to retrieve the full list of issues with resource and property details, resolve each error, then retry the operation.' — every word of that sentence is fixed text; the ONLY variable part is N, the number of validation errors the operation actually collected. For this template N is 1, because exactly one schema rule is violated: the single property `/Resources/InvestigationGroup/Properties/RoleArn` fails the resource type's `minLength: 20` (the value supplied is 8 characters long). The stack then settles ROLLBACK_COMPLETE. (b) The per-error detail lives in DescribeEvents as exactly one VALIDATION_ERROR OperationEvent with ValidationName='PROPERTY_VALIDATION', ValidationStatus='FAILED', ValidationFailureMode='FAIL', ValidationPath='/Resources/<LogicalId>/Properties/<Property>' and ValidationStatusReason '#/<Property>: expected minLength: <schema minimum>, actual: <length of the value supplied>' — fixed text '#/', ': expected minLength: ', ', actual: ', with the JSON pointer and logical id taken from the template, the minimum taken from the resource type's schema and the actual length taken from the submitted value. The CFN resource-type schema is not a Smithy model, so the one-error count and these texts are recorded behavior only; note that the AIOps API model is strictly stricter than the resource schema here — Smithy (aiops): CreateInvestigationGroup.roleArn -> RoleArn @length min 20 max 2048 AND @pattern '^arn:.*$' — and AWS still reports a single error, i.e. CloudFormation's property validation applies the resource type's own schema rules (the length bound), not the service API's constraint set.

Emulator: the stack does settle ROLLBACK_COMPLETE and the stack-level CREATE_FAILED event does carry the aggregate sentence, but with the wrong count: 'Validation failed with 2 error(s). Call DescribeEvents to retrieve the full list of issues with resource and property details, resolve each error, then retry the operation.' where AWS writes 'Validation failed with 1 error(s). ...'. One property violating one schema rule is counted as two validation errors. Hypothesis (neither the resource schema nor the recording states the emulator's internals): the validator is driven by the AIOps Smithy constraints rather than the resource type's schema, so the 8-character value 'tooshort' trips BOTH the @length min 20 and the @pattern '^arn:.*$' rule and is reported as two errors. The check stops on this assertion, so everything downstream of it is unverified and a fixer must confirm it as part of the fix: the DescribeEvents VALIDATION_ERROR rows (exactly one, with ValidationName='PROPERTY_VALIDATION', ValidationStatus='FAILED', ValidationFailureMode='FAIL', reason '#/RoleArn: expected minLength: 20, actual: <len>' and path '/Resources/InvestigationGroup/Properties/RoleArn'), the empty DescribeStackResources for the rejected stack, the absence of the rejected group from ListInvestigationGroups, the untouched positive-control group, and the ResourceNotFoundException 'InvestigationGroup does not exist.' after the control stack is deleted.

Why: a client that classifies a deploy refusal reads the stack-level aggregate reason first and uses N to size and cross-check the per-error list it then fetches with DescribeEvents. Against this emulator N does not agree with the number of real defects in the template or with the number of VALIDATION_ERROR events retrievable afterwards, so CI log scrapers and CDK/SAM-style deploy wrappers report a count of problems the operator cannot reconcile with the template, and anyone asserting on the exact reason sentence (its only variable part) gets a mismatch for a template with a single bad property. The same mis-sourced rule set means properties the resource type's schema permits but the service API constrains differently would be refused — or counted — where AWS accepts them.

Fix: CloudFormation's pre-provisioning property-validation stage and the stack-event writer that renders the aggregate reason — the validation stage must evaluate the registered resource type's schema rules for the offending property and emit exactly one validation error per violated schema rule (here only the length bound), and the writer must render N as the number of errors that stage actually collected and that DescribeEvents will return.

Traces: aiops__cloudformation.cfn-investigation-group-round-trip-then-invalid-rolearn-rejected (assertion at check line 335). Related but NOT covering this: open issue 20261114T222509Z-cloudformation-events-a-stack-rejected-by-pre-provisioning (there the aggregate sentence is absent altogether, replaced by the resource-level text) and open issue 20261112T024755Z-cloudformation-mwaa-a-template-property-that-violates-the (there no property-schema stage runs at all and the handler message is relayed). Here the stage does run and does write the aggregate sentence; only its error count diverges.

## Evidence
Check: aiops__cloudformation.cfn-investigation-group-round-trip-then-invalid-rolearn-rejected (mismatch)

AssertionError at check line 335 (`assert bad_reason == _SCHEMA_REJECTION_REASON`):
  expected CREATE_FAILED reason 'Validation failed with 1 error(s). Call DescribeEvents to retrieve the full list of issues with resource and property details, resolve each error, then retry the operation.',
  got 'Validation failed with 2 error(s). Call DescribeEvents to retrieve the full list of issues with resource and property details, resolve each error, then retry the operation.'

Expected vs actual, for the DescribeStackEvents event whose LogicalResourceId == the stack name and ResourceStatus == CREATE_FAILED:
  expected ResourceStatusReason = 'Validation failed with N error(s). Call DescribeEvents to retrieve the full list of issues with resource and property details, resolve each error, then retry the operation.' with N = 1 (the whole sentence is fixed text; N is the only variable part and equals the number of collected validation errors)
  actual   ResourceStatusReason = the same sentence with N = 2

The template under test declares a single resource, AWS::AIOps::InvestigationGroup, with Properties Name (a per-run generated name), RetentionInDays 30 and RoleArn set to the 8-character string 'tooshort' — one property violating one schema rule (the resource type's RoleArn minLength 20). Stack status ROLLBACK_COMPLETE matched; only the error count in the reason diverges.

What the check asserts next and never reached (unverified, must hold after the fix):
  DescribeEvents(StackName=<StackId>) VALIDATION_ERROR OperationEvents == exactly one row
    (LogicalResourceId='InvestigationGroup', ValidationName='PROPERTY_VALIDATION', ValidationStatus='FAILED',
     ValidationFailureMode='FAIL', ValidationStatusReason='#/RoleArn: expected minLength: 20, actual: <length of the submitted value>',
     ValidationPath='/Resources/InvestigationGroup/Properties/RoleArn')
  DescribeStackResources(StackName=<StackId>)['StackResources'] == []
  ListInvestigationGroups contains no group with the rejected template's Name
  the positive-control group is unchanged, and after DeleteStack GetInvestigationGroup raises ResourceNotFoundException 'InvestigationGroup does not exist.'

Smithy (aiops, services/service-com-amazonaws-aiops-aiops/smithy-model/com-amazonaws-aiops-aiops.json): CreateInvestigationGroup.roleArn -> RoleArn, @length min 20 max 2048, @pattern '^arn:.*$'; name -> StringWithPatternAndLengthLimits @length 1..512; retentionInDays -> Retention @range 7..90. The submitted 'tooshort' violates both the API's length and pattern rules, which is consistent with the emulator counting two errors, while AWS's CloudFormation property validation counts one — the resource type's schema bound. Per-run values in the recording (stack id/name, generated group names, request tokens, the IAM role ARN, timestamps) are not part of the requirement.

## Steps to Reproduce
1. Preconditions: no AIOps investigation group exists in the account (ListInvestigationGroups returns []). Create an IAM role trusted by aiops.amazonaws.com and note its ARN.
2. Positive control (passes today, keep it green): CreateStack with a template declaring one AWS::AIOps::InvestigationGroup { Name: <unique name>, RoleArn: <the role ARN>, RetentionInDays: 30 } and Outputs for Ref, and GetAtt Arn/CreatedBy/CreatedAt/LastModifiedBy/LastModifiedAt, Capabilities=['CAPABILITY_IAM']; wait for CREATE_COMPLETE.
3. CreateStack a second stack with the SAME template shape but RoleArn set to the 8-character string 'tooshort' (shorter than the resource type's minLength 20), Capabilities=['CAPABILITY_IAM'].
4. Poll DescribeStacks(StackName=<StackId>) until terminal: ROLLBACK_COMPLETE (matches today).
5. Page DescribeStackEvents(StackName=<StackId>) and read the ResourceStatusReason of the single CREATE_FAILED event whose LogicalResourceId is the STACK name.
   Expected: 'Validation failed with 1 error(s). Call DescribeEvents to retrieve the full list of issues with resource and property details, resolve each error, then retry the operation.'
   Emulator: the same sentence with '2 error(s)'.
6. Then confirm the rest of the rejection contract (not reached today): DescribeEvents(StackName=<StackId>) returns exactly ONE OperationEvent with EventType='VALIDATION_ERROR' (LogicalResourceId='InvestigationGroup', ValidationName='PROPERTY_VALIDATION', ValidationStatus='FAILED', ValidationFailureMode='FAIL', ValidationStatusReason='#/RoleArn: expected minLength: 20, actual: 8', ValidationPath='/Resources/InvestigationGroup/Properties/RoleArn'); DescribeStackResources(StackName=<StackId>) is empty; ListInvestigationGroups never shows the rejected name; the control group from step 2 is unchanged.
7. DeleteStack the control stack and confirm GetInvestigationGroup(identifier=<its Ref>) raises ResourceNotFoundException 'InvestigationGroup does not exist.'
