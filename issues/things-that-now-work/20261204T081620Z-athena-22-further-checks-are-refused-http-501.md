Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: athena.capacity-reservation-target-dpus-below-minimum-rejected athena.capacity-reservation-unknown-name-rejected athena.deploy-capacity-reservation-cloudformation-lifecycle athena.deploy-capacity-reservation-rename-with-assigned-workgroup-rejected athena.deploy-datacatalog-cloudformation-queryable athena.deploy-named-query-cloudformation-retrievable-and-removed-on-stack-delete athena.deploy-workgroup-cfn-then-query-honors-config athena.deploy-workgroup-cloudformation-enforces-configuration athena.deploy-workgroup-cloudformation-enforces-output-location athena.execute-prepared-statement-with-parameter athena.get-database-and-table-metadata-reflects-glue-catalog athena.get-resource-dashboard-unknown-resource-not-found athena.get-session-endpoint-status-nonexistent-resource-not-found athena.get-session-endpoint-unknown-session-not-found athena.list-data-catalogs-includes-builtin-and-created athena.list-named-queries-reflects-live-creation-deletion athena.list-notebook-sessions-nonexistent-notebook-not-found athena.metadata-exception-for-invalid-catalog athena.metadata-nonexistent-catalog-database-table-raises-metadata-exception athena.metadata-reads-reject-unknown-database athena.prepared-statement-lifecycle athena.primary-workgroup-cannot-be-deleted
Issue-Shape-Id: com.amazonaws.athena#AmazonAthena
Issue-Key: athena.capacity-reservation-target-dpus-below-minimum-rejected|run#7|AssertionError|assert code == "InvalidRequestException", f"expected InvalidRequestException, got {code!r}"
Issue-Key: athena|ListCapacityReservations|NotImplemented
Issue-Key: athena|GetCapacityReservation|NotImplemented
Issue-Key: athena|GetDataCatalog|NotImplemented
Issue-Key: athena|GetNamedQuery|NotImplemented
Issue-Key: athena|GetWorkGroup|NotImplemented
Issue-Key: athena|CreatePreparedStatement|NotImplemented
Issue-Key: athena|GetDatabase|NotImplemented
Issue-Key: athena.get-resource-dashboard-unknown-resource-not-found|run#6|AssertionError|assert code == "InvalidRequestException", f"GOT={code!r}"
Issue-Key: athena.get-session-endpoint-status-nonexistent-resource-not-found|run#4|AssertionError|assert code == "InvalidRequestException", f"GetSession: expected InvalidRequestException, got {code}"
Issue-Key: athena.get-session-endpoint-unknown-session-not-found|run#4|AssertionError|assert start_code == "InvalidRequestException", f"GOT={start_code!r}"
Issue-Key: athena|ListDataCatalogs|NotImplemented
Issue-Key: athena|ListNamedQueries|NotImplemented
Issue-Key: athena.list-notebook-sessions-nonexistent-notebook-not-found|run#4|AssertionError|assert code == "InvalidRequestException", (
Issue-Commit: b472db540629d64607fec62b6a1b6d3045ec215b

# athena: 22 further checks are refused HTTP 501 NotImplemented "operation POST / is not implemented in this emulator" — capacity-reservation, workgroup, prepared-statement, data-catalog, metadata, session and notebook reads are never routed to their handlers

