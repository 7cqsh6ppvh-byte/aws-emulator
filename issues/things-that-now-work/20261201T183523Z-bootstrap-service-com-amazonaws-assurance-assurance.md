Issue-Severity: CRITICAL
Issue-Gap-Class: wrong-behavior
Issue-Commit: f70bfa97a4a2d679a6d21bee79ea7093bca0890d

# Bootstrap the com-amazonaws-assurance-assurance (Assurance) emulator

_Filed: 2026-12-01T18:35:23Z_
_Operation: service-com-amazonaws-assurance-assurance | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f70bfa97a4a2d679a6d21bee79ea7093bca0890d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every one of the 91 operations in this crate is an untouched scaffold answering HTTP 501 `NotImplemented` and holding no state, so no client workflow can run. Implement a FIRST, SMALL, stateful slice: the governance-environment root resource plus its project child, which is the resource every other operation in the model keys off (`environmentArn` is a required input on nearly every op).

Happy path to implement, in order (fields from OPERATIONS.md):

1. **CreateEnvironment** — input `environmentName` (required, len 1..128, pattern `^[a-zA-Z0-9._-]+$`), optional `description`, `domainPrefix`, `operatorRole`, `kmsKeyArn`, `regions`, `environmentScope` (ORGANIZATION | SINGLE_ACCOUNT), `organizationalUnitIds`, `identityStore`, `tags`. Output: `environmentArn` (required, pattern `^arn:.+$`). Must mint and PERSIST an environment: generate an `environmentId`, build the ARN from it, store every supplied member plus `status`, `createdAt`, `updatedAt`. A second create with the same `environmentName` or an already-used `domainPrefix` is the `ConflictException (HTTP 409)` the op declares.
2. **GetEnvironment** — input `lookup` (required union `EnvironmentLookup`, exactly one of `environmentArn` or `domain`). Output: `environment` (required `Environment` structure: `environmentId` + `environmentArn` + `status` required, plus `environmentName`, `description`, `domainPrefix`, `regions`, `environmentScope`, `organizationalUnitIds`, `tags`, `createdAt`, `updatedAt`). Must resolve BOTH union arms out of the store (ARN lookup and domain-prefix/UUID lookup) and echo back exactly what CreateEnvironment stored; unknown environment is `ResourceNotFoundException (HTTP 404)`.
3. **CreateProject** — input `environmentArn` (required), `project` (required, len 1..256), `resourceFilters` (list<string>, max 10). Output: `project`, `resourceFilters`. Must insert the project under the named environment; unknown environment -> 404 `ResourceNotFoundException`, duplicate project name -> 409 `ConflictException`. `resourceFilters` must be STORED, not merely echoed.
4. **GetProject** — input `environmentArn`, `project` (both required). Output: `project`, `resourceFilters` — read from the stored project, including the `resourceFilters` CreateProject persisted; missing project -> 404.
5. **ListProjects** — input `environmentArn` (required), `maxResults` (1..1000), `nextToken` (len ..2048). Output: `projects` (list<ProjectSummary>, each `project` required), `nextToken`. Must enumerate the environment's stored projects in a stable order and honour `maxResults`/`nextToken` as real pagination (@paginated inputToken=nextToken, outputToken=nextToken, items=projects); `nextToken` must be absent on the last page.
6. **DeleteProject** — input `environmentArn`, `project` (both required). Output: `message`. Must remove the project from the store so a following GetProject answers 404 and ListProjects no longer lists it. The op is `@idempotent`, so make its behaviour on repeat calls deliberate and consistent.

No canned, hardcoded or echoed responses: each of these six must compute its response from the persisted store reached via `crate::state::service_state(&*self.engine)` (see README.md "State" — never construct a fresh engine inside a handler), and the `//! SCAFFOLDED, NOT IMPLEMENTED:` marker must be deleted from each of the six handler files as it is implemented.

## State Model

In `src/state.rs`, on `ComAmazonawsAssuranceAssuranceState`:

- `environments: BTreeMap<String /* environmentArn */, Environment>` where `Environment { environment_id: String, environment_arn: String, environment_name: String, description: Option<String>, domain_prefix: Option<String>, operator_role: Option<String>, service_role: Option<String>, kms_key_arn: Option<String>, identity_store: Option<IdentityStoreInfo>, regions: Vec<String>, environment_scope: Option<EnvironmentScope>, organizational_unit_ids: Vec<String>, evidence_location: Option<String>, status: EnvironmentStatus, tags: Vec<Tag>, created_at: SystemTime, updated_at: SystemTime, projects: BTreeMap<String /* project name */, Project> }`
- `Project { name: String, resource_filters: Vec<String>, created_at: SystemTime }` — held in the owning `Environment.projects` map so project lookups are scoped per environment.
- `environments_by_name: BTreeMap<String, String>` and `environments_by_domain: BTreeMap<String, String>` (name/domainPrefix -> ARN) so CreateEnvironment can detect the 409 conflict and GetEnvironment can serve the `domain` arm of `EnvironmentLookup` without a scan.
- `next_environment_seq: u64` to derive deterministic `environmentId` values (3..36 chars, pattern `^[a-zA-Z0-9][a-zA-Z0-9\-]*$`) from which the ARN is composed.

