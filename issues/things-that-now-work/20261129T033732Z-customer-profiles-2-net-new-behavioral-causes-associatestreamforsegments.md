Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: customer-profiles.associate-stream-for-segments-rejects-a-role-without-stream-describe-access customer-profiles.segment-stream-association-reads-running-then-stopped
Issue-Shape-Id: com.amazonaws.customerprofiles#CustomerProfiles_20200815
Issue-Key: customer-profiles.associate-stream-for-segments-rejects-a-role-without-stream-describe-access|_refusal#22|AssertionError|raise AssertionError(f"expected a refusal, but the call answered {result!r}")
Issue-Key: customer-profiles.segment-stream-association-reads-running-then-stopped|_refusal#29|AssertionError|raise AssertionError(f"the request was expected to be refused, but it returned {answer!r}")
Issue-Commit: 8fbcf01bbd935991f2f0673642f24e5afe1f2477

# customer-profiles: 2 net-new behavioral causes — AssociateStreamForSegments never authorizes the destination role and never refuses a second association while one is active

> _Note: this issue was identified against the code base at commit `8fbcf01bbd935991f2f0673642f24e5afe1f2477`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateStreamForSegments

## Description
`AssociateStreamForSegments` is now implemented (it is no longer the 501 scaffold that open issue 20261127T125822Z-customer-profiles-associatestreamforsegments-stub.md describes), but the handler accepts every well-formed request: it looks up the domain and unconditionally overwrites `domain.segment_stream`. Two refusals AWS makes are therefore served as HTTP 200 with an empty body. Both causes live in the same operation's handler in the same service; neither is covered by any open issue (the stub issue above is keyed to the operation's 501, and 20261129T000123Z-customer-profiles-refusal-messages-diverge-from-aws-wording.md covers GetStreamForSegments/StopUploadJob wording, not these).

Cause 1 of 2: the destination role is never authorized against the destination Kinesis stream.
AWS: Smithy — AssociateStreamForSegments requires DestinationArn (DestinationArnString, len 1..2048) and DestinationRoleArn (DestinationRoleArn, len 1..512, pattern `arn:aws:iam:.*:[0-9]+:`), and models `AccessDeniedException` (HTTP 403, "You do not have sufficient access to perform this action"). The model's DestinationRoleArn doc states the role "must grant the following Amazon Kinesis permissions to deliver segment membership events to the stream: kinesis:PutRecord kinesis:PutRecords kinesis:DescribeStream". Recorded behavior: a role that is assumable by profile.amazonaws.com and may PutRecord/PutRecords on the stream but has no kinesis:DescribeStream/DescribeStreamSummary is refused with code `AccessDeniedException` and the message `The provided role <role-arn> does not have permission to access the Kinesis Data Stream <stream-arn>.` — the fixed text is "The provided role ", " does not have permission to access the Kinesis Data Stream " and the trailing "."; the two variable parts are the request's DestinationRoleArn and DestinationArn, verbatim. After that refusal the domain must hold NO segment stream, so GetStreamForSegments answers ResourceNotFoundException "No segment event stream found for domain <domain-name>" (fixed text plus the requested DomainName). Granting describe then makes the same call succeed and GetStreamForSegments read State RUNNING on that stream and role. The recording also shows AWS answering a message beginning "Unable to assume the provided DestinationRoleArn " while a freshly created role is not yet assumable, i.e. assumability is checked before stream access.
Emulator: the call returns HTTP 200 with body `{}` for the describe-less role; no permission is consulted and the association is stored, so the domain now reports a stream AWS would never have associated.
Why: a client that relies on this refusal to validate its delivery role sees a green association that would never deliver on AWS; permission-regression tests pass against the emulator and the mis-scoped role reaches production. It also hides the required state effect — a refused association must leave the domain streamless.
Fix: the AssociateStreamForSegments handler's validation, before it writes `domain.segment_stream` — authorize the named role for kinesis:DescribeStream/DescribeStreamSummary (and the put actions) on the named stream against the emulator's IAM/Kinesis state and return the modeled AccessDeniedException instead, leaving the domain's segment_stream untouched.
Traces: customer-profiles.associate-stream-for-segments-rejects-a-role-without-stream-describe-access.