> _Note: this issue was identified against the code base at commit `b472db540629d64607fec62b6a1b6d3045ec215b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetWorkGroup

## Description
REOPENS 20261203T003044Z-athena-2-net-new-causes-getsessionendpoint-grants-a.md: its fix left the call refused. Two of the checks carried here (athena.get-session-endpoint-unknown-session-not-found, athena.get-session-endpoint-status-nonexistent-resource-not-found) now fail on a REFUSAL of exactly the operations that fix touched — StartSession/GetSession/GetSessionStatus/GetSessionEndpoint are answered HTTP 501 NotImplemented instead of the modelled 400 InvalidRequestException they used to answer. The same is true of the capacity-reservation refusals that 20261111T163757Z-athena-capacity-reservation-lifecycle-refusals-diverge-delete-state.md and 20261116T161544Z-athena-3-net-new-causes-both-targetdpus-refusal.md fixed, and of the GetResourceDashboard resource-ARN refusal that 20261201T123540Z-athena-2-net-new-causes-listsessions-never-reports.md fixed. These are not new behavioral nuances: the service stopped serving on these paths too.

This issue carries ONE root cause, and exists because the 22 failing checks listed in trace_ids are NOT carried by any open issue's replay keys. The open issue 20261204T042022Z-athena-every-operation-answers-http-501-notimplemented-operation.md describes the same root cause and 20261204T070846Z-athena-glue-s3-listdatabases-and-gettablemetadata-listtablemetadata-answer.md describes it for the Glue-metadata subset, but neither names these 22 checks, so neither replays them and a fixer closing those two would leave these unverified. Fix once, then re-replay this issue's trace_ids.

Cause 1 of 1: no Athena request an AWS SDK or the AWS CLI sends is resolved to a modelled operation, so every call is answered by the framework's unroutable-request renderer (HTTP 501, code NotImplemented, message "operation POST / is not implemented in this emulator") and the implemented handler behind that operation is never reached.

AWS: Smithy (services/service-com-amazonaws-athena-amazonathena/smithy-model/com-amazonaws-athena-amazonathena.json), service com.amazonaws.athena#AmazonAthena, sdkId Athena, sigv4Name/endpointPrefix athena. Every operation these checks call is modelled with its own REST binding and its own answer surface, and NONE of them models a NotImplemented error or a `POST /` binding, so HTTP 501/NotImplemented is outside Athena's response surface entirely:
- GetWorkGroup GET /workgroups/{WorkGroup} -> 200 GetWorkGroupOutput{WorkGroup}; errors InvalidRequestException (400), InternalServerException (500).
- CreateCapacityReservation POST /capacity-reservations, TargetDpus @range min 4 -> 200 empty body; error InvalidRequestException (400). Below the minimum AWS refuses with InvalidRequestException and the fixed text "Capacity must be requested in increments of 4."
- GetCapacityReservation GET /capacity-reservations/{Name}, Name @length 1..128 @pattern ^[a-zA-Z0-9._-]+$ -> 200 {CapacityReservation}; errors InvalidRequestException (400), InternalServerException (500).
- ListDataCatalogs GET /data-catalogs, MaxResults @range 2..50 -> 200 {DataCatalogsSummary, NextToken}; error InvalidRequestException (400).
- CreatePreparedStatement POST /workgroups/{WorkGroup}/prepared-statements, StatementName @pattern ^[a-zA-Z_][a-zA-Z0-9_@:]{1,256}$ -> 200 empty body; error InvalidRequestException (400).
- GetDatabase GET /data-catalogs/{CatalogName}/databases/{DatabaseName} -> 200 {Database}; errors InvalidRequestException (400), MetadataException (400).
- GetSessionEndpoint GET /sessions/{SessionId}/endpoint -> 200 {EndpointUrl, AuthToken, AuthTokenExpirationTime}; errors InvalidRequestException (400), ResourceNotFoundException (400), InternalServerException (500).
- GetResourceDashboard GET /resource-dashboard/{ResourceARN} -> 200 {Url}; errors InvalidRequestException (400), ResourceNotFoundException (400).
- ListNotebookSessions GET /notebooks/{NotebookId}/sessions, NotebookId @pattern a UUID -> 200 {NotebookSessionsList, NextToken}; errors InvalidRequestException (400), ResourceNotFoundException (400).
Also GetNamedQuery, ListNamedQueries, GetDataCatalog, ListCapacityReservations — same shape: a 200 modelled output or a modelled 400/500. Recorded behavior: botocore and the aws CLI address Athena in its RPC form (POST / with header `X-Amz-Target: AmazonAthena.<Operation>` and a JSON body), and real AWS answers such a request with the named operation's own answer; a routing failure is never the reply.

Emulator: each of these 22 checks dies on its first Athena call with HTTP 501, Error.Code "NotImplemented", Error.Message "operation POST / is not implemented in this emulator". Observed for GetWorkGroup, GetCapacityReservation, ListCapacityReservations, GetDataCatalog, GetNamedQuery, ListNamedQueries, ListDataCatalogs, CreatePreparedStatement, GetDatabase, GetSession, StartSession, GetResourceDashboard and ListNotebookSessions. Five of them get far enough to assert on the error CLASS and report the wrong one: "expected InvalidRequestException, got 'NotImplemented'". Message anatomy: the fixed text is "operation " + <the request's HTTP method and path> + " is not implemented in this emulator"; the only variable part is the method+path, always "POST /" for an SDK/CLI client — i.e. the message names no Athena operation at all. That distinguishes it from a scaffold stub, whose sentence is "operation <Op> is scaffolded but not implemented in this emulator" (src/scaffolded.rs): the service claimed the request by signing name and then resolved no modelled operation, so the restJson1 default 501 renderer answered.

Why: a client gets nothing from Athena on these paths. No workgroup, prepared statement, named query, data catalog, capacity reservation, Spark session, notebook session or catalog-metadata read can be performed, and every CloudFormation deploy check that verifies the deployed Athena resource through the API fails at verification even if the stack itself lands. The status and code are outside Athena's modelled surface, so error handling written against AWS never matches: code that branches on InvalidRequestException / ResourceNotFoundException / MetadataException sees NotImplemented, negative tests that require a 400 refusal see a 501, and SDK retry policy treats 501 as a non-retryable server failure rather than the modelled client error. Behaviors previously fixed on these operations are masked, so they read as regressed.

Fix: the Athena service's request ROUTING, not any handler — services/service-com-amazonaws-athena-amazonathena/src/service.rs (Service::can_handle / Service::override_operation over the generated ServiceDefinition routing table, with override_routing_error as the last resort). The operation must be resolved for the form AWS SDK/CLI clients actually send — POST / with `X-Amz-Target: AmazonAthena.<Operation>` — and mapped onto the modelled operation before the framework's rest 501 renderer is reached; the existing handlers under src/ops/ then answer with the modelled 200/400/500 surface.

Traces: the 22 failing checks in trace_ids, all under the suite's `### athena` heading: capacity-reservation-target-dpus-below-minimum-rejected, capacity-reservation-unknown-name-rejected, deploy-capacity-reservation-cloudformation-lifecycle, deploy-capacity-reservation-rename-with-assigned-workgroup-rejected, deploy-datacatalog-cloudformation-queryable, deploy-named-query-cloudformation-retrievable-and-removed-on-stack-delete, deploy-workgroup-cfn-then-query-honors-config, deploy-workgroup-cloudformation-enforces-configuration, deploy-workgroup-cloudformation-enforces-output-location, execute-prepared-statement-with-parameter, get-database-and-table-metadata-reflects-glue-catalog, get-resource-dashboard-unknown-resource-not-found, get-session-endpoint-status-nonexistent-resource-not-found, get-session-endpoint-unknown-session-not-found, list-data-catalogs-includes-builtin-and-created, list-named-queries-reflects-live-creation-deletion, list-notebook-sessions-nonexistent-notebook-not-found, metadata-exception-for-invalid-catalog, metadata-nonexistent-catalog-database-table-raises-metadata-exception, metadata-reads-reject-unknown-database, prepared-statement-lifecycle, primary-workgroup-cannot-be-deleted.

