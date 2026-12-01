Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle
Issue-Key: ec2|SearchTransitGatewayRoutes|InvalidRouteTableId.Malformed
Issue-Commit: 1712ffcdfcc152e3d068b5c7770be0f07bbb0cde

# ec2__ecs__elasticache: Ref of an AWS::EC2::TransitGatewayRouteTable resolves to a CloudFormation-generated physical name instead of its tgw-rtb- id

> _Note: this issue was identified against the code base at commit `1712ffcdfcc152e3d068b5c7770be0f07bbb0cde`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SearchTransitGatewayRoutes

## Description
One root cause, filed from one failing behavioral check.

Cause 1 of 1: CloudFormation resolves Ref on an AWS::EC2::TransitGatewayRouteTable to a generated "<stack-name>-<logical-id>-<suffix>" physical name rather than to the transit gateway route table id, so every consumer of that Ref — the stack's own TransitGatewayRouteTableAssociation/Route/RouteTablePropagation resources and the stack outputs clients read — carries a value the EC2 API cannot accept. Failing check: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle.

AWS: Smithy (com.amazonaws.ec2#AmazonEC2): a transit gateway route table is identified by TransitGatewayRouteTableId, the member SearchTransitGatewayRoutes, CreateTransitGatewayRoute, AssociateTransitGatewayRouteTable and EnableTransitGatewayRouteTablePropagation all take, and the value CreateTransitGatewayRouteTable returns as TransitGatewayRouteTable.TransitGatewayRouteTableId — a tgw-rtb-prefixed id. The documented return value of Ref for AWS::EC2::TransitGatewayRouteTable is that TransitGatewayRouteTableId, so a template that declares {"Ref": "EcsClientRouteTable"} in a TransitGatewayRouteTableAssociation/TransitGatewayRoute property or in an Output yields a tgw-rtb- id, and SearchTransitGatewayRoutes called with it returns that table's Routes. A value that is not a well-formed route table id is refused with Code "InvalidRouteTableId.Malformed".

Emulator: Ref on the template's AWS::EC2::TransitGatewayRouteTable resources resolves to the CloudFormation-style generated name the emulator mints for resources with no id of their own — of the form <stack-name>-<logical-id>-<random-suffix>. The stack reaches a state the check reads outputs from, but the first EC2 call made with that output, SearchTransitGatewayRoutes(TransitGatewayRouteTableId=<that name>), is refused: Code "InvalidRouteTableId.Malformed", message "Invalid Transit Gateway Route Table id <stack>-<logical-id>-<suffix>." The message's fixed text is "Invalid Transit Gateway Route Table id " plus a terminating period and its variable part is the id from the request — the refusal itself is correct for a malformed id; what is wrong is that CloudFormation handed the client a malformed id for a resource that has a real one.

Why: every transit-gateway estate built by CloudFormation is unusable. Within the stack, TransitGatewayRouteTableAssociation, TransitGatewayRoute and TransitGatewayRouteTablePropagation all address their table by Ref, so the association/propagation graph a template declares cannot be built against real route tables; outside it, any client reading the stack output and calling SearchTransitGatewayRoutes, CreateTransitGatewayRoute or AssociateTransitGatewayRouteTable is refused InvalidRouteTableId.Malformed. A caller cannot even discover the real id from the stack, since the id it is given does not name anything. The identity it DOES get (a name built from stack and logical id) is also environment-specific, so nothing portable can be written against it.

Fix: the CloudFormation resource provider for AWS::EC2::TransitGatewayRouteTable — its physical resource id must be the TransitGatewayRouteTableId returned by CreateTransitGatewayRouteTable (and Ref must resolve to that), instead of falling back to the generated-name path used for resources that have no service-assigned id.

Traces: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle.

## Evidence
Failing check: ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle [error]

Replay output:
  _PhaseError: [phase 1/4 deploy] ClientError: An error occurred (InvalidRouteTableId.Malformed) when calling the SearchTransitGatewayRoutes operation: Invalid Transit Gateway Route Table id sim2real-tgwc-e2e-29e053a09a9a-EcsClientRouteTable-87EF7D04894D.

The stack template declares:
  "EcsClientRouteTable": {"Type": "AWS::EC2::TransitGatewayRouteTable", "Properties": {"TransitGatewayId": {"Ref": "TransitGateway"}, ...}}
  "CacheRouteTable":     {"Type": "AWS::EC2::TransitGatewayRouteTable", ...}
  "EcsClientRouteTableAssociation" / "CacheRouteTableAssociation" (AWS::EC2::TransitGatewayRouteTableAssociation), "EcsClientToCacheRoute" (AWS::EC2::TransitGatewayRoute) and "EcsClientRoutePropagation" (AWS::EC2::TransitGatewayRouteTablePropagation), each addressing its table by {"Ref": "EcsClientRouteTable"} / {"Ref": "CacheRouteTable"}
  Outputs "EcsClientTgwRouteTableId" / "CacheTgwRouteTableId", both {"Ref": <that route table>}

Expected (AWS): Ref on AWS::EC2::TransitGatewayRouteTable returns the TransitGatewayRouteTableId (a tgw-rtb- id), so the outputs carry tgw-rtb- ids and SearchTransitGatewayRoutes(TransitGatewayRouteTableId=<output>, Filters=[{Name: "state", Values: ["active","blackhole"]}]) returns that table's Routes (2 for the client table, 0 for the cache table in this estate).

Actual (emulator): the Ref resolves to "sim2real-tgwc-e2e-29e053a09a9a-EcsClientRouteTable-87EF7D04894D" — a <stack-name>-<logical-id>-<suffix> name — and the first EC2 call made with it is refused InvalidRouteTableId.Malformed, failing the check in its deploy phase before any of the connectivity diagnosis runs.

## Steps to Reproduce
1. CreateStack with a template containing an AWS::EC2::TransitGateway, an AWS::EC2::TransitGatewayRouteTable (logical id e.g. EcsClientRouteTable) referencing it, an AWS::EC2::TransitGatewayRouteTableAssociation and an AWS::EC2::TransitGatewayRoute that address the table by {"Ref": "EcsClientRouteTable"}, and an Output whose Value is {"Ref": "EcsClientRouteTable"}.
2. Wait for the stack to finish and read DescribeStacks Outputs — the exported value is "<stack-name>-EcsClientRouteTable-<suffix>" rather than a tgw-rtb- id.
3. Call SearchTransitGatewayRoutes(TransitGatewayRouteTableId=<that output>, Filters=[{Name: "state", Values: ["active", "blackhole"]}]) — refused with InvalidRouteTableId.Malformed instead of returning the table's Routes. The same value also fails CreateTransitGatewayRoute / AssociateTransitGatewayRouteTable.
4. Cross-check DescribeTransitGatewayRouteTables / DescribeTransitGatewayAttachments: the Association.TransitGatewayRouteTableId the stack produced is that same non-id name.

Replay: run_behavioral_suite and re-run check ec2__ecs__elasticache.e2e-tgwc-ecs-elasticache-transit-gateway-connectivity-lifecycle.
