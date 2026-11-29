Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild.retry-build-account-limit-exceeded-blocked
Issue-Shape-Id: com.amazonaws.codebuild#CodeBuild_20161006
Issue-Key: codebuild.retry-build-account-limit-exceeded-blocked|run#32|AssertionError|assert retried_now["buildStatus"] == "IN_PROGRESS", (
Issue-Commit: 5f2a13023bdab07e8341a01264bf2e15fd5b14aa

# codebuild: a retried build is already SUCCEEDED on the first independent BatchGetBuilds after RetryBuild — no retried build is ever observable IN_PROGRESS (1 cause)

> _Note: this issue was identified against the code base at commit `5f2a13023bdab07e8341a01264bf2e15fd5b14aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RetryBuild

## Description
ONE net-new root cause in the codebuild crate (services/service-com-amazonaws-codebuild-codebuild-20161006). It is the only failing codebuild check of this sweep the suite report does not mark OWNED or ALREADY FILED.

Not a reopen, and not covered by an existing issue: the open issue 20261125T142812Z-codebuild-a-build-advances-only-while-an-api.md describes builds that advance only while an API request is in flight, and the open issue 20261025T014438Z-codebuild-builds-never-execute-so-no-report-or-test-case-flow-is-observable.md describes builds that never execute at all. Neither covers this check, and this run shows those symptoms no longer gate it: in this replay the first build on the project completed SUCCEEDED, a second build with a `sleep 600` buildspec WAS observable IN_PROGRESS across repeated BatchGetBuilds polls, RetryBuild on the saturated project was correctly refused with AccountLimitExceededException and the exact AWS message, ListBuildsForProject showed no extra build, and StopBuild settled the occupying build to STOPPED. Every call in the check answers HTTP 200 or the modelled 400; nothing is refused by an unimplemented operation. The check fails only at the positive control that follows.

Cause 1 of 1: a build whose buildspec runs only instantaneous commands is driven to its terminal state with no elapsed time, so the build RetryBuild just minted is already complete by the time the very next BatchGetBuilds is served.
AWS: Smithy RetryBuild(id: NonEmptyString required, length min 1; idempotencyToken: String) -> {build: Build}; modelled errors AccountLimitExceededException, InvalidInputException, ResourceNotFoundException (all client, httpError 400). Build carries id, buildStatus (StatusType: SUCCEEDED | FAILED | FAULT | TIMED_OUT | IN_PROGRESS | STOPPED), currentPhase (BuildPhaseType: SUBMITTED, QUEUED, PROVISIONING, DOWNLOAD_SOURCE, INSTALL, PRE_BUILD, BUILD, POST_BUILD, UPLOAD_ARTIFACTS, FINALIZING, COMPLETED), buildComplete, startTime ("When the build process started, expressed in Unix time format") and endTime ("When the build process ended, expressed in Unix time format"). RetryBuild mints a NEW build id and returns it IN_PROGRESS, and that build then runs asynchronously of the API through its phase sequence: SUBMITTED/QUEUED/PROVISIONING alone take real wall-clock time on real AWS before any buildspec command runs, so an independent BatchGetBuilds issued immediately after RetryBuild returns reports buildStatus IN_PROGRESS with buildComplete false, and reaches SUCCEEDED only after a later poll. Recorded behavior: the check asserts exactly that ordering — RetryBuild returns IN_PROGRESS, one immediate independent BatchGetBuilds still reads IN_PROGRESS, and a subsequent poll reads SUCCEEDED.
Emulator: RetryBuild itself answers correctly (a new id distinct from the retried build, buildStatus IN_PROGRESS), but the immediately following BatchGetBuilds on that new id already answers buildStatus 'SUCCEEDED'. The whole phase timeline of the retried build is consumed before or inside that single read, with no intermediate instant visible to a client. Hypothesis (neither the model nor the recording states the mechanism): the build's elapsed time is taken from the runtime of its buildspec commands only, so a build whose only command is `echo` is given a zero-length window and settles terminal immediately, with none of the fixed per-phase provisioning time AWS spends.
Why: a client cannot observe or act on a retried build. Anything that waits for a retry to start — a poller that waits for IN_PROGRESS before attaching to logs, a concurrency reconciler that counts running builds, a pipeline step that stops or inspects the build it just retried — sees the build already finished on its first read and either skips its wait entirely or concludes the build was never running. It also makes the retry path indistinguishable from a synchronous no-op, so no caller can rely on RetryBuild's documented asynchronous semantics.
Fix: the build-execution/clock component of the codebuild crate (the module that advances a build's phases and the queue that holds a build while it runs), on the RetryBuild path as well as StartBuild — a newly minted build must stay IN_PROGRESS for the time its phases consume, advanced by a clock independent of request handling, rather than being settled to a terminal buildStatus within the same request or in zero elapsed time.
Traces: codebuild.retry-build-account-limit-exceeded-blocked.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 189/203 passed; per-service line 'codebuild 145/146 (99%) 1 failed'. That one failure is the check below; every other failing codebuild-family check of this sweep is marked OWNED by an existing issue.

[mismatch] codebuild.retry-build-account-limit-exceeded-blocked
check_codebuild_retry_build_account_limit_exceeded_blocked.py, line 100, in run:
  assert retried_now["buildStatus"] == "IN_PROGRESS", (
AssertionError: expected the retried build '<project>:<uuid>' to read back IN_PROGRESS via an independent BatchGetBuilds, got 'SUCCEEDED'

Sequence that passed before it, in the same run (so none of these is the divergence): CreateProject(concurrentBuildLimit=1) returned concurrentBuildLimit 1; StartBuild A (buildspec `echo build-a`) polled to SUCCEEDED; StartBuild B (buildspec `sleep 600`) returned IN_PROGRESS and read back IN_PROGRESS via BatchGetBuilds; RetryBuild(A) while B held the single slot was refused with Error.Code 'AccountLimitExceededException' and the message AWS words for that class — fixed text "Concurrent build limit exceeded. This build project has a limit of <n> concurrent build(s). Start the build again after other builds are complete, or edit project configuration.", where <n> is the project's own concurrentBuildLimit from state (1 here); ListBuildsForProject returned exactly {A, B}; StopBuild(B) settled B to STOPPED; RetryBuild(A) then returned a new build id != A with buildStatus 'IN_PROGRESS'.

The divergence is the next call: BatchGetBuilds(ids=[<retried id>]), issued immediately after that RetryBuild response, returns buildStatus 'SUCCEEDED' (expected 'IN_PROGRESS', buildComplete false, currentPhase in SUBMITTED..UPLOAD_ARTIFACTS). No HTTP status or error code diverges here — the response is a 200 with a prematurely terminal build.

Smithy model consulted: services/service-com-amazonaws-codebuild-codebuild-20161006/smithy-model/com-amazonaws-codebuild-codebuild-20161006.json — RetryBuild(id: NonEmptyString required, length min 1; idempotencyToken) -> {build: Build}, errors AccountLimitExceededException/InvalidInputException/ResourceNotFoundException (client, 400); BatchGetBuilds(ids: BuildIds required, 1..100) -> {builds, buildsNotFound}, error InvalidInputException (client, 400); Build.startTime "When the build process started, expressed in Unix time format", Build.endTime "When the build process ended, expressed in Unix time format".

## Steps to Reproduce
1. Boot the emulator built from this checkout.
2. iam CreateRole trusting codebuild.amazonaws.com; take its ARN.
3. codebuild CreateProject(name=<p>, source={type: NO_SOURCE, buildspec: version 0.2 with build commands [`echo default`]}, artifacts={type: NO_ARTIFACTS}, environment={type: LINUX_CONTAINER, image: aws/codebuild/amazonlinux2-x86_64-standard:5.0, computeType: BUILD_GENERAL1_SMALL}, serviceRole=<role ARN>, logsConfig both DISABLED, concurrentBuildLimit=1).
4. StartBuild(projectName=<p>, buildspecOverride build commands [`echo build-a`]) -> build A; poll BatchGetBuilds until A is SUCCEEDED.
5. StartBuild(projectName=<p>, buildspecOverride build commands [`sleep 600`]) -> build B (holds the single slot); StopBuild(id=B) and poll until B is STOPPED, freeing the slot.
6. RetryBuild(id=A). It returns a new build id with buildStatus IN_PROGRESS.
7. Immediately call BatchGetBuilds(ids=[<new id>]) once. Expect buildStatus 'IN_PROGRESS' with buildComplete false, because provisioning alone outlasts a single call on AWS; observe buildStatus 'SUCCEEDED'.
8. Re-replay codebuild.retry-build-account-limit-exceeded-blocked to confirm the fix.
