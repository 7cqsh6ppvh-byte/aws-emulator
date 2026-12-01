Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.cfn-deploy-rds-cluster-s3-export-role-positive rds__s3.deploy-cfn-rds-instance-with-s3-import-role-positive rds__s3.deploy-rds-aurora-s3-import-extension-positive
Issue-Key: rds__s3.cfn-deploy-rds-cluster-s3-export-role-positive|run#28|AssertionError|assert error.get("Message") == (
Issue-Key: rds__s3.deploy-cfn-rds-instance-with-s3-import-role-positive|run#19|PublishedUrlRejected|endpoint, port = ctx.endpoint_host(outputs["ClusterEndpoint"], int(outputs["ClusterPort"]))
Issue-Key: rds__s3.deploy-rds-aurora-s3-import-extension-positive|run#25|PublishedUrlRejected|endpoint, port = ctx.endpoint_host(endpoint, port)
Issue-Commit: 420350f825c98dc2b3ede9e89f2eda74a3dff373

# rds__s3: 2 net-new causes — AddRoleToDBCluster answers the feature-name sentence where AWS answers the AWS_ROLE_INTEGRATION role sentence for s3Export on Aurora MySQL, and a DB cluster's published Endpoint host is not an address the emulator serves

> _Note: this issue was identified against the code base at commit `420350f825c98dc2b3ede9e89f2eda74a3dff373`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddRoleToDBCluster

## Description
Two net-new root causes in the rds__s3 surface. BOTH must be closed before submitting; each is numbered below with its own failing check ids.

=== Cause 1 of 2: AddRoleToDBCluster(FeatureName='s3Export') on an Aurora MySQL cluster is refused with the feature-name sentence instead of AWS's IAM-role sentence ===
Failing check id: rds__s3.cfn-deploy-rds-cluster-s3-export-role-positive.

