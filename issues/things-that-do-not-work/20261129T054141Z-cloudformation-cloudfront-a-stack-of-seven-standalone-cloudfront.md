Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cloudfront.deploy-cfn-cloudfront-standalone-resources-lifecycle
Issue-Key: cloudformation__cloudfront.deploy-cfn-cloudfront-standalone-resources-lifecycle|run#6|AssertionError|assert status == "CREATE_COMPLETE", (
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# cloudformation__cloudfront: a stack of seven standalone CloudFront resources ends ROLLBACK_COMPLETE although every resource reached CREATE_COMPLETE, and no event records a failure reason

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One root cause, grounded in one failing behavioral check.

Cause 1 of 1: a CreateStack whose seven CloudFront resources all reach CREATE_COMPLETE is nevertheless rolled back — the stack settles at ROLLBACK_COMPLETE, every resource is deleted again, and the event stream contains no CREATE_FAILED row and no ResourceStatusReason explaining why. Failing check: cloudformation__cloudfront.deploy-cfn-cloudfront-standalone-resources-lifecycle.

AWS: a create whose every declared resource reaches CREATE_COMPLETE ends with the stack in CREATE_COMPLETE, and its declared Outputs resolved. Smithy (cloudformation 2010-05-15): StackStatus is an enum whose values include CREATE_COMPLETE and ROLLBACK_COMPLETE; StackEvent.ResourceStatus is "Current status of the resource" and StackEvent.ResourceStatusReason is the "Success/failure message associated with the resource" — i.e. a rollback is always attributable: it is preceded by a resource row in a FAILED status (or a stack-level row) that carries the reason, which is how a client learns what to fix. Recorded behavior: on AWS this template (AWS::CloudFront::OriginAccessControl, ::CachePolicy, ::CloudFrontOriginAccessIdentity, ::OriginRequestPolicy, ::ResponseHeadersPolicy, ::KeyValueStore and ::ConnectionFunction with AutoPublish=false, plus Outputs that Ref each one and Fn::GetAtt CachePolicy.LastModifiedTime, Oai.S3CanonicalUserId, OriginRequestPolicy.LastModifiedTime, ResponseHeadersPolicy.LastModifiedTime, Kvs.Arn/Id/Status and ConnFn.ConnectionFunctionArn/Stage/Status) reaches CREATE_COMPLETE and every output resolves. The resource names and ids are per-run values and are not requirements; the requirement is the terminal status CREATE_COMPLETE, and — whenever a create does fail — a FAILED resource row carrying a ResourceStatusReason.

Emulator: DescribeStacks settles the stack at ROLLBACK_COMPLETE. The decisive (non-IN_PROGRESS) event rows are, in order: Oac CREATE_COMPLETE, CachePolicy CREATE_COMPLETE, Oai CREATE_COMPLETE, OriginRequestPolicy CREATE_COMPLETE, ResponseHeadersPolicy CREATE_COMPLETE, Kvs CREATE_COMPLETE, ConnFn CREATE_COMPLETE, then ConnFn DELETE_COMPLETE, Kvs DELETE_COMPLETE, ResponseHeadersPolicy DELETE_COMPLETE, OriginRequestPolicy DELETE_COMPLETE, Oai DELETE_COMPLETE, CachePolicy DELETE_COMPLETE, Oac DELETE_COMPLETE, then <stack> ROLLBACK_COMPLETE. Not one CREATE_FAILED row appears and no reason is recorded anywhere, so the stack is rolled back for a cause the API never discloses. Hypothesis (neither the model nor the recording states which step fails, because no event names it): the failure happens after provisioning, in the output-resolution step — the same Ref/Fn::GetAtt set that the open issue below reports as resolving to entries with no OutputValue — so an unresolvable attribute now aborts the create instead of being emitted empty.

Why: the whole deploy-then-use pattern for these resources is dead and undiagnosable. A client gets no stack, no outputs, and no reason: there is no resource to attribute the failure to, nothing to correct in the template, and the normally reliable "read the CREATE_FAILED ResourceStatusReason" recovery path returns nothing. A template AWS deploys cleanly cannot be deployed at all, and a caller cannot even tell whether the fault is its own.

Fix: the CloudFormation create/rollback driver and its event recorder — (a) a create whose resources all reach CREATE_COMPLETE must settle at CREATE_COMPLETE, with each declared Output's Ref/Fn::GetAtt resolved against the provisioned CloudFront resource (OriginAccessControl, CachePolicy incl. LastModifiedTime, CloudFrontOriginAccessIdentity incl. S3CanonicalUserId, OriginRequestPolicy incl. LastModifiedTime, ResponseHeadersPolicy incl. LastModifiedTime, KeyValueStore incl. Arn/Id/Status, ConnectionFunction incl. ConnectionFunctionArn/Stage/Status), and (b) whenever a create IS rolled back, the responsible resource must be recorded in a FAILED status with a ResourceStatusReason, never silently. Related open issue that does NOT cover this (the replay reports this check unowned, so it carries no key for this run): 20261116T174247Z-cloudformation-cloudfront-3-net-new-causes-handler-reason.md, whose Cause 2 names this same check but describes the stack reaching CREATE_COMPLETE with an Outputs entry missing OutputValue — the behavior has changed to a full rollback, so that cause's evidence no longer reproduces and this filing re-grounds it; the two should be closed together.

