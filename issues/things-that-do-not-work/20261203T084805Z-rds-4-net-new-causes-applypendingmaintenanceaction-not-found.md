Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds.apply-pending-maintenance-action rds.db-proxy-dual-network-type-rejects-non-dual-stack-subnet rds.modify-cluster-parameter-invalid-value-rejected rds.iam-db-auth-token-minted-for-another-user-is-refused
Issue-Shape-Id: com.amazonaws.rds#AmazonRDSv19
Issue-Key: rds.apply-pending-maintenance-action|run#14|AssertionError|assert bogus_code == ERR_RESOURCE_NOT_FOUND, f"unexpected error code: {bogus_code!r}"
Issue-Key: rds.db-proxy-dual-network-type-rejects-non-dual-stack-subnet|run#10|AssertionError|assert resp is None, f"expected CreateDBProxy to reject an IPv4-only VPC under DUAL, got {resp!r}"
Issue-Key: rds.modify-cluster-parameter-invalid-value-rejected|run#20|AssertionError|assert after_accept is not None and after_accept["Source"] == "user", (
Issue-Key: rds.iam-db-auth-token-minted-for-another-user-is-refused|_login_refusal#20|AssertionError|raise AssertionError(
Issue-Commit: d3aa71e5d6cf0660a2965c22264491fb6e6536ea

# rds: 4 net-new causes — ApplyPendingMaintenanceAction not-found is InvalidParameterValue, CreateDBProxy skips the DUAL dual-stack-subnet check, an accepted cluster-parameter value is never recorded as Source='user', and a tampered IAM auth token logs in

