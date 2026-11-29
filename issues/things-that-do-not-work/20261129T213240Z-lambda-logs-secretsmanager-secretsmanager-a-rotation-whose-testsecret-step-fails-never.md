Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__logs__secretsmanager.rotation-with-a-failing-testsecret-step-rejected-and-awscurrent-never-moves
Issue-Key: lambda__logs__secretsmanager.rotation-with-a-failing-testsecret-step-rejected-and-awscurrent-never-moves|run#20|Timeout|time.sleep(5.0)
Issue-Commit: 5017cea16dca06bfe28405f03dafcc775cc5d1cc

# secretsmanager: a rotation whose testSecret step fails never settles — neither the held-back AWSCURRENT nor a terminal rotation state is observable

> _Note: this issue was identified against the code base at commit `5017cea16dca06bfe28405f03dafcc775cc5d1cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RotateSecret

## Description
Cause 1 of 1: a rotation driven against a rotation function that raises in its testSecret step never reaches an observable outcome. Neither the failing arm nor its identically-wired positive control settles, and the check is killed at its 60 s cap without grading.

AWS: RotateSecret(SecretId, ClientRequestToken, RotationLambdaARN / RotationRules, RotateImmediately=true) drives the four-step rotation protocol by invoking the rotation function once per step with an event carrying SecretId, ClientRequestToken and Step, in the order createSecret, setSecret, testSecret, finishSecret. The function stages the new value as a version with VersionStages ['AWSPENDING'] in createSecret, and only finishSecret moves AWSCURRENT onto that version. If the testSecret invocation fails, the protocol stops there: finishSecret is never invoked, the candidate stays staged AWSPENDING, AWSCURRENT stays on the pre-rotation version, and GetSecretValue/DescribeSecret keep reporting that pre-rotation version id and value. The control arm, identical but for the environment variable that makes testSecret raise, completes all four steps and ends with AWSCURRENT on the new version. The observable end state must be reached — the rotation terminates rather than remaining indefinitely in flight.

Emulator: the scenario produces no verdict. Replay detail is `Error: Check timed out after 60.0s`. No post-rotation staging ladder, AWSCURRENT version id or terminal rotation state was observed, so the failing-testSecret contract is entirely unobservable. Hypothesis: the rotation neither runs the step protocol to its stopping point nor settles into any readable state, so the check's polls burn the window; the replay gives no further diagnosis than the timeout.

Why: a client that wires a rotation function with a real testSecret gate relies on a failed test holding the old credential in place and on being able to see that it was held. Here the caller can observe neither the pending candidate nor the unmoved AWSCURRENT nor a finished rotation, so it cannot tell a safely-aborted rotation from one still in flight, and cannot distinguish the failing arm from the healthy control.

Fix: the secretsmanager rotation driver — the component that invokes the rotation function once per Step, stops the protocol when a step invocation fails, and leaves the secret in the readable end state (candidate staged AWSPENDING, AWSCURRENT unmoved) rather than leaving the rotation un-terminated.

Traces: the failing check below. The resolved issues 20261111T030649Z-lambda-logs-secretsmanager-a-rotation-whose-testsecret-step.md, 20261121T053640Z-lambda-logs-secretsmanager-a-rotation-whose-testsecret-step-c89f69.md and 20261113T163938Z-lambda-logs-secretsmanager-an-immediate-rotation-whose-rotation.md covered this same scenario; this failure is a never-settling timeout rather than a refusal, and the replay report does not mark the check as owned, so it is filed fresh with those issues named for cross-reference, alongside the open 20261127T155721Z-lambda-logs-secretsmanager-secretsmanager-rotation-function-invocations-omit-the-rotationtoken-field.md.

## Evidence
Expected (AWS): for the arm whose rotation function raises in testSecret — the function is invoked with Step createSecret, then setSecret, then testSecret (which fails); finishSecret is never invoked; the candidate version remains staged ['AWSPENDING']; GetSecretValue(SecretId) (AWSCURRENT) still returns the pre-rotation version id and value; DescribeSecret's AWSCURRENT version id is unchanged. For the control arm (identical but for FAIL_ON_TEST unset) all four steps run and AWSCURRENT ends on the newly staged version carrying the rotation marker.

Actual (emulator): no outcome is produced for either arm. Replay detail: `Error: Check timed out after 60.0s`. No staging ladder, version id or terminal state was observed.

## Steps to Reproduce
1. CreateRole trusting lambda.amazonaws.com with permission to call secretsmanager GetSecretValue/PutSecretValue/UpdateSecretVersionStage/DescribeSecret.
2. CreateFunction (python3.13) implementing the four-step rotation protocol, honouring a FAIL_ON_TEST environment variable that makes the testSecret step raise; add the lambda permission that lets secretsmanager.amazonaws.com invoke it. Deploy it twice — once with FAIL_ON_TEST=1 (failing arm) and once without (control) — so the two differ only in that variable.
3. CreateSecret for each arm with an initial value.
4. RotateSecret(SecretId, RotationLambdaARN=<arm's function>, RotateImmediately=True, ClientRequestToken=<token>) on each arm.
5. Poll GetSecretValue/DescribeSecret and ListSecretVersionIds: expect the control arm's AWSCURRENT to move onto the rotated value, and the failing arm's AWSCURRENT to stay on the pre-rotation version with the candidate left staged AWSPENDING.
Observed: neither arm reaches any of those states; the check is killed at 60 s with no graded answer.
