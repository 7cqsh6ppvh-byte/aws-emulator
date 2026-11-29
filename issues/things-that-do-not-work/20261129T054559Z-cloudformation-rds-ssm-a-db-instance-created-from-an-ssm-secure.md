Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__rds__ssm.rds-ssm-secure-dynamic-reference-misuse-rejected
Issue-Key: cloudformation__rds__ssm.rds-ssm-secure-dynamic-reference-misuse-rejected|run#28|AssertionError|assert initiated[1] == "Resource creation Initiated", (
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# A DB instance created from an ssm-secure dynamic reference skips the "Resource creation Initiated" event and completes without reaching RDS creation

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
Cause 1 of 1: when MasterUserPassword is supplied through a correctly-used {{resolve:ssm-secure:...}} dynamic reference, the AWS::RDS::DBInstance resource's event sequence jumps straight to CREATE_COMPLETE, with no intermediate CREATE_IN_PROGRESS "Resource creation Initiated" event.

AWS: a resource that clears CloudFormation's own template/dynamic-reference gate is then handed to the owning service, and that handoff is recorded as a second event for the logical id: CREATE_IN_PROGRESS with ResourceStatusReason "Resource creation Initiated" (fixed text), followed by the terminal event. Recorded behavior only (ResourceStatusReason is a free-form String): the recording requires the second event of the DB instance to be exactly "Resource creation Initiated", proving the ssm-secure reference resolved and real RDS creation was started.

Emulator: the second event for that resource is already the terminal one (status CREATE_COMPLETE, reason None), so there is no evidence the resource was ever handed to RDS — the dynamic reference is accepted and the resource is reported complete without the creation step the events must show.

Why: a client that waits for "Resource creation Initiated" to know provisioning actually began (deployment progress tooling, gates that distinguish a template-level refusal from a service-level failure) never sees it, and a resource whose secure password may never have reached RDS is reported as successfully created.

Fix: the CloudFormation create path for AWS::RDS::DBInstance with a resolved dynamic reference — it must record the "Resource creation Initiated" event when it hands the resolved properties to RDS (and actually perform that call).

Traces: cloudformation__rds__ssm.rds-ssm-secure-dynamic-reference-misuse-rejected.

## Evidence
rds-ssm-secure-dynamic-reference-misuse-rejected — AssertionError: a correctly-used ssm-secure reference on MasterUserPassword must clear CloudFormation's own gate and reach real RDS creation, got status='CREATE_COMPLETE' reason=None (the second event of the DB instance was expected to be CREATE_IN_PROGRESS / 'Resource creation Initiated').

## Steps to Reproduce
1. PutParameter a SecureString in SSM.
2. CreateStack with an AWS::RDS::DBInstance whose MasterUserPassword is {{resolve:ssm-secure:<name>:<version>}}.
3. DescribeStackEvents and read the events for that logical id oldest-first: the second event must be CREATE_IN_PROGRESS with reason "Resource creation Initiated"; the emulator reports CREATE_COMPLETE with no reason.
