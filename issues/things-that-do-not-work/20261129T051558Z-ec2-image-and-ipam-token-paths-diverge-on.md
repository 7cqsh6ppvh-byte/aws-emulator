Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-image-copy-and-fpga-invalid-input-errors
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-image-copy-and-fpga-invalid-input-errors ec2-image-usage-report-describes ec2-ipam-consolidated-delete-and-deprovision-lifecycle ec2-create-image-copy-and-usage-report
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|CreateImage|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|CreateImage|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|DescribeImageUsageReports|2xx->4xx|$.DescribeImageUsageReportsResponse
Issue-Key: ec2|DescribeImageUsageReports|2xx->4xx|status
Issue-Key: ec2|DescribeImages|2xx->4xx|$
Issue-Key: ec2|DescribeImages|2xx->4xx|$.DescribeImagesResponse.imagesSet
Issue-Key: ec2|CreateIpamExternalResourceVerificationToken|2xx->2xx|$.CreateIpamExternalResourceVerificationTokenResponse.ipamExternalResourceVerificationToken.ipamExternalResourceVerificationTokenId
Issue-Key: ec2|CreateIpamExternalResourceVerificationToken|2xx->2xx|$.CreateIpamExternalResourceVerificationTokenResponse.ipamExternalResourceVerificationToken.state
Issue-Key: ec2|CreateIpamExternalResourceVerificationToken|2xx->2xx|$.CreateIpamExternalResourceVerificationTokenResponse.ipamExternalResourceVerificationToken.tokenName
Issue-Key: ec2|DeleteIpamExternalResourceVerificationToken|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|DeleteIpamExternalResourceVerificationToken|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|CreateImageUsageReport|2xx->2xx|$.CreateImageUsageReportResponse.reportId
Issue-Related: 20261127T205235Z-ec2-aws-owned-ami-snapshot-and-prefix-list.md
Issue-Commit: 0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb

# ec2 image and IPAM-token paths diverge on id refusal class and resource state (6 causes)

