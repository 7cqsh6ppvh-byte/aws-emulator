Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected|run#32|AssertionError|assert after["ETag"] == etag_before, (
Issue-Commit: ecea302e2dcb4f8c967a4c8a92679b83c292ff50

# cloudfront: 2 causes — a rejected CloudFront Function write rotates the function's DEVELOPMENT ETag, and an associated CLOUDFRONT web ACL is still not enforced at the edge

## Resolution

Read this section before the report below: the report is the account the finder filed, and the two
causes it bundles ended in different places, so this file holds ONE of them.

**Cause 1 of 2 — FIXED, and this file's remaining subject.** A CloudFront function stage's version
token identifies the code and the configuration that stage holds, so a write that stores exactly what
is already there mints no token and moves no `LastModifiedTime`
(`services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/src/state/functions.rs`,
`function_stage_already_holds`, read by `apply_function_update` and by
`apply_connection_function_update`). A refused write already left the version alone, since every
refusal is decided before anything is written. The rule is pinned by
`tests/all/function_write_versions_only_a_change.rs`, and the check
`cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected` — the one replay key this
file now carries — passes.

**Cause 2 of 2 — NOT FIXED, and no longer this file's: it is filed OPEN as
`issues/things-that-do-not-work/20261207T000000Z-cloudfront-the-web-acl-edge-check-needs-an-origin-on-the-public-internet.md`,
which carries its trace id and its replay key
(`cloudfront.web-acl-association-enforced-at-edge`) and the measurement behind it.** In short: the web
ACL enforcement that cause calls absent is implemented and pinned by two suites, and what the check
still cannot reach is its BASELINE leg, whose single custom origin is a host on the public internet —
which the emulator's in-process origin fetch cannot reach and must not dial. Nothing about that cause
is claimed to work here; the open file is where its state is recorded.

