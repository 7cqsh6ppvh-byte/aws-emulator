Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__cloudformation__ec2.deploy-apigatewayv2-vpclink-mismatched-vpc-security-group-rejected
Issue-Key: apigatewayv2__cloudformation__ec2.deploy-apigatewayv2-vpclink-mismatched-vpc-security-group-rejected|run#24|AssertionError|assert status == "ROLLBACK_COMPLETE", f"rejected stack ended {status!r}"
Issue-Commit: d2f519fb395112af90648b4033cc177b1bffc9c7

# apigatewayv2: CreateVpcLink accepts a VPC link whose SecurityGroupIds are in a different VPC than its SubnetIds, so the CloudFormation stack reaches CREATE_COMPLETE instead of being refused with 400 BadRequestException and rolled back

> _Note: this issue was identified against the code base at commit `d2f519fb395112af90648b4033cc177b1bffc9c7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateVpcLink

## Description
Cause 1 of 1: the VPC-consistency guardrail on CreateVpcLink is missing, so a VpcLink naming a security group from another VPC than its subnets is created rather than refused, and a CloudFormation stack that declares such a link settles CREATE_COMPLETE instead of ROLLBACK_COMPLETE. Failing check: apigatewayv2__cloudformation__ec2.deploy-apigatewayv2-vpclink-mismatched-vpc-security-group-rejected.

AWS: Smithy (service-com-amazonaws-apigatewayv2-apigatewayv2) CreateVpcLink — POST /v2/vpclinks, success 201; input Name (required, StringWithLengthBetween1And128), SubnetIds (required, SubnetIdList), SecurityGroupIds (SecurityGroupIdList), Tags; modeled errors BadRequestException (client, httpError 400) and TooManyRequestsException (429). The model does not state the cross-VPC rule itself, so for that rule this is recorded behavior only: AWS refuses a link whose SecurityGroupIds belong to a VPC other than the VPC of its SubnetIds with HTTP 400, error code BadRequestException, message "All subnets and security groups should be in the same VPC". Through CloudFormation this is not an early template-validation refusal: the AWS::ApiGatewayV2::VpcLink handler fails the resource and the stack rolls back, and the failed resource's ResourceStatusReason is the handler envelope `Resource handler returned message: "All subnets and security groups should be in the same VPC (Service: AmazonApiGatewayV2; Status Code: 400; Error Code: BadRequestException; Request ID: <id>; Proxy: null)" (RequestToken: <token>, HandlerErrorCode: GeneralServiceException)`. Fixed text in that message: "All subnets and security groups should be in the same VPC", the `Service: AmazonApiGatewayV2`, `Status Code: 400`, `Error Code: BadRequestException`, `Proxy: null` envelope, and `HandlerErrorCode: GeneralServiceException`; the only variable parts are the per-run `Request ID` and `RequestToken`, which are not requirements. The stack ends ROLLBACK_COMPLETE, DescribeStackEvents shows no early validation rows for the resource, and GetVpcLinks lists no link under the refused link's Name. The same template whose SecurityGroupIds are in the subnets' VPC deploys to CREATE_COMPLETE with the link AVAILABLE.

Emulator: the mismatched-VPC template is accepted end to end. CreateVpcLink does not compare the VpcId of the named security groups with the VpcId of the named subnets, the link is created, the AWS::ApiGatewayV2::VpcLink resource succeeds and the stack settles CREATE_COMPLETE — the replay fails at `assert status == "ROLLBACK_COMPLETE"` with AssertionError "rejected stack ended 'CREATE_COMPLETE'". No 400/BadRequestException is produced anywhere, so no CREATE_FAILED ResourceStatusReason is emitted either. The positive control in the same check passes, so the link is otherwise created and discoverable; only the refusal is missing.

Why: a client relying on AWS's behavior gets a deployment that reports success while the private integration it provisioned can never route — in AWS the mistake is caught at deploy time and the stack is rolled back, here the broken VpcLink is left in place and the operator has no error, no CREATE_FAILED reason and no rollback to react to. Any infrastructure test that asserts the guardrail (or that depends on rollback to leave no link behind) passes against the emulator and fails against AWS.

Fix: the validation of the CreateVpcLink handler in the apigatewayv2 crate — it must resolve each entry of SecurityGroupIds and SubnetIds against EC2 state, and when the security groups' VpcId is not the subnets' VpcId return 400 BadRequestException with AWS's message; and the AWS::ApiGatewayV2::VpcLink resource handler in the cloudformation crate must surface that refusal as a CREATE_FAILED carrying the resource-handler reason envelope (HandlerErrorCode GeneralServiceException) so the stack rolls back to ROLLBACK_COMPLETE.

Related but not covering: open issue 20261109T154749Z-apigatewayv2-cloudformation-ec2-a-vpc-link-created-by.md carries this check id, but its replay key for it is the GetVpcLinks-visibility assertion `assert listed == [good_out["VpcLinkId"]]` on the positive control, which now passes; the surviving failure is the different assertion `assert status == "ROLLBACK_COMPLETE"`, which that issue's key does not own.

Traces: apigatewayv2__cloudformation__ec2.deploy-apigatewayv2-vpclink-mismatched-vpc-security-group-rejected.

## Evidence
Expected (AWS): a stack whose single AWS::ApiGatewayV2::VpcLink names SubnetIds in VPC A and SecurityGroupIds in VPC B ends ROLLBACK_COMPLETE; there are no early-validation rows for the resource; the VpcLink's failed-resource ResourceStatusReason is `Resource handler returned message: "All subnets and security groups should be in the same VPC (Service: AmazonApiGatewayV2; Status Code: 400; Error Code: BadRequestException; Request ID: <id>; Proxy: null)" (RequestToken: <token>, HandlerErrorCode: GeneralServiceException)`; and GetVpcLinks lists no link with that Name.

Actual (emulator): the stack reaches CREATE_COMPLETE. Replay output:
  File "check_apigatewayv2__cloudformation__ec2_deploy_apigatewayv2_vpclink_mismatched_vpc_security_group_rejected.py", line 262, in run
    assert status == "ROLLBACK_COMPLETE", f"rejected stack ended {status!r}"
  AssertionError: rejected stack ended 'CREATE_COMPLETE'
The positive control leg of the same check (matching-VPC security group, link AVAILABLE and listed by GetVpcLinks) passes, confirming the divergence is the missing cross-VPC refusal and not link creation or discovery.

## Steps to Reproduce
1. Create two VPCs (e.g. 10.222.0.0/16 and 10.224.0.0/16), two subnets in the first VPC, and one security group in each VPC.
2. CreateStack with a template containing those resources plus an AWS::ApiGatewayV2::VpcLink whose SubnetIds are the two subnets of the first VPC and whose SecurityGroupIds is the security group of the SECOND VPC.
3. Poll DescribeStacks by StackId until a terminal status: the emulator reports CREATE_COMPLETE; AWS reports ROLLBACK_COMPLETE.
4. Call DescribeStackEvents for the stack: no CREATE_FAILED event for the VpcLink with the resource-handler reason naming BadRequestException / "All subnets and security groups should be in the same VPC" is emitted.
5. Equivalently, call apigatewayv2 CreateVpcLink directly with SubnetIds from one VPC and SecurityGroupIds from another: the emulator answers 201 instead of 400 BadRequestException.
6. Replay apigatewayv2__cloudformation__ec2.deploy-apigatewayv2-vpclink-mismatched-vpc-security-group-rejected.