AWS: Smithy (com.amazonaws.rds#AmazonRDSv19, awsQuery) models AddRoleToDBCluster with required DBClusterIdentifier and RoleArn (IAMRoleArn, @length 20..2048, @pattern ^arn:aws[a-z-]*:iam::[0-9]*:role/.*$) plus FeatureName, a plain String with NO enum; its modeled errors are DBClusterNotFoundFault(404), DBClusterRoleAlreadyExistsFault(400), DBClusterRoleQuotaExceededFault(400), InvalidDBClusterStateFault(400). InvalidParameterValue is a service-common error and neither its code nor its text is modeled, so the behavior here is recorded behavior only. Recorded: for FeatureName='s3Export' on an aurora-mysql DB cluster — a feature name that is a real RDS feature name but one no aurora-mysql engine version reports in SupportedFeatureNames (the check proves that from the account's own DescribeDBEngineVersions(Engine='aurora-mysql', IncludeAll=True) before asserting) — AWS answers HTTP 400, code InvalidParameterValue, message exactly "IAM role ARN value is invalid or does not include the required permissions for: AWS_ROLE_INTEGRATION". That message is entirely fixed text: it carries no value from the request or from state. The cluster's AssociatedRoles stays [] afterwards. This is NOT the same class as a feature name the engine does not recognise at all (s3Import on aurora-mysql, or an arbitrary string), where AWS answers "The feature name <FeatureName> is not valid for the engine <engine label>." — fixed text "The feature name " ... " is not valid for the engine " ... ".", with FeatureName copied from the request and the engine label taken from the resolved cluster.
Emulator: the code is right (400 InvalidParameterValue) but the message is the feature-name sentence for s3Export too: 'The feature name s3Export is not valid for the engine Aurora MySQL.' (full error envelope served: {'Type': 'Sender', 'Code': 'InvalidParameterValue', 'Message': 'The feature name s3Export is not valid for the engine Aurora MySQL.'}). The feature-name sentence is therefore applied to a feature name whose refusal AWS words as the role-validation refusal.
Why: the two sentences carry opposite instructions to a client under one error code. The AWS_ROLE_INTEGRATION sentence is the one AWS also serves while a freshly-created role is not yet resolvable by RDS, so a caller following AWS's documented pattern retries while it sees that sentence and treats anything else as terminal. Against the emulator the s3Export refusal looks terminal and differently-classified: tooling that branches on the role sentence (retry / surface 'check the role trust and permissions') never takes that branch, and a user is told their template's feature name is unsupported where AWS tells them the role ARN or its permissions are at fault. Clients that string-match either sentence take the wrong branch.
Fix: the FeatureName/role decision in the AddRoleToDBCluster handler — the feature-name sentence must be raised only for a FeatureName the resolved cluster's engine does not recognise, and s3Export on an aurora-mysql cluster must fall through to the role-validation refusal with AWS's AWS_ROLE_INTEGRATION sentence, leaving AssociatedRoles untouched. Note 20261125T230334Z-rds-s3-2-net-new-causes-addroletodbcluster-answers.md (status fixed) introduced the feature-name sentence for s3Import-on-aurora-mysql and for an unrecognised feature name on aurora-postgresql; that sentence is now applied too broadly. This is not a reopening of that issue — the refusal AWS gives here is still a refusal under the same code — but the fix must keep that issue's cases answering the feature-name sentence while restoring the role sentence for s3Export. The open issue 20261130T062117Z-rds-s3-reopens-addroletodbcluster-still-refuses-a-correctly.md covers a correctly-trusted s3Import role on Aurora PostgreSQL never being ACCEPTED; it does not cover which sentence an s3Export refusal on Aurora MySQL carries.
Traces: rds__s3.cfn-deploy-rds-cluster-s3-export-role-positive — everything before this assertion passed (the CFN stack deployed, the cluster snapshot became available, StartExportTask reached COMPLETE and wrote objects under the prefix, and no aurora-mysql version reported s3Export support), and the error-code assertion immediately before it passed too.

=== Cause 2 of 2: the Endpoint a DB cluster publishes is a host the emulator does not serve, so no client can reach the engine ===
Failing check ids: rds__s3.deploy-cfn-rds-instance-with-s3-import-role-positive, rds__s3.deploy-rds-aurora-s3-import-extension-positive.

AWS: Smithy models DBCluster$Endpoint as "The connection endpoint for the primary instance of the DB cluster" (with DBCluster$Port beside it). Recorded behavior only for the value itself: that endpoint is a resolvable address a client connects to over the engine's native wire protocol (MySQL for aurora-mysql, PostgreSQL for aurora-postgresql) — the writer endpoint derived from the cluster identifier, served on the engine's port. The requirement for an emulator is the generic one its own harness states: the published endpoint must be an address the emulator is reachable on — its own host[:port], a documented own host, or a loopback address for a loopback endpoint. The concrete generated hostname, zone token and port are per-run values and are not themselves a requirement.
Emulator: a CFN-deployed Aurora cluster publishes an Endpoint whose host is in a domain the emulator does not serve and does not announce as its own — recorded as '<cluster-id>.cluster-<token>.us-west-2.rds.localhost' paired with an ephemeral port. The replay refuses it before any connection is attempted: 'simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-xsvc-auc-02a89f540a4e.cluster-ca1c1c7kttgp.us-west-2.rds.localhost:41999 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address' (second check: '...aur-338c641de69e.cluster-md6riy0x2dri.us-west-2.rds.localhost:35197'). This is the emulator's own announcement — it published an address other than the one it is reached on.
Why: every native-protocol client of the cluster is dead on arrival. A customer that reads Endpoint/Port from DescribeDBClusters (or a stack Output) and connects, exactly as the AWS documentation says to, cannot resolve the name at all, so LOAD DATA FROM S3 on aurora-mysql and aws_s3.table_import_from_s3 on aurora-postgresql — the whole RDS↔S3 import surface — is unreachable, and so is any other data-plane use of a cluster.
Fix: the DBCluster endpoint minting in the RDS cluster state and the publication of the engine's data-plane listener behind CreateDBCluster/DescribeDBClusters (and the AWS::RDS::DBCluster handler's Endpoint.Address/Endpoint.Port attributes) — publish a host the emulator actually serves the engine on, so the endpoint it reports is the endpoint a client can connect to. Related open issues that do NOT cover this: 20261129T033020Z-rds-db-cluster-and-cluster-snapshot-envelopes-drop.md (dropped envelope members and the republished ephemeral listener port), 20261129T054559Z-cloudformation-rds-rds-global-cluster-endpoint-is-minted-as-a.md (a GLOBAL cluster endpoint minted as a bare IP), 20261127T014232Z-rds-the-aurora-mysql-reader-endpoint-read-only.md (ReaderEndpoint not distinguishable as a read-only replica) and 20261126T173632Z-rds-secretsmanager-a-served-aurora-db-cluster-publishes.md (Endpoint and ReaderEndpoint sharing one host) — none of them is about the writer Endpoint host being outside the set of hosts the emulator serves.
Traces: rds__s3.deploy-cfn-rds-instance-with-s3-import-role-positive, rds__s3.deploy-rds-aurora-s3-import-extension-positive — in both, the CloudFormation stack deployed and its Outputs were read; the refusal is on the published ClusterEndpoint value itself.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 2765/3407 passed (81.2%). The three rds__s3 failures below are the ones the report returns with no owning issue and no blocking stub.

