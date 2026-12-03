Issue-Severity: CRITICAL
Issue-Gap-Class: wrong-behavior
Issue-Commit: c03305746ae637ea1cf6fcc99b79c32bd9e5d08d

# Bootstrap the com-amazonaws-context-context (AWS Context) emulator

_Filed: 2026-12-01T21:45:40Z_
_Operation: service-com-amazonaws-context-context | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c03305746ae637ea1cf6fcc99b79c32bd9e5d08d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every one of the 52 operations in this crate is an unmodified scaffold: it carries the `//! SCAFFOLDED, NOT IMPLEMENTED:` header and answers HTTP 501 `NotImplemented` while holding no state (see `src/ops/create_agent_context.rs:4` and `:237`). No client workflow against this service can succeed.

Implement a FIRST, SMALL, stateful slice: the connection + agent-context lifecycle, which is the service's primary resource loop. Wire protocol is `rpcv2Cbor`, sigv4 signing name `context` (OPERATIONS.md:10-11).

Happy path, in order (6 operations):

1. **CreateConnection** — `POST /api/v1/connections -> 201`. Input: `name` (required, 3..63), `dataSource` (DataSourceReference{type: ConnectionType, location} required), `ingestionConfig` (IngestionConfig{roleArn} required), optional `scope`, `accessConfig`, `syncSchedule`, `glueConnectionMappings`, `publish`, `acknowledgements`, `tags`, `clientToken`. Must mint and PERSIST a connection: `id` (matching `^[a-z0-9]+(-[a-z0-9]+)*$`), `arn` (`arn:aws:context:<region>:<account>:connection/<id>`), echo back the stored `name`/`dataSource`/`scope`/`accessConfig`/`syncSchedule`/`ingestionConfig`/`glueConnectionMappings`, plus `status` (ConnectionStatus), `createdAt`, `updatedAt`. Store the ConnectionStatus so step 2's mapping validation can read it.
2. **CreateAgentContext** — `POST /api/v1/agent-contexts -> 201`. Input: `connectionMappings` (required, 0..20), optional `name` (3..63), `description`, `traceAnalysisConfig`, `workforceSignInConfig`, `entityResolutionConfig`, `trustedIdentitySources`, `tags`, `curationPolicyIds`, `clientToken`. Must mint `id`/`arn`, default `name` to `default` when absent ("If you omit it, the name is default"), set `createdAt`=`updatedAt`, populate the required `encryptionConfig` (EncryptionConfig{encryptionMode}), and return a `status` from the stored record. Each `connectionMappings[].connectionId` must resolve against the connections created in step 1; an unknown connection is `ResourceNotFoundException` (404) and an empty mapping list is a `ValidationException`, per the modelled docs. Honour `clientToken`: the same token must return the SAME stored agent context, not a second one.
3. **GetAgentContext** — `GET /api/v1/agent-contexts/{agentContextId}` (`@readonly`). Must read the record persisted in step 2 and return exactly what was stored (`id`, `arn`, `name`, `description`, `status`, `createdAt`, `updatedAt`, `connectionMappings`, `encryptionConfig`, the three configs, `trustedIdentitySources`). Accept BOTH the bare id and the full ARN form, as the member pattern allows either. Unknown id -> `ResourceNotFoundException` (404). Nothing here may be canned: the doc says creation is asynchronous and "GetAgentContext returns its status", so the status must come from the stored record.
4. **ListAgentContexts** — `GET /api/v1/agent-contexts`, `@paginated(inputToken=nextToken, outputToken=nextToken, items=items)`. Must project each stored agent context into an `AgentContextSummary` (`id` required, `arn`, `name`, `description`, `status`, `createdAt`, `updatedAt` required, `workforceSignInConfig`) and honour `maxResults` (1..100) and `nextToken` (1..4096) against the SAME stored collection — a token must resume where the previous page stopped, never restart.
5. **UpdateAgentContext** — `PATCH /api/v1/agent-contexts/{agentContextId}`. Input: any of `name`, `description`, `connectionMappings`, `traceAnalysisConfig`, `workforceSignInConfig`, `entityResolutionConfig`, `trustedIdentitySources`. Must MUTATE the stored record (absent members left untouched), bump `updatedAt`, and return the post-update record — a following GetAgentContext must observe the change. Unknown id -> `ResourceNotFoundException`.
6. **DeleteAgentContext** — `DELETE /api/v1/agent-contexts/{agentContextId} -> 204`, empty output. Must remove the stored record so a following GetAgentContext answers 404 and ListAgentContexts no longer lists it.

