Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__events.deploy-cfn-events-connection-and-api-destination-lifecycle cloudformation__events.deploy-cfn-events-connection-auth-type-switch-without-its-parameters-rejected cloudformation__events.deploy-cfn-events-connection-declared-arn-is-ignored-and-getatt-keeps-the-minted-arn
Issue-Key: cloudformation__events.deploy-cfn-events-connection-and-api-destination-lifecycle|expect_error#34|AssertionError|raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
Issue-Key: cloudformation__events.deploy-cfn-events-connection-auth-type-switch-without-its-parameters-rejected|_code_and_message#24|AssertionError|raise AssertionError(f"expected a refusal, but the call returned {result!r}")
Issue-Key: cloudformation__events.deploy-cfn-events-connection-declared-arn-is-ignored-and-getatt-keeps-the-minted-arn|_refusal#32|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {result!r}")
Issue-Commit: b992aad2e117a67388d2a99ca98a1a7bf61a0b62

# cloudformation__events: deleting an AWS::Events::Connection never completes — the connection rests in ConnectionState=DELETING and DescribeConnection keeps answering 200 instead of ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `b992aad2e117a67388d2a99ca98a1a7bf61a0b62`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteConnection

## Description
Cause 1 of 1 — the EventBridge connection record is never removed once its deletion is initiated; it is only flipped to ConnectionState=DELETING and left there, so the connection stays readable forever.

AWS: DeleteConnection (Smithy: input Name @required, ConnectionName @length 1..64 pattern ^[.\-_A-Za-z0-9]+$; output ConnectionArn/ConnectionState/CreationTime/LastModifiedTime/LastAuthorizedTime; errors ConcurrentModificationException, ResourceNotFoundException (errorKind client, httpError 400), InternalException) starts an asynchronous delete that CONVERGES: the connection passes briefly through ConnectionState=DELETING and is then gone, and from that point DescribeConnection (same model, errors InternalException + ResourceNotFoundException, errorKind client, httpError 400) refuses the name. The same holds when the deletion is driven by CloudFormation: once DeleteStack settles at DELETE_COMPLETE, every resource the stack owned is absent in its own service, so `events describe-connection --name <conn>` is refused with HTTP 400 ResourceNotFoundException and the message `Failed to describe the connection(s). Connection '<name>' does not exist.` — the fixed text is `Failed to describe the connection(s). Connection '` + `' does not exist.`, and the only variable part is the Name taken from the request. The sibling AWS::Events::ApiDestination in the very same stacks IS removed and its DescribeApiDestination refusal matches AWS (`Failed to describe the api-destination(s). An api-destination '<name>' does not exist.`), so the divergence is specific to the connection record.

Emulator: after DeleteStack reaches DELETE_COMPLETE, DescribeConnection answers HTTP 200 with the full connection body and `ConnectionState: 'DELETING'` — ConnectionArn, Name, Description, AuthorizationType and AuthParameters are all still served, with LastModifiedTime stamped at the delete. The state never advances past DELETING and the record is never reaped, so the expected ResourceNotFoundException never arrives. All three checks fail on exactly this read: the lifecycle check gets a 200 where it expects ResourceNotFoundException, and the two refusal checks get a 200 where they expect any refusal at all (so their post-destroy absence assertions are unreachable).

Why: a client that deletes an EventBridge connection — directly or by deleting the stack that owns it — can never observe the deletion. Its polling loop on DescribeConnection never terminates (DELETING is not a terminal state), teardown-then-recreate under the same Name sees a live record, and tooling that treats a 200 as "still present" reports leaked resources after a stack that CloudFormation already declared DELETE_COMPLETE.

Why (second-order): because DELETING is reported as a readable, non-terminal state, the connection also still serves AuthorizationType/AuthParameters after deletion, so a rejected auth-type switch cannot be distinguished from a deleted connection.

Fix: the events service's DeleteConnection handler and its connection state (the connection must be removed from state when the delete converges, and DescribeConnection must refuse the Name with ResourceNotFoundException thereafter), plus the CloudFormation provider for AWS::Events::Connection so the stack's DELETE waits for that convergence instead of settling DELETE_COMPLETE on a record still in DELETING. The ApiDestination path in the same provider already converges and is the reference. Open issue 20261117T115655Z-cloudformation-events-a-stack-reaches-create-complete-without.md covers the CREATE path (connections not materialized at CREATE_COMPLETE) and does not carry these checks' replay keys, so it does not cover this delete path; 20261202T175047Z-cloudformation-events-2-causes-a-stack-declaring-aws.md covers Archive create and GetAtt on an existing connection, also not this.

Traces: cloudformation__events.deploy-cfn-events-connection-and-api-destination-lifecycle (expects ResourceNotFoundException after delete_stack, gets 200 ConnectionState=DELETING), cloudformation__events.deploy-cfn-events-connection-auth-type-switch-without-its-parameters-rejected, cloudformation__events.deploy-cfn-events-connection-declared-arn-is-ignored-and-getatt-keeps-the-minted-arn.

## Evidence
Expected (AWS): DescribeConnection on the deleted connection -> HTTP 400 ResourceNotFoundException, Message `Failed to describe the connection(s). Connection '<Name from the request>' does not exist.`

Actual (emulator), all three checks, after the owning stack reached DELETE_COMPLETE:
- lifecycle check: `AssertionError: expected ResourceNotFoundException but the call succeeded: {'ConnectionArn': 'arn:aws:events:<region>:<account>:connection/<name>/<id>', 'Name': '<name>', 'Description': 'sim2real cfn connection', 'ConnectionState': 'DELETING', 'AuthorizationType': 'API_KEY', 'AuthParameters': {'ApiKeyAuthParameters': {'ApiKeyName': 'sim2real-auth-header'}}, ...}` with HTTPStatusCode 200. The preceding `describe_api_destination` for the sibling destination in the same stack WAS refused correctly, so only the connection lingers.
- auth-type-switch check: `AssertionError: expected a refusal, but the call returned {... 'ConnectionState': 'DELETING', 'AuthorizationType': 'BASIC', 'AuthParameters': {'BasicAuthParameters': {'Username': 'sim2real-operator'}}, ...}` (HTTP 200).
- declared-arn check: `AssertionError: expected the call to be refused, but it succeeded: {... 'ConnectionState': 'DELETING', 'AuthorizationType': 'API_KEY', ...}` (HTTP 200).

In every case ConnectionState is DELETING and never becomes absent; the generated ARNs, names, ids and timestamps above are per-run values, not part of the requirement.

## Steps to Reproduce
1. CreateStack with a template containing an AWS::Events::Connection (Name, AuthorizationType API_KEY, ApiKeyAuthParameters with a NoEcho ApiKeyValue parameter) and an AWS::Events::ApiDestination whose ConnectionArn is Fn::GetAtt [Connection, Arn]; wait for CREATE_COMPLETE.
2. Confirm `events describe-connection --name <conn>` answers 200 with a terminal ConnectionState (AUTHORIZED).
3. DeleteStack and wait for DELETE_COMPLETE.
4. Call `events describe-connection --name <conn>`: it answers HTTP 200 with ConnectionState=DELETING instead of HTTP 400 ResourceNotFoundException `Failed to describe the connection(s). Connection '<conn>' does not exist.` (the sibling `events describe-api-destination --name <dest>` is refused correctly).
5. Keep polling: the state never leaves DELETING.
6. Re-replay the three checks in trace_ids to confirm the fix.
