Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event
Issue-Key: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event|_drain#45|Timeout|resp = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 816da1061790e9014a4e776652f27c857b23e45c

# codecommit__events__sqs: a reference-moving PutFile publishes no 'CodeCommit Repository State Change' event, so the stale-parent negative-delivery check never reaches a verdict

> _Note: this issue was identified against the code base at commit `816da1061790e9014a4e776652f27c857b23e45c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutFile

## Description
Cause 1 of 1: a CodeCommit write that moves a branch reference publishes no 'CodeCommit Repository State Change' event onto the EventBridge default bus, so a consumer (and this check's positive control) waits forever and the check burns its whole deadline without ever reaching the property under test.

AWS: recorded behavior only for the eventing itself — CodeCommit eventing is not in the Smithy model. Recorded AWS behavior: an accepted PutFile that creates or moves refs/heads/<branch> causes CodeCommit to publish, with no opt-in, an event to the account's default event bus with source 'aws.codecommit', detail-type 'CodeCommit Repository State Change', resources containing the repository ARN, and detail carrying event='referenceCreated' for the write that creates the branch and event='referenceUpdated' for a later write to an existing branch, referenceName = the BARE branch name (e.g. 'main'), referenceFullName = the full ref ('refs/heads/main'), and commitId = the commitId PutFile returned. The fixed text of those field values is 'referenceCreated'/'referenceUpdated', 'aws.codecommit' and 'CodeCommit Repository State Change'; the branch name, ref, commit id and repository ARN are values taken from the request and the service's state. The surrounding refusal leg is modeled: Smithy (com-amazonaws-codecommit-codecommit-20150413) PutFile models ParentCommitIdOutdatedException (client, HTTP 400) for a parentCommitId that is no longer the branch tip, and GetFile models FileDoesNotExistException (client, HTTP 400) for a path absent from the tree — AWS words the latter 'Could not find path <filePath>' where <filePath> is the requested path, and the stale-parent refusal with its documented fixed sentence 'The parent commit ID is not valid because it is not the current tip of the branch. You must provide the commit ID for the tip of the branch. ...' (no variable parts).
Emulator: the check does not complete: the suite reports 'Check timed out after 60.0s'. Its FIRST step after wiring an EventBridge rule on {source: ['aws.codecommit'], detail-type: ['CodeCommit Repository State Change'], resources: [<repo arn>]} to an SQS target is to long-poll that queue for the event of the branch-creating PutFile; nothing arrives, so the poll (whose own budget is 240s) is still running when the harness kills the check. Hypothesis (neither the model nor the recording states the emulator's internals): the codecommit crate's write path publishes no EventBridge events at all, so the positive control can never be satisfied and none of the downstream assertions — the refusal's error identity/message, the frozen branch tip, the withheld event, or the restore leg — is ever evaluated.
Why: every event-driven CodeCommit integration sees nothing happen — a build triggered by a push, a mirroring consumer, an audit pipeline. Worse for correctness testing, a consumer cannot distinguish 'no event because the write was refused' (the real AWS property) from 'this service never emits events'.
Why (secondary): because the check never gets past its control, the emulator's stale-parent refusal identity and message and its GetFile 'Could not find path ...' wording are also unverified on this path.
Fix: event publication in the codecommit crate's reference-moving write path (its PutFile handler, plus the sibling DeleteFile/CreateCommit handlers that move a ref), emitting the default-bus envelope only after the write is accepted; the EventBridge default-bus ingest side is already exercised by passing checks in this suite.
Traces: codecommit__events__sqs.a-commit-refused-for-a-stale-parent-moves-no-reference-and-emits-no-state-change-event.
Related open issues (neither is marked as owning this check in the replay report, so this is filed separately): 20261022T171422Z-codecommit-events-sqs-codecommit-createbranch-is-a-501-stub-and-no.md describes the same missing-eventing cause for this service pair, and 20261129T082445Z-codecommit-events-sqs-a-rule-whose-eventpattern-nests.md covers a distinct rule-matching defect. If the eventing cause is fixed under the first of those, this check should be re-replayed rather than closed unrun.

## Evidence
Expected: within seconds of the branch-creating PutFile, the SQS target of a rule matching {"source": ["aws.codecommit"], "detail-type": ["CodeCommit Repository State Change"], "resources": ["<repository ARN>"]} carries one message whose EventBridge envelope has source 'aws.codecommit', detail-type 'CodeCommit Repository State Change', detail.event 'referenceCreated', detail.referenceName 'main', detail.referenceFullName 'refs/heads/main' and detail.commitId equal to the commitId PutFile returned; a second accepted PutFile then yields detail.event 'referenceUpdated'; a third PutFile carrying the now-stale parentCommitId is refused HTTP 400 ParentCommitIdOutdatedException with AWS's fixed stale-parent sentence, moves no reference (GetBranch tip unchanged), its path is absent (GetFile -> FileDoesNotExistException, message 'Could not find path <filePath>'), and NO further state-change event arrives during the hold.
Actual: the check never reaches any of those assertions — the suite reports only 'Error: Check timed out after 60.0s' while it is long-polling the rule's queue for the FIRST (positive-control) event; no 'CodeCommit Repository State Change' message was observed at all.

## Steps to Reproduce
1. Boot the emulator and point botocore at it.
2. codecommit.create_repository(repositoryName=R); note repositoryMetadata.Arn.
3. sqs.create_queue(...); set a Policy allowing events.amazonaws.com sqs:SendMessage on the queue ARN.
4. events.put_rule(Name=X, EventPattern={"source":["aws.codecommit"],"detail-type":["CodeCommit Repository State Change"],"resources":[<repo arn>]}, State="ENABLED"); events.put_targets(Rule=X, Targets=[{"Id":"q","Arn":<queue arn>}]) and assert FailedEntryCount == 0.
5. codecommit.put_file(repositoryName=R, branchName='main', filePath='seed.txt', fileContent=b'seed\n', commitMessage='seed') -> 200 with a commitId.
6. Long-poll the queue: expect one message with detail.event 'referenceCreated', detail.referenceName 'main', detail.referenceFullName 'refs/heads/main', detail.commitId == the returned commitId. Observed: nothing arrives; the poll runs to its deadline and the harness kills the check at 60s.
7. Re-replay the check id in trace_ids to confirm the fix.