NO operation in this slice may return a canned, hardcoded or purely echoed response: every field above must be computed from the persisted record held in the ONE shared engine reached through `crate::state::service_state(&*self.engine)` (README.md:84-102). Minting an id without storing it, or echoing the input back without a write, is a failure of this issue, not a pass.

## State Model

In `src/state.rs`, on `ComAmazonawsContextContextState`:

- `connections: HashMap<String /*connectionId*/, Connection>` where `Connection { id: String, arn: String, name: String, data_source: DataSourceReference, scope: Option<DataSourceScope>, access_config: Option<AccessConfig>, sync_schedule: Option<SyncSchedule>, ingestion_config: IngestionConfig, glue_connection_mappings: Vec<GlueConnectionMapping>, status: ConnectionStatus, sub_status: Option<ResourceSubStatus>, failure: Option<ConnectionFailure>, tags: BTreeMap<String,String>, created_at: Timestamp, updated_at: Timestamp }`
- `agent_contexts: HashMap<String /*agentContextId*/, AgentContext>` where `AgentContext { id: String, arn: String, name: String, description: Option<String>, status: AgentContextStatus, connection_mappings: Vec<ConnectionMapping /*connectionId, ontologyMappings, dataFilter, extractionDepth, pathSegments, type*/>, encryption_config: EncryptionConfig { encryption_mode, key_arn: Option<String> }, trace_analysis_config: Option<TraceAnalysisConfig>, workforce_sign_in_config: Option<WorkforceSignInConfig>, entity_resolution_config: Option<EntityResolutionConfig>, trusted_identity_sources: Vec<TrustedIdentitySource>, mcp_server_url: Option<String>, curation_policy_ids: Vec<String>, tags: BTreeMap<String,String>, created_at: Timestamp, updated_at: Timestamp }`
- `agent_context_order: Vec<String>` — stable insertion order so ListAgentContexts pages deterministically.
- `idempotency: HashMap<String /*clientToken*/, String /*created resource id*/>` — so a repeated `clientToken` on CreateAgentContext / CreateConnection returns the existing resource.

Everything outside this slice (change sets, curation policies/proposals, ontologies, ontology inductions, tasks, resource policies, tagging, AgenticRetrieve / SearchAgentContext / TraverseAgentContext / ExecuteSql / PutTrace) stays 501 and is filed as individual gap issues later. Keep this first slice small.

## Evidence

All handlers are scaffolds. `services/service-com-amazonaws-context-context/src/ops/create_agent_context.rs:4`: "//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and" and :237: `Err(crate::scaffolded::Scaffolded::not_implemented("CreateAgentContext"))`. README.md:38-42: "Every generated stub starts out **scaffolded, not implemented**: ... it answers **HTTP 501 `NotImplemented`** until you write it."

