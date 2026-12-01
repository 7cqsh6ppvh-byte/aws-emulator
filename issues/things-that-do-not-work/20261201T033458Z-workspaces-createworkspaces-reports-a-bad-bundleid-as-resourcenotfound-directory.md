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
Issue-Commit: b98c244d7a5fb4b159b2feab940c574e2ee3dd37

# CreateWorkspaces reports a bad BundleId as ResourceNotFound.Directory instead of ResourceNotFound.Bundle

> _Note: this issue was identified against the code base at commit `b98c244d7a5fb4b159b2feab940c574e2ee3dd37`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateWorkspaces

## Description
Cause 1 of 1: CreateWorkspaces misclassifies a per-item failure, blaming the directory for a request whose BundleId is the unresolvable member.

AWS: CreateWorkspaces is a batch operation that always answers HTTP 200 and reports per-item failures in FailedRequests, each entry being a FailedCreateWorkspaceRequest { WorkspaceRequest, ErrorCode, ErrorMessage } (Smithy: CreateWorkspaces output member FailedRequests -> FailedCreateWorkspaceRequests -> FailedCreateWorkspaceRequest; ErrorCode targets ErrorType, an unconstrained string; ErrorMessage targets Description). Each WorkspaceRequest carries three required members, DirectoryId (@pattern ^(d-[0-9a-f]{8,63}$)|(wsd-[0-9a-z]{8,63}$)$) and BundleId (@pattern ^wsb-[0-9a-z]{8,63}$) and UserName, so the directory and the bundle are resolved independently and the failure entry must name the member that actually failed to resolve. The ErrorCode/ErrorMessage vocabulary itself is recorded behavior only (ErrorType is a bare string in the model): the recording shows a request whose DirectoryId resolves but whose BundleId does not, and AWS answers 200 with ErrorCode 'ResourceNotFound.Bundle' and ErrorMessage 'The specified bundle could not be found in the specified region.' The message is entirely fixed text for this error class -- it interpolates nothing from the request, so the wording above is the requirement verbatim; the sibling directory class is likewise the fixed text 'The specified directory could not be found in the specified region.' and the discriminator between the two is which member did not resolve, never a fixed precedence.

Emulator: for the same batch element the emulator answers HTTP 200 (status matches) but emits the directory variant of the pair: $.FailedRequests[1].ErrorCode = 'ResourceNotFound.Directory' instead of 'ResourceNotFound.Bundle', and $.FailedRequests[1].ErrorMessage = 'The specified directory could not be found in the specified region.' instead of 'The specified bundle could not be found in the specified region.' The other FailedRequests entries and PendingRequests in the same response match, so the emulator is resolving the batch but attributing this element's failure to the wrong required member -- consistent with its per-item validation either short-circuiting on a directory lookup before it ever resolves BundleId, or with a single catch-all not-found entry that is always built from the directory template.

Why: a client cannot tell which input it must correct. Callers branch on ErrorCode to decide whether to re-resolve bundles (DescribeWorkspaceBundles) or directories (DescribeWorkspaceDirectories) before retrying the failed subset; told 'ResourceNotFound.Directory' for a directory that is in fact present and registered, a provisioning workflow re-checks or re-registers a healthy directory, retries the identical request, and loops -- while the genuinely bad BundleId is never surfaced. Operators and tests that assert on the error text see a wrong, confidently-worded diagnosis rather than a missing one.

Fix: in the workspaces service crate, the CreateWorkspaces handler's per-item validation for each WorkspaceRequest -- resolve DirectoryId and BundleId independently against state and build the FailedCreateWorkspaceRequest entry from whichever lookup failed (bundle-not-found must win when the directory resolves), rather than emitting a single directory-shaped not-found entry. The ErrorCode/ErrorMessage pair must be selected together so code and text never disagree.

Traces: workspaces-create-workspaces-batch-start-stop-reboot#task#3 (cluster member: workspaces-create-workspaces-batch-start-stop-reboot#task#3).

## Evidence
Fixture workspaces-create-workspaces-batch-start-stop-reboot, step task#3, operation CreateWorkspaces (service workspaces). Expected status 200, actual status 200 -- body diverges on two fields of the same FailedRequests element:

  $.FailedRequests[1].ErrorCode
    expected: 'ResourceNotFound.Bundle'
    actual:   'ResourceNotFound.Directory'

  $.FailedRequests[1].ErrorMessage
    expected: 'The specified bundle could not be found in the specified region.'
    actual:   'The specified directory could not be found in the specified region.'

Both expected strings are the fixed text of the bundle-not-found error class (no request- or state-derived values appear in either message). Verdict: mismatch; divergence_key service=workspaces|CreateWorkspaces|status=200->200|keys=$.FailedRequests[1].ErrorCode,$.FailedRequests[1].ErrorMessage. Model references: CreateWorkspaces (FailedRequests -> FailedCreateWorkspaceRequest{ErrorCode: ErrorType, ErrorMessage: Description}); WorkspaceRequest.BundleId @pattern ^wsb-[0-9a-z]{8,63}$, WorkspaceRequest.DirectoryId @pattern ^(d-[0-9a-f]{8,63}$)|(wsd-[0-9a-z]{8,63}$)$, both required.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture workspaces-create-workspaces-batch-start-stop-reboot up to step task#3: a CreateWorkspaces call whose Workspaces list mixes creatable requests with a request that names a registered, resolvable DirectoryId together with a BundleId that does not exist in the region.
3. Read the 200 response body and inspect the FailedRequests entry for that element (index 1).
4. Observed: ErrorCode 'ResourceNotFound.Directory' and ErrorMessage 'The specified directory could not be found in the specified region.'
5. Expected (AWS/recorded): ErrorCode 'ResourceNotFound.Bundle' and ErrorMessage 'The specified bundle could not be found in the specified region.', because the directory resolves and only the bundle does not.
6. Cross-check that the same directory is accepted by the other elements of the same batch (they appear in PendingRequests), confirming the directory is present and the attribution is wrong.