Done = an integration test under `tests/all/` drives the six calls above against one engine and asserts the response BODIES (the ARN round-trips, the `Environment` fields equal what was created, `resourceFilters` survive, pagination pages correctly, and the deleted project is gone), not just 2xx. All other operations stay 501 and are filed as individual gap issues later.

## Evidence

All 91 handlers are scaffolds: `grep -n '^//! SCAFFOLDED, NOT IMPLEMENTED:' services/service-com-amazonaws-assurance-assurance/src/ops/*.rs` matches every file, e.g. services/service-com-amazonaws-assurance-assurance/src/ops/create_environment.rs:4 and services/service-com-amazonaws-assurance-assurance/src/ops/get_environment.rs:4: "//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and".

README.md:38-42 — "Every generated stub starts out **scaffolded, not implemented**: it is fully typed and registered, and it answers **HTTP 501 `NotImplemented`** until you write it. It deliberately does not return an empty success — a hollow `200` with a zeroed body is indistinguishable from a real implementation to a client".

Contract quoted from OPERATIONS.md (generated from smithy-model/com-amazonaws-assurance-assurance.json):
- OPERATIONS.md:81-85 CreateEnvironment — "**Input:** `environmentName` (string, len 1..128, pattern ^[a-zA-Z0-9._-]+$, required), ... **Output:** `environmentArn` (string, len ..512, pattern ^arn:.+$, required)" with "ConflictException (HTTP 409)".
- OPERATIONS.md:269-274 GetEnvironment — "**Traits:** @readonly / **Input:** `lookup` (EnvironmentLookup, required) / **Output:** `environment` (Environment, required)"; shape doc for EnvironmentLookup: "The criteria used to identify the environment. Provide exactly one of <code>environmentArn</code> or <code>domain</code>."
- OPERATIONS.md:111-115 CreateProject — "**Input:** `environmentArn` (..., required), `project` (string, len 1..256, ..., required), `resourceFilters` (list<string>, len ..10) / **Output:** `project` ..., `resourceFilters` ...".
- OPERATIONS.md:311-316 GetProject — "**Traits:** @readonly ... **Output:** `project` ..., `resourceFilters` (list<string>, len ..10)".
- OPERATIONS.md:479-484 ListProjects — "**Traits:** @paginated(inputToken=nextToken, outputToken=nextToken, items=projects), @readonly ... `maxResults` (integer, range 1..1000), `nextToken` (string, len ..2048) / **Output:** `projects` (list<ProjectSummary>, len ..1000), `nextToken`".
- OPERATIONS.md:180-185 DeleteProject — "**Traits:** @idempotent ... **Output:** `message` (string)" with "ResourceNotFoundException (HTTP 404)".
- Environment shape (smithy_query): members `environmentId` (required), `environmentArn` (required, "The ARN of this governance environment."), `status` (required, "The current lifecycle state of the environment."), plus `createdAt`/`updatedAt` — the fields GetEnvironment must serve from state.

## Steps to Reproduce

1. Start the emulator with the Assurance service mounted (sdk id `Assurance`, sigv4 name `assurance`).
2. CreateEnvironment with environmentName="demo-env", domainPrefix="demo-env", environmentScope="SINGLE_ACCOUNT" — today HTTP 501; must return a persisted `environmentArn`.
3. GetEnvironment with lookup={environmentArn: <arn from step 2>} and again with lookup={domain: "demo-env"} — both must return the same `environment` with environmentName="demo-env", a non-empty environmentId, status and createdAt.
4. CreateProject with environmentArn=<arn>, project="proj-a", resourceFilters=["arn:aws:s3:::*"] — must return project="proj-a" and the filters.
5. GetProject with environmentArn=<arn>, project="proj-a" — must return resourceFilters=["arn:aws:s3:::*"] read back from state.
6. CreateProject "proj-b", then ListProjects with maxResults=1 — must return exactly one ProjectSummary plus a nextToken; passing that nextToken must return the other project and no nextToken.
7. DeleteProject environmentArn=<arn>, project="proj-a" — then GetProject "proj-a" must answer ResourceNotFoundException (HTTP 404) and ListProjects must list only "proj-b".
8. CreateProject against an unknown environmentArn must answer ResourceNotFoundException (HTTP 404), and re-running step 2 with the same environmentName must answer ConflictException (HTTP 409).