Cause 1 — [mismatch] rds__s3.cfn-deploy-rds-cluster-s3-export-role-positive:
  File "check_rds__s3_cfn_deploy_rds_cluster_s3_export_role_positive.py", line 104, in run
    assert error.get("Message") == (
  AssertionError: unexpected InvalidParameterValue message for AddRoleToDBCluster(s3Export): {'Type': 'Sender', 'Code': 'InvalidParameterValue', 'Message': 'The feature name s3Export is not valid for the engine Aurora MySQL.'}
Expected (the check asserts it verbatim):
  Code    = 'InvalidParameterValue'            (the emulator matches — the assertion on the code, one line earlier, passed)
  Message = 'IAM role ARN value is invalid or does not include the required permissions for: AWS_ROLE_INTEGRATION'
Actual:
  Code    = 'InvalidParameterValue'
  Message = 'The feature name s3Export is not valid for the engine Aurora MySQL.'
The expected message is wholly fixed text. In the actual message, 'The feature name ' / ' is not valid for the engine ' / '.' is the emulator's fixed text, 's3Export' is the FeatureName copied from the request and 'Aurora MySQL' is the engine label taken from the resolved cluster — that whole sentence is the wrong refusal class for this request, not a wrong value inside the right one.
Context proving the divergence is this one sentence and not a blanket failure: the check first deployed the export stack, created a DB cluster snapshot and polled it to available, ran StartExportTask to COMPLETE and asserted it wrote objects under the S3 prefix, then asserted from the account's own DescribeDBEngineVersions(Engine='aurora-mysql', IncludeAll=True) that NO aurora-mysql version lists s3Export in SupportedFeatureNames. All of that passed; the run stops on the message.

Cause 2 — [mismatch] rds__s3.deploy-cfn-rds-instance-with-s3-import-role-positive:
  File "context.py", line 772, in endpoint_host
    self._published_target(f"{published_host}:{port}", "endpoint_host")
  simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-xsvc-auc-02a89f540a4e.cluster-ca1c1c7kttgp.us-west-2.rds.localhost:41999 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address
The refused value came straight from the stack's own Outputs: ctx.endpoint_host(outputs["ClusterEndpoint"], int(outputs["ClusterPort"])).

Cause 2 — [mismatch] rds__s3.deploy-rds-aurora-s3-import-extension-positive:
  File "context.py", line 772, in endpoint_host
  simparity.published.PublishedUrlRejected: endpoint_host was given sim2real-xsvc-aur-338c641de69e.cluster-md6riy0x2dri.us-west-2.rds.localhost:35197 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; ...

The cluster identifiers, the cluster- tokens and the ports in those two values are per-run values and are not part of the requirement; the graded part is that the host the emulator publishes as the cluster endpoint must be one the emulator serves, so that a client can connect to the engine on it.

## Steps to Reproduce
Cause 1 (AddRoleToDBCluster(s3Export) refusal message on Aurora MySQL):
1. CreateStack (CAPABILITY_NAMED_IAM) with an AWS::RDS::DBCluster of Engine aurora-mysql, an S3 bucket, a KMS CMK, and an IAM role trusting export.rds.amazonaws.com with the export grants on that bucket; output the role ARN and key ARN. Wait for CREATE_COMPLETE.
2. Confirm the premise the way the check does: DescribeDBEngineVersions(Engine='aurora-mysql', IncludeAll=True) must list NO version whose SupportedFeatureNames contains 's3Export'.
3. Call AddRoleToDBCluster(DBClusterIdentifier=<cluster>, RoleArn=<role>, FeatureName='s3Export').
   AWS: 400 InvalidParameterValue, Message exactly 'IAM role ARN value is invalid or does not include the required permissions for: AWS_ROLE_INTEGRATION'.
   Emulator: 400 InvalidParameterValue, Message 'The feature name s3Export is not valid for the engine Aurora MySQL.'
4. DescribeDBClusters(<cluster>) and confirm AssociatedRoles == [] (the emulator already satisfies this).
5. Confirm the neighbouring cases still answer the feature-name sentence: AddRoleToDBCluster(..., FeatureName='s3Import') on aurora-mysql -> 'The feature name s3Import is not valid for the engine Aurora MySQL.', and an unrecognised FeatureName on aurora-postgresql -> 'The feature name <name> is not valid for the engine Aurora (PostgreSQL).'
6. Re-replay to confirm: rds__s3.cfn-deploy-rds-cluster-s3-export-role-positive.

Cause 2 (DB cluster Endpoint host unreachable):
1. CreateStack with an AWS::RDS::DBCluster (aurora-mysql for one form, aurora-postgresql for the other), an AWS::RDS::DBInstance member, a DB cluster parameter group, a security group in the shared VPC, an S3 bucket and an associated IAM role; output the cluster's Endpoint.Address and Endpoint.Port. Wait for CREATE_COMPLETE.
2. Read those outputs (or DescribeDBClusters -> DBClusters[0].Endpoint / Port).
   AWS: a resolvable writer-endpoint host derived from the cluster identifier, served on the engine's port.
   Emulator: '<cluster-id>.cluster-<token>.us-west-2.rds.localhost' with an ephemeral port — a host the emulator neither serves nor announces as one of its own, so the replay refuses the value with PublishedUrlRejected before connecting.
3. Connect to the published host:port with a native client and run the import the check needs (MySQL: CREATE DATABASE / CREATE TABLE / LOAD DATA FROM S3 's3://<bucket>/<key>' INTO TABLE ...; PostgreSQL: aws_s3.table_import_from_s3). Against AWS this reaches the engine; against the emulator there is no reachable address to connect to.
4. Re-replay to confirm: rds__s3.deploy-cfn-rds-instance-with-s3-import-role-positive, rds__s3.deploy-rds-aurora-s3-import-extension-positive.
