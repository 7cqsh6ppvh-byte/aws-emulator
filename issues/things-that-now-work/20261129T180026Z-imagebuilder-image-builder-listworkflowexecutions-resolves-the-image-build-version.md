Issue-Source: trace-sweep-divergence
Issue-Trace: imagebuilder-list-workflow-executions-of-an-unbuilt-image
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: imagebuilder-list-workflow-executions-of-an-unbuilt-image imagebuilder-list-workflow-executions-refusals
Issue-Shape-Id: com.amazonaws.imagebuilder#imagebuilder
Issue-Key: imagebuilder|ListWorkflowExecutions|2xx->4xx|$.imageBuildVersionArn
Issue-Key: imagebuilder|ListWorkflowExecutions|2xx->4xx|$.workflowExecutions
Issue-Key: imagebuilder|ListWorkflowExecutions|2xx->4xx|status
Issue-Key: imagebuilder|ListWorkflowExecutions|4xx->2xx|$.message
Issue-Key: imagebuilder|ListWorkflowExecutions|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: imagebuilder|ListWorkflowExecutions|4xx->2xx|status
Issue-Commit: 1f1100ade653b9158ef16027ac1af515aabc45d8

# Image Builder ListWorkflowExecutions resolves the image build version backwards: rejects a real unbuilt image, accepts a nonexistent one