The slice's contract, quoted from the crate's own generated contract files:
- OPERATIONS.md:3 — "52 operations from `smithy-model/com-amazonaws-context-context.json`."; :10-11 — "**SDK id:** `Context`", "**sigv4 signing name:** `context`".
- OPERATIONS.md:71-75 (CreateAgentContext) — "**Route:** `POST /api/v1/agent-contexts -> 201`", input "`connectionMappings` (list<ConnectionMapping>, len 0..20, required)", output "`id` ... required), `arn` ... required), `name` ... required), `status` (AgentContextStatus, one of: ACTIVE | CREATING | DELETING | FAILED | UPDATING, required), `createdAt` (timestamp, required), `updatedAt` (timestamp, required), ... `encryptionConfig` (EncryptionConfig, required)".
- create_agent_context.rs:52-53 (modelled op doc) — "Creates an agent context over one or more connections. Creation is asynchronous. GetAgentContext returns its status."
- create_agent_context.rs:62-64 (connectionMappings doc) — "**required** — The connection mappings for this agent context, up to 20. CreateAgentContext requires at least one: an empty list returns ValidationException. ... Each referenced connection must exist, be owned by your account, and be ACTIVE."
- create_agent_context.rs:57-61 (clientToken doc) — "An identical request with the same token returns the existing agent context."
- create_agent_context.rs:82-84 (name doc) — "Optional. The name of the agent context. If you omit it, the name is default."
- OPERATIONS.md:183-187 (GetAgentContext) — "**Route:** `GET /api/v1/agent-contexts/{agentContextId}`", "**Traits:** @readonly", "**Errors:** `ResourceNotFoundException (HTTP 404)`".
- OPERATIONS.md:255-258 (ListAgentContexts) — "**Traits:** @paginated(inputToken=nextToken, outputToken=nextToken, items=items), @readonly", input "`maxResults` (integer, range 1..100, @httpQuery(maxResults)), `nextToken` (string, len 1..4096, @httpQuery(nextToken))", output "`items` (list<AgentContextSummary>, required), `nextToken`".
- OPERATIONS.md:407-411 (UpdateAgentContext) — "**Route:** `PATCH /api/v1/agent-contexts/{agentContextId}`" with optional `name`/`description`/`connectionMappings`/configs and the full resource as output.
- OPERATIONS.md:119-123 (DeleteAgentContext) — "**Route:** `DELETE /api/v1/agent-contexts/{agentContextId} -> 204`", "**Output:** (no members)".
- OPERATIONS.md:87-91 (CreateConnection) — "**Route:** `POST /api/v1/connections -> 201`", input "`name` ... required), `dataSource` (DataSourceReference, required), ... `ingestionConfig` (IngestionConfig, required)", output includes "`status` (ConnectionStatus, ... required), `createdAt` (timestamp, required), `updatedAt` (timestamp, required)".
- smithy_query(shape="ConnectionMapping") — member `connectionId`: "The connection, by its ID (which starts with `conn-`) or its full ARN. Required."; smithy_query(shape="AgentContextSummary") — "Condensed representation of an agent context for ListAgentContexts." with required `id` and `updatedAt`.

No tests exercise any of this today: `tests/all/` holds only `state_roundtrip.rs`, "compiled example of the state API" (README.md:21-22).

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. CreateConnection{name:'my-source', dataSource:{type:'GLUE_DATA_CATALOG', location:<arn>}, ingestionConfig:{roleArn:'arn:aws:iam::123456789012:role/ctx'}} -> expect 201 with a stored id/arn/status/createdAt; today 501 NotImplemented.
3. CreateAgentContext{name:'my-context', connectionMappings:[{connectionId:<id from step 1>, ontologyMappings:[<one entry>]}], clientToken:'tok-1'} -> expect 201 with id, arn, name 'my-context', status, createdAt==updatedAt, encryptionConfig.
4. Repeat the identical CreateAgentContext with clientToken 'tok-1' -> expect the SAME id back, not a second agent context.
5. GetAgentContext{agentContextId:<id>} -> expect every field from step 3 returned from stored state; repeat with the full ARN form of the id and expect the same record.
6. ListAgentContexts{maxResults:1} -> expect exactly 1 item summarising the created context plus a nextToken; call again with that nextToken and expect the page to RESUME (no repeat of the first item).
7. UpdateAgentContext{agentContextId:<id>, description:'updated'} -> expect 200 with description 'updated' and updatedAt > createdAt; then GetAgentContext and expect the new description.
8. DeleteAgentContext{agentContextId:<id>} -> expect 204; then GetAgentContext{<id>} -> expect 404 ResourceNotFoundException and ListAgentContexts to no longer include it.
9. CreateAgentContext{connectionMappings:[{connectionId:'conn-does-not-exist', ...}]} -> expect 404 ResourceNotFoundException, not 501 and not 201.
