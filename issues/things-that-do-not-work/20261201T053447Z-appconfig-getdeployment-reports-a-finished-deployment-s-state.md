Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appconfig.start-experiment-run-invalid-treatment-allocation-rejected appconfig.stop-experiment-run-double-stop-conflict
Issue-Shape-Id: com.amazonaws.appconfig#AmazonAppConfig
Issue-Key: appconfig.start-experiment-run-invalid-treatment-allocation-rejected|_poll_until#2|Timeout|time.sleep(interval_s)
Issue-Key: appconfig.stop-experiment-run-double-stop-conflict|_poll_until#2|Timeout|time.sleep(interval_s)
Issue-Commit: 2a5c6010d320bceb6f3bebc95ebf5d499d56ce0f

# appconfig: GetDeployment reports a finished deployment's State as 'COMPLETE', not the 'Complete' the behavioral corpus records, so a poll-until-terminal loop never terminates (2 checks hang out their budget)

> _Note: this issue was identified against the code base at commit `2a5c6010d320bceb6f3bebc95ebf5d499d56ce0f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDeployment

## Description
One root cause, grounded in the two appconfig behavioral checks that are not already owned by an open issue. Both time out at 60.0s without ever reaching their own assertions, and both share exactly one wait the emulator can never satisfy: a bounded poll of GetDeployment until Deployment$State equals the value the recorded service reports for a finished deployment.

Cause 1 of 1: the Deployment$State token GetDeployment serves for a terminated rollout is not the token the behavioral corpus recorded from AWS, so a client waiting for a deployment to finish waits forever (failing checks: appconfig.start-experiment-run-invalid-treatment-allocation-rejected, appconfig.stop-experiment-run-double-stop-conflict).

  AWS: Smithy: GetDeployment GET /applications/{ApplicationId}/environments/{EnvironmentId}/deployments/{DeploymentNumber}, http 200, output shape Deployment; Deployment$State targets com.amazonaws.appconfig#DeploymentState. The model declares no @enumValue for that enum, so it does NOT settle the served casing by itself; what the behavioral recording shows is the requirement here (recorded behavior only). Both failing checks poll GetDeployment(...)["State"] until it equals "Complete" and carry the recorded note "despite the API documentation showing these enums in SCREAMING_SNAKE_CASE (e.g. COMPLETE, READY_FOR_DEPLOYMENT), the actual wire values returned by the service are PascalCase ('Complete', 'ReadyForDeployment') -- confirmed against real AWS". That places Deployment$State in the same casing family as Environment$State, which this emulator already serves CamelCase ('ReadyForDeployment', 'Deploying'). So for a deployment started with a strategy of DeploymentDurationInMinutes=0 / GrowthFactor=100 / FinalBakeTimeInMinutes=0, AWS's GetDeployment reports a terminal State within seconds, and the value is the CamelCase member rendering ('Complete'); the generic requirement is that the token a terminal deployment reports is the one the recorded service serves, for every DeploymentState the service can leave a record in (not just the completed one).
  Emulator: the terminal token is served verbatim from the stored state value, which is the model's member name: services/service-com-amazonaws-appconfig-amazonappconfig/src/state.rs defines DEPLOYMENT_COMPLETE = "COMPLETE" (with DEPLOYMENT_DEPLOYING = "DEPLOYING", DEPLOYMENT_ROLLING_BACK = "ROLLING_BACK", DEPLOYMENT_ROLLED_BACK = "ROLLED_BACK", DEPLOYMENT_REVERTED = "REVERTED"), Deployment::materialize assigns self.state = DEPLOYMENT_COMPLETE once completion falls due, and ops/get_deployment.rs projects `state: Some(deployment.state.clone())` unchanged. The deployment DOES reach its terminal state on time — the sibling environment read settles to 'ReadyForDeployment', which the other appconfig checks in this same replay observe successfully — but the token a client compares against never matches, so the equality poll spins for its whole 60s budget and the harness kills the check ("Check timed out after 60.0s"). Neither check ever reaches its real subject: the StartExperimentRun invalid-treatment-override refusal and the StopExperimentRun double-stop refusal are therefore still unverified behind this hang.
  Why: the standard AppConfig client pattern is StartDeployment then GetDeployment-until-terminal. Against this emulator that loop never observes a terminal deployment: the caller blocks until its own timeout and then reports the deployment as stuck or failed, although the rollout actually finished and the environment is already ready for the next one. Anything gated on "the configuration is live" (test harnesses, CI deploy steps, progressive-rollout tooling, anything that calls StartExperimentRun only after its prerequisite deployment completed) stalls rather than proceeds.
  Fix: the appconfig deployment-state token — the DEPLOYMENT_* constants in services/service-com-amazonaws-appconfig-amazonappconfig/src/state.rs and their verbatim projection in the deployment read/serialization path (ops/get_deployment.rs) — must emit the form the recorded service serves, using the same rule the service already applies to Environment$State rather than reusing the stored member name. CAUTION, conflicting evidence a fixer must reconcile rather than flip blindly: the open wire-corpus issue 20261116T014021Z-appconfig-serves-deployment-state-in-pascalcase-across-the.md asserts the opposite direction (recorded 'DEPLOYING'/'COMPLETE' on StartDeployment/StopDeployment/ListDeployments) and is what the current spelling implements; that issue does not cover these two behavioral checks and does not bind them. Whatever single token is chosen, it must be consistent across GetDeployment, StartDeployment, StopDeployment and ListDeployments, and GetDeployment must report a terminal deployment in the form the corpora record so a poll recognises it.
  Traces: appconfig.start-experiment-run-invalid-treatment-allocation-rejected, appconfig.stop-experiment-run-double-stop-conflict.

## Evidence
Replay of simparity-behavioral-aws-v1: 256/266 passed; 8 of the 10 failures are marked OWNED by existing issues. The two surviving failures are both in service appconfig and both report `Error: Check timed out after 60.0s` with no assertion reached.

Both checks' setup contains, verbatim:
    _poll_until(
        lambda: appconfig.get_deployment(ApplicationId=app_id, EnvironmentId=env_id, DeploymentNumber=deployment["DeploymentNumber"])["State"],
        lambda state: state == "Complete", timeout_s=60.0, interval_s=2.0)
and the recorded note "the actual wire values returned by the service are PascalCase ('Complete', 'ReadyForDeployment') -- confirmed against real AWS. Polling for the documented-but-wrong casing never matches, so both waits below previously burned their *entire* timeout budget on every run".

Expected: GetDeployment's $.State for the finished 0-minute/0-bake deployment is the recorded terminal token ('Complete'), reached within seconds.
Actual: $.State is 'COMPLETE' (state.rs: `pub const DEPLOYMENT_COMPLETE: &str = "COMPLETE";`, set by Deployment::materialize at `self.state = DEPLOYMENT_COMPLETE.to_string();` and serialized unchanged at ops/get_deployment.rs `state: Some(deployment.state.clone())`). The equality never holds, the 60s poll runs to exhaustion and the check is killed at 60.0s.

Corroborating, from the same replay: the emulator's Environment$State IS served CamelCase (state.rs `ENVIRONMENT_READY_FOR_DEPLOYMENT = "ReadyForDeployment"`), and the other appconfig checks that wait on GetEnvironment for 'ReadyForDeployment' pass through that wait and reach their assertions — so the rollout genuinely terminates on time and the divergence is the deployment token alone, not a stuck deployment clock. Application/environment/profile ids, run numbers and timestamps in these runs are per-run values, not requirements.

## Steps to Reproduce
1. CreateApplication, CreateEnvironment, and a hosted (LocationUri="hosted", Type="AWS.AppConfig.FeatureFlags") CreateConfigurationProfile; CreateHostedConfigurationVersion with any JSON feature-flag document.
2. CreateDeploymentStrategy with DeploymentDurationInMinutes=0, GrowthFactor=100, FinalBakeTimeInMinutes=0, ReplicateTo="NONE".
3. StartDeployment of that hosted version with that strategy.
4. Poll GetDeployment for the deployment number until $.State == "Complete" (the value the behavioral corpus records from AWS). Against the emulator the comparison never holds: $.State is 'COMPLETE' and the loop runs until its own timeout, while GetEnvironment for the same environment already reports 'ReadyForDeployment'.
5. Replay appconfig.start-experiment-run-invalid-treatment-allocation-rejected and appconfig.stop-experiment-run-double-stop-conflict: both are killed at 60.0s inside that poll, before their StartExperimentRun / StopExperimentRun refusal assertions run. After the fix both must get past setup so those refusals are actually exercised.