## Evidence
Suite summary: Total 22/488 passed (4.5%); Mismatched 39, Errored 427. The plain `athena` heading is 0/349.

Expected (AWS, per the on-disk Smithy model and recorded behavior):
- GetWorkGroup(WorkGroup='primary') -> HTTP 200 with GetWorkGroupOutput.WorkGroup; DeleteWorkGroup('primary') -> HTTP 400 InvalidRequestException.
- CreateCapacityReservation(Name=<new>, TargetDpus=1) -> HTTP 400 InvalidRequestException, message "Capacity must be requested in increments of 4." (entirely fixed text; TargetDpus @range min 4 is the model's).
- GetCapacityReservation/ListCapacityReservations over an unknown reservation name -> HTTP 400 InvalidRequestException naming the reservation from the request.
- ListDataCatalogs() -> HTTP 200 with DataCatalogsSummary including the built-in AwsDataCatalog plus any created catalog.
- CreatePreparedStatement(WorkGroup=<wg>, StatementName=<name>, QueryStatement=<sql>) -> HTTP 200 with an empty body; GetPreparedStatement then returns it.
- GetDatabase(CatalogName=<unknown>, DatabaseName=<name>) -> HTTP 400 MetadataException (the wrapped AmazonDataCatalog not-found text, variable parts taken from the request's catalog/database names).
- GetSession/GetSessionStatus/GetSessionEndpoint on a never-issued SessionId -> HTTP 400 InvalidRequestException.
- GetResourceDashboard(ResourceARN=<unknown athena ARN>) -> HTTP 400 InvalidRequestException.
- ListNotebookSessions(NotebookId=<well-formed but unknown uuid>) -> HTTP 400 InvalidRequestException "Notebook <id> was not found" (fixed text around the id from the request).

Actual (emulator), for every one of the above: HTTP 501, Error.Code 'NotImplemented', Error.Message 'operation POST / is not implemented in this emulator'.

Exact failing details from the replay:
- athena.primary-workgroup-cannot-be-deleted [error]: botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the GetWorkGroup operation: operation POST / is not implemented in this emulator.
- athena.deploy-workgroup-cfn-then-query-honors-config / deploy-workgroup-cloudformation-enforces-configuration / deploy-workgroup-cloudformation-enforces-output-location [error]: same ClientError on GetWorkGroup.
- athena.deploy-capacity-reservation-cloudformation-lifecycle and deploy-capacity-reservation-rename-with-assigned-workgroup-rejected [error]: same ClientError on GetCapacityReservation.
- athena.capacity-reservation-unknown-name-rejected [error]: same ClientError on ListCapacityReservations.
- athena.capacity-reservation-target-dpus-below-minimum-rejected [mismatch]: AssertionError: expected InvalidRequestException, got 'NotImplemented' (check_athena_capacity_reservation_target_dpus_below_minimum_rejected.py line 33).
- athena.deploy-datacatalog-cloudformation-queryable [error]: same ClientError on GetDataCatalog.
- athena.deploy-named-query-cloudformation-retrievable-and-removed-on-stack-delete [error]: same ClientError on GetNamedQuery.
- athena.list-named-queries-reflects-live-creation-deletion [error]: same ClientError on ListNamedQueries.
- athena.list-data-catalogs-includes-builtin-and-created [error]: same ClientError on ListDataCatalogs.
- athena.prepared-statement-lifecycle and athena.execute-prepared-statement-with-parameter [error]: same ClientError on CreatePreparedStatement.
- athena.get-database-and-table-metadata-reflects-glue-catalog, athena.metadata-exception-for-invalid-catalog, athena.metadata-nonexistent-catalog-database-table-raises-metadata-exception, athena.metadata-reads-reject-unknown-database [error]: same ClientError on GetDatabase.
- athena.get-session-endpoint-status-nonexistent-resource-not-found [mismatch]: AssertionError: GetSession: expected InvalidRequestException, got NotImplemented.
- athena.get-session-endpoint-unknown-session-not-found [mismatch]: AssertionError: GOT='NotImplemented' (asserting StartSession/GetSessionEndpoint refusal class).
- athena.get-resource-dashboard-unknown-resource-not-found [mismatch]: AssertionError: GOT='NotImplemented'.
- athena.list-notebook-sessions-nonexistent-notebook-not-found [mismatch]: AssertionError: ListNotebookSessions: expected InvalidRequestException for a nonexistent notebook id, got NotImplemented.

Corroboration that this is routing, not a scaffold stub: the observed message names a method+path ("POST /") and omits the scaffold's "scaffolded but" wording, i.e. the service matched the request by signing name and then named no modelled operation.

## Steps to Reproduce
1. Boot the emulator and point an ordinary AWS SDK/CLI client at it (region us-west-2, any credentials) — the suite's own clients.
2. Call athena.get_work_group(WorkGroup='primary'). Observed: HTTP 501, Error.Code 'NotImplemented', Error.Message 'operation POST / is not implemented in this emulator'. Expected: HTTP 200 with GetWorkGroupOutput.WorkGroup.
3. Call athena.list_data_catalogs(). Observed: the same 501 NotImplemented. Expected: HTTP 200 with DataCatalogsSummary including AwsDataCatalog.
4. Call athena.create_prepared_statement(WorkGroup=<existing wg>, StatementName='ps_1', QueryStatement='SELECT 1'). Observed: the same 501. Expected: HTTP 200 with an empty body.
5. Call athena.get_database(CatalogName='does-not-exist', DatabaseName='d'). Observed: the same 501. Expected: HTTP 400 MetadataException naming the catalog from the request.
6. Error-class controls: with client-side parameter validation disabled, call create_capacity_reservation(Name=<new>, TargetDpus=1) — expected HTTP 400 InvalidRequestException 'Capacity must be requested in increments of 4.', observed HTTP 501 NotImplemented. Call get_session(SessionId=<random uuid>), get_resource_dashboard(ResourceARN=<unknown athena ARN>) and list_notebook_sessions(NotebookId=<random uuid>) — expected HTTP 400 InvalidRequestException each, observed HTTP 501 NotImplemented each.
7. Confirm the cause: the SDK sends `POST /` with header `X-Amz-Target: AmazonAthena.<Operation>`, while the modelled bindings are REST (GetWorkGroup GET /workgroups/{WorkGroup}, ListDataCatalogs GET /data-catalogs, CreatePreparedStatement POST /workgroups/{WorkGroup}/prepared-statements, GetDatabase GET /data-catalogs/{CatalogName}/databases/{DatabaseName}, GetSessionEndpoint GET /sessions/{SessionId}/endpoint, GetResourceDashboard GET /resource-dashboard/{ResourceARN}, ListNotebookSessions GET /notebooks/{NotebookId}/sessions), so no routing-table entry matches and the service's 501 routing renderer answers.
8. After fixing routing, re-replay all 22 check ids in trace_ids; additionally re-run the replay keys of 20261203T003044Z-athena-2-net-new-causes-getsessionendpoint-grants-a.md, 20261201T123540Z-athena-2-net-new-causes-listsessions-never-reports.md and 20261111T163757Z-athena-capacity-reservation-lifecycle-refusals-diverge-delete-state.md to confirm those fixes are intact and no longer hidden behind the 501.
