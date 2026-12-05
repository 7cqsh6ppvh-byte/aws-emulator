Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__wafv2.wafv2-associate-web-acl-with-a-never-created-load-balancer-rejected
Issue-Key: elbv2__wafv2.wafv2-associate-web-acl-with-a-never-created-load-balancer-rejected|run#18|AssertionError|assert code == "WAFNonexistentItemException", f"associating a never-created load balancer gave {code!r}"
Issue-Commit: c2a60fd87bb87043874ef5a6d9d298a695072a53

# elbv2__wafv2: AssociateWebACL with a load balancer ARN that names no load balancer is refused WAFUnavailableEntityException instead of WAFNonexistentItemException

> _Note: this issue was identified against the code base at commit `c2a60fd87bb87043874ef5a6d9d298a695072a53`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateWebACL

## Description
Cause 1 of 1: the wrong WAFv2 error class is chosen for a resource ARN that names nothing.
AWS: AssociateWebACL(WebACLArn=<existing REGIONAL web ACL>, ResourceArn=<well-formed load balancer ARN that was never created>) is refused with HTTP 400 WAFNonexistentItemException, and the web ACL afterwards lists no protected resource. Smithy (wafv2 AssociateWebACL): both codes are modelled on this operation and they mean different things — WAFNonexistentItemException is documented 'WAF couldn\u2019t perform the operation because your resource doesn't exist', while WAFUnavailableEntityException is documented 'WAF couldn\u2019t retrieve a resource that you specified for this operation ... you might just need to wait a few minutes ... for changes to propagate'. The non-existent-resource case is the former; the message is WAFv2's fixed text for that class, with no value from this run in it.
Emulator: the call is refused with WAFUnavailableEntityException for an ARN that names no load balancer at all.
Why: the two classes drive opposite client behaviour — WAFUnavailableEntityException is the documented 'still propagating, retry' signal, so a client that associates a web ACL right after creating a load balancer will retry a permanently impossible association until its budget ends, instead of failing fast on a bad/typo'd or deleted resource ARN. Error-code-based branching in deployment tooling takes the wrong branch.
Fix: the wafv2 AssociateWebACL handler's resource-resolution step — distinguish 'no such resource' (WAFNonexistentItemException) from 'resource exists but is not retrievable/ready' (WAFUnavailableEntityException).
Traces: elbv2__wafv2.wafv2-associate-web-acl-with-a-never-created-load-balancer-rejected.

## Evidence
AssertionError: associating a never-created load balancer gave 'WAFUnavailableEntityException' (the check asserts code == 'WAFNonexistentItemException'). Expected: HTTP 400 WAFNonexistentItemException with WAFv2's fixed text for a non-existent resource; actual: HTTP 400 WAFUnavailableEntityException.

## Steps to Reproduce
CreateWebACL(Scope='REGIONAL', ...) to get a web ACL ARN, then call wafv2 AssociateWebACL with WebACLArn=<that ACL> and ResourceArn=<a syntactically valid arn:aws:elasticloadbalancing:...:loadbalancer/app/<name>/<id> for a load balancer that was never created>; read Error.Code. Then ListResourcesForWebACL to confirm no resource was attached.
