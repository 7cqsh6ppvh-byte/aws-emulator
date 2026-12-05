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
Issue-Commit: 6ee419f5596e55ab939665f00fb206420dccd441

# CreateWorkspaces per-item failure resolves the directory before the bundle, so an unresolvable element is reported ResourceNotFound.Directory where AWS reports ResourceNotFound.Bundle

> _Note: this issue was identified against the code base at commit `6ee419f5596e55ab939665f00fb206420dccd441`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateWorkspaces

## Description
Cause 1 of 1: CreateWorkspaces mis-attributes a per-element create failure to the wrong resource, so the FailedRequests entry's ErrorCode/ErrorMessage pair names the directory instead of the bundle.

AWS: CreateWorkspaces models no missing-resource error and always answers 200 (Smithy: CreateWorkspaces -> CreateWorkspacesResult{FailedRequests: FailedCreateWorkspaceRequests, PendingRequests: WorkspaceList}; modeled errors are only InvalidParameterValuesException and ResourceLimitExceededException, both HTTP 400). A batch element that cannot be created is reported, in its submitted position, as a FailedCreateWorkspaceRequest whose ErrorCode is the per-item ErrorType vocabulary value for the resource that failed to resolve (Smithy: FailedCreateWorkspaceRequest$ErrorCode -> ErrorType, "The error code that is returned if the WorkSpace cannot be created"; ErrorMessage is free text). The model publishes no precedence between an unresolvable DirectoryId and an unresolvable BundleId, so this is recorded behavior only: for the element at FailedRequests index 1 of this fixture's batch the recorded AWS response reports ErrorCode 'ResourceNotFound.Bundle' with ErrorMessage 'The specified bundle could not be found in the specified region.' — i.e. AWS attributes the refusal to the BUNDLE for this element, where the emulator attributes it to the directory. In both messages the entire sentence is FIXED text for its error class ('The specified bundle could not be found in the specified region.' / 'The specified directory could not be found in the specified region.'); neither carries any value from the request or from state, so the only request-derived thing here is WHICH of the two classes applies, selected by which of DirectoryId / BundleId the service judges unresolvable.

Emulator: for the same element it answers 200 with ErrorCode 'ResourceNotFound.Directory' and ErrorMessage 'The specified directory could not be found in the specified region.' at $.FailedRequests[1]. The handler resolves the element's CONTAINER first and reports the bundle only for an element whose directory already resolved, so an element that AWS refuses on the bundle is reported against the directory and the bundle code is never reached. The order is deliberate and documented in the crate as what AWS answers, so it is the stated rule that is wrong, not an accidental fall-through. $.FailedRequests[0] and the rest of the batch match, so this is specifically the resource-attribution rule for this element, not a batch-wide or serialization fault.

Why: FailedRequests is the only channel this operation has for per-element outcomes — the HTTP status is 200 either way. A client reads ErrorCode to decide what to do with the element: 'ResourceNotFound.Bundle' sends it to re-resolve a bundle via DescribeWorkspaceBundles or pick another BundleId, while 'ResourceNotFound.Directory' sends it to register or repair a directory. Against the emulator such a client remediates the wrong resource, retries the identical request, and gets the identical failure, and any code branching on the per-item code (retry classifiers, batch partitioning, operator alerting) takes the wrong branch. The ErrorMessage surfaced to an operator names the wrong missing resource for the same reason.

Fix: the per-element judgement in the service state — the create_workspace resolution order in service-com-amazonaws-workspaces-workspacesservice/src/state.rs, which the CreateWorkspaces handler consumes verbatim as the item's (code, message) pair. The directory-before-bundle precedence (and the doc comment asserting it is AWS's answer) is what must change so that an element AWS refuses on the bundle is reported with ERROR_CODE_BUNDLE_NOT_FOUND / MESSAGE_BUNDLE_NOT_FOUND; the handler itself needs no change, as it already echoes whatever pair the state returns.

Traces: workspaces-create-workspaces-batch-start-stop-reboot#task#3 ($.FailedRequests[1].ErrorCode, $.FailedRequests[1].ErrorMessage).

Related but NOT covering this: the open issue 20261108T072651Z-workspaces-describeworkspacebundles-nexttoken-is-an-internal-positional-offset-not.md is about DescribeWorkspaceBundles pagination tokens and owns a different replay key.

## Evidence
Fixture workspaces-create-workspaces-batch-start-stop-reboot, step task#3, operation CreateWorkspaces (service workspaces). Expected status 200, actual status 200 — the divergence is in the body:
  $.FailedRequests[1].ErrorCode: expected 'ResourceNotFound.Bundle', got 'ResourceNotFound.Directory'
  $.FailedRequests[1].ErrorMessage: expected 'The specified bundle could not be found in the specified region.', got 'The specified directory could not be found in the specified region.'
Sibling entries of the same FailedRequests list, including $.FailedRequests[0], matched, and no other key of the response diverged.

Code that produces the actual values: services/service-com-amazonaws-workspaces-workspacesservice/src/state.rs — create_workspace() checks `self.directories.contains_key(&request.directory_id)` first and returns (ERROR_CODE_DIRECTORY_NOT_FOUND, MESSAGE_DIRECTORY_NOT_FOUND) (around lines 1851-1856), and only then checks `self.bundle_ids.contains_key(&request.bundle_id)` to return (ERROR_CODE_BUNDLE_NOT_FOUND, MESSAGE_BUNDLE_NOT_FOUND) (around lines 1864-1869); the doc comment at lines 1812-1827 states directory-before-bundle is "what AWS answers for an element where neither resolves", which the recording contradicts. The constants themselves are correct spellings (lines 203-205, 222-227), and services/service-com-amazonaws-workspaces-workspacesservice/src/ops/create_workspaces.rs lines 178-212 echo the pair unchanged into FailedRequests.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Fixture workspaces-create-workspaces-batch-start-stop-reboot, step task#3, diverges: CreateWorkspaces returns 200 whose $.FailedRequests[1].ErrorCode is 'ResourceNotFound.Directory' instead of the recorded 'ResourceNotFound.Bundle', and $.FailedRequests[1].ErrorMessage is 'The specified directory could not be found in the specified region.' instead of 'The specified bundle could not be found in the specified region.'.
3. Equivalently, by hand: register a workspace directory, then call CreateWorkspaces with a batch whose elements reproduce that fixture's second failing element, and observe that the per-item ErrorCode names the directory rather than the bundle for the element AWS refuses on the bundle.
