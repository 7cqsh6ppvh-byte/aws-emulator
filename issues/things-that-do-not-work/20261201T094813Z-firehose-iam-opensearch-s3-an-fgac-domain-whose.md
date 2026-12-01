Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-indexes-only-conforming-documents firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-routes-conflicts-to-s3 firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-unmapped-role-denied-all-records-to-s3
Issue-Key: firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-indexes-only-conforming-documents|_wait_admin#18|Timeout|raise AssertionError(f"the IAM admin never got 200 on /_cluster/health within {timeout_s}s "
Issue-Key: firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-routes-conflicts-to-s3|_wait_master#18|AssertionError|raise AssertionError(f"the IAM master never got 200 on /_cluster/health within {timeout_s}s "
Issue-Key: firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-unmapped-role-denied-all-records-to-s3|_wait_admin#20|AssertionError|raise AssertionError(f"the IAM admin role never got 200 on /_cluster/health within {timeout_s}s "
Issue-Commit: 16b67d9164788a4b987f7d6b996f1e8f52a6218c

# firehose__iam__opensearch__s3: an FGAC domain whose master user is an IAM role ARN refuses that role's SigV4-signed data-plane requests with HTTP 401 Unauthorized, so no Firehose-to-OpenSearch delivery can ever be verified

