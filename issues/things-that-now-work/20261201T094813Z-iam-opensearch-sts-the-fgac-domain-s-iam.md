Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam__opensearch__sts.xsvc-opensearch-1-unmapped-iam-role-search-forbidden
Issue-Key: iam__opensearch__sts.xsvc-opensearch-1-unmapped-iam-role-search-forbidden|_wait_admin#11|TimeoutError|raise TimeoutError("the IAM admin role getting 200 on /_cluster/health: the run budget ended first; not graded")
Issue-Commit: 16b67d9164788a4b987f7d6b996f1e8f52a6218c

# iam__opensearch__sts: the FGAC domain's IAM master role is never admitted on the domain REST endpoint, so an unmapped IAM role's security_exception on search cannot be observed

> _Note: this issue was identified against the code base at commit `16b67d9164788a4b987f7d6b996f1e8f52a6218c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDomain

## Description
Cause 1 of 1: on a domain created with AdvancedSecurityOptions {Enabled: true, InternalUserDatabaseEnabled: false, MasterUserOptions: {MasterUserARN: <an IAM role ARN>}}, the signed GET /_cluster/health made as that very master role never returns 200 — the check polls it until its whole remaining budget is gone. Failing check: iam__opensearch__sts.xsvc-opensearch-1-unmapped-iam-role-search-forbidden.

AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService) models MasterUserOptions.MasterUserARN as 'Amazon Resource Name (ARN) for the master user. Only specify if InternalUserDatabaseEnabled is false.' Fine-grained access control maps that ARN to the domain's all-access principal, so its SigV4-signed ('es') GET /_cluster/health answers HTTP 200 with the cluster-health document; a DIFFERENT IAM role that FGAC has no role mapping for is the thing this check wants to see refused, with OpenSearch's recorded refusal shape {"error":{"type":"security_exception","reason":...},"status":403} on HTTP 403. The model says nothing about data-plane wire shapes, so those bodies are recorded behavior only.

Emulator: the master role's signed health read is never answered 200; the poll loop runs until the run budget is exhausted and the check reports 'the IAM admin role getting 200 on /_cluster/health: the run budget ended first; not graded'. The sibling checks of the same scenario family under firehose__iam__opensearch__s3 show what that loop is actually reading: HTTP 401 with the body 'Unauthorized' on every attempt for 420 s, i.e. the signed request is treated as carrying no credential at all rather than as the domain's master user. Same root cause, different service heading, so it is filed separately.

Why: an FGAC domain with an IAM master role is unusable end to end — the admin cannot read health, install an index or create a role mapping — and, worse for a client reasoning about authorization, the emulator's 401 'Unauthorized' is indistinguishable from the 403 security_exception a genuinely unmapped principal must get. A client cannot tell 'my credentials were not accepted' from 'this principal is not permitted', which is the exact distinction this check exists to assert.

Fix: the domain REST data plane's authentication/authorization path for FGAC domains with InternalUserDatabaseEnabled=false — resolve the SigV4 principal, admit MasterUserOptions.MasterUserARN as all-access (200), and refuse a principal with no role mapping as 403 with OpenSearch's security_exception JSON body (fixed text: error.type 'security_exception' and status 403; variable: the reason naming the attempted action and the principal from the request).

Traces: see trace_ids; the graded 401 evidence is in the firehose__iam__opensearch__s3 issue filed alongside this one.

## Evidence
Suite replay: 310/368 passed (84.2%). Service iam__opensearch__sts: 0/1.

[error] iam__opensearch__sts.xsvc-opensearch-1-unmapped-iam-role-search-forbidden
  File "check_iam__opensearch__sts_xsvc_opensearch_1_unmapped_iam_role_search_forbidden.py", line 325, in run: _wait_admin(ctx, host, admin)
  TimeoutError: the IAM admin role getting 200 on /_cluster/health: the run budget ended first; not graded

The same wait, on the same FGAC-with-IAM-master domain shape, is graded in two sibling checks and reads: 'never got 200 on /_cluster/health within 420.0s (last HTTP 401: {\'raw\': \'Unauthorized\'})'.

Expected (AWS): 200 + cluster-health JSON for the master role; 403 + {"error":{"type":"security_exception","reason":...},"status":403} for an IAM role FGAC has not mapped.
Actual (emulator): 401 with the bare body 'Unauthorized' for the master role, sustained; the unmapped-role arm is never reached.

## Steps to Reproduce
1. Clone the repo and let the behavioral suite build and boot the emulator.
2. Create two IAM roles (one intended as the FGAC master, one deliberately unmapped), both assumable by this account's root, both with an identity policy allowing es:ESHttp* on the domain ARN; AssumeRole both via STS.
3. CreateDomain with EngineVersion OpenSearch_2.11, ClusterConfig {t3.small.search, 1}, EBSOptions {gp3, 10}, encryption at rest + node-to-node, DomainEndpointOptions.EnforceHTTPS=true, AdvancedSecurityOptions {Enabled: true, InternalUserDatabaseEnabled: false, MasterUserOptions: {MasterUserARN: <master role ARN>}}, AccessPolicies allowing arn:aws:iam::<account>:root to es:*.
4. Wait for Processing=false with an Endpoint, then send a SigV4 ('es') signed GET https://<Endpoint>/_cluster/health as the master role.
5. Observe that it never answers 200 (401 'Unauthorized' instead). AWS answers 200.
6. Then send a signed GET https://<Endpoint>/<index>/_search as the unmapped role and confirm it is refused 403 with error.type 'security_exception'.
7. Re-replay exactly the check id in trace_ids to confirm a fix.
