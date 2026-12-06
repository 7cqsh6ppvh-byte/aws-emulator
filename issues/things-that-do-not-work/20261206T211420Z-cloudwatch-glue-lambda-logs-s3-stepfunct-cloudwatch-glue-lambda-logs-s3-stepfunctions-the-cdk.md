Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow-alarm-echoes-one-minute-period
Issue-Key: cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow|verdict#19|AssertionError|raise AssertionError(self._summary(leg, evidence))
Issue-Key: cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow-alarm-echoes-one-minute-period|verdict#19|AssertionError|raise AssertionError(self._summary(leg, evidence))
Issue-Commit: d5c4608db9a92913948a40baac4a356d79d4d0d4

# cloudwatch__glue__lambda__logs__s3__stepfunctions: the CDK ETL workflow's teardown leg fails — the state machine still exists after its stack was deleted

> _Note: this issue was identified against the code base at commit `d5c4608db9a92913948a40baac4a356d79d4d0d4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStateMachine

## Description
Cause 1 of 1: in the long-horizon CDK-bootstrapped Step Functions ETL workflow, eleven of twelve legs pass and the teardown leg fails because the stack's AWS::StepFunctions::StateMachine outlives the stack delete — after `cdk destroy` the state machine is still readable, so the workflow reports "WORKFLOW FAILED at teardown: the state machine still exists after the stack was deleted". Failing check ids: cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow, cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow-alarm-echoes-one-minute-period. Both variants fail at the identical leg with the identical evidence, so they are one cause.

AWS: destroying the stack removes its AWS::StepFunctions::StateMachine via DeleteStateMachine, which the Smithy model (services/service-com-amazonaws-sfn-awsstepfunctions) documents as asynchronous — status goes to DELETING and the machine is deleted once all executions are complete, immediately when none are running. After the stack is deleted, DescribeStateMachine on that ARN is refused with the modeled StateMachineDoesNotExist (Smithy: DescribeStateMachine errors, errorKind client, httpError 400) and the message form "State Machine Does Not Exist: '<stateMachineArn>'" — fixed text plus the ARN taken from the request. A teardown leg that polls for the resource's absence therefore converges.

Emulator: the stack delete completes, but the state machine record is never removed; DescribeStateMachine on it keeps succeeding, so the teardown leg's absence check never holds and the workflow's verdict is: LEGS 11/12 PASS | ... teardown=FAIL / WORKFLOW FAILED at teardown: the state machine still exists after the stack was deleted. The 400 StateMachineDoesNotExist response that the absence check needs is never produced. (The related post-delete reads in the cloudformation__stepfunctions checks show the record resting in status "DELETING".)

Why: a client running the full build/serve/destroy loop of an IaC app cannot complete the destroy half. Repeated deploy/destroy cycles in CI accumulate phantom state machines, name reuse after a destroy is blocked, and any wait-for-absence step (the standard way to confirm a teardown) never returns.

Fix: the Step Functions state-machine delete path and the state it mutates, plus CloudFormation's AWS::StepFunctions::StateMachine delete handler — the DELETING transition must complete and remove the record (at once when no executions remain), and DescribeStateMachine must resolve a removed ARN to StateMachineDoesNotExist (400, "State Machine Does Not Exist: '<arn>'"). The open issue 20261204T043914Z-stepfunctions-deletestatemachine-never-completes-describestatemachine-keeps-answering-200.md reports the same missing terminal transition for a direct DeleteStateMachine; it carries only stepfunctions check ids and does not cover this IaC teardown leg.

Traces: the two cloudwatch__glue__lambda__logs__s3__stepfunctions CDK ETL workflow checks above; both reach teardown with every other leg green.

## Evidence
Expected (AWS): after the CDK app's stack is destroyed, DescribeStateMachine on the ETL state machine's ARN is refused with HTTP 400, Error.Code "StateMachineDoesNotExist", Error.Message "State Machine Does Not Exist: '<stateMachineArn>'", so the teardown leg passes (12/12).

Actual (emulator): the read keeps succeeding and the workflow verdict is:
  AssertionError: LEGS 11/12 PASS | bootstrap=PASS deploy=PASS assets=PASS wiring=PASS logs=PASS metrics=PASS alarm=PASS denial=PASS drift=PASS rebuild=PASS teardown=FAIL toolkit=PASS
  WORKFLOW FAILED at teardown: the state machine still exists after the stack was deleted

Stacks:
  - cdk-bootstrapped-sfn-etl-workflow: run() line 102 -> verdict() line 188
  - cdk-bootstrapped-sfn-etl-workflow-alarm-echoes-one-minute-period: run() line 97 -> verdict() line 183

## Steps to Reproduce
1. Bootstrap and `cdk deploy` the sfn_etl_cdk app (S3 + Glue + Lambda + Logs + CloudWatch alarm + Step Functions state machine); let the workflow run its records through and confirm logs/metrics/alarm legs.
2. `cdk destroy` the stack and wait for the stack delete to settle.
3. Call DescribeStateMachine on the ETL state machine's ARN. AWS refuses it 400 StateMachineDoesNotExist "State Machine Does Not Exist: '<arn>'"; the emulator still answers successfully, so a wait-for-absence loop never completes.
4. Equivalently, replay cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow and cloudwatch__glue__lambda__logs__s3__stepfunctions.cdk-bootstrapped-sfn-etl-workflow-alarm-echoes-one-minute-period.
