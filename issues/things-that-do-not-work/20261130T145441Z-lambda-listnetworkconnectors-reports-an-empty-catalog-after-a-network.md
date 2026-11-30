Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-core-list-network-connectors-ambient
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-core-list-network-connectors-ambient
Issue-Shape-Id: com.amazonaws.lambdacore#LambdaCoreApiService
Issue-Key: lambda|ListNetworkConnectors|2xx->2xx|$.NetworkConnectors[*]
Issue-Commit: fc7b0a7201f9988ef13f9761b30b50d691c2d49d

# ListNetworkConnectors reports an empty catalog after a network connector was created

> _Note: this issue was identified against the code base at commit `fc7b0a7201f9988ef13f9761b30b50d691c2d49d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListNetworkConnectors

## Description
ONE net-new root cause. It must be closed before this issue is submitted.

Scope note on the service token: the replay attributes this divergence to the `lambda` service token (network-connector requests reach the emulator under Lambda's shared SigV4 signing name / endpoint prefix — see service-com-amazonaws-lambdacore-lambdacoreapiservice's dependency on service-common, "the shared request-claim rule for a SigV4 signing name several services share"), so `lambda` is this issue's service token even though the operation is modelled on, and served by, the lambda-core crate. ListNetworkConnectors is NOT in com-amazonaws-lambda-awsgirapiservice's model (smithy_query reports `operation 'ListNetworkConnectors' not found`, suggesting ListFunctions/ListFunctionUrlConfigs); it is com.amazonaws.lambdacore#ListNetworkConnectors.

AWS: Smithy (lambda-core, com.amazonaws.lambdacore#LambdaCoreApiService) ListNetworkConnectors — @readonly, http {method GET, uri /2026-04-04/network-connectors, code 200}, @paginated {inputToken Marker, outputToken NextMarker, pageSize MaxItems, items NetworkConnectors}. Input {State NetworkConnectorState @httpQuery State, Marker @httpQuery Marker, MaxItems MaxHundredListItems @httpQuery MaxItems @range 1-100}. Output {NetworkConnectors required NetworkConnectorsList @length 0-50, NextMarker}. A listing is the account-and-Region catalog of network connectors, so a connector a previous call created and that has not been deleted is a MEMBER of it: AWS reports one entry per such connector, carrying that connector's own identity and state — Id, Arn, Name, Type and State, plus LastModified. The recorded step is AWS answering 200 with a NetworkConnectors list whose first entry is the connector the fixture created in its setup, reported with Type='VPC_EGRESS', State='ACTIVE' and the Id/Arn/Name the create issued.

Emulator: the step answers 200 but with NO entry at all — `$.NetworkConnectors[0]: missing (expected {'LastModified': '<shaped-not-asserted>', 'Type': 'VPC_EGRESS', 'State': 'ACTIVE', 'Id': '{{connector_id}}', 'Arn': '{{connector_arn}}', 'Name': 'sim2real-lnc-<generated>'}, got None)`. The connector name, Id and Arn in that expectation are per-run generated values and are not part of the requirement; the requirement is that a connector the account holds is reported, with its own Id and Arn (the Arn's resource segment naming that same Id), its Name, Type='VPC_EGRESS' for a VpcEgressConfiguration connector, and State='ACTIVE' once provisioning has settled. Hypothesis: the listing is empty because the connector was never created — in the same replay, CreateNetworkConnector at setup#7 of this fixture answers 400 instead of 202, which itself follows from iam AttachRolePolicy at setup#6 answering 404 instead of 200, so the handler's state store holds no connector to project. The possibility that the listing's own projection/filtering drops a connector that IS in the store is not excluded by this evidence and must be checked once the create succeeds.

Why: a client relying on AWS's behavior cannot discover its own network connectors. A listing that answers 200 with an empty list is indistinguishable from "this account has none", so a client that enumerates before acting concludes nothing exists, skips or re-creates connectors, and any paginated walk terminates immediately. It is the most damaging shape of a read divergence: a successful status over a catalog that silently omits live resources.

Fix: ListNetworkConnectors' handler and the connector store it projects, in the lambda-core crate (services/service-com-amazonaws-lambdacore-lambdacoreapiservice — ops/list_network_connectors.rs and src/state.rs), together with the create path that is meant to populate that store (see the companion lambda-core CreateNetworkConnector issue of this sweep). Every connector the account holds in the request's Region must appear as a NetworkConnectors entry carrying its own Id, Arn, Name, Type and settled State, with NextMarker only when a page was truncated.

Traces: lambda-core-list-network-connectors-ambient#task#9 (representative); cluster member lambda-core-list-network-connectors-ambient#task#10.

Relation to already-open issues: 20261130T082400Z-lambda-core-the-pending-window-of-a-new.md concerns the length of a new connector's PENDING window, 20261023T022015Z-lambda-core-admits-requests-aws-refuses-and-misclassifies.md concerns requests lambda-core wrongly ADMITS and identifier-refusal classification, and 20261109T163455Z-cloudformation-ec2-lambda-core-aws-lambda-networkconnector-is.md concerns the CloudFormation resource type. None of them carries this step's replay key (this cluster's `owned_by` and `stub_path` are both empty), so none covers it and a fixer closing them would never re-replay this step.

## Evidence
One replay of trace_set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, bootstrap_signal false, 9 fixtures replayed, 88 steps total, 53 passed, 12 mismatched, 0 errored, 23 blocked, score 60.2%, 5 divergence clusters.

Cluster divergence_key `service=lambda|ListNetworkConnectors|status=200->200|keys=$.NetworkConnectors[0]`:
  fixture_id: lambda-core-list-network-connectors-ambient
  step_key:   task#9
  verdict:    mismatch
  expected_status: 200 ; actual_status: 200
  detail:     $.NetworkConnectors[0]: missing (expected {'LastModified': '<shaped-not-asserted>', 'Type': 'VPC_EGRESS', 'State': 'ACTIVE', 'Id': '{{connector_id}}', 'Arn': '{{connector_arn}}', 'Name': 'sim2real-lnc-90a80661'}, got None)
  affected (2): lambda-core-list-network-connectors-ambient#task#9, lambda-core-list-network-connectors-ambient#task#10
  owned_by: [] ; stub_path: ""

  Expected (AWS): HTTP 200 whose NetworkConnectors list reports the connector created earlier in the fixture — Id and Arn bound to the create's output (the fixture's {{connector_id}}/{{connector_arn}} placeholders), Name the connector's own name, Type 'VPC_EGRESS', State 'ACTIVE', plus a LastModified date-time (shape asserted, value not).
  Actual (emulator): HTTP 200 with no element at $.NetworkConnectors[0] — an empty catalog.
  Per-run values: 'sim2real-lnc-90a80661' is a generated name and {{connector_id}}/{{connector_arn}} are bound from the create's own response; neither the literal name nor any particular id/arn is a requirement. The requirement is that the connector the account holds is reported at all, with those members.

Upstream in the same replay: cluster `service=lambda-core|CreateNetworkConnector|status=202->400|keys=status` at this fixture's setup#7 (expected 202, got 400), itself downstream of cluster `service=iam|AttachRolePolicy|status=200->404|keys=status` at setup#6 (expected 200, got 404). With the create refused, the lambda-core connector store is empty, which is the most likely reason the listing has nothing to project; lambda-core's CreateNetworkConnector gates the create on IAM proving the OperatorRole grants ec2:CreateNetworkInterface and ec2:DeleteNetworkInterface (services/service-com-amazonaws-lambdacore-lambdacoreapiservice/src/state/network.rs, `unusable_operator_role`).

Model grounding — smithy_query(query="operation", operation="ListNetworkConnectors") on services/service-com-amazonaws-lambdacore-lambdacoreapiservice/smithy-model/com-amazonaws-lambdacore-lambdacoreapiservice.json: readonly true, http {method GET, uri /2026-04-04/network-connectors, code 200}, paginated {inputToken Marker, outputToken NextMarker, pageSize MaxItems, items NetworkConnectors}; input {State @httpQuery, Marker @httpQuery, MaxItems @httpQuery @range 1-100}; output {NetworkConnectors required, @length 0-50; NextMarker}; errors InvalidParameterValueException(400), ServiceException(500), TooManyRequestsException(429). smithy_query on services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json reports the operation is not in the lambda model, which is why the defective component is lambda-core's even though the replay's service token is `lambda`.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout.
2. Replay simparity-wire-aws-v1 (replay_wire_corpus) and observe the cluster `service=lambda|ListNetworkConnectors|status=200->200|keys=$.NetworkConnectors[0]` at lambda-core-list-network-connectors-ambient#task#9 (and #task#10).
3. Minimal reproduction: create a VPC, a subnet and a security group in ec2 and an IAM role Lambda can assume that grants ec2:CreateNetworkInterface and ec2:DeleteNetworkInterface; POST /2026-04-04/network-connectors with {Name: 'sim2real-lnc-<unique>', Configuration: {VpcEgressConfiguration: {SubnetIds: [<subnet>], SecurityGroupIds: [<group>]}}, OperatorRole: <role arn>, ClientToken: '<unique>'} and note the Id and Arn it returns (today this answers 400 — see the companion lambda-core issue). Then GET /2026-04-04/network-connectors.
   Expected: HTTP 200 whose NetworkConnectors list contains an entry for that connector with Id and Arn equal to the create's, Name equal to the requested name, Type='VPC_EGRESS', State='ACTIVE' after provisioning settles, and a LastModified date-time.
   Observed: HTTP 200 with an empty NetworkConnectors list.
4. Also verify the listing once a connector IS in the store: check that it is reported for the Region it was created in, that a State= query filter selects it, and that MaxItems/Marker page it rather than dropping it — an empty page here must only ever mean the account holds no connector.
5. Re-replay simparity-wire-aws-v1 and confirm lambda-core-list-network-connectors-ambient#task#9 and #task#10 pass.