> _Note: this issue was identified against the code base at commit `ecea302e2dcb4f8c967a4c8a92679b83c292ff50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateFunction

## Description
TWO root causes in the cloudfront service; a fixer must close BOTH before submitting. Numbered below, each with its own failing check ids.

Cause 1 of 2: a CloudFront Function write that is REJECTED (and the rollback that follows it) still bumps the function's resource version, so DescribeFunction(Stage=DEVELOPMENT) reports a new ETag for a function whose configuration never changed.
AWS:      recorded behavior only — the model states the version contract but not the no-op rule. Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): UpdateFunction is PUT /2020-05-31/function/{Name}, code 200, input {Name @required @httpLabel pattern ^[a-zA-Z0-9-_]{1,64}$, IfMatch @required @httpHeader If-Match, FunctionConfig @required, FunctionCode @required blob}, errors FunctionSizeLimitExceeded(413), InvalidArgument(400), InvalidIfMatchVersion(400), NoSuchFunctionExists(404), PreconditionFailed(412), UnsupportedOperation(400); DescribeFunction is GET /2020-05-31/function/{Name}/describe and returns the current ETag in the ETag header. Recorded behavior: when a stack update that adds a SECOND KeyValueStoreAssociation to an AWS::CloudFront::Function is refused (the Fn resource reaches UPDATE_FAILED with HandlerErrorCode InvalidRequest, the stack ends UPDATE_ROLLBACK_COMPLETE) nothing about the deployed function moves — the DEVELOPMENT ETag read before the update is still the current DEVELOPMENT ETag after the rollback, the LIVE ETag is unchanged, the associations are unchanged, and the pre-update ETag is still a usable If-Match for the next UpdateFunction. A refused write and a rollback that restores an unchanged configuration are both no-ops on the resource's version.
Emulator: the configuration is preserved (the check's `assoc_after == assoc` assertion passed) but the version is not: DescribeFunction(Stage='DEVELOPMENT') reports a NEW ETag after the refused update and rollback — observed 'EGZNI4PND7H2S3' before and 'E89FKDDMX3R403' after (both are per-run values; the requirement is that the two are IDENTICAL, not these strings). Something on the refused-update/rollback path commits a write and re-derives the ETag although no member changed.
Why:      the ETag is CloudFront's optimistic-concurrency token. A caller that read the ETag, had its write refused, and retries with that ETag is answered InvalidIfMatchVersion/PreconditionFailed instead of the real refusal for its request, so the actual validation error (here InvalidArgument 'The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function.') is never surfaced and the retry looks like a lost-update conflict. Conversely a rotated version makes an unchanged function look modified, so deployment tooling and drift detection report a change that never happened, and a rejected write becomes indistinguishable from an applied one.
Fix:      the CloudFront Functions state/commit path for UpdateFunction (PUT /2020-05-31/function/{Name}) and for the configuration restore the CloudFormation AWS::CloudFront::Function provider issues during rollback — validate before committing, and make a refused write and a write that changes no member leave the stored record's version (and therefore the ETag of both DEVELOPMENT and LIVE) untouched. Related, NOT covering: the open issue 20261203T052744Z-cloudfront-function-publish-and-invalidation-completion-never-update.md concerns function publish/invalidation STATUS, not the version rotated by a refused write, and does not carry this check's replay key.
Traces:   cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected.

Cause 2 of 2: a WAFv2 CLOUDFRONT-scope web ACL associated with a deployed distribution produces no observable change at the edge, so the 200 -> 403 -> 200 associate/disassociate workflow never reaches a verdict. This REOPENS the fixed issue 20261110T105638Z-cloudfront-4-net-new-causes-origin-group-failover.md, which carries exactly this check's replay key (cloudfront.web-acl-association-enforced-at-edge) and claimed WAF web-ACL enforcement at the served edge as fixed; the same enforcement gap was also claimed fixed as Cause 1 of 20261121T003208Z-cloudfront-2-net-new-causes-an-associated-cloudfront.md.
AWS:      recorded behavior only for the edge path; the control-plane binding is modeled. Smithy: AssociateDistributionWebACL is PUT /2020-05-31/distribution/{Id}/associate-web-acl, code 200, input {Id @required @httpLabel, WebACLArn @required, IfMatch @httpHeader If-Match}, errors AccessDenied(403), EntityLimitExceeded(400), EntityNotFound(404), InvalidArgument(400), InvalidIfMatchVersion(400), PreconditionFailed(412); DisassociateDistributionWebACL is the mirror route. Recorded behavior: a freshly Deployed distribution answers HTTP 200 at its published domain; once a CLOUDFRONT-scope web ACL whose DefaultAction is Block is associated, the same request is answered HTTP 403 BY THE EDGE and the origin is never reached; after DisassociateDistributionWebACL the same request is answered 200 again.
Emulator: the check never observes that sequence — it ends on 'Check timed out after 60.0s' inside its HTTP status polling, so no 403 is ever produced for a block-all web ACL (and the run does not even confirm the baseline 200). The association call itself is accepted, so the divergence is on the edge request pipeline, not in the control-plane binding.
Why:      WAF protection a client believes sits in front of its distribution is inert: a request it expects to be blocked is carried to the origin or left unanswered, and a rule regression that blocks legitimate traffic or fails to block hostile traffic cannot be detected before production. Because the edge never answers definitively, client code that waits for a 403/200 hangs instead of failing fast.
Fix:      the cloudfront edge request pipeline — evaluate the distribution's associated web ACL (the ARN bound by AssociateDistributionWebACL / DistributionConfig.WebACLId) against each viewer request BEFORE the origin fetch, answer 403 on a Block outcome (including a Block DefaultAction), pass the request through on Allow, and drop the evaluation again on DisassociateDistributionWebACL; it must consult the wafv2 service's web-ACL evaluation. Note on grading: the only diagnosis the replay emits for this check is the 60 s timeout, so on re-replay confirm which leg it stalls on (the baseline 200, the blocked 403, or the restored 200). Related, NOT covering: open issue 20261029T175823Z-cloudfront-10-more-divergences-the-edge-data-plane.md (edge data plane and unvalidated web-ACL association, different replay keys) and open issue 20261125T052443Z-cloudfront-s3-wafv2-the-web-acl-at-the.md (a different service heading, cloudfront__s3__wafv2).
Traces:   cloudfront.web-acl-association-enforced-at-edge.

Hosts, ports, distribution ids, function names, KeyValueStore names and the concrete ETag strings in both checks are per-run values and are not requirements; the requirements are the ETag identity across a refused write in cause 1 and the 200 -> 403 -> 200 edge sequence in cause 2.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 670/709 passed (94.5%), 36 mismatched, 3 errored, 0 skipped, bootstrap_signal false. Both checks are listed under the service heading '### cloudfront' (453/471, 96%) with no 'ALREADY FILED' marker and no 'OWNED by' owner.

Cause 1 — check cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected, verdict mismatch:
  File "check_cloudfront_deploy_cloudfront_2_function_second_kvs_association_rejected.py", line 139, in run
    assert after["ETag"] == etag_before, (
  AssertionError: the rejected update changed the DEVELOPMENT ETag 'EGZNI4PND7H2S3' -> 'E89FKDDMX3R403'
Everything the check asserts before that point PASSED, which localises the defect: the single-association stack reached CREATE_COMPLETE, DescribeFunction(Stage=DEVELOPMENT) showed KeyValueStoreAssociations {Quantity 1, Items[0].KeyValueStoreARN == the StoreA ARN}, TestFunction ran clean, the two-association stack update ended UPDATE_ROLLBACK_COMPLETE with exactly one Fn UPDATE_FAILED event whose reason carried HandlerErrorCode InvalidRequest and the full SDK envelope, and `assoc_after == assoc` held — the stored configuration is intact. Only the resource VERSION moved:
  expected: DescribeFunction(Name=<fn>, Stage='DEVELOPMENT').ETag unchanged across the refused update + rollback
  actual:   a different ETag ('EGZNI4PND7H2S3' -> 'E89FKDDMX3R403'; both values are per-run and not part of the requirement)
The assertions the check could not reach because of this are the ones that make the consequence concrete: the LIVE ETag must also be unchanged, the rolled-back StoreB must answer DescribeKeyValueStore EntityNotFound 'The specified KeyValueStore does not exist.', and UpdateFunction re-sent with the PRE-UPDATE ETag as If-Match and two KeyValueStoreAssociations must be refused InvalidArgument with 'The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function.' — a refusal that is unreachable once the pre-update ETag is stale.

Cause 2 — check cloudfront.web-acl-association-enforced-at-edge, verdict mismatch:
  Error: Check timed out after 60.0s
The check creates a distribution (one custom origin, ViewerProtocolPolicy 'redirect-to-https', managed CachePolicyId 658327ea-f89d-4fab-a63d-7e88639e58f6), waits for Status 'Deployed', then asserts, through HTTPS requests to the published domain only:
  GET <edge>/                                             -> 200 (baseline, freshly deployed)
  CreateWebACL(Scope 'CLOUDFRONT', DefaultAction Block) + AssociateDistributionWebACL(Id, IfMatch=<ETag>, WebACLArn), then GET <edge>/ -> 403
  DisassociateDistributionWebACL(Id, IfMatch=<ETag>), then GET <edge>/                                   -> 200
None of the three was observed inside the run; the check ends inside _poll_until_status, i.e. the edge produced no definite status for the asserted leg. The association/disassociation control-plane calls themselves are accepted (the check reached its data-plane polls).

Model evidence via smithy_query(query='operation', operation='UpdateFunction,DescribeFunction,AssociateDistributionWebACL', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json'):
  UpdateFunction — PUT /2020-05-31/function/{Name}, code 200; IfMatch @required @httpHeader If-Match; errors FunctionSizeLimitExceeded(413), InvalidArgument(400), InvalidIfMatchVersion(400), NoSuchFunctionExists(404), PreconditionFailed(412), UnsupportedOperation(400).
  DescribeFunction — GET /2020-05-31/function/{Name}/describe, code 200; output ETag @httpHeader, Stage @httpQuery.
  AssociateDistributionWebACL — PUT /2020-05-31/distribution/{Id}/associate-web-acl, code 200; errors AccessDenied(403), EntityLimitExceeded(400), EntityNotFound(404), InvalidArgument(400), InvalidIfMatchVersion(400), PreconditionFailed(412).
The model carries the ETag/If-Match concurrency contract and the association routes but says nothing about the no-op rule or about edge enforcement, so both expectations above are recorded behavior.

## Steps to Reproduce
Cause 1 (cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected):
1. Clone the repo, boot the emulator built from that checkout, and point cloudformation and cloudfront clients at it.
2. CreateStack with an AWS::CloudFront::KeyValueStore 'StoreA' and an AWS::CloudFront::Function (AutoPublish true, Runtime 'cloudfront-js-2.0') whose FunctionConfig.KeyValueStoreAssociations holds exactly StoreA's ARN; wait for CREATE_COMPLETE.
3. Record etag_before = DescribeFunction(Name=<fn>, Stage='DEVELOPMENT').ETag and live_etag_before = DescribeFunction(Name=<fn>, Stage='LIVE').ETag.
4. UpdateStack with the same template plus a second KeyValueStore 'StoreB' associated to the same function; wait for the terminal status (UPDATE_ROLLBACK_COMPLETE, with Fn UPDATE_FAILED / HandlerErrorCode InvalidRequest).
5. Read DescribeFunction(Name=<fn>, Stage='DEVELOPMENT').ETag again. Observe a DIFFERENT ETag; expected the SAME value as etag_before (and LIVE unchanged), since the refused update and its rollback changed no member — the associations read back unchanged.
6. Positive control for the version contract: UpdateFunction(Name=<fn>, IfMatch=etag_before, FunctionCode=<same code>, FunctionConfig=<same config plus a second KeyValueStoreAssociation>) must be refused InvalidArgument 'The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function.' — not InvalidIfMatchVersion/PreconditionFailed — and must itself leave the DEVELOPMENT ETag at etag_before.

Cause 2 (cloudfront.web-acl-association-enforced-at-edge):
7. CreateDistribution with one custom origin (OriginProtocolPolicy 'https-only'), ViewerProtocolPolicy 'redirect-to-https' and CachePolicyId 658327ea-f89d-4fab-a63d-7e88639e58f6; wait for Status 'Deployed'.
8. GET https://<published DomainName>/ -> expect 200.
9. wafv2 CreateWebACL(Scope 'CLOUDFRONT', DefaultAction {Block:{}}) in us-east-1; AssociateDistributionWebACL(Id=<dist>, IfMatch=<GetDistribution ETag>, WebACLArn=<acl arn>); GET https://<published DomainName>/ -> expect HTTP 403 from the edge. Observe instead that no 403 is ever produced and the check is killed by the 60 s per-check cap.
10. DisassociateDistributionWebACL(Id=<dist>, IfMatch=<GetDistribution ETag>); GET https://<published DomainName>/ -> expect 200 again.
11. Re-replay both check ids in trace_ids (cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected and cloudfront.web-acl-association-enforced-at-edge); for cause 2 report which leg the poll stalls on. Both causes must close before submitting.
