Issue-Source: trace-sweep-divergence
Issue-Trace: codecommit-comment-reply-required-member-and-token-refusals
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: codecommit-comment-reply-required-member-and-token-refusals codecommit-pull-request-comment-token-and-reply-target-refusals codecommit-compared-commit-comment-location-refusals
Issue-Shape-Id: com.amazonaws.codecommit#CodeCommit_20150413
Issue-Key: codecommit|PostCommentReply|4xx->4xx|$.message
Issue-Key: codecommit|PostCommentForComparedCommit|4xx->4xx|$.message
Issue-Key: codecommit|PostCommentForComparedCommit|4xx->4xx|$.__type
Issue-Commit: 5f2a13023bdab07e8341a01264bf2e15fd5b14aa

# CodeCommit comment-posting refusals return the Smithy exception doc text instead of AWS's message, and a directory filePath is refused with the wrong exception

> _Note: this issue was identified against the code base at commit `5f2a13023bdab07e8341a01264bf2e15fd5b14aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PostCommentReply

## Description
Three net-new wire causes in the codecommit crate's comment-posting refusal paths. They share one fault: the emulator builds the client-error body from the Smithy exception's DOCUMENTATION string rather than from AWS's message for that error class, and on one location path it also selects the wrong exception shape. Every cause keeps the correct HTTP 400, so only the `__type` and `message` members diverge. No open codecommit issue owns these three steps (the replay report marks them with an empty `owned_by`); the related open issue '20261022T213415Z-codecommit-putcommentreaction-is-a-501-stub-cmk-disablement.md' covers GetCommit / RepositoryDoesNotExist message templates, not the comment-posting ones below, and the three comment issues dated 20261127T160338Z own the serializer / listing / GetBlob clusters, not these.

Cause 1 of 3: PostCommentReply's CommentIdRequiredException message is the exception's doc sentence, not AWS's message.
AWS: Smithy PostCommentReply takes inReplyTo (@required, target CommentId) and models CommentIdRequiredException (client, httpError 400), whose shape doc reads 'The comment ID is missing or null. A comment ID is required.' Recorded behavior: when inReplyTo is absent/null the service answers HTTP 400 with __type CommentIdRequiredException and the message 'Comment id is missing' — fixed text, with no variable part taken from the request or state.
Emulator: HTTP 400 and __type CommentIdRequiredException are correct, but the message is 'The comment ID is missing or null. A comment ID is required.' — the Smithy doc sentence verbatim.
Why: a client or test that asserts on the refusal message for a missing reply target (and differential tooling comparing emulator output with AWS) sees a message AWS never emits; the longer prose also reads as a different error class than the one AWS reports.
Fix: the CommentIdRequiredException construction in the PostCommentReply handler's input validation in the codecommit crate (do not source the message from the model's shape documentation).
Traces: codecommit-comment-reply-required-member-and-token-refusals#task#6 (also codecommit-pull-request-comment-token-and-reply-target-refusals#task#8).

Cause 2 of 3: PostCommentForComparedCommit's PathDoesNotExistException message drops the request-derived file path.
AWS: Smithy PostCommentForComparedCommit models PathDoesNotExistException (client, httpError 400) and takes location (Location{filePath, filePosition, relativeFileVersion}); the shape doc reads 'The specified path does not exist.' Recorded behavior: when location.filePath names a path that is not present in the compared commits, the service answers HTTP 400 / PathDoesNotExistException with the message 'The following file was not found or does not exist: <filePath>. Make sure that the file name is correct and that you provided the full path to the file.' The fixed text is 'The following file was not found or does not exist: ' and '. Make sure that the file name is correct and that you provided the full path to the file.'; the only variable part is <filePath>, taken verbatim from the request's location.filePath (the recording's 'docs/absent.txt' is one filling of that template, not part of it).
Emulator: HTTP 400 and __type PathDoesNotExistException are correct, but the message is 'The specified path does not exist.' — the Smithy doc sentence, carrying none of the requested path.
Why: the requested path is the only thing that tells a caller WHICH path was rejected when a comment is posted against a stale or mistyped location; clients that surface or match the message lose that and cannot distinguish one bad path from another.
Fix: the PathDoesNotExistException construction in the PostCommentForComparedCommit handler's location validation in the codecommit crate — format the message from the request's location.filePath instead of the model documentation.
Traces: codecommit-compared-commit-comment-location-refusals#task#6.

Cause 3 of 3: a location that is not a full file path is refused as InvalidFileLocationException instead of PathRequiredException.
AWS: PostCommentForComparedCommit models both PathRequiredException (client, httpError 400; shape doc 'The folderPath for a location cannot be null.') and InvalidFileLocationException (client, httpError 400). Recorded behavior: when the supplied location does not identify a file — a filePath that names a directory rather than a file, or no filePath at all alongside a file position — the service answers HTTP 400 with __type PathRequiredException and the message 'You must provide the full path and file name. Comments are only allowed on files, not directories.' That message is entirely fixed text with no variable part.
Emulator: HTTP 400 is correct, but the error identity is InvalidFileLocationException and the message is 'The location of the file is not valid. Make sure that you include the file name and extension.' — again the Smithy doc sentence of the (wrong) shape.
Why: this is an error-code divergence, not just wording: a client that catches PathRequiredException to prompt for a full file path never matches, and one that catches InvalidFileLocationException matches on the emulator but not on AWS, so retry/branching logic around commenting diverges.
Fix: the location-validation branch of the PostCommentForComparedCommit handler in the codecommit crate — classify a non-file / missing file path as PathRequiredException with AWS's fixed message, reserving InvalidFileLocationException for the cases AWS uses it for.
Traces: codecommit-compared-commit-comment-location-refusals#task#7.

## Evidence
Replay of trace set simparity-wire-aws-v1 (68 fixtures, 565 steps, 515 passed, score 91.2%). All three causes are mismatch clusters with expected_status 400 and actual_status 400 — status is right, body is not.

Cause 1 — fixture codecommit-comment-reply-required-member-and-token-refusals, step task#6, operation PostCommentReply, verdict mismatch, divergence_key 'service=codecommit|PostCommentReply|status=400->400|keys=$.message': $.message value_mismatch — expected 'Comment id is missing', got 'The comment ID is missing or null. A comment ID is required.'. $.__type matched. Cluster also covers codecommit-pull-request-comment-token-and-reply-target-refusals#task#8 (affected_count 2).

Cause 2 — fixture codecommit-compared-commit-comment-location-refusals, step task#6, operation PostCommentForComparedCommit, verdict mismatch, divergence_key 'service=codecommit|PostCommentForComparedCommit|status=400->400|keys=$.message': $.message value_mismatch — expected 'The following file was not found or does not exist: docs/absent.txt. Make sure that the file name is correct and that you provided the full path to the file.', got 'The specified path does not exist.'. The path 'docs/absent.txt' is the request's location.filePath for this recording; the requirement is the template, not that literal.

Cause 3 — fixture codecommit-compared-commit-comment-location-refusals, step task#7, operation PostCommentForComparedCommit, verdict mismatch, divergence_key 'service=codecommit|PostCommentForComparedCommit|status=400->400|keys=$.__type,$.message': $.__type value_mismatch — expected 'PathRequiredException', got 'InvalidFileLocationException'; $.message value_mismatch — expected 'You must provide the full path and file name. Comments are only allowed on files, not directories.', got 'The location of the file is not valid. Make sure that you include the file name and extension.'.

Corroborating model facts (services/service-com-amazonaws-codecommit-codecommit-20150413/smithy-model/com-amazonaws-codecommit-codecommit-20150413.json): PostCommentReply errors include CommentIdRequiredException (client, 400) with doc 'The comment ID is missing or null. A comment ID is required.'; PostCommentForComparedCommit errors include PathDoesNotExistException (doc 'The specified path does not exist.'), PathRequiredException and InvalidFileLocationException (doc 'The location of the file is not valid. Make sure that you include the file name and extension.') — each emulator message observed above is exactly the corresponding shape's documentation text, which is what identifies the shared root cause.

## Steps to Reproduce
1. Boot the emulator from this checkout and point an AWS client at its data listener (region/credentials as the harness uses).
2. Cause 1: create a repository R, put two files to get commit ids c1 and c2, then call PostCommentReply with content='...' and NO inReplyTo (or inReplyTo=null) plus a clientRequestToken -> expect HTTP 400, __type CommentIdRequiredException, message exactly 'Comment id is missing'; observe message 'The comment ID is missing or null. A comment ID is required.'. Replay fixture codecommit-comment-reply-required-member-and-token-refusals step task#6.
3. Cause 2: PostCommentForComparedCommit(repositoryName=R, beforeCommitId=c1, afterCommitId=c2, content='...', location={filePath: '<path absent from both commits>', filePosition: 1, relativeFileVersion: 'AFTER'}) -> expect HTTP 400, __type PathDoesNotExistException, message 'The following file was not found or does not exist: <that filePath>. Make sure that the file name is correct and that you provided the full path to the file.'; observe 'The specified path does not exist.'. Replay fixture codecommit-compared-commit-comment-location-refusals step task#6.
4. Cause 3: PostCommentForComparedCommit(repositoryName=R, beforeCommitId=c1, afterCommitId=c2, content='...', location={filePath: '<a directory in the tree, e.g. docs>', filePosition: 1, relativeFileVersion: 'AFTER'}) -> expect HTTP 400, __type PathRequiredException, message 'You must provide the full path and file name. Comments are only allowed on files, not directories.'; observe __type InvalidFileLocationException with 'The location of the file is not valid. Make sure that you include the file name and extension.'. Replay fixture codecommit-compared-commit-comment-location-refusals step task#7.
5. Re-replay every fixture#step listed in Issue-Trace/Issue-Step and Issue-Trace-Ids to confirm all three causes are closed.
