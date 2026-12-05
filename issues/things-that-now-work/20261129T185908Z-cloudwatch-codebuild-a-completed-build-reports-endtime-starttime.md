Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__codebuild.build-outcome-splits-succeeded-and-failed-builds-in-the-codebuild-namespace
Issue-Key: cloudwatch__codebuild.build-outcome-splits-succeeded-and-failed-builds-in-the-codebuild-namespace|run#13|AssertionError|assert good_seconds > 0 and bad_seconds > 0, (
Issue-Commit: 5f2a13023bdab07e8341a01264bf2e15fd5b14aa

# cloudwatch__codebuild: a completed build reports endTime == startTime, so its BatchGetBuilds window is zero seconds and AWS/CodeBuild Duration cannot be attributed (1 cause)

> _Note: this issue was identified against the code base at commit `5f2a13023bdab07e8341a01264bf2e15fd5b14aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchGetBuilds

## Description
ONE net-new root cause behind the only failing check of this service grouping. The check is not marked OWNED or ALREADY FILED by the suite report.

Not a reopen, and not covered by an existing issue: the open issue 20261022T172625Z-cloudwatch-codebuild-builds-fault-at-provisioning-so-aws.md describes builds FAULTing at PROVISIONING so per-outcome AWS/CodeBuild metrics cannot be attributed. That symptom is gone in this replay — both builds of this check reached a confirmed terminal outcome (one SUCCEEDED, one FAILED) and both reported startTime and endTime. The check now fails earlier than any CloudWatch call, on the build window itself, which that issue does not describe.

Cause 1 of 1: a build whose buildspec contains only instantaneous commands is recorded with endTime equal to startTime, i.e. a zero-second build window.
AWS: Smithy BatchGetBuilds(ids: BuildIds required, 1..100) -> {builds: Builds, buildsNotFound: BuildIds}, only error InvalidInputException (client, httpError 400). Build.startTime is documented "When the build process started, expressed in Unix time format" and Build.endTime "When the build process ended, expressed in Unix time format"; BuildPhase carries durationInSeconds, "How long, in seconds, between the starting and ending times of the build's phase". A real build is a sequence of phases — SUBMITTED, QUEUED, PROVISIONING, DOWNLOAD_SOURCE, INSTALL, PRE_BUILD, BUILD, POST_BUILD, UPLOAD_ARTIFACTS, FINALIZING, COMPLETED — each of which consumes wall-clock time whatever the buildspec does, so a completed build always satisfies endTime > startTime and (endTime - startTime) is strictly positive even for a buildspec that only runs `echo`. That positive window is what the AWS/CodeBuild Duration metric (Unit Seconds) is published from, so a client can bound the published Duration by the build's own reported window. Recorded behavior: the check derives its Duration ceiling from the two builds' own BatchGetBuilds windows and requires both to be > 0.
Emulator: both completed builds report a window of exactly 0.0 s — the succeeding build (buildspec `echo sim2real-cwcb-success`, `exit 0`) and the failing one (`echo sim2real-cwcb-failure`, `exit 1`) each come back with endTime == startTime. buildStatus, buildComplete and the presence of startTime/endTime are all correct; only the elapsed time is absent. Hypothesis (neither the model nor the recording states the mechanism): the build's window is computed from the runtime of the buildspec's own commands alone, with no time attributed to the phases AWS always spends, so a build with no sleeping command collapses to a single instant.
Why: every duration- and cost-derived client behavior built on CodeBuild breaks. A zero window makes the build look instantaneous, so a client cannot compute build time, cannot sanity-bound or alarm on the AWS/CodeBuild Duration metric (any threshold compares against 0), cannot distinguish a fast build from a build whose timing was never recorded, and cannot tell whether a Duration datapoint published in the wrong unit is wrong, because the ground truth it would check against is 0. It also makes the per-phase durationInSeconds timeline useless for attributing where a build spent its time.
Fix: the build-execution/clock component of the codebuild crate (services/service-com-amazonaws-codebuild-codebuild-20161006) that advances a build's phases and stamps the build's startTime/endTime and each BuildPhase's startTime/endTime/durationInSeconds — a completed build must close with endTime strictly after startTime, with the per-phase times summing into that window, independently of whether its buildspec commands take any time; and the AWS/CodeBuild Duration metric must be published from that same window in Seconds.
Traces: cloudwatch__codebuild.build-outcome-splits-succeeded-and-failed-builds-in-the-codebuild-namespace.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 189/203 passed; per-service line 'cloudwatch__codebuild 0/1 (0%) 1 failed'.

[mismatch] cloudwatch__codebuild.build-outcome-splits-succeeded-and-failed-builds-in-the-codebuild-namespace
check_cloudwatch__codebuild_build_outcome_splits_succeeded_and_failed_builds_in_the_codebuild_namespace.py, line 79, in run:
  assert good_seconds > 0 and bad_seconds > 0, (
AssertionError: CodeBuild reported non-positive build windows (good 0.0s, bad 0.0s); the Duration bound below is derived from those windows and cannot be computed

What passed first, in the same run: CreateProject with source {type: NO_SOURCE, buildspec: build commands [`echo sim2real-cwcb-success`, `exit 0`]}; StartBuild with no override polled via BatchGetBuilds to buildComplete true and buildStatus 'SUCCEEDED'; StartBuild with buildspecOverride (build commands [`echo sim2real-cwcb-failure`, `exit 1`]) polled to buildComplete true and buildStatus 'FAILED'; both builds carry startTime and endTime. Every call answered HTTP 200 — nothing is refused.

The divergence: for both builds, (endTime - startTime).total_seconds() == 0.0. Expected a strictly positive window for any completed build. Because the check's AWS/CodeBuild Duration ceiling is derived from these windows, the later CloudWatch assertions (Duration has a datapoint for ProjectName=<project>, Unit exactly {'Seconds'}, 0 < Maximum <= longest window + 60 s, SucceededBuilds/FailedBuilds each 1, Builds 2, and a ('ProjectName',) dimension set in ListMetrics) were never reached and are not part of this finding.

Smithy model consulted: services/service-com-amazonaws-codebuild-codebuild-20161006/smithy-model/com-amazonaws-codebuild-codebuild-20161006.json — BatchGetBuilds(ids: BuildIds required, 1..100) -> {builds, buildsNotFound}, error InvalidInputException (client, 400); Build.startTime "When the build process started, expressed in Unix time format", Build.endTime "When the build process ended, expressed in Unix time format"; BuildPhase.durationInSeconds "How long, in seconds, between the starting and ending times of the build's phase".

## Steps to Reproduce
1. Boot the emulator built from this checkout.
2. iam CreateRole trusting codebuild.amazonaws.com with an inline policy allowing logs:CreateLogGroup/CreateLogStream/PutLogEvents on arn:aws:logs:<region>:<account>:log-group:/aws/codebuild/*; take its ARN.
3. codebuild CreateProject(name=<p>, source={type: NO_SOURCE, buildspec: {"version":"0.2","phases":{"build":{"commands":["echo sim2real-cwcb-success","exit 0"]}}}}, artifacts={type: NO_ARTIFACTS}, environment={type: LINUX_CONTAINER, image: aws/codebuild/amazonlinux2-x86_64-standard:5.0, computeType: BUILD_GENERAL1_SMALL}, serviceRole=<role ARN>).
4. StartBuild(projectName=<p>); poll BatchGetBuilds(ids=[<id>]) until buildComplete is true (buildStatus SUCCEEDED).
5. StartBuild(projectName=<p>, buildspecOverride={"version":"0.2","phases":{"build":{"commands":["echo sim2real-cwcb-failure","exit 1"]}}}); poll until buildComplete is true (buildStatus FAILED).
6. For each build compute endTime - startTime. Expect a strictly positive number of seconds; observe exactly 0.0 for both.
7. Then check cloudwatch GetMetricStatistics(Namespace='AWS/CodeBuild', MetricName='Duration', Dimensions=[{ProjectName: <p>}], Period=300, Statistics=['Sum','Maximum','SampleCount']): its Maximum must be a positive value in Unit 'Seconds' bounded by that window.
8. Re-replay cloudwatch__codebuild.build-outcome-splits-succeeded-and-failed-builds-in-the-codebuild-namespace to confirm the fix.