Traces: cloudformation__cloudfront.deploy-cfn-cloudfront-standalone-resources-lifecycle.

## Evidence
Failing check cloudformation__cloudfront.deploy-cfn-cloudfront-standalone-resources-lifecycle (verdict mismatch).

Expected (AWS): wait_stack(DescribeStacks by StackId) settles at 'CREATE_COMPLETE', after which the seven resources are readable through the CloudFront API and the stack's Outputs resolve.

Actual (emulator), verbatim:
  AssertionError: stack ended 'ROLLBACK_COMPLETE': [('Oac', 'CREATE_COMPLETE'), ('CachePolicy', 'CREATE_COMPLETE'), ('Oai', 'CREATE_COMPLETE'), ('OriginRequestPolicy', 'CREATE_COMPLETE'), ('ResponseHeadersPolicy', 'CREATE_COMPLETE'), ('Kvs', 'CREATE_COMPLETE'), ('ConnFn', 'CREATE_COMPLETE'), ('ConnFn', 'DELETE_COMPLETE'), ('Kvs', 'DELETE_COMPLETE'), ('ResponseHeadersPolicy', 'DELETE_COMPLETE'), ('OriginRequestPolicy', 'DELETE_COMPLETE'), ('Oai', 'DELETE_COMPLETE'), ('CachePolicy', 'DELETE_COMPLETE'), ('Oac', 'DELETE_COMPLETE'), ('<stack name>', 'ROLLBACK_COMPLETE')]
(the stack name is a per-run value.) Every one of the seven resources is CREATE_COMPLETE; the only other decisive rows are their deletions and the stack's ROLLBACK_COMPLETE. No CREATE_FAILED row exists, so DescribeStackEvents carries no ResourceStatusReason for the failure.

Because the stack rolls back, everything downstream in the recording is unreachable: Ref/Fn::GetAtt vs. ListOriginAccessControls / GetOriginAccessControl, ListCachePolicies / GetCachePolicy (incl. LastModifiedTime == the GetAtt), ListCloudFrontOriginAccessIdentities (Id + S3CanonicalUserId), ListOriginRequestPolicies / ListResponseHeadersPolicies (incl. FrameOptions DENY/Override), ListKeyValueStores + DescribeKeyValueStore (Name/Id/ARN/Status/Comment), ListConnectionFunctions + DescribeConnectionFunction + GetConnectionFunction (Stage DEVELOPMENT under AutoPublish=false, code round-trip), and the seven not-found refusals expected after DeleteStack.

## Steps to Reproduce
1. CreateStack with one template declaring exactly seven resources: AWS::CloudFront::OriginAccessControl (s3 / always / sigv4), AWS::CloudFront::CachePolicy (MinTTL 1, DefaultTTL 50, MaxTTL 100, all cache-key behaviors 'none'), AWS::CloudFront::CloudFrontOriginAccessIdentity (a Comment), AWS::CloudFront::OriginRequestPolicy (all behaviors 'none'), AWS::CloudFront::ResponseHeadersPolicy (SecurityHeadersConfig.FrameOptions DENY/Override true), AWS::CloudFront::KeyValueStore (Name + Comment) and AWS::CloudFront::ConnectionFunction (Runtime cloudfront-js-2.0, AutoPublish false).
2. Declare Outputs that Ref each resource and Fn::GetAtt CachePolicy.LastModifiedTime, Oai.S3CanonicalUserId, OriginRequestPolicy.LastModifiedTime, ResponseHeadersPolicy.LastModifiedTime, Kvs.Arn/Id/Status and ConnFn.ConnectionFunctionArn/Stage/Status.
3. Poll DescribeStacks by StackId to a terminal status.
4. Observe: the status is ROLLBACK_COMPLETE. Expected: CREATE_COMPLETE.
5. Call DescribeStackEvents and look for a CREATE_FAILED row and its ResourceStatusReason: there is none — all seven resources show CREATE_COMPLETE and then DELETE_COMPLETE. Expected, whenever a create is rolled back: a FAILED resource row carrying the reason.
6. Bisect by removing Outputs (or each GetAtt) from the template to confirm whether the create itself or the output-resolution step triggers the rollback.
7. Re-replay cloudformation__cloudfront.deploy-cfn-cloudfront-standalone-resources-lifecycle.
