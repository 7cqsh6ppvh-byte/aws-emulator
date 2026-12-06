Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event
Issue-Key: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event|_drain#45|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 79242e49dfeb1303cb0edfb71a31c1b32f9c23f7

# codecommit__events__sqs: a PutFile commit produces no 'CodeCommit Repository State Change' event on a rule scoped to the repository ARN, so the stale-parent negative-delivery check reaches no verdict

> _Note: this issue was identified against the code base at commit `79242e49dfeb1303cb0edfb71a31c1b32f9c23f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutFile

## Description
One net-new root cause under the service heading codecommit__events__sqs.

Cause 1 of 1: the branch-creating PutFile commit emits no 'CodeCommit Repository State Change' event to a default-bus rule that matches on source + detail-type + the repository ARN in `resources`, so the check's first positive control never completes and it is cut off at the harness cap (Error: Check timed out after 60.0s) with none of its observables — the event envelope fields, the ParentCommitIdOutdatedException refusal, the reference-freeze, or the withholding claim — ever reported.

AWS: recorded/documented behavior only for the eventing half — the EventBridge envelope CodeCommit emits is not expressed in any Smithy model. AWS documents (https://docs.aws.amazon.com/codecommit/latest/userguide/monitoring-events.html) that a commit that moves a branch reference publishes onto the account's default event bus an event with source == "aws.codecommit", detail-type == "CodeCommit Repository State Change", `resources` containing the repository ARN, and a `detail` carrying: `event` == "referenceCreated" when the commit creates the branch and "referenceUpdated" when the branch already existed; `referenceName` == the BARE branch name (e.g. "main"); `referenceFullName` == the full ref (e.g. "refs/heads/main"); and `commitId` == the commit id PutFile returned. referenceName and referenceFullName are distinct fields, not one field spelled two ways. The refusal half IS modeled: Smithy codecommit PutFile declares error ParentCommitIdOutdatedException (client, HTTP 400), and AWS words it with the fixed text "The parent commit ID is not valid because it is not the current tip of the branch. You must provide the commit ID for the tip of the branch. The most common reason for this error is that your local repository is not synchronized to the latest changes in the AWS CodeCommit repository. Either synchronize your local repo by using the git pull command, or use GetBranch to retrieve the latest commit ID for the branch, and then try again." — that message is entirely fixed text with no request- or state-derived parts. The check also requires GetFile on the refused path to answer FileDoesNotExistException with message "Could not find path <filePath>", whose fixed text is "Could not find path " and whose one variable part is the filePath from the request.

Emulator: the check is terminated at the 60 s harness cap having reached no assertion. Its first step after wiring is a 240 s poll for the branch-creating commit's state-change event on the SQS target of the repository-scoped rule, and that poll is what the cap lands inside. Hypothesis (the replay output reports only the cutoff, not which poll was blocked): no CodeCommit repository state-change event is published at all, so the positive control never arrives; open issue 20261022T171422Z-codecommit-events-sqs-codecommit-createbranch-is-a-501-stub-and-no.md reports that no CodeCommit repository/pull-request events reach EventBridge for a different pair of checks and does not carry this check's replay key, and open issue 20261205T002429Z-codecommit-events-sqs-a-default-bus-rule-matching.md reports a default-bus rule matching on source + detail-type + a detail prefix delivering nothing for the approval-rule-template check and likewise does not carry this one's key. This check additionally pins the envelope's referenceCreated/referenceUpdated discrimination and the bare-vs-full reference name split, neither of which either open issue asserts.

Why: a client that reacts to repository pushes through EventBridge — a CI trigger, a mirror, an audit sink — receives nothing against this emulator, so the whole push-driven automation path is silently dead rather than failing loudly. Because the check cannot get past its control, the emulator's stale-parent refusal is also unverified: a consumer cannot establish that a refused commit moves no reference AND emits no event, which is precisely the pair of properties that stops a downstream clone-on-event consumer from chasing a commit id GetCommit cannot resolve.

Fix: the CodeCommit commit path's event emission — whatever publishes the repository state-change event onto the default bus when PutFile (and the other commit-creating operations) moves a reference, including the referenceCreated/referenceUpdated discrimination and the referenceName (bare) / referenceFullName (full ref) split — together with the default-bus rule matcher's handling of a `resources` pattern element so a rule scoped to the repository ARN admits it.

Traces: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event.

## Evidence
Replay verdict: [mismatch] codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event — `Error: Check timed out after 60.0s`. No assertion in the check body was reached.

Expected (AWS), in order:
  1. PutFile(branchName="main", filePath="seed.txt") on a fresh repository returns a commitId, and one message arrives on the rule's SQS target with detail-type "CodeCommit Repository State Change", source "aws.codecommit", the repository ARN in `resources`, detail.commitId == that commitId, detail.event == "referenceCreated", detail.referenceName == "main", detail.referenceFullName == "refs/heads/main";
  2. a second PutFile with parentCommitId == the first commitId yields a second event with detail.event == "referenceUpdated";
  3. a third PutFile reusing the now-stale first commitId as parentCommitId is refused HTTP 400 ParentCommitIdOutdatedException with the fixed message quoted in the description;
  4. GetBranch still reports the tip from step 2, and GetFile on the refused path answers FileDoesNotExistException "Could not find path <refused path>";
  5. a bounded hold of max(3x measured latency, 15 s) on the target queue yields no further state-change event for that repository, and GetQueueAttributes reports ApproximateNumberOfMessages 0;
  6. the identical write against the current tip is accepted and emits exactly one event, detail.event == "referenceUpdated".

Actual (emulator): the check is terminated at the 60 s harness cap with none of 1-6 observed. Its declared worst case is 1200 s (three 240 s positive-control polls plus the holds), so it reports only the cutoff; the first 240 s poll — for the branch-creating commit's state-change event — is where it is blocked.

## Steps to Reproduce
1. codecommit.CreateRepository(repositoryName=<repo>) and note repositoryMetadata.Arn.
2. sqs.CreateQueue; read QueueArn; SetQueueAttributes with a Policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on that ARN.
3. events.PutRule(Name=<rule>, EventPattern={"source":["aws.codecommit"],"detail-type":["CodeCommit Repository State Change"],"resources":[<repo arn>]}, State="ENABLED"); events.PutTargets(Rule=<rule>, Targets=[{"Id":"q","Arn":<queue arn>}]) and assert FailedEntryCount == 0.
4. codecommit.PutFile(repositoryName=<repo>, branchName="main", fileContent=b"seed\n", filePath="seed.txt", commitMessage="seed"). Poll the queue with ReceiveMessage for up to 240 s. Observe that no message with detail-type "CodeCommit Repository State Change" and <repo arn> in `resources` ever arrives — expected exactly one, with detail.event "referenceCreated", detail.referenceName "main", detail.referenceFullName "refs/heads/main", detail.commitId == the returned commitId. This is where the check hangs.
5. Independently of step 4, PutFile again with parentCommitId == the FIRST commitId after a second commit has moved the tip: expect HTTP 400 ParentCommitIdOutdatedException with the fixed message quoted in the evidence, GetBranch unchanged, and GetFile on the refused path answering FileDoesNotExistException "Could not find path <filePath>".
