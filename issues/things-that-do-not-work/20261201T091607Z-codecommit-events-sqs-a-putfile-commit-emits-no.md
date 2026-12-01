Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event
Issue-Key: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event|_drain#45|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 9aebd19bb28c84bc8dc4c1c171d000b515c63c54

# codecommit__events__sqs: a PutFile commit emits no 'CodeCommit Repository State Change' event, so the stale-parent negative-delivery check never reaches its positive control

> _Note: this issue was identified against the code base at commit `9aebd19bb28c84bc8dc4c1c171d000b515c63c54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutFile

## Description
Cause 1 of 1: a CodeCommit write that moves a branch reference (PutFile) publishes no 'CodeCommit Repository State Change' event onto the default event bus, so an EventBridge rule scoped to that repository's ARN never delivers anything to its SQS target and the check's positive control — the branch-CREATING commit — never completes. Failing check: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event.

AWS: PutFile commits the file and returns commitId/blobId/treeId (Smithy: PutFile output members commitId, blobId, treeId all required; refusal for a stale parent is ParentCommitIdOutdatedException, httpError 400). The EventBridge emission itself is not in the Smithy model — recorded behavior and the CodeCommit monitoring-events documentation only: every reference change publishes one event on the default bus with source 'aws.codecommit', detail-type 'CodeCommit Repository State Change', resources = [the repository ARN], and a detail carrying event ('referenceCreated' for the commit that creates the branch, 'referenceUpdated' for a later commit on an existing branch), referenceType 'branch', referenceName = the BARE branch name (e.g. 'main'), referenceFullName = the full ref ('refs/heads/main') and commitId = the id PutFile returned. The two reference fields are distinct members, not one field spelled two ways. A write REFUSED for a stale parentCommitId moves no reference and therefore publishes no event at all — never one that is merely late.

Emulator: nothing is published. The check creates the repository, a rule on {source: aws.codecommit, detail-type: CodeCommit Repository State Change, resources: [repo arn]} with an SQS target whose queue policy grants events.amazonaws.com sqs:SendMessage, then calls PutFile to create branch 'main'. Its bounded wait for the branch-creating commit's event (a 240s poll, draining the queue in 6s windows) never sees a matching message and the check is killed at the suite's 60s budget — i.e. the CodeCommit -> EventBridge -> SQS wiring produces no event whatsoever, so neither the referenceCreated/referenceUpdated distinction, the referenceName vs referenceFullName split, nor the negative (no event for the refused stale-parent write) can be observed.

Why: every consumer that reacts to repository pushes — a build trigger, a mirroring job, a notification — is wired on this event. Against the emulator such a pipeline is silent: a commit lands, GetBranch moves, and no downstream target ever runs, with no error anywhere to explain it.

Fix: the CodeCommit reference-write path (PutFile and the other commit-producing operations) must publish the repository-state-change event onto the default event bus after it moves the reference, and must publish nothing on a write it refuses; the event envelope/detail construction belongs with that service's event emission, not in the EventBridge routing layer (which already routes matching events for other sources). Context: open issue 20261022T171422Z-codecommit-events-sqs-codecommit-createbranch-is-a-501-stub-and-no.md reports 'no CodeCommit repository/pull-request events reach EventBridge' for OTHER checks and does not carry this check's replay key; open issue 20261129T082445Z-codecommit-events-sqs-a-rule-whose-eventpattern-nests.md is about pattern nesting and is a different cause.

Traces: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event (times out inside the first _poll_until, the positive control at check lines 1774-1783).

## Evidence
Check codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event — verdict: mismatch, 'Check timed out after 60.0s'.

Expected (AWS): after cc.put_file(repositoryName=<repo>, branchName='main', filePath='seed.txt', fileContent=b'seed\n', commitMessage='seed'), the rule's SQS queue receives one message whose body is an EventBridge envelope with
  source        = 'aws.codecommit'
  detail-type   = 'CodeCommit Repository State Change'
  resources     = [<repository ARN>]
  detail.event            = 'referenceCreated'
  detail.referenceName    = 'main'            (bare branch name)
  detail.referenceFullName= 'refs/heads/main'
  detail.commitId         = the commitId PutFile returned
and after a second PutFile against that tip, the same envelope with detail.event = 'referenceUpdated'. The PutFile whose parentCommitId is no longer the tip is refused ParentCommitIdOutdatedException (HTTP 400) with the documented message 'The parent commit ID is not valid because it is not the current tip of the branch. You must provide the commit ID for the tip of the branch. The most common reason for this error is that your local repository is not synchronized to the latest changes in the AWS CodeCommit repository. Either synchronize your local repo by using the git pull command, or use GetBranch to retrieve the latest commit ID for the branch, and then try again.' (fixed text, no variable parts), leaves GetBranch's tip unchanged, and produces NO further event.

Actual (emulator): no 'CodeCommit Repository State Change' message ever arrives on the queue; the check exhausts the 60s suite budget inside the 240s wait for the branch-creating commit's event, so the refusal arm is never reached.

## Steps to Reproduce
1. codecommit:CreateRepository a repository; note repositoryMetadata.Arn.
2. sqs:CreateQueue a queue and set a Policy allowing Principal {"Service": "events.amazonaws.com"} sqs:SendMessage on its ARN.
3. events:PutRule on the default bus with EventPattern {"source": ["aws.codecommit"], "detail-type": ["CodeCommit Repository State Change"], "resources": ["<repository ARN>"]}, State=ENABLED, then events:PutTargets with the queue ARN (FailedEntryCount must be 0).
4. codecommit:PutFile(repositoryName, branchName='main', filePath='seed.txt', fileContent=b'seed\n', commitMessage='seed') — this CREATES the branch.
5. sqs:ReceiveMessage the queue.
   Expected: one envelope with source 'aws.codecommit', detail-type 'CodeCommit Repository State Change', resources [repository ARN], detail.event 'referenceCreated', detail.referenceName 'main', detail.referenceFullName 'refs/heads/main', detail.commitId = the commit id from step 4.
   Emulator: the queue stays empty indefinitely.
6. PutFile again with parentCommitId = the step-4 commit id: expect a second envelope with detail.event 'referenceUpdated'.
7. PutFile a third time with the STALE step-4 commit id as parentCommitId: expect ParentCommitIdOutdatedException (400) with the documented stale-parent message, GetBranch's tip unchanged, GetFile on the refused path FileDoesNotExistException with message 'Could not find path <filePath>', and no further event on the queue.