> _Note: this issue was identified against the code base at commit `d3aa71e5d6cf0660a2965c22264491fb6e6536ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ApplyPendingMaintenanceAction, CreateDBProxy, ModifyDBClusterParameterGroup, DescribeDBClusterParameters (plus the PostgreSQL endpoint's IAM-auth login path)

## Description
Four independent root causes in the RDS emulator, all grounded in failing behavioral checks of the `rds` service. Each is a separate defect and must be closed separately.

=== Cause 1 of 4: ApplyPendingMaintenanceAction refuses a nonexistent resource with InvalidParameterValue instead of ResourceNotFoundFault ===
Failing check: rds.apply-pending-maintenance-action
AWS: Smithy (com-amazonaws-rds-amazonrdsv19) models ApplyPendingMaintenanceAction with error ResourceNotFoundFault, errorKind=client, httpError 404, awsQueryError {code: "ResourceNotFoundFault", httpResponseCode: 404}. A well-formed DB-instance ARN (arn:aws:rds:<region>:<account>:db:<identifier>) that names no existing instance is a resource that does not exist, not a malformed parameter, so AWS answers HTTP 404 with Code=ResourceNotFoundFault and the message template "Resource not found: <identifier>" — fixed text "Resource not found: " followed by the DB identifier taken from the ResourceIdentifier ARN in the request. (The sibling DocDB view of the same operation is already filed as a mirror-image defect in 20261201T082215Z-docdb-applypendingmaintenanceaction-not-found-is-answered-with-the.md; that issue is about DocDB and does not cover RDS.)
Emulator: the call is refused with Code='InvalidParameterValue' (400) rather than ResourceNotFoundFault; the check's positive control against a real, available instance does NOT come back not-found, so the handler does resolve real ARNs and only misclassifies the unresolved one.
Why: a client that branches on ResourceNotFoundFault (or on the 404 status) to decide "this instance is gone" instead sees a 400 request-validation error, so cleanup/reconciliation loops treat a deleted instance as a bad request and either retry forever or abort.
Fix: the ApplyPendingMaintenanceAction handler's resource-resolution step — the ARN that resolves to no stored instance/cluster must raise the modeled ResourceNotFoundFault, not the generic invalid-parameter refusal.
Traces: rds.apply-pending-maintenance-action

=== Cause 2 of 4: CreateDBProxy(EndpointNetworkType=DUAL) accepts subnets that carry no IPv6 CIDR ===
Failing check: rds.db-proxy-dual-network-type-rejects-non-dual-stack-subnet
AWS: Smithy documents CreateDBProxyRequest.EndpointNetworkType (enum IPV4|IPV6|DUAL, default IPV4) with the explicit constraint "If you specify IPV6 or DUAL, the VPC and all subnets must have an IPv6 CIDR block." A create under DUAL whose VpcSubnetIds include a subnet with no associated IPv6 CIDR is refused 400 InvalidParameterCombination, message template "Subnet <subnet-id> is not a dual stack subnet" — fixed text "Subnet " / " is not a dual stack subnet", with <subnet-id> being the FIRST subnet in the request's VpcSubnetIds that is not dual-stack (a value from the request, never a literal id). No proxy is left behind: a later DescribeDBProxies on the refused name answers DBProxyNotFoundFault. This holds both when the whole VPC is IPv4-only and when the VPC is dual-stack but the named subnets were never given an IPv6 CIDR.
Emulator: the create is accepted with HTTP 200 and returns a DBProxy record (Status 'creating', EndpointNetworkType 'DUAL', TargetConnectionNetworkType defaulted to 'IPV4') for an IPv4-only VPC's subnets. services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_proxy.rs validates subnet-id syntax (check_subnet_id) and that the subnets span one VPC, then stores input.endpoint_network_type verbatim (lines ~215-303); it never reads the subnets' IPv6 CIDR associations, so no network-type constraint is ever enforced. The same gap exists on the endpoint create path in src/ops/create_db_proxy_endpoint.rs, which likewise stores endpoint_network_type unchecked.
Why: a client that relies on AWS refusing an unsupported network layout gets a proxy that claims DUAL/IPv6 reachability it cannot provide; the misconfiguration surfaces only later as unreachable connections instead of as a create-time 400, and negative tests of IaC guardrails pass against the emulator and fail on AWS.
Fix: the CreateDBProxy handler's validation (and the matching CreateDBProxyEndpoint validation) — resolve each named subnet's IPv6 CIDR association from EC2 state and refuse DUAL/IPV6 with InvalidParameterCombination naming the first non-dual-stack subnet, before any listener is bound or record stored.
Traces: rds.db-proxy-dual-network-type-rejects-non-dual-stack-subnet

=== Cause 3 of 4: an ACCEPTED ModifyDBClusterParameterGroup value is never recorded — the parameter still reads Source='engine-default' ===
Failing check: rds.modify-cluster-parameter-invalid-value-rejected
AWS: Smithy models ModifyDBClusterParameterGroup (input DBClusterParameterGroupName + Parameters, output DBClusterParameterGroupName; errors DBParameterGroupNotFoundFault 404, InvalidDBParameterGroupStateFault 400). AWS records a successfully modified parameter against the group: a subsequent DescribeDBClusterParameters reports that parameter with Source='user' (the customer-supplied override) and its ParameterValue set to the submitted value, including for ApplyMethod='pending-reboot'. Source stays 'engine-default' only for parameters the customer never set.
Emulator: the prior refusal of the out-of-set value is answered correctly, and the positive modify of the SAME parameter with a value drawn from its AllowedValues returns 200 naming the group, but the follow-up DescribeDBClusterParameters still reports that parameter with Source='engine-default' — the accepted override is not persisted or not projected into the read. Replay detail: "pending-reboot apply of a valid value should have been recorded, observed Source='engine-default'".
Why: a client cannot tell an applied override from an untouched engine default, so drift detection, CFN/IaC parameter reconciliation and any read-back-after-write confirmation all conclude the modification did not happen; a pending-reboot change also becomes invisible, so no client can know a reboot is required. (Related but distinct and about CloudFormation-declared DBParameterGroup values: 20261201T145506Z-cloudformation-rds-an-aws-rds-dbparametergroup-s-declared.md — it does not cover ModifyDBClusterParameterGroup on the RDS API.)
Fix: the ModifyDBClusterParameterGroup handler's state write and/or the DescribeDBClusterParameters projection — an accepted parameter override must be stored on the cluster parameter group and surfaced with Source='user' and the submitted ParameterValue, for both 'immediate' and 'pending-reboot' ApplyMethod.
Traces: rds.modify-cluster-parameter-invalid-value-rejected

=== Cause 4 of 4: the served PostgreSQL endpoint accepts an IAM DB auth token whose signature has been altered ===
Failing check: rds.iam-db-auth-token-minted-for-another-user-is-refused
AWS: recorded behavior only (the token itself is a SigV4-presigned string, not a modeled shape). An RDS IAM DB authentication token is a signed credential: a token with a single altered signature character is not a valid signature over the request, so the engine refuses the login — PostgreSQL answers a connection-time FATAL authentication failure (the rds_iam/PAM refusal) and the connection is never established; no session appears in pg_stat_activity for that role.
Emulator: the login SUCCEEDS with the tampered token — the session opens and `SELECT current_user` returns the role. Replay detail: "real AWS refuses this login, but it SUCCEEDED as [('sim2real_iam_a',)]". The check's earlier DBUser-binding assertion (A's token offered as B) passes, so the handler compares the token's embedded user but never verifies the token's signature, i.e. any string shaped like a token authenticates.
Why: IAM DB authentication provides no authentication at all against the emulator — a client or test that proves "only a correctly signed, unexpired token can connect" passes here and fails on AWS, and any negative security test around forged/expired credentials is silently green.
Fix: the served PostgreSQL endpoint's IAM-auth login path (the rds_iam authentication handler beside the token minting used by GenerateDBAuthToken) — verify the presented token's SigV4 signature (and its expiry) against the signing credentials before accepting the connection, and refuse with the engine's connection-time authentication failure when it does not verify. (Related, already-filed and about the MySQL endpoint's token binding/validity: 20261117T083457Z-rds-7-net-new-behavioral-causes-in-the.md — it does not cover the PostgreSQL endpoint's signature verification.)
Traces: rds.iam-db-auth-token-minted-for-another-user-is-refused

## Evidence
Cause 1 — rds.apply-pending-maintenance-action:
  expected: HTTP 404, Code='ResourceNotFoundFault', Message='Resource not found: <db-identifier from the request ARN>'
  actual:   Code='InvalidParameterValue'
  assertion: "AssertionError: unexpected error code: 'InvalidParameterValue'" (check line 62; the positive control against the real instance did not return ResourceNotFoundFault, so only the unresolved ARN is misclassified).

Cause 2 — rds.db-proxy-dual-network-type-rejects-non-dual-stack-subnet:
  expected: ('InvalidParameterCombination', 'Subnet <first non-dual-stack subnet id from VpcSubnetIds> is not a dual stack subnet'), HTTP 400, and DescribeDBProxies on the refused name -> DBProxyNotFoundFault
  actual:   HTTP 200 with a DBProxy: {'Status': 'creating', 'EngineFamily': 'MYSQL', 'EndpointNetworkType': 'DUAL', 'TargetConnectionNetworkType': 'IPV4', 'VpcSubnetIds': [<the two IPv4-only subnets>], ...}
  assertion: "AssertionError: expected CreateDBProxy to reject an IPv4-only VPC under DUAL, got {...}" (check line 228).
  Source: services/service-com-amazonaws-rds-amazonrdsv19/src/ops/create_db_proxy.rs lines 215-303 validate subnet syntax and single-VPC membership, then store endpoint_network_type/target_connection_network_type verbatim with no IPv6-CIDR check; src/ops/create_db_proxy_endpoint.rs lines 200-306 do the same.
  Smithy: CreateDBProxyRequest.EndpointNetworkType doc — "If you specify IPV6 or DUAL, the VPC and all subnets must have an IPv6 CIDR block."

Cause 3 — rds.modify-cluster-parameter-invalid-value-rejected:
  expected: after a 200 ModifyDBClusterParameterGroup with a value from the parameter's AllowedValues (ApplyMethod='pending-reboot'), DescribeDBClusterParameters reports that parameter with Source='user'
  actual:   Source='engine-default'
  assertion: "AssertionError: pending-reboot apply of a valid value should have been recorded, observed Source='engine-default'" (check line 93). The preceding invalid-value refusal (InvalidParameterValue, "Invalid boolean value: <value>") and the untouched-after-refusal read both passed, so the defect is purely the missing record of the ACCEPTED value.

Cause 4 — rds.iam-db-auth-token-minted-for-another-user-is-refused:
  expected: a login presenting an IAM DB auth token with one altered signature character is refused at connection time (PostgreSQL FATAL authentication failure) and leaves no session
  actual:   the login succeeded; `SELECT current_user` returned [('sim2real_iam_a',)]
  assertion: "AssertionError: real AWS refuses this login, but it SUCCEEDED as [('sim2real_iam_a',)]" raised from the tampered-token step (check line 415 -> helper line 233). The DBUser-binding step just before it passed, isolating the gap to signature verification.

## Steps to Reproduce
Cause 1:
1. CreateDBInstance (mysql, db.t3.micro, 20 GiB) in a DB subnet group and wait for 'available'.
2. ApplyPendingMaintenanceAction(ResourceIdentifier=<that instance's ARN>, ApplyAction='system-update', OptInType='immediate') — confirm it is NOT refused ResourceNotFoundFault.
3. ApplyPendingMaintenanceAction with the same arguments but ResourceIdentifier='arn:aws:rds:<region>:<account>:db:<identifier that does not exist>'.
4. Observe Code='InvalidParameterValue' instead of HTTP 404 ResourceNotFoundFault / 'Resource not found: <identifier>'.

Cause 2:
1. Create a VPC with an IPv4 CIDR only and two subnets in two AZs (no IPv6 CIDR). Also create a dual-stack VPC (AmazonProvidedIpv6CidrBlock) with two subnets that are given NO IPv6 CIDR.
2. Create an IAM role trusted by rds.amazonaws.com and a Secrets Manager secret for SECRETS auth.
3. CreateDBProxy(EngineFamily='MYSQL', RoleArn=<role>, Auth=[{AuthScheme:'SECRETS',SecretArn:<secret>,IAMAuth:'DISABLED'}], VpcSubnetIds=[<the two IPv4-only subnets>], EndpointNetworkType='DUAL').
4. Observe HTTP 200 and a DBProxy record instead of 400 InvalidParameterCombination 'Subnet <first subnet id> is not a dual stack subnet'. Repeat with the dual-stack VPC's non-dual-stack subnets for the second trigger.

Cause 3:
1. Resolve the default aurora-postgresql DBParameterGroupFamily via DescribeDBEngineVersions.
2. CreateDBClusterParameterGroup in that family; find a modifiable boolean parameter with a comma-separated AllowedValues via DescribeDBClusterParameters.
3. ModifyDBClusterParameterGroup with that parameter set to a value outside AllowedValues — correctly refused InvalidParameterValue.
4. ModifyDBClusterParameterGroup with the same parameter set to a value FROM AllowedValues, ApplyMethod='pending-reboot' — returns 200.
5. DescribeDBClusterParameters again and read that parameter: Source is 'engine-default', expected 'user'.

Cause 4:
1. Create a PostgreSQL DB instance with EnableIAMDatabaseAuthentication and wait for 'available'.
2. As admin, CREATE ROLE sim2real_iam_a WITH LOGIN; GRANT rds_iam TO sim2real_iam_a; GRANT CONNECT ON DATABASE ... (same for a second role).
3. Mint a token with generate_db_auth_token for sim2real_iam_a against the published endpoint/port and confirm it authenticates (positive control).
4. Alter ONE character of that token's signature and connect as sim2real_iam_a with the tampered token.
5. Observe the connection succeeds and `SELECT current_user` returns 'sim2real_iam_a', where AWS refuses the login with a connection-time authentication failure.