> _Note: this issue was identified against the code base at commit `16b67d9164788a4b987f7d6b996f1e8f52a6218c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDomain

## Description
Cause 1 of 1: a domain created with AdvancedSecurityOptions {Enabled: true, InternalUserDatabaseEnabled: false, MasterUserOptions: {MasterUserARN: <an IAM role ARN>}} publishes an Endpoint and reports Processing=false, but every SigV4-signed ('es') request that very master role makes to the published REST endpoint is answered HTTP 401 with the plain-text body 'Unauthorized' instead of being authenticated and authorized. Failing checks: firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-routes-conflicts-to-s3 and firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-unmapped-role-denied-all-records-to-s3 (both report 'never got 200 on /_cluster/health within 420.0s (last HTTP 401: {\'raw\': \'Unauthorized\'})'); firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-indexes-only-conforming-documents is the third arm of the same scenario and ends at the harness's per-check cap ('Check timed out after 60.0s') inside the same wait.

AWS: Smithy (com.amazonaws.opensearch#AmazonOpenSearchService) models CreateDomain.AdvancedSecurityOptions as AdvancedSecurityOptionsInput {Enabled, InternalUserDatabaseEnabled, MasterUserOptions}; MasterUserOptions.MasterUserARN is documented 'Amazon Resource Name (ARN) for the master user. Only specify if InternalUserDatabaseEnabled is false.' Fine-grained access control then treats that ARN as the domain's all-access (security_manager/all_access) principal. The domain's resource policy here delegates to IAM (Principal = arn:aws:iam::<account>:root, Action es:*, Resource arn:aws:es:<region>:<account>:domain/<name>/*) and the role carries an identity policy allowing es:ESHttp*, so on AWS a SigV4-signed GET /_cluster/health as the master role answers HTTP 200 with the cluster-health document ({"cluster_name":..., "status":"green"|"yellow", ...}). The model says nothing about the wire shape of a data-plane refusal, so the refusal wording is recorded behavior only: OpenSearch's security plugin answers an unauthenticated request 401 with a JSON body, and an authenticated-but-unauthorized one 403 with {"error":{"type":"security_exception","reason":...},"status":403} — never a bare 'Unauthorized' string.

Emulator: the published domain endpoint answers 401 with the body text 'Unauthorized' to the master role's signed GET /_cluster/health, repeatedly, for the whole 420 s wait. The status (401), the absence of an error code and the body ('Unauthorized', a fixed string with no variable part, not even a JSON envelope) all diverge: the request is treated as having no acceptable credential at all rather than as the domain's master user. Hypothesis: the data-plane authenticator does not resolve a SigV4 credential to the MasterUserARN recorded in AdvancedSecurityOptions, so every signed request falls through to an unauthenticated reject.

Why: a client that stands up an FGAC domain with an IAM master role — the only FGAC configuration that needs no internal user database — can do nothing at all with it: no index creation, no mapping install, no role mapping, no health read. Everything layered on top is unverifiable, which is exactly what these checks lose: Firehose's OpenSearch destination (strict-mapping documents indexed, conflicting documents routed to the S3 failure prefix AmazonOpenSearchService-failed/ with an 'OS.' errorCode, and an unmapped delivery role's records all landing in S3) is never exercised, because the scenario cannot even install the index mapping it tests against.

Fix: the domain REST data plane's request authentication/authorization path for domains with AdvancedSecurityOptions.Enabled=true and InternalUserDatabaseEnabled=false — it must resolve the SigV4 principal, recognise MasterUserOptions.MasterUserARN as the all-access user, and answer 200 for that principal; a genuine refusal must carry OpenSearch's security_exception JSON body with 401/403 as appropriate, not a bare 'Unauthorized' string.

Traces: see trace_ids. Related but not covering: the open issues 20261129T000034Z-logs-opensearch-the-directly-created-fgac-audit-logs.md and 20261201T041707Z-logs-opensearch-the-cloudformation-deployed-fgac-opensearch-domain-f0ac0e.md describe FGAC domains that never become usable in the logs__opensearch family; neither carries these checks' replay keys and neither is grounded in the 401 'Unauthorized' answer to an IAM-master-role signed request.

## Evidence
Suite replay: 310/368 passed (84.2%). Service firehose__iam__opensearch__s3: 0/3.

[mismatch] firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-routes-conflicts-to-s3
  AssertionError: the IAM master never got 200 on /_cluster/health within 420.0s (last HTTP 401: {'raw': 'Unauthorized'})

[mismatch] firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-unmapped-role-denied-all-records-to-s3
  AssertionError: the IAM admin role never got 200 on /_cluster/health within 420.0s (last HTTP 401: {'raw': 'Unauthorized'})

[mismatch] firehose__iam__opensearch__s3.xsvc-opensearch-1-firehose-fgac-strict-mapping-indexes-only-conforming-documents
  Error: Check timed out after 60.0s (same scenario, same _wait_master loop)

Expected (AWS): GET /_cluster/health, SigV4-signed with the credentials of the role named in MasterUserOptions.MasterUserARN, answers HTTP 200 and a cluster-health JSON document. Fixed text in the response: the member names (cluster_name, status, number_of_nodes...); variable: the domain's generated cluster name and node counts.

Actual (emulator): HTTP 401, body 'Unauthorized' (not JSON, no error code). Sustained across ~210 polls over 420 s, so it is not a propagation lag. On AWS an unauthenticated data-plane request is 401 with a JSON security_exception body and an authenticated-but-denied one is 403 with {"error":{"type":"security_exception","reason":"no permissions for [...] and User [name=..., backend_roles=[...]]"},"status":403}; the emulator's bare 'Unauthorized' string matches neither.

## Steps to Reproduce
1. Clone the repo and let the behavioral suite build and boot the emulator.
2. Create an IAM role (trust: this account's root; inline policy allowing es:ESHttp* on arn:aws:es:<region>:<account>:domain/<name>/*) and AssumeRole it via STS.
3. CreateDomain with EngineVersion OpenSearch_2.11, ClusterConfig {t3.small.search, 1}, EBSOptions {gp3, 10}, EncryptionAtRestOptions.Enabled=true, NodeToNodeEncryptionOptions.Enabled=true, DomainEndpointOptions {EnforceHTTPS: true, TLSSecurityPolicy: Policy-Min-TLS-1-2-2019-07}, AdvancedSecurityOptions {Enabled: true, InternalUserDatabaseEnabled: false, MasterUserOptions: {MasterUserARN: <that role ARN>}} and AccessPolicies allowing Principal arn:aws:iam::<account>:root to es:* on the domain.
4. Poll DescribeDomain until Processing=false and Endpoint is published.
5. SigV4-sign (service 'es') GET https://<Endpoint>/_cluster/health with the assumed master-role credentials and send it.
6. Observe HTTP 401 with the body 'Unauthorized'. AWS answers 200 with the cluster-health document.
7. Re-replay exactly the check ids in trace_ids to confirm a fix.
