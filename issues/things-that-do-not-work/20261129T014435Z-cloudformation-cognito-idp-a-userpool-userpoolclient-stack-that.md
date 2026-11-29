Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__cognito-idp.cfn-user-pool-client-properties-round-trip-and-removed-on-stack-delete
Issue-Key: cloudformation__cognito-idp.cfn-user-pool-client-properties-round-trip-and-removed-on-stack-delete|run#9|WaiterError|cfn.get_waiter("stack_create_complete").wait(
Issue-Commit: 9543ce63a2504f63f55cd061ac60a7b84951d85d

# cloudformation__cognito-idp: a UserPool + UserPoolClient stack that declares only writable properties settles ROLLBACK_COMPLETE on create, so no app client is ever provisioned

> _Note: this issue was identified against the code base at commit `9543ce63a2504f63f55cd061ac60a7b84951d85d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new root cause in CloudFormation's Cognito app-client resource surface.

Cause 1 of 1: a two-resource template — AWS::Cognito::UserPool with UserPoolName + DeletionProtection, and AWS::Cognito::UserPoolClient with ClientName, UserPoolId (Ref to the pool), GenerateSecret, ExplicitAuthFlows and RefreshTokenValidity — fails to create and rolls back.
AWS: recorded behavior only for the CloudFormation side (the CFN resource schema is not in this repo's Smithy models). Every property the template sets is a writable input of its resource type: DeletionProtection takes ACTIVE|INACTIVE on AWS::Cognito::UserPool, and ClientName / UserPoolId / GenerateSecret / ExplicitAuthFlows / RefreshTokenValidity are inputs of AWS::Cognito::UserPoolClient. Such a stack reaches CREATE_COMPLETE; the client resource's Ref and its Fn::GetAtt ClientId resolve to the same service-assigned app-client id, and Cognito's own DescribeUserPoolClient (Smithy: DescribeUserPoolClient -> UserPoolClientType, members ClientId, ClientName, UserPoolId, ExplicitAuthFlows, RefreshTokenValidity, ClientSecret) answers with the declared ClientName, the pool id, the declared ExplicitAuthFlows set, the declared RefreshTokenValidity and a non-empty ClientSecret because GenerateSecret was true. After DeleteStack completes, DescribeUserPoolClient on the deleted pool raises ResourceNotFoundException (Smithy: ResourceNotFoundException, httpError 404) whose message is "User pool <userPoolId> does not exist." — fixed text "User pool " ... " does not exist." with the pool id taken from the request.
Emulator: CreateStack never reaches CREATE_COMPLETE — the StackCreateComplete waiter matches the terminal path ROLLBACK_COMPLETE for "Stacks[].StackStatus", so the stack is rolled back and neither the pool nor the client exists. Because creation fails, nothing downstream of it is observable: the Ref/Fn::GetAtt agreement, the described client properties, the generated ClientSecret and the post-delete ResourceNotFoundException are all left unverified by this run (they are consequences of this cause, not separate findings).
Why: the most ordinary Cognito app-client template there is cannot be deployed at all against the emulator. A client that provisions a user pool plus an app client by stack — the normal way an application's Cognito estate is created — gets a rolled-back stack with no resources and no usable app client, and any later stage of its deployment that consumes the client id or secret cannot run.
Fix: the create path of CloudFormation's AWS::Cognito::UserPool and AWS::Cognito::UserPoolClient resource handlers and their property projection — the writable properties above must be accepted and mapped onto CreateUserPool/CreateUserPoolClient instead of failing the resource. The failing logical id and its ResourceStatusReason are available from DescribeStackEvents for this stack and name which of the two resources rejects which property. Note: open issue 20261127T225047Z-cloudformation-cognito-idp-7-net-new-causes-declared.md (Cause 1) covers stacks that roll back because they declare READ-ONLY properties (ClientSecret, ProviderName); this template declares no read-only property, so that issue does not cover this failure.
Traces: cloudformation__cognito-idp.cfn-user-pool-client-properties-round-trip-and-removed-on-stack-delete.

## Evidence
Verbatim from the replay (service heading: cloudformation__cognito-idp):

[error] cloudformation__cognito-idp.cfn-user-pool-client-properties-round-trip-and-removed-on-stack-delete
  File "waiter.py", line 378, in wait
    raise WaiterError(
  botocore.exceptions.WaiterError: Waiter StackCreateComplete failed: Waiter encountered a terminal failure state: For expression "Stacks[].StackStatus" we matched expected path: "ROLLBACK_COMPLETE" at least once

Expected: CreateStack on the template below reaches CREATE_COMPLETE, then Ref PoolClient == Fn::GetAtt PoolClient.ClientId == DescribeUserPoolClient's ClientId; ClientName, UserPoolId, sorted ExplicitAuthFlows == [ALLOW_REFRESH_TOKEN_AUTH, ALLOW_USER_PASSWORD_AUTH] and RefreshTokenValidity == 45 read back as declared; ClientSecret non-empty; after DeleteStack, DescribeUserPoolClient -> ResourceNotFoundException with message "User pool <poolId> does not exist.".
Actual: the stack settles ROLLBACK_COMPLETE on create; none of the above is reachable.

Template (names are per-run values, not requirements):
  Resources.Pool  = AWS::Cognito::UserPool { UserPoolName: <name>, DeletionProtection: "INACTIVE" }
  Resources.PoolClient = AWS::Cognito::UserPoolClient { ClientName: <name>, UserPoolId: {"Ref": "Pool"}, GenerateSecret: true, ExplicitAuthFlows: ["ALLOW_REFRESH_TOKEN_AUTH", "ALLOW_USER_PASSWORD_AUTH"], RefreshTokenValidity: 45 }
  Outputs = PoolRef (Ref Pool), ClientRef (Ref PoolClient), ClientGetAttClientId (Fn::GetAtt PoolClient.ClientId)

## Steps to Reproduce
1. CreateStack with the two-resource template above (AWS::Cognito::UserPool with DeletionProtection INACTIVE; AWS::Cognito::UserPoolClient with GenerateSecret true, ExplicitAuthFlows [ALLOW_REFRESH_TOKEN_AUTH, ALLOW_USER_PASSWORD_AUTH], RefreshTokenValidity 45) and wait on stack_create_complete -> expect CREATE_COMPLETE; the emulator reaches ROLLBACK_COMPLETE.
2. DescribeStackEvents for the stack and read the CREATE_FAILED ResourceStatusReason to see which resource/property is refused.
3. Once creation succeeds: compare Outputs ClientRef and ClientGetAttClientId, then DescribeUserPoolClient(UserPoolId=<PoolRef>, ClientId=<ClientRef>) and check ClientName, UserPoolId, ExplicitAuthFlows, RefreshTokenValidity == 45 and a non-empty ClientSecret.
4. DeleteStack, wait for stack_delete_complete, then DescribeUserPoolClient again -> expect ResourceNotFoundException, message "User pool <poolId> does not exist.".
5. Re-replay cloudformation__cognito-idp.cfn-user-pool-client-properties-round-trip-and-removed-on-stack-delete to confirm.
