Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemakerjobruntime.concurrent-failed-rollout-marks-once
Issue-Shape-Id: com.amazonaws.sagemakerjobruntime#AgenticRFTRuntimeService
Issue-Key: sagemakerjobruntime.concurrent-failed-rollout-marks-once|run#13|AssertionError|assert len(accepted) == 1, (
Issue-Commit: efad759bb5040dbc9a13f661d2266ea45eb1507c

# sagemakerjobruntime: CompleteRollout cannot seal a never-sampled trajectory, so N concurrent failed marks are ALL refused instead of exactly one winning

> _Note: this issue was identified against the code base at commit `efad759bb5040dbc9a13f661d2266ea45eb1507c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CompleteRollout

## Description
One root cause in the rollout-lifecycle plane of the AgenticRFT job runtime (CompleteRollout / UpdateReward).

Cause 1 of 1: CompleteRollout with Status=failed on a (JobArn, TrajectoryId) pair that no Sample call ever materialised is refused as a missing resource, so no mark is ever accepted and the single-winner race the operation must arbitrate never has a winner. Failing check ids: sagemakerjobruntime.concurrent-failed-rollout-marks-once.

AWS: Smithy (com.amazonaws.sagemakerjobruntime#AgenticRFTRuntimeService): CompleteRollout, POST /complete-rollout, @idempotent; input CompleteRolloutRequest = JobArn (httpHeader X-Amzn-SageMaker-Job-Arn, @required, @length 1..256, ARN @pattern ^arn:aws[a-z\-]*:sagemaker:...:job/<category>/<name>$), TrajectoryId (@required, @length 1..256), Status (CompletionStatus enum: ready|failed), ClientToken (@idempotencyToken); output CompleteRolloutResponse has NO members; modelled errors ValidationException(400), ConflictException(409), ResourceNotFoundException(404), AccessDeniedException(403), ThrottlingException(429), ServiceQuotaExceededException(402), InternalServiceError(500). The model makes NO captured turn a precondition of sealing: sealing a rollout is what establishes the trajectory's terminal status. Recorded behavior: for a job ARN the control plane minted and a TrajectoryId that was never sampled, the FIRST CompleteRollout is answered HTTP 200 with the empty body; every LATER CompleteRollout for the same pair is refused HTTP 400 ValidationException with Message "Cannot transition trajectory <TrajectoryId> to <requested status> from current status: <stored status>" — fixed text "Cannot transition trajectory " / " to " / " from current status: ", with the trajectory id taken from the request, the target status from the request's Status member (its CompletionStatus wire value, e.g. failed) and the current status from the trajectory's stored lifecycle status; and UpdateReward against that sealed trajectory is refused HTTP 400 ValidationException "Cannot transition trajectory <TrajectoryId> to reward_received from current status: failed" (same template, target status reward_received — note the underscore spelling AWS uses). Because the create-and-seal is one atomic transition on the stored trajectory, N simultaneous identical marks resolve to exactly ONE 200 and N-1 of the 400 transition refusals. Before any mark exists, UpdateReward is refused 404 ResourceNotFoundException "Trajectory <TrajectoryId> not found for account <accountId>" — the emulator already matches that step.

Emulator: all five simultaneous CompleteRollout calls are refused; the check saw 0 of 5 accepted where exactly 1 is required. The refusal is the shared resolution's 404 ResourceNotFoundException "Trajectory <TrajectoryId> not found for account <accountId>": the pair is only servable if a prior sampling call put the trajectory in this service's map, so sealing can never CREATE the record. Behind that gap the handler's own transition rules also diverge from the recorded ones: a repeat seal with the SAME status returns 200 (an @idempotent branch) where AWS refuses it, and a seal with a DIFFERENT status returns 409 ConflictException "Trajectory <id> is already completed with Status <sealed>; it cannot be completed with Status <requested>." — wrong status, wrong error class and emulator-authored prose instead of the 400 transition sentence. So merely letting the first mark through would turn the four losing marks into wrong 200s rather than the required ValidationException.

Why: the normal agentic-RFT failure path — a rollout that fails before it issues any inference call, possibly marked by several racing workers — can never be sealed. A client sees a 404 "resource gone" for a rollout it legitimately owns, abandons it, and can never submit or suppress a reward; and because no mark is accepted, no worker can tell which of them owns the terminal transition. Retry and dedup logic keyed on 400-vs-404/409 diverges from AWS in the opposite direction (404 reads as non-retryable-wrong-id, 409 as retryable-conflict).

Fix: the CompleteRollout handler and the shared rollout resolution it is served by — services/service-com-amazonaws-sagemakerjobruntime-agenticrftruntimeservice/src/ops/complete_rollout.rs (the crate::state::serve_rollout_trajectory call and the closure's completion_status match) and src/state.rs (serve_rollout_trajectory / trajectory_not_found_message, TrajectoryStatus and CompletionStatus wording). Sealing must be able to create the trajectory record for a resolved (job, TrajectoryId) pair under the same lock that applies the transition, so exactly one of N concurrent marks commits; every seal of an already-sealed trajectory, including one requesting the status it already holds, must be refused with the 400 ValidationException transition sentence, and UpdateReward's terminal-status refusal must use the same sentence and class.

Related but NOT covering: open issue 20261127T104822Z-sagemakerjobruntime-rollout-lifecycle-completerollout-cannot-seal-a-trajectory.md describes the same resolution gap from the wire corpus; this behavioral check adds the concurrency requirement (exactly one of N simultaneous marks accepted) and is not carried by that issue's replay keys.

Traces: behavioral check sagemakerjobruntime.concurrent-failed-rollout-marks-once.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, 14/15 passed; failing check [mismatch] sagemakerjobruntime.concurrent-failed-rollout-marks-once:

  check_sagemakerjobruntime_concurrent_failed_rollout_marks_once.py line 73
  AssertionError: 0 of 5 concurrent failed marks were accepted, expected exactly 1

Expected (AWS): of five simultaneous CompleteRollout(JobArn=<minted job ARN>, TrajectoryId=<never sampled>, Status="failed") calls, exactly ONE is answered 200 with an empty body; the other four are refused 400 ValidationException with Message "Cannot transition trajectory <TrajectoryId> to failed from current status: failed"; a following UpdateReward(Rewards=[...]) on the same pair is refused 400 ValidationException "Cannot transition trajectory <TrajectoryId> to reward_received from current status: failed".

Actual (emulator): zero of the five calls were accepted — every one was refused, by the shared resolution's 404 ResourceNotFoundException with Message "Trajectory <TrajectoryId> not found for account <accountId>" (the same sentence the check's pre-mark UpdateReward step correctly receives, which is why that earlier assertion passed). The later assertions on the losing marks' class/wording and on the post-race reward refusal were never reached.

Code producing the actual answer: src/state.rs serve_rollout_trajectory returns trajectory_not_found_message whenever guard.trajectory_mut(job_arn, trajectory_id) misses; src/ops/complete_rollout.rs lines 264-293 map that through not_found, and its own branches return 200 for a same-status re-seal and 409 ConflictException "Trajectory <id> is already completed with Status <sealed>; it cannot be completed with Status <requested>." for a different one.

## Steps to Reproduce
1. Boot the emulator and replay behavioral check sagemakerjobruntime.concurrent-failed-rollout-marks-once.
2. Pick a JobArn of the modelled form arn:aws:sagemaker:<region>:<account>:job/AgentRFT/<name> and a TrajectoryId that no Sample call has used.
3. Call UpdateReward(JobArn, TrajectoryId, Rewards=[0.5]) once: it is refused 404 ResourceNotFoundException "Trajectory <TrajectoryId> not found for account <account>" (matches AWS).
4. Issue five CompleteRollout(JobArn, TrajectoryId, Status="failed") calls simultaneously (release them from one barrier). AWS accepts exactly one with 200 {} and refuses the rest 400 ValidationException "Cannot transition trajectory <TrajectoryId> to failed from current status: failed"; the emulator refuses all five with 404 ResourceNotFoundException "Trajectory <TrajectoryId> not found for account <account>".
5. Call UpdateReward(JobArn, TrajectoryId, Rewards=[0.5]) again. AWS refuses it 400 ValidationException "Cannot transition trajectory <TrajectoryId> to reward_received from current status: failed"; the emulator still reports the trajectory as not found.
