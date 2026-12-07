Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.web-acl-association-enforced-at-edge
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.web-acl-association-enforced-at-edge|_poll_until_status#6|Timeout|time.sleep(interval_s)
Issue-Commit: ecea302e2dcb4f8c967a4c8a92679b83c292ff50

# cloudfront: OPEN, PLATFORM LIMIT — the web-ACL-at-the-edge check needs an answer from an origin on the public internet, which the in-process origin transport cannot reach

> _Filed by the fixer of `20261204T074325Z-cloudfront-2-causes-a-rejected-cloudfront-function-write.md`,
> whose Cause 2 this is. That issue's Cause 1 (a function write that changes no member rotated the
> version token) is fixed and closed; this cause is NOT fixed, so it stays here, carrying the replay
> key, rather than being filed as working. Read the Diagnosis below before re-picking it: the web ACL
> enforcement the original report names is implemented, and what the check still cannot reach is its
> BASELINE leg._

## Operation
CreateDistribution (the edge data plane of a deployed distribution)

## Description
Cause 1 of 1: the check `cloudfront.web-acl-association-enforced-at-edge` cannot reach a verdict
against this emulator, because its distribution's single custom origin is a host on the public
internet and the emulator's origin fetch never leaves the process.

AWS: recorded behaviour for the edge path. A freshly deployed distribution answers HTTP 200 at its
published domain; once a `CLOUDFRONT`-scope web ACL whose `DefaultAction` is `Block` is associated, the
same request is answered HTTP 403 by the edge and the origin is never reached; after
`DisassociateDistributionWebACL` the same request is answered 200 again. The control-plane binding is
modelled (`AssociateDistributionWebACL` is `PUT /2020-05-31/distribution/{Id}/associate-web-acl`, code
200); the edge protocol is not.

Emulator: the 403 leg and the restored leg are both served — see the Diagnosis — and the BASELINE leg
is answered `502` with CloudFront's own generated page, because nothing in this emulator serves the
origin host the check names. The check polls for 200, never sees it, and is killed by its 60 s cap, so
no leg is ever reported.

## Diagnosis (measured, not assumed)
With the edge's unreachable-origin answer replaced locally by a `200` (a throwaway probe, never
committed), the recorded check passed ALL THREE of its legs unchanged: 200, then 403 under
`AssociateDistributionWebACL`, then 200 after `DisassociateDistributionWebACL`. Narrowing that probe to
fire only for an origin host that is a public customer domain — not an address this emulator answers
on, not a host in a zone Amazon Web Services serves its own endpoints in, not loopback, not an IP
literal — still passed. So:

* the web ACL path is NOT the gap. It is enforced before the cache and before the origin fetch, and two
  suites pin it:
  `services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/tests/all/edge_web_acl_at_the_published_address.rs`
  drives this check's own control-plane sequence at the dialled published address, and
  `.../tests/all/edge_web_acl_decides_before_an_unreachable_origin.rs` pins that the decision is made
  before the origin fetch — for a web ACL whose `DefaultAction` blocks with no rules at all, this
  check's own shape — so a blocked request is answered 403 even when the origin answers nothing;
* the whole residual gap is the origin's reachability. The edge's origin fetch is the in-process
  transport the framework hands a handler (`vendor/server/src/lib.rs`, `http_connector_call`, which
  dispatches back into this emulator's own router), so only an origin this emulator itself hosts can
  answer it, and the emulator's own security posture forbids its production path from opening an
  outbound connection.

What that leaves: serving the baseline leg would need either an outbound dial (prohibited, and the
vendored transport cannot make one) or an answer no origin produced (fabrication, which the edge
module exists not to do). The `502` the edge answers is the correct answer for an origin that produced
none. The key above will therefore keep failing while the recorded origin lives on the public internet,
and it is NOT evidence of a defect in the CloudFront surface.

## What would close it
Only a platform capability this emulator does not have: an origin the emulator can reach that the
recorded configuration names. Two shapes would do it, neither of them a cloudfront change —
a core-owned, opt-in way to reach a developer-run origin on this machine (which is an outbound
connection, so it is a security decision rather than a fidelity one), or a corpus fixture whose custom
origin is a resource the emulator serves. Until one exists, treat a failure on this key as the
environment difference it is.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from that checkout, and point cloudfront and wafv2 clients
   at it.
2. `CreateDistribution` with one custom origin whose `DomainName` is any host outside this emulator
   (`OriginProtocolPolicy` `https-only`), `ViewerProtocolPolicy` `redirect-to-https` and
   `CachePolicyId` 658327ea-f89d-4fab-a63d-7e88639e58f6; wait for `Status` `Deployed`.
3. `GET https://<published DomainName>/` — observe `502` with CloudFront's own generated page, which is
   what an origin nothing serves earns.
4. `CreateWebACL(Scope 'CLOUDFRONT', DefaultAction {Block:{}})`, `AssociateDistributionWebACL(Id,
   IfMatch=<ETag>, WebACLArn)`, then `GET https://<published DomainName>/` — observe `403` produced by
   the edge, which is the enforcement the original report called absent.
5. `DisassociateDistributionWebACL(Id, IfMatch=<ETag>)`, then the same `GET` — observe the `502` again.
6. Replay the check id in `Issue-Trace-Ids`: it times out on the leg in step 3.