> _Note: this issue was identified against the code base at commit `1f1100ade653b9158ef16027ac1af515aabc45d8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListWorkflowExecutions

## Description
ListWorkflowExecutions gets its image-build-version lookup inverted: it refuses a well-formed ARN that names an existing image build version which has not run any workflow, and it happily answers 200 for an ARN that names no image at all. Both causes are the same component — the handler's resolution of `imageBuildVersionArn` against stored image state — but they are two distinct faults and BOTH must be fixed.

Cause 1 of 2: a valid image build version with no workflow executions is refused with 400 instead of returning an empty list.
AWS: Smithy: ListWorkflowExecutions, POST /ListWorkflowExecutions, http code 200; input member `imageBuildVersionArn` is @required with pattern ^arn:aws[^:]*:imagebuilder:[^:]+:(?:[0-9]{12}|aws(?:-[a-z-]+)?):image/[a-z0-9-_]+/[0-9]+\.[0-9]+\.[0-9]+/[0-9]+$. ListWorkflowExecutionsResponse documents `workflowExecutions` as "an array of runtime details that represents each time a workflow ran for the requested image build version" and `imageBuildVersionArn` as the ARN "for which you requested a list of workflow runtime details". An image build version that exists but has recorded no workflow run is not an error condition: AWS answers 200 with `workflowExecutions` as an empty list and echoes `imageBuildVersionArn` back unchanged (the request's own ARN value, not a fixed string). The modeled client errors (ClientException, InvalidRequestException, InvalidPaginationTokenException, ForbiddenException) do not cover "exists but has no executions".
Emulator: returns HTTP 400 for that request. `workflowExecutions` is absent entirely (expected []) and the echoed `imageBuildVersionArn` is absent, so no part of the success shape is produced.
Why: a client polling an image build's workflow progress from the moment the build is created cannot distinguish "no workflow has started yet" from a malformed request. SDK pagination over `workflowExecutions` raises a client error on the first page instead of yielding zero items, so any build-monitoring loop fails at step one rather than waiting for the first execution to appear.
Fix: the ListWorkflowExecutions handler's image-build-version resolution — an ARN that resolves to a known image build version with an empty execution set must take the 200 path and serialize `workflowExecutions: []` plus the echoed `imageBuildVersionArn` (and `requestId`), not fall through to a 400.
Traces: imagebuilder-list-workflow-executions-of-an-unbuilt-image#task#2 (representative); also imagebuilder-list-workflow-executions-refusals#task#3.

Cause 2 of 2: an ARN naming an image build version that does not exist is answered 200 instead of refused 404.
AWS: recorded behavior only for the error selection — the model binds no ResourceNotFoundException to ListWorkflowExecutions, but the recording shows AWS refusing an unknown image build version with HTTP 404, an `x-amzn-errortype` error header, and the body member `message`. Smithy: ResourceNotFoundException is httpError 404, errorKind client, documented "At least one of the resources referenced by your request does not exist", with a single `message` member. The recorded message follows Image Builder's standard missing-resource template: the fixed text is "The following required resource '" + <resource type> + "' cannot be found: '" + <arn> + "'." — here the resource type is the literal `Image` and the ARN is the caller's own `imageBuildVersionArn` value taken verbatim from the request. The ARN in any one recording (e.g. an us-east-1 image/.../1.0.0/1 ARN) is the request's value filling that template, not part of the requirement.
Emulator: returns HTTP 200 with no `message` member and no `x-amzn-errortype` header, i.e. it serves a success response for an image build version it holds no state for. Combined with cause 1 this is exactly inverted: present-but-empty is refused, absent is accepted.
Why: a client that mistypes or stales an image build version ARN — or that queries a build in the wrong Region/account — is told the call succeeded and sees an empty-looking execution list, so it concludes the build has simply not started workflows yet and waits forever instead of surfacing a not-found error. Error-handling branches keyed on 404/ResourceNotFoundException are never exercised against the emulator.
Fix: the ListWorkflowExecutions handler's validation/lookup must, after the ARN pattern check passes, look the image build version up in state and raise the 404 ResourceNotFoundException path (error header + `message` built from the template above with the requested ARN substituted) when it is absent.
Traces: imagebuilder-list-workflow-executions-refusals#task#5.

No already-open issue covers either cause: 20261128T000127Z-imagebuilder-image-builder-skips-its-own-request-validation-and.md covers CreateWorkflow/ListWorkflowStepExecutions validation and duplicate-version refusals, and 20261128T000127Z-imagebuilder-image-builder-workflow-mutations-omit-requestid-from-the.md covers a missing requestId on workflow mutations — neither owns the ListWorkflowExecutions status inversion above.

## Evidence
Cause 1 — fixture imagebuilder-list-workflow-executions-of-an-unbuilt-image, step task#2 (cluster also covers imagebuilder-list-workflow-executions-refusals#task#3):
  expected status 200, actual status 400
  $.workflowExecutions: missing (expected [], got None)
  $.imageBuildVersionArn: missing (expected the requested image build version ARN, got None)

Cause 2 — fixture imagebuilder-list-workflow-executions-refusals, step task#5:
  expected status 404, actual status 200
  $.message: missing (expected "The following required resource 'Image' cannot be found: '<requested imageBuildVersionArn>'.", got None)
  $headers.x-amzn-errortype: missing (expected an error type header naming the 404 client error, got None)

Smithy references used: ListWorkflowExecutions (http POST /ListWorkflowExecutions, code 200; imageBuildVersionArn @required + ARN pattern; errors ClientException/InvalidRequestException/InvalidPaginationTokenException/ForbiddenException/CallRateLimitExceededException/ServiceException/ServiceUnavailableException), ListWorkflowExecutionsResponse (workflowExecutions, imageBuildVersionArn, requestId, nextToken, message), ResourceNotFoundException (httpError 404, client, member message).

## Steps to Reproduce
1. Replay fixture imagebuilder-list-workflow-executions-of-an-unbuilt-image against the emulator and stop at step task#2: create an image recipe/infrastructure configuration and an image build version, then call ListWorkflowExecutions with that build version's ARN before any workflow has run. The emulator answers 400; AWS answers 200 with workflowExecutions: [] and the ARN echoed in imageBuildVersionArn.
2. Replay fixture imagebuilder-list-workflow-executions-refusals and stop at step task#5: call ListWorkflowExecutions with a syntactically valid image build version ARN that was never created (e.g. in another Region). The emulator answers 200 with no message body; AWS answers 404 with x-amzn-errortype set and message "The following required resource 'Image' cannot be found: '<the ARN sent>'."
3. Step task#3 of imagebuilder-list-workflow-executions-refusals reproduces cause 1 as well.
