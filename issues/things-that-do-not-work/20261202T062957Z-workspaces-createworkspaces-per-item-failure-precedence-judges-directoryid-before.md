Issue-Source: trace-sweep-divergence
Issue-Trace: workspaces-create-workspaces-batch-start-stop-reboot
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: workspaces-create-workspaces-batch-start-stop-reboot
Issue-Shape-Id: com.amazonaws.workspaces#WorkspacesService
Issue-Key: workspaces|CreateWorkspaces|2xx->2xx|$.FailedRequests[*].ErrorCode
Issue-Key: workspaces|CreateWorkspaces|2xx->2xx|$.FailedRequests[*].ErrorMessage
Issue-Commit: 05ceae8ae39335d55595076a22e081cc2f06bc7c

# CreateWorkspaces per-item failure precedence judges DirectoryId before BundleId

> _Note: this issue was identified against the code base at commit `05ceae8ae39335d55595076a22e081cc2f06bc7c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateWorkspaces

## Description
One cause.

Cause 1 of 1: a batch element of CreateWorkspaces whose DirectoryId and whose BundleId both fail to resolve is reported against the wrong resource, because the emulator resolves the directory first and short-circuits.

AWS: recorded behavior only. The Smithy model gives FailedCreateWorkspaceRequest$ErrorCode the free-form target com.amazonaws.workspaces#ErrorType ("The error code that is returned if the WorkSpace cannot be created") with no enum, and WorkspaceRequest marks both DirectoryId (pattern ^(d-[0-9a-f]{8,63}$)|(wsd-[0-9a-z]{8,63}$)$) and BundleId (pattern ^wsb-[0-9a-z]{8,63}$) required; CreateWorkspaces models only InvalidParameterValuesException and ResourceLimitExceededException, so a per-element failure travels inside the HTTP 200 FailedRequests list and never as a top-level error. The recording shows AWS, for a batch element that resolves NEITHER resource, reporting that element as ErrorCode "ResourceNotFound.Bundle" with ErrorMessage "The specified bundle could not be found in the specified region." — i.e. AWS's per-item precedence reports the BUNDLE, not the directory. Both strings are fixed text for this error class: the message has no variable part (it names neither the submitted bundle id nor the region), so it is reproduced verbatim; the only request-derived part of the entry is the echoed WorkspaceRequest beside it.

Emulator: for the same element it answers HTTP 200 with FailedRequests[1].ErrorCode "ResourceNotFound.Directory" and FailedRequests[1].ErrorMessage "The specified directory could not be found in the specified region.". The status, the entry's position in the list and the echoed WorkspaceRequest all match; only the code and message are wrong. The ordering is deliberate in the code and documented with the opposite claim: crate::state::create_workspace tests self.directories.contains_key(&request.directory_id) and returns ERROR_CODE_DIRECTORY_NOT_FOUND/MESSAGE_DIRECTORY_NOT_FOUND before it ever tests self.bundle_ids.contains_key(&request.bundle_id), and its doc comment asserts "ERROR_CODE_BUNDLE_NOT_FOUND is reported only for an element whose directory resolved and whose bundle did not. That is what AWS answers for an element where neither resolves." The recording contradicts that sentence.

Why: a client that branches on the per-item ErrorCode to decide what to repair is sent to the wrong resource. On AWS it re-resolves the bundle (DescribeWorkspaceBundles, pick a valid wsb-* id) and retries; against the emulator it re-resolves the directory instead, retries with the same bad BundleId, and gets the identical refusal forever. Retry/remediation logic keyed on "ResourceNotFound.Bundle" never fires at all, and a test asserting the recorded code fails.

Fix: the per-element judging order in the state transition — swap the precedence so the bundle lookup is evaluated before the directory lookup for an element where both are unresolvable (equivalently, resolve both and prefer the bundle refusal), and correct the stale doc comment that states the opposite as AWS behavior. The code/message constants themselves (ERROR_CODE_BUNDLE_NOT_FOUND, MESSAGE_BUNDLE_NOT_FOUND, ERROR_CODE_DIRECTORY_NOT_FOUND, MESSAGE_DIRECTORY_NOT_FOUND) are already correct and need no change; an element that fails only on the directory must keep reporting ResourceNotFound.Directory.

Traces: fixture workspaces-create-workspaces-batch-start-stop-reboot step task#3. Code: services/service-com-amazonaws-workspaces-workspacesservice/src/state.rs lines 1729-1779 (create_workspace precedence and its doc comment); services/service-com-amazonaws-workspaces-workspacesservice/src/ops/create_workspaces.rs lines 178-212 (handler relays the (code, message) pair unchanged). Not covered by any open issue: the only other open workspaces wire issue, 20261108T072651Z-workspaces-describeworkspacebundles-nexttoken-is-an-internal-positional-offset-not.md, is about DescribeWorkspaceBundles pagination tokens.

## Evidence
Replay of fixture workspaces-create-workspaces-batch-start-stop-reboot, step task#3, operation CreateWorkspaces, verdict mismatch, expected status 200 / actual status 200:

  $.FailedRequests[1].ErrorCode: expected 'ResourceNotFound.Bundle', got 'ResourceNotFound.Directory'
  $.FailedRequests[1].ErrorMessage: expected 'The specified bundle could not be found in the specified region.', got 'The specified directory could not be found in the specified region.'

Every other member of that FailedRequests entry (the echoed WorkspaceRequest, its resolved WorkspaceProperties and Tags) and every other entry in the response matched, so the divergence is confined to which resource the per-item failure is attributed to. Fixed text vs variable parts: both expected strings are fixed text for this error class — the message contains no request- or state-derived value — so the emulator must emit them verbatim for an element that resolves neither resource.

## Steps to Reproduce
1. Register a WorkSpaces directory and seed the bundle catalog as fixture workspaces-create-workspaces-batch-start-stop-reboot does in its earlier steps.
2. Call CreateWorkspaces with a batch whose element at index 1 names BOTH an unregistered DirectoryId and a BundleId that is in no stored bundle catalog (the batch replayed at step task#3).
3. Read FailedRequests[1] of the 200 response. AWS reports ErrorCode 'ResourceNotFound.Bundle' with ErrorMessage 'The specified bundle could not be found in the specified region.'; the emulator reports 'ResourceNotFound.Directory' with 'The specified directory could not be found in the specified region.'.
4. Re-replay fixture workspaces-create-workspaces-batch-start-stop-reboot step task#3 to confirm a fix.