Cause 2 of 2: a second association while one is active is accepted instead of refused.
AWS: Smithy — the operation's own documentation states "A domain can have only one associated stream at a time"; the operation models `BadRequestException` (HTTP 400, "The input you provided is invalid"). Recorded behavior: with an association already in State RUNNING, calling AssociateStreamForSegments again on that domain (even with the same DestinationArn and DestinationRoleArn) is refused with code `BadRequestException` and the message `Domain already has an active stream association` — that text is entirely fixed, with no values taken from the request. Only after DisassociateStreamForSegments (which answers Message "Stream disassociated successfully" and leaves GetStreamForSegments at State STOPPED) may a new association be made.
Emulator: the handler comments that an association "REPLACES whatever the domain held" and overwrites `domain.segment_stream` unconditionally, answering HTTP 200 `{}`; no conflict is detected.
Why: a client reading AWS's one-stream-at-a-time rule gets no error and silently repoints an active segment-event stream, losing the AssociatedAt of the live association and any delivery to the previous destination, where AWS would have required an explicit disassociation first.
Fix: the AssociateStreamForSegments handler's validation/state check — when the domain's stored segment stream exists and is not STOPPED, return the modeled BadRequestException with that message and leave the existing association unchanged.
Traces: customer-profiles.segment-stream-association-reads-running-then-stopped.

## Evidence
Cause 1 — check customer-profiles.associate-stream-for-segments-rejects-a-role-without-stream-describe-access:
Expected (AWS): ClientError AccessDeniedException, Message "The provided role <role> does not have permission to access the Kinesis Data Stream <stream>." (HTTP 403), and the domain left with no segment stream.
Actual (emulator): no exception at all —
  AssertionError: expected a refusal, but the call answered {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/json', 'content-length': '2', ...}}}
(content-length 2 = the empty JSON body `{}`).

Cause 2 — check customer-profiles.segment-stream-association-reads-running-then-stopped:
Expected (AWS): the second AssociateStreamForSegments on a domain whose stream reads State RUNNING raises ('BadRequestException', 'Domain already has an active stream association') (HTTP 400).
Actual (emulator):
  AssertionError: the request was expected to be refused, but it returned {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/json', 'content-length': '2', ...}}}

Source: services/service-com-amazonaws-customerprofiles-customerprofiles-20200815/src/ops/associate_stream_for_segments.rs lines 141-172 — `handle` resolves the domain (ResourceNotFoundException only) and then sets `domain.segment_stream = Some(StoredSegmentStream::associated(...))` with no authorization check and no check of an existing association.

## Steps to Reproduce
Cause 1:
1. Boot the emulator; create a Kinesis stream and read its StreamARN.
2. Create an IAM role trusted by profile.amazonaws.com and attach an inline policy granting ONLY kinesis:PutRecord and kinesis:PutRecords on that stream ARN (no kinesis:DescribeStream / DescribeStreamSummary).
3. CreateDomain, then call AssociateStreamForSegments(DomainName=<domain>, DestinationArn=<stream arn>, DestinationRoleArn=<role arn>).
4. Observe HTTP 200 with body `{}`. AWS refuses with 403 AccessDeniedException "The provided role <role arn> does not have permission to access the Kinesis Data Stream <stream arn>."
5. Call GetStreamForSegments(DomainName=<domain>): the emulator reports an association; on AWS it answers 404 ResourceNotFoundException "No segment event stream found for domain <domain>".

Cause 2:
1. Boot the emulator; create a domain, a Kinesis stream and a role granting PutRecord/PutRecords/DescribeStream/DescribeStreamSummary/ListShards on the stream.
2. AssociateStreamForSegments once; confirm GetStreamForSegments reads State RUNNING.
3. Call AssociateStreamForSegments again with the same DomainName, DestinationArn and DestinationRoleArn.
4. Observe HTTP 200 with body `{}`. AWS refuses with 400 BadRequestException "Domain already has an active stream association" and keeps the existing association (including its AssociatedAt).
