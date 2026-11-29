Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly
Issue-Key: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly|run#11|AssertionError|assert (created["Arn"], created["RoleArn"]) == (integration_arn, role_arn), (
Issue-Commit: f3684add7d6e03828fe43c1a604779fba5b6d12a

# observabilityadmin: CreateDatasetIntegration mints a random per-call ARN with resource type 'datasetintegration', not the account's single 'dataset-integration/default' integration

> _Note: this issue was identified against the code base at commit `f3684add7d6e03828fe43c1a604779fba5b6d12a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDatasetIntegration

## Description
1 net-new root cause, grounded in the one surviving failing check of this service group (0/2, 0% this run; the other failure is marked ALREADY FILED against the unimplemented StartTelemetryQuery stub, so it is excluded). This check is marked neither ALREADY FILED nor OWNED.

Cause 1 of 1: observabilityadmin CreateDatasetIntegration returns an Arn built from the wrong resource layout — resource type 'datasetintegration' and a freshly generated 32-hex-character resource id — instead of the account-singleton ARN AWS publishes, whose resource part is the fixed text 'dataset-integration/default'.
Failing check ids for this cause: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly.

AWS: Smithy (com.amazonaws.observabilityadmin) CreateDatasetIntegration — POST /CreateDatasetIntegration, HTTP 201; input RoleArn (required, ResourceArn, @length 1..1011, @pattern ^arn:aws([a-z0-9\\-]+)?:([a-zA-Z0-9\\-]+):([a-z0-9\\-]+)?:([0-9]{12})?:(.+)$); output Arn (required), RoleArn (required), CreatedAt, UpdatedAt; errors AccessDeniedException 400, ConflictException 409, InternalServerException 500, TooManyRequestsException 429, ValidationException 400. The model constrains the ARN only generically, so the resource layout is recorded behavior only: the dataset integration is an account singleton (ListDatasetIntegrations holds at most one, a second CreateDatasetIntegration is refused 409 ConflictException "Dataset integration already exists for this account."), and its ARN is arn:<partition>:observabilityadmin:<region>:<account-id>:dataset-integration/default — resource type 'dataset-integration', resource id the fixed text 'default'. The recording relies on exactly that: it addresses the integration with that ARN in GetDatasetIntegration and DeleteDatasetIntegration without ever reading the created ARN back, and it is the same ARN that the execution role's trust policy constrains via the aws:SourceArn ArnLike condition. In the requirement, partition, region and account id are values from the caller's identity; 'observabilityadmin', 'dataset-integration' and 'default' are fixed text.

Emulator: CreateDatasetIntegration is served (no error) but answers Arn = 'arn:aws:observabilityadmin:<region>:<account>:datasetintegration/<32 hex chars>' — e.g. arn:aws:observabilityadmin:us-west-2:000000000000:datasetintegration/51c9403118ae4c4faa63b8e0ea42ee68. Two things diverge: the resource type is written without its hyphen ('datasetintegration' instead of 'dataset-integration'), and the resource id is a generated opaque identifier instead of the singleton's fixed 'default'. RoleArn is echoed correctly. The hex id in the recording is a per-run generated value, not a requirement; the requirement is that there be no generated id at all. The check fails at its identity assertion (AssertionError: "unexpected integration identity 'arn:aws:observabilityadmin:us-west-2:000000000000:datasetintegration/51c9403118ae4c4faa63b8e0ea42ee68' / 'arn:aws:iam::000000000000:role/sim2real-behav-cwo-ds-30043b79661a'") before the second-create ConflictException, the GetDatasetIntegration read-back and the forwarding/query assertions are reached.

Why: because the resource is an account singleton, every client addresses it by its well-known ARN rather than by storing one returned from a create. A client that constructs arn:<partition>:observabilityadmin:<region>:<account>:dataset-integration/default — as the IAM trust-policy aws:SourceArn condition and the CloudFormation/CLI idioms do — cannot address the integration the emulator created: GetDatasetIntegration and DeleteDatasetIntegration on that ARN will not find it, so the integration can neither be read nor cleaned up. Worse, a generated id per create implies the resource is not a singleton, which contradicts the 409 ConflictException contract; and the hyphen-less resource type breaks any policy or code that matches the ARN by pattern.

Fix: the CreateDatasetIntegration handler (and the shared ARN construction it uses, which GetDatasetIntegration, ListDatasetIntegrations' DatasetIntegrationSummaries and DeleteDatasetIntegration must agree with) must mint the singleton ARN deterministically from the caller's partition, region and account with the fixed resource part 'dataset-integration/default', and must stop generating a per-call resource id. The integration's state must be keyed on the account, not on a generated id, so that the second create is the 409 ConflictException and the well-known ARN resolves.

Traces: cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly (fails at line 134 of the check, the CreateDatasetIntegration identity assertion). Note on prior work: the resolved issues 20261029T174915Z-observabilityadmin-success-response-projection-diverges-minted-arns-omitted.md and 20261030T012240Z-observabilityadmin-deletes3tableintegration-answers-an-unknown-integration-arn-with-400.md touched minted ARNs for other observabilityadmin resources; neither is open and neither carries this check's key, so neither covers this failure.

## Evidence
Suite run (1073/1450 passed, 74.0%): service cloudwatchomni__logs__observabilityadmin scored 0/2 (0%), 2 failed. One failure is marked ALREADY FILED (blocked by the unimplemented StartTelemetryQuery stub) and is excluded; this issue is grounded in the other.

[mismatch] cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly
  File "check_cloudwatchomni__logs__observabilityadmin_log_events_forwarded_by_the_dataset_integration_query_back_exactly.py", line 134, in run
    assert (created["Arn"], created["RoleArn"]) == (integration_arn, role_arn), (...)
  AssertionError: unexpected integration identity 'arn:aws:observabilityadmin:us-west-2:000000000000:datasetintegration/51c9403118ae4c4faa63b8e0ea42ee68' / 'arn:aws:iam::000000000000:role/sim2real-behav-cwo-ds-30043b79661a'

The check's expectation, verbatim from its source:
  integration_arn = f"arn:aws:observabilityadmin:{ctx.region}:{ctx.account}:dataset-integration/default"
  created = oa.create_dataset_integration(RoleArn=role_arn)
  assert (created["Arn"], created["RoleArn"]) == (integration_arn, role_arn)
and the same ARN is reused for oa.get_dataset_integration(Arn=integration_arn) and oa.delete_dataset_integration(Arn=integration_arn), and inside the execution role's trust policy as the aws:SourceArn ArnLike value.

Expected (AWS): 201 with Arn = arn:<partition>:observabilityadmin:<region>:<account-id>:dataset-integration/default and RoleArn echoing the request. Fixed text: ':observabilityadmin:', ':dataset-integration/default'. Values from the caller: partition, region, account id. A second CreateDatasetIntegration for the same account is then refused 409 ConflictException with message "Dataset integration already exists for this account."

Actual (emulator): served, Arn = arn:aws:observabilityadmin:<region>:<account>:datasetintegration/<32 hex> (resource type missing its hyphen; a generated resource id where AWS has the fixed 'default'). RoleArn is correct. The 32-hex value 51c9403118ae4c4faa63b8e0ea42ee68 and the account 000000000000 / region us-west-2 are per-run values, not requirements — the requirement is the absence of any generated id and the hyphenated 'dataset-integration' type.

Consequence observed in the same recording: because the created ARN is not the well-known one, the integration the emulator stores is not addressable by arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default, which is the ARN the check (and any AWS client) uses for GetDatasetIntegration and for cleanup.

## Steps to Reproduce
1. Point an AWS client at the emulator.
2. observabilityadmin:ListDatasetIntegrations — confirm DatasetIntegrationSummaries is empty for the account.
3. iam:CreateRole with any role trusted by logs.amazonaws.com, note its ARN as <roleArn>.
4. observabilityadmin:CreateDatasetIntegration(RoleArn=<roleArn>) and read Arn from the response.
   -> AWS: 201, Arn == arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default (fixed resource part 'dataset-integration/default'), RoleArn == <roleArn>.
   -> Emulator: Arn == arn:aws:observabilityadmin:<region>:<account>:datasetintegration/<32 random hex chars>.
5. observabilityadmin:GetDatasetIntegration(Arn='arn:aws:observabilityadmin:<region>:<account>:dataset-integration/default') — the ARN every AWS client builds for this account singleton.
   -> AWS: 200 with that Arn and RoleArn.
   -> Emulator: the integration just created is not reachable under that ARN.
6. observabilityadmin:CreateDatasetIntegration(RoleArn=<roleArn>) a second time and confirm it is refused 409 ConflictException with message "Dataset integration already exists for this account." (the singleton contract the generated id contradicts).
7. Re-replay check cloudwatchomni__logs__observabilityadmin.log-events-forwarded-by-the-dataset-integration-query-back-exactly to confirm the fix.
