Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__iam__opensearch__sts.deploy-opensearch-1-changeset-swaps-allowed-and-denied-roles-in-place
Issue-Key: cloudformation__iam__opensearch__sts.deploy-opensearch-1-changeset-swaps-allowed-and-denied-roles-in-place|_wait_data_plane_allows#20|TimeoutError|raise TimeoutError(f"allowed role getting 200 from {url}: "
Issue-Commit: 16b67d9164788a4b987f7d6b996f1e8f52a6218c

# cloudformation__iam__opensearch__sts: the role a CloudFormation-deployed AccessPolicies document explicitly Allows is never admitted on the domain REST endpoint, so the change-set Allow/Deny swap is never observed

> _Note: this issue was identified against the code base at commit `16b67d9164788a4b987f7d6b996f1e8f52a6218c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeDomain

## Description
Cause 1 of 1: a stack that deploys two IAM roles and one AWS::OpenSearchService::Domain whose AccessPolicies Allows RoleA and Denies RoleB reaches CREATE_COMPLETE and DescribeDomain resolves the !GetAtt role ARNs correctly, but the SigV4-signed ('es') GET /_cluster/health issued as RoleA — the principal the deployed resource policy explicitly Allows — never answers 200. The check polls it until the run budget is gone. Failing check: cloudformation__iam__opensearch__sts.deploy-opensearch-1-changeset-swaps-allowed-and-denied-roles-in-place.

AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService) models DescribeDomain's DomainStatus.AccessPolicies as the domain's resource policy and DomainEndpointOptions.EnforceHTTPS; the policy is evaluated on the domain's REST endpoint, not on the control plane. The model says nothing about data-plane wire shapes, so these are recorded behavior only: a principal a statement Allows for es:ESHttp* gets HTTP 200 on GET /_cluster/health and HTTP 201 {"result":"created"} on PUT /<index>/_doc/<id>, while a principal an explicit Deny names gets HTTP 403 whose body Message is the explicit-deny refusal naming that principal's ARN and the action (fixed text: 'User: <arn> is not authorized to perform: <action> ... with an explicit deny in a resource-based policy'; variable: the role ARN from the request and the es:ESHttp* action attempted).

Emulator: the allowed role's signed health read is never answered 200, so the whole assertion chain after it — RoleA's 201 create, RoleB's 403 explicit-deny body, the positive-control read-back, and then the change set that swaps Allow and Deny in place and the re-verified verdicts — is never evaluated. The emulator's answer in the equivalent wait on sibling checks of this family is HTTP 401 with the bare body 'Unauthorized' (see the firehose__iam__opensearch__s3 issue filed alongside), i.e. a signed request is rejected as credential-less rather than being evaluated against the domain's resource policy.

Why: a client that expresses OpenSearch authorization in CloudFormation gets no enforcement at all to observe: the deployed AccessPolicies document round-trips through DescribeDomain but has no effect on the endpoint, and an allowed principal cannot distinguish 'credentials rejected' (401) from 'policy denied' (403). In-place policy updates via a change set are likewise unverifiable.

Fix: the domain REST data plane's authentication and resource-policy evaluation path — resolve the SigV4 principal, evaluate the domain's AccessPolicies statements (explicit Deny wins over Allow), answer 200/201 for an allowed principal, and answer 403 with the explicit-deny Message for a denied one; a missing/unusable credential is the only case that may be 401, and then with a JSON body rather than a bare 'Unauthorized'.

Traces: see trace_ids.

## Evidence
Suite replay: 310/368 passed (84.2%). Service cloudformation__iam__opensearch__sts: 0/1.

[error] cloudformation__iam__opensearch__sts.deploy-opensearch-1-changeset-swaps-allowed-and-denied-roles-in-place
  File "...deploy_opensearch_1_changeset_swaps_allowed_and_denied_roles_in_place.py", line 172, in run: _wait_data_plane_allows(ctx, f"{base}/_cluster/health", creds_a)
  TimeoutError: allowed role getting 200 from https://<domain-endpoint>/_cluster/health: the run budget ended first; not graded

What succeeded before it: CreateStack -> CREATE_COMPLETE, DescribeDomain published an Endpoint matching the stack output, EnforceHTTPS=true, and AccessPolicies resolved to {RoleAArn: 'Allow', RoleBArn: 'Deny'}.

Expected (AWS): signed GET /_cluster/health as RoleA -> 200; PUT /<index>/_doc/1 as RoleA -> 201 {"result":"created"}; GET the same doc as RoleB -> 403 with the explicit-deny Message naming RoleB's ARN and es:ESHttpGet; after the change set swaps the effects, the verdicts swap.
Actual (emulator): RoleA's health read never returns 200 (the same wait on sibling checks reads HTTP 401 body 'Unauthorized'), so none of the above is reached.

## Steps to Reproduce
1. Clone the repo and let the behavioral suite build and boot the emulator.
2. CreateStack (CAPABILITY_IAM) with two IAM roles — both assumable by this account's root, both with an identity policy allowing es:ESHttpGet/Head/Post/Put on arn:aws:es:<region>:<account>:domain/<name>/* — and one AWS::OpenSearchService::Domain whose AccessPolicies Allows !GetAtt RoleA.Arn and Denies !GetAtt RoleB.Arn, with DomainEndpointOptions.EnforceHTTPS true.
3. Wait for CREATE_COMPLETE and for DescribeDomain to report Processing=false with an Endpoint; confirm AccessPolicies resolves both role ARNs.
4. AssumeRole RoleA via STS and send a SigV4 ('es') signed GET https://<Endpoint>/_cluster/health.
5. Observe it never answers 200. AWS answers 200 for the explicitly-allowed principal.
6. Then confirm the rest of the contract: RoleA PUT -> 201 'created', RoleB GET -> 403 with the explicit-deny Message, and after a change set that swaps the Allow/Deny effects in place (no replacement, same PhysicalResourceId) the two verdicts swap.
7. Re-replay exactly the check id in trace_ids to confirm a fix.
