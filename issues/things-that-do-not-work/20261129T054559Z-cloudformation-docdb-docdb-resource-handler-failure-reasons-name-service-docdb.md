Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__docdb.deploy-docdb-dbsubnetgroup-single-az-rejected-and-rolled-back cloudformation__docdb.deploy-docdb-dbcluster-invalid-engine-version-rejected-and-rolled-back
Issue-Key: cloudformation__docdb.deploy-docdb-dbsubnetgroup-single-az-rejected-and-rolled-back|run#12|AssertionError|assert got == _REJECTED, f"handler reason {got!r}, expected {_REJECTED!r}"
Issue-Key: cloudformation__docdb.deploy-docdb-dbcluster-invalid-engine-version-rejected-and-rolled-back|handler_reason#12|AssertionError|assert m is not None, f"not a resource-handler failure reason: {reason!r}"
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# DocDB resource-handler failure reasons name "Service: DocDB" where AWS names "Service: Rds"

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDBCluster

## Description
Cause 1 of 1: the SDK-rendered service name embedded in a CREATE_FAILED resource-handler reason for AWS::DocDB::* resources is "DocDB" instead of "Rds".

AWS: Amazon DocumentDB is served by the RDS API, so the exception the resource handler surfaces is rendered by the SDK with the RDS service id. A rolled-back DocDB resource records ResourceStatusReason of the fixed shape 'Resource handler returned message: "<service message> (Service: Rds, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)' — fixed text "Resource handler returned message:", "(Service: Rds, Status Code:", "(SDK Attempt Count:", "HandlerErrorCode:"; the service message, status code, request id, attempt count and request token are the per-call values. Recorded behavior only (the wrapper text is CloudFormation/SDK rendering, not modelled): the recordings of both checks show "Service: Rds".

Emulator: emits "Service: DocDB" in that position. Both the invalid-engine-version reason ('Cannot find version 99.9.9 for docdb (Service: DocDB, Status Code: 400, ...)') and the single-AZ subnet-group reason ("The DB subnet group doesn't meet Availability Zone (AZ) coverage requirement. Current AZ coverage: <az>. Add subnets to cover at least 2 AZs. (Service: DocDB, Status Code: 400, ...)") carry it; the human-readable part of both messages already matches AWS, only the service id diverges.

Why: clients and CI gates that parse the handler reason to recover the originating service (the documented '(Service: X, Status Code: Y, Request ID: Z)' tail) attribute the failure to a service that does not exist on the wire for DocDB, and reason-matching assertions on DocDB rollbacks never match.

Fix: the DocDB resource handler's error-to-reason rendering in the CloudFormation provisioning path — the service id used when wrapping a DocDB (RDS-served) API error into "Resource handler returned message: ...".

Traces: cloudformation__docdb.deploy-docdb-dbsubnetgroup-single-az-rejected-and-rolled-back; cloudformation__docdb.deploy-docdb-dbcluster-invalid-engine-version-rejected-and-rolled-back.

## Evidence
deploy-docdb-dbsubnetgroup-single-az-rejected-and-rolled-back — AssertionError: handler reason ("The DB subnet group doesn't meet Availability Zone (AZ) coverage requirement. Current AZ coverage: <az>. Add subnets to cover at least 2 AZs. (Service: DocDB, Status Code: 400, Request ID: <id>) (SDK Attempt Count: <n>)", 'InvalidRequest'), expected the identical message with "(Service: Rds, Status Code: 400, ...)".

deploy-docdb-dbcluster-invalid-engine-version-rejected-and-rolled-back — AssertionError: not a resource-handler failure reason: 'Resource handler returned message: "Cannot find version 99.9.9 for docdb (Service: DocDB, Status Code: 400, Request ID: ...) (SDK Attempt Count: 1)" (RequestToken: ..., HandlerErrorCode: InvalidRequest)' — the reason parser requires the AWS rendering of the service tail.

## Steps to Reproduce
1. CreateStack with an AWS::DocDB::DBSubnetGroup whose SubnetIds all sit in one Availability Zone; wait for ROLLBACK_COMPLETE and read the resource's CREATE_FAILED ResourceStatusReason — it reads "(Service: DocDB, ...)" where AWS reads "(Service: Rds, ...)".
2. CreateStack with an AWS::DocDB::DBCluster whose EngineVersion is 99.9.9; the same substitution appears inside 'Resource handler returned message: "..."'.
