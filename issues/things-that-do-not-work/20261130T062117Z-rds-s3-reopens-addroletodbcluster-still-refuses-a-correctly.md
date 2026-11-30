Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
Issue-Key: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative|_assert_add_role_never_accepted#13|Timeout|assert code == "InvalidParameterValue", f"expected InvalidParameterValue for a mistrusted role, got {code}: {exc}"
Issue-Commit: deab19be3503a9749b5c3a564ef899dfa5aa6ba8

# rds__s3: REOPENS — AddRoleToDBCluster still refuses a correctly-trusted s3Import role on an Aurora PostgreSQL cluster, so the mixed-trust CFN scenario never reaches a verdict

> _Note: this issue was identified against the code base at commit `deab19be3503a9749b5c3a564ef899dfa5aa6ba8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddRoleToDBCluster

## Description
REOPENS 20261129T083755Z-rds-s3-the-cloudformation-rds-cluster-stack-whose.md: its fix left the call refused. That issue was filed on this exact check (its Issue-Trace-Ids is rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative) and resolved, but the check still fails on the replay with the same symptom, and the replay report returns it with no owning issue and no blocking stub.

Cause 1 of 1: AddRoleToDBCluster never accepts the role that DOES trust rds.amazonaws.com, so the scenario's positive control never settles and the negative half is never graded. Failing check id: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative.

AWS: Smithy (com.amazonaws.rds#AmazonRDSv19, awsQuery) models AddRoleToDBCluster with required DBClusterIdentifier and RoleArn (IAMRoleArn, @length 20..2048, @pattern ^arn:aws[a-z-]*:iam::[0-9]*:role/.*$) plus FeatureName (a plain String, no enum); its modeled errors are DBClusterNotFoundFault(404), DBClusterRoleAlreadyExistsFault(400), DBClusterRoleQuotaExceededFault(400) and InvalidDBClusterStateFault(400). The behavior below is recorded behavior only. On an Aurora PostgreSQL cluster, AddRoleToDBCluster(FeatureName="s3Import") with a role whose trust policy names rds.amazonaws.com is ACCEPTED: the call answers 200 and DescribeDBClusters then reports that RoleArn in AssociatedRoles, settling at Status=ACTIVE. While a brand-new role is not yet resolvable by RDS, AWS may answer 400 InvalidParameterValue with the fixed sentence "IAM role ARN value is invalid or does not include the required permissions for: AWS_ROLE_INTEGRATION" — that sentence is the transient, retry-until-it-stops answer, so a caller polls it out and then gets the acceptance. A role whose trust policy names ec2.amazonaws.com instead is refused with the same code and that same sentence on every attempt and never appears in AssociatedRoles. The requirement is that the two roles diverge: the rds-trusting one stops being refused and reaches ACTIVE, the ec2-trusting one does not.

Emulator: the correctly-trusted role is never accepted. The run ends with "Error: Check timed out after 60.0s" with no verdict: the retry-through-propagation loop around AddRoleToDBCluster for the rds-trusting role (which exits as soon as the call stops answering InvalidParameterValue) never exits, so the positive control's ACTIVE read and the mistrusted-role assertions after it are never reached. Hypothesis: the handler takes its role decision without consulting the role's trust policy and falls through to the AWS_ROLE_INTEGRATION refusal unconditionally, which makes a terminal refusal and a transient one indistinguishable and makes the rds-trusting role's acceptance unreachable.

Why: a client following AWS's documented pattern — retry AddRoleToDBCluster while the answer is the AWS_ROLE_INTEGRATION sentence, then read AssociatedRoles — never terminates against the emulator, because the sentence that means "wait and retry" is also the permanent answer for a request AWS accepts. s3Import/s3Export on Aurora can therefore never be enabled, and a caller cannot tell a genuinely mistrusted role from a role RDS has simply not resolved yet.

Fix: the role-trust evaluation in the AddRoleToDBCluster handler and the DBCluster AssociatedRoles state behind it — resolve the RoleArn, accept a role whose trust policy admits rds.amazonaws.com for the requested FeatureName (recording it in AssociatedRoles and driving it to ACTIVE), and keep the AWS_ROLE_INTEGRATION refusal for the case it describes, a role RDS cannot resolve or whose trust/permissions do not admit the service.

Traces: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative.

Related already-open issue, which the replay report does NOT record as owning this check: 20261125T230334Z-rds-s3-2-net-new-causes-addroletodbcluster-answers.md covers the wording that distinguishes a feature-name rejection from the role rejection (an unsupported/unknown FeatureName answered with the role sentence); it does not cover a SUPPORTED FeatureName with a correctly-trusted role being refused, which is what this check's positive control needs.

## Evidence
Failing check (replay against the emulator built from this checkout):

[mismatch] rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative
  Error: Check timed out after 60.0s

The previously-filed-and-resolved issue on this same check recorded the failure as rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative|_assert_add_role_never_accepted#13|Timeout, i.e. the run already could not get past the AddRoleToDBCluster loops; after that fix the check still times out with no verdict.

Expected (as the check grades it), after a CloudFormation stack creates one aurora-postgresql cluster and two IAM roles with identical S3 policies but different trust (GoodTrustRole trusts rds.amazonaws.com, BadTrustRole trusts ec2.amazonaws.com):
  - AddRoleToDBCluster(DBClusterIdentifier=<cluster>, RoleArn=<good>, FeatureName='s3Import') stops answering InvalidParameterValue and is accepted; DescribeDBClusters then reports that role reaching Status 'ACTIVE' (the check asserts ACTIVE explicitly).
  - AddRoleToDBCluster(..., RoleArn=<bad>, FeatureName='s3Import') is refused on every attempt with code InvalidParameterValue and exactly the message 'IAM role ARN value is invalid or does not include the required permissions for: AWS_ROLE_INTEGRATION', and <bad> never appears in DescribeDBClusters AssociatedRoles.

Actual: the retry loop for the GOOD role never exits — the emulator keeps answering InvalidParameterValue for a role AWS accepts — so no ACTIVE status is ever read and the mistrusted-role half is never reached; the 60 s cap fires first. The cluster id, role names and role ARNs are per-run values filling the request; the graded parts are that the rds-trusting role stops being refused and reaches ACTIVE, and that the ec2-trusting role keeps the InvalidParameterValue code with that exact fixed sentence and stays out of AssociatedRoles.

## Steps to Reproduce
1. CreateStack (CAPABILITY_NAMED_IAM) with: an AWS::RDS::DBCluster of Engine aurora-postgresql, an IAM role whose AssumeRolePolicyDocument trusts rds.amazonaws.com, and a second IAM role with the same S3 policy whose trust document names ec2.amazonaws.com instead; output both role ARNs. Wait for CREATE_COMPLETE.
2. Call AddRoleToDBCluster(DBClusterIdentifier=<cluster>, RoleArn=<rds-trusting role>, FeatureName='s3Import') repeatedly, retrying only while the answer is 400 InvalidParameterValue. AWS stops refusing and accepts the association; the emulator keeps answering InvalidParameterValue 'IAM role ARN value is invalid or does not include the required permissions for: AWS_ROLE_INTEGRATION' indefinitely, so the loop never exits.
3. DescribeDBClusters(<cluster>) and read the AssociatedRoles entry for that role: AWS reaches Status 'ACTIVE'.
4. Call AddRoleToDBCluster(..., RoleArn=<ec2-trusting role>, FeatureName='s3Import') repeatedly: every attempt must be 400 InvalidParameterValue with that same fixed sentence, and the role must never appear in AssociatedRoles.
5. Re-replay to confirm: rds__s3.cfn-deploy-rds-cluster-missing-iam-trust-negative.