> _Note: this issue was identified against the code base at commit `0b3d41ab20c0e9cafa7ef09e70dc3e94492eb3cb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateImage

## Description
This is a BUNDLE OF 6 CAUSES, all in the ec2 crate: the image (AMI / image-usage-report) and the IPAM external-resource-verification-token slices classify identifier refusals by the wrong error class, answer a refusal where AWS answers an empty result set, and settle resource state instantly instead of through AWS's transitional states. All six must be closed before the issue is submitted.

Note on the Smithy model: the ec2 service model is ec2Query and binds NO error shapes to any of these operations (smithy_query query=operation on CreateImage, DescribeImages, DescribeImageUsageReports, CreateImageUsageReport, CreateIpamExternalResourceVerificationToken, DeleteIpamExternalResourceVerificationToken all return errors: []), so every error code and message below is grounded in the recorded response, labelled 'recorded behavior only'. Member names and enum value sets ARE taken from the model and cited per cause.

Cause 1 of 6 — CreateImage refuses a well-formed but unknown InstanceId as malformed.
AWS: recorded behavior only (no modeled errors). Smithy: CreateImage.InstanceId is @required, target com.amazonaws.ec2#InstanceId. AWS distinguishes a syntactically invalid instance id (InvalidInstanceID.Malformed) from a syntactically valid one that no instance matches (InvalidInstanceID.NotFound). For an id of the modern long form — 'i-' followed by 17 hexadecimal characters — that no instance matches, AWS answers HTTP 400 with Code 'InvalidInstanceID.NotFound' and Message "The instance ID '<InstanceId from the request>' does not exist". Fixed text: "The instance ID '" ... "' does not exist"; the only variable part is the instance id echoed from the request.
Emulator: HTTP 400 with Code 'InvalidInstanceID.Malformed' and Message "The instance ID '<id>' is malformed" — i.e. the handler's id check rejects the well-formed 17-hex-character form as syntactically invalid and never reaches the existence lookup.
Why: a client that retries on Malformed (a bug in its own request) versus NotFound (the instance is gone / wrong region / not yet visible) takes the wrong branch; SDK waiters and Terraform-style reconcilers treat Malformed as fatal and NotFound as retryable/absent, so an absent instance is reported as a malformed request.
Fix: the identifier validation in front of the CreateImage handler in the ec2 crate — the long-form id grammar must accept 'i-' + 17 hex characters and fall through to the state lookup, which raises the NotFound class.
Traces: ec2-image-copy-and-fpga-invalid-input-errors#task#2.

Cause 2 of 6 — DescribeImageUsageReports answers a 400 refusal where AWS answers an empty report set.
AWS: recorded behavior only. Smithy: DescribeImageUsageReports output member ImageUsageReports (xmlName imageUsageReportSet) is a list and is not @required; the operation is paginated. A describe whose selector matches no report is a successful empty read: HTTP 200 with DescribeImageUsageReportsResponse carrying requestId and an empty imageUsageReportSet, no Errors element.
Emulator: HTTP 400 with no DescribeImageUsageReportsResponse body at all (the replay reports 'status: expected 200, got 400' and '$.DescribeImageUsageReportsResponse: missing'); the divergence record does not expose the emulator's error code, so it is not quoted here — whatever it is, no refusal belongs on this path.
Why: 'no rows' is the normal steady state of a describe; raising a 400 makes an empty list indistinguishable from a bad request, breaks pagination loops and makes polling for report disappearance impossible.
Fix: the DescribeImageUsageReports handler in the ec2 crate — a selector that resolves to nothing must serialize a 200 with an empty imageUsageReportSet instead of raising.
Traces: ec2-image-usage-report-describes#task#10.

Cause 3 of 6 — DescribeImages refuses a deregistered AMI id instead of answering an empty imagesSet.
AWS: recorded behavior only. Smithy: DescribeImages output member Images (xmlName imagesSet) is a non-required list. After the AMI has been deregistered, AWS keeps the id recognized and answers HTTP 200 with an empty imagesSet for a DescribeImages that names it, which is what lets a teardown poll observe the image going away.
Emulator: HTTP 400 with Code 'InvalidAMIID.NotFound' and Message "The image id '[<ami id>]' does not exist", repeated for the whole 60s poll window (21 attempts), so the poll never converges. Fixed text of the emulator's message: "The image id '[" ... "]' does not exist"; the bracketed AMI id is the value echoed from the request. The requirement on this path is not a different message but no error at all: 200 with an empty imagesSet.
Why: every deregister-then-wait flow (CLI waiters, CloudFormation-style teardown, the SDK's image-deleted polling) hangs or errors out, and a client cannot tell a deleted image from an invalid request.
Fix: the DescribeImages handler / image state in the ec2 crate — deregistration must remove the image from the result set while leaving the id recognized, not convert the read into InvalidAMIID.NotFound.
Traces: ec2-image-usage-report-describes#teardown#13.

Cause 4 of 6 — CreateIpamExternalResourceVerificationToken reports the token already created.
AWS: recorded behavior only for the value, model-grounded for the member and its domain. Smithy: IpamExternalResourceVerificationToken.State targets the enum com.amazonaws.ec2#IpamExternalResourceVerificationTokenState with values create-in-progress, create-complete, create-failed, delete-in-progress, delete-complete, delete-failed. The create call returns the token in its initial transitional state 'create-in-progress'; it reaches 'create-complete' only on a later read.
Emulator: returns state 'create-complete' in the CreateIpamExternalResourceVerificationToken response itself, skipping the transitional state. The same cluster also reports the response's ipamExternalResourceVerificationTokenId and tokenName failing the recorded shape check (the emulator mints 'ipam-ervt-' + a zero-padded sequential counter and the literal tokenName 'ipam-verification-token'); the requirement there is the id/name FORM AWS mints, not the recorded run's literal value.
Why: a client that waits for create-in-progress -> create-complete never observes a transition, so state-machine code that asserts the documented progression (or that only starts polling after seeing an in-progress state) is driven down an impossible path.
Fix: the CreateIpamExternalResourceVerificationToken handler and the token state in the ec2 crate — mint the token in create-in-progress and let the read path settle it.
Traces: ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#16.

Cause 5 of 6 — DeleteIpamExternalResourceVerificationToken answers IncorrectState for a token that is gone.
AWS: recorded behavior only. Once the token has been deleted, its id no longer resolves, and a further delete answers HTTP 400 with Code 'InvalidIpamExternalResourceVerificationTokenId.NotFound' and Message "The ipam-external-resource-verification-token ID '<token id from the request>' does not exist". Fixed text: "The ipam-external-resource-verification-token ID '" ... "' does not exist"; the only variable part is the token id echoed from the request.
Emulator: HTTP 400 with Code 'IncorrectState' and Message "ipam-external-resource-verification-token '<token id>' is in the 'delete-in-progress' state." — the deleted token is retained in a terminal-looking delete-in-progress state, so the refusal is classified as a state conflict rather than a missing resource.
Why: NotFound is the idempotent/absent answer a delete-retry and a reconciler treat as success-equivalent, while IncorrectState reads as 'try again later'; a cleanup loop therefore spins forever on a token that no longer exists.
Fix: the DeleteIpamExternalResourceVerificationToken handler and the token lifecycle in the ec2 crate — a completed delete must drop the token so the id lookup raises the NotFound class. The analogous already-open issue 20261124T160014Z-ec2-ipam-2-net-new-causes-deleteipampool-on.md covers DeleteIpamPool only and does not carry this operation's replay key.
Traces: ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#19.

Cause 6 of 6 — CreateImageUsageReport mints a reportId that is not of AWS's form.
AWS: recorded behavior only. Smithy: CreateImageUsageReport output member ReportId (xmlName reportId) targets com.amazonaws.ec2#ImageUsageReportId; AWS mints an opaque id of the form 'imgusgrpt-' followed by a 17-character hexadecimal suffix drawn at random. The recorded value is redacted to a shape assertion, so the requirement is the id FORM, never a particular recorded value.
Emulator: returns 'imgusgrpt-000000000000000e6' — a zero-padded global sequence counter — which fails the recorded id shape. Hypothesis: the ec2 crate mints every resource id from one monotonic counter instead of a per-type random suffix generator.
Why: clients and fixtures that validate or correlate ec2 ids by their documented form reject the value, and a predictable counter leaks and collides across resource types.
Fix: the id minting used by the CreateImageUsageReport handler in the ec2 crate.
Traces: ec2-create-image-copy-and-usage-report#task#8.

Related open issues (none of them carries any of the six replay keys above): 20261128T132842Z-ec2-image-slice-6-net-new-causes-describeimages.md and 20261125T150300Z-ec2-2-net-new-causes-describeimages-refuses-a.md describe neighbouring DescribeImages / DescribeImageUsageReports refusals; 20261118T110421Z-ec2-copyfpgaimage-collapses-a-well-formed-but-unknown-source.md and 20261120T094145Z-ec2-image-id-refusals-diverge-deletefpgaimage-misclassifies-a.md describe the same Malformed-vs-NotFound confusion on FPGA-image ids.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (458 fixtures, 4304 steps, 544 mismatched).

Cause 1 — ec2-image-copy-and-fpga-invalid-input-errors#task#2, CreateImage, 400/400:
  $.Response.Errors.Error.Code: expected 'InvalidInstanceID.NotFound', got 'InvalidInstanceID.Malformed'
  $.Response.Errors.Error.Message: expected "The instance ID 'i-00000000000000000' does not exist", got "The instance ID 'i-00000000000000000' is malformed"
  (the id is the request's InstanceId; the fixed text is "The instance ID '...' does not exist")

Cause 2 — ec2-image-usage-report-describes#task#10, DescribeImageUsageReports:
  status: expected 200, got 400
  $.DescribeImageUsageReportsResponse: missing (expected {'requestId': <shaped>, 'imageUsageReportSet': ''}, got None)

Cause 3 — ec2-image-usage-report-describes#teardown#13, DescribeImages:
  status: expected 200, got 400
  poll capped at 60s after 21 attempts; got {'Response': {'Errors': {'Error': {'Code': 'InvalidAMIID.NotFound', 'Message': "The image id '[ami-000000000000000d7]' does not exist"}}}}
  expected $.DescribeImagesResponse.imagesSet to become '' (empty)

Cause 4 — ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#16, CreateIpamExternalResourceVerificationToken, 200/200:
  $...ipamExternalResourceVerificationToken.state: expected 'create-in-progress', got 'create-complete'
  $...ipamExternalResourceVerificationTokenId: expected <shaped-not-asserted>, got 'ipam-ervt-000000000000000ca' (shape check failed)
  $...tokenName: expected <shaped-not-asserted>, got 'ipam-verification-token' (shape check failed)

Cause 5 — ec2-ipam-consolidated-delete-and-deprovision-lifecycle#task#19, DeleteIpamExternalResourceVerificationToken, 400/400:
  $.Response.Errors.Error.Code: expected 'InvalidIpamExternalResourceVerificationTokenId.NotFound', got 'IncorrectState'
  $.Response.Errors.Error.Message: expected "The ipam-external-resource-verification-token ID 'ipam-ervt-000000000000000ca' does not exist", got "ipam-external-resource-verification-token 'ipam-ervt-000000000000000ca' is in the 'delete-in-progress' state."

Cause 6 — ec2-create-image-copy-and-usage-report#task#8, CreateImageUsageReport, 200/200:
  $.CreateImageUsageReportResponse.reportId: expected <shaped-not-asserted>, got 'imgusgrpt-000000000000000e6' (shape check failed)

Model evidence: smithy_query(query=operation) on all six operations returns errors: [] (ec2Query binds no error shapes), CreateImage.InstanceId @required, DescribeImages.Images xmlName imagesSet, DescribeImageUsageReports.ImageUsageReports xmlName imageUsageReportSet, CreateImageUsageReport.ReportId target ImageUsageReportId; smithy_query(query=shape, shape=IpamExternalResourceVerificationTokenState) -> enum values [create-in-progress, create-complete, create-failed, delete-in-progress, delete-complete, delete-failed].

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from this checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1).
3. Cause 1: fixture ec2-image-copy-and-fpga-invalid-input-errors, step task#2 — CreateImage with a well-formed 17-hex-character instance id that no instance matches; compare Response.Errors.Error.Code/Message.
4. Cause 2: fixture ec2-image-usage-report-describes, step task#10 — DescribeImageUsageReports for a selector that matches no report; expect 200 with an empty imageUsageReportSet.
5. Cause 3: fixture ec2-image-usage-report-describes, step teardown#13 — deregister the AMI, then DescribeImages naming that id; expect 200 with an empty imagesSet, not InvalidAMIID.NotFound.
6. Cause 4: fixture ec2-ipam-consolidated-delete-and-deprovision-lifecycle, step task#16 — CreateIpamExternalResourceVerificationToken; inspect ipamExternalResourceVerificationToken.state.
7. Cause 5: same fixture, step task#19 — delete the token, then DeleteIpamExternalResourceVerificationToken again; compare Code/Message.
8. Cause 6: fixture ec2-create-image-copy-and-usage-report, step task#8 — CreateImageUsageReport; inspect the minted reportId form.
9. Re-replay all six steps after fixing; all six must pass.
