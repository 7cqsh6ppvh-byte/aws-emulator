Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete
Issue-Key: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete|run#21|AssertionError|assert _wired(ec2, rt_id) == ([(out["AttachmentA"], "associated")],
Issue-Commit: 06720cc9176dcfab55d7e94e285371c1b715f480

# cloudformation__ec2: a stack's AWS::EC2::TransitGatewayRouteTableAssociation and ...Propagation reach CREATE_COMPLETE but wire nothing — the TGW route table reads back empty

> _Note: this issue was identified against the code base at commit `06720cc9176dcfab55d7e94e285371c1b715f480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetTransitGatewayRouteTableAssociations

## Description
One net-new root cause.

Cause 1 of 1: CloudFormation reports CREATE_COMPLETE for AWS::EC2::TransitGatewayRouteTableAssociation and AWS::EC2::TransitGatewayRouteTablePropagation, but neither association nor propagation is recorded on the transit-gateway route table, so both EC2 reads come back empty.

AWS: a stack that declares AWS::EC2::TransitGatewayRouteTableAssociation with TransitGatewayRouteTableId + TransitGatewayAttachmentId associates that attachment with that route table; an independent read of GetTransitGatewayRouteTableAssociations(TransitGatewayRouteTableId=<the table>) then returns exactly one entry in Associations whose TransitGatewayAttachmentId is the declared attachment and whose State is "associated". A declared AWS::EC2::TransitGatewayRouteTablePropagation likewise makes GetTransitGatewayRouteTablePropagations(TransitGatewayRouteTableId=<the table>) return exactly one entry in TransitGatewayRouteTablePropagations whose TransitGatewayAttachmentId is the declared attachment and whose State is "enabled". Smithy: GetTransitGatewayRouteTableAssociations requires TransitGatewayRouteTableId and outputs Associations (TransitGatewayRouteTableAssociationList); GetTransitGatewayRouteTablePropagations requires TransitGatewayRouteTableId and outputs TransitGatewayRouteTablePropagations; both model no errors (ec2Query), so the wiring is observed only through these reads. The transit gateway in this scenario is created with Options.DefaultRouteTableAssociation=disable and DefaultRouteTablePropagation=disable, so the only wiring that can exist is the wiring the stack declares — recorded behavior only for the per-resource outcome.

Emulator: everything up to the wiring matches — the gateway, both VPC attachments (one via AWS::EC2::TransitGatewayVpcAttachment, one via AWS::EC2::TransitGatewayAttachment) and the route table all read back available with their tags, and the stack reaches CREATE_COMPLETE — but the pair of reads answers 200 with two EMPTY lists: ([], []). The association and the propagation the stack declared were never applied to the route table.

Why: a client that provisions transit-gateway wiring through CloudFormation is told the stack succeeded while no attachment is associated with, or propagating into, the route table. Every routing decision that depends on that wiring (which attachment's routes the table carries, which attachment resolves a TGW route) is silently wrong, and the error surfaces far from the stack that caused it. The same stack's later update — which removes only the association and propagation — is then indistinguishable from the create, so a client cannot tell applied wiring from absent wiring at all.

Fix: the CloudFormation resource handlers for AWS::EC2::TransitGatewayRouteTableAssociation and AWS::EC2::TransitGatewayRouteTablePropagation (they must drive EC2's associate/enable-propagation paths rather than only minting a logical resource), and/or the EC2 transit-gateway route-table association and propagation state that GetTransitGatewayRouteTableAssociations / GetTransitGatewayRouteTablePropagations read.

Traces: cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete.

## Evidence
Check cloudformation__ec2.deploy-cfn-ec2-transit-gateway-attachments-association-propagation-round-trip-and-delete, after the stack reached CREATE_COMPLETE:

Expected (AWS): GetTransitGatewayRouteTableAssociations -> [(<AttachmentA id>, "associated")]; GetTransitGatewayRouteTablePropagations -> [(<AttachmentB id>, "enabled")], every page read.

Actual (emulator): AssertionError: route table wiring ([], []) — raised at
  assert _wired(ec2, rt_id) == ([(out["AttachmentA"], "associated")], [(out["AttachmentB"], "enabled")])
where _wired paginates get_transit_gateway_route_table_associations("Associations") and get_transit_gateway_route_table_propagations("TransitGatewayRouteTablePropagations") for the route table the stack created.

The attachment ids, route-table id and stack name are per-run values; the requirement is one "associated" association for the declared attachment and one "enabled" propagation for the declared attachment.

## Steps to Reproduce
1. CreateStack with: AWS::EC2::TransitGateway (DefaultRouteTableAssociation=disable, DefaultRouteTablePropagation=disable), two VPCs + one subnet each, one AWS::EC2::TransitGatewayVpcAttachment (VpcA) and one AWS::EC2::TransitGatewayAttachment (VpcB), one AWS::EC2::TransitGatewayRouteTable, plus an AWS::EC2::TransitGatewayRouteTableAssociation (route table + attachment A) and an AWS::EC2::TransitGatewayRouteTablePropagation (route table + attachment B). Output Ref for each resource.
2. Wait for CREATE_COMPLETE.
3. Call ec2 GetTransitGatewayRouteTableAssociations(TransitGatewayRouteTableId=<RouteTable output>) and GetTransitGatewayRouteTablePropagations(TransitGatewayRouteTableId=<RouteTable output>), reading every page.
   AWS: one association (attachment A, State "associated") and one propagation (attachment B, State "enabled"). Emulator: both lists empty.
4. UpdateStack with the same template minus the Association and Propagation resources and re-read: AWS now returns the two empty lists, which the emulator already returned in step 3 — so the removal is unobservable too.
