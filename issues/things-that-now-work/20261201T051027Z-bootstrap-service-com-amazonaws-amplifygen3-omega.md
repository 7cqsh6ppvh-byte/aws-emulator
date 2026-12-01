Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: 2a5c6010d320bceb6f3bebc95ebf5d499d56ce0f

# Bootstrap the service-com-amazonaws-amplifygen3-omega emulator

_Filed: 2026-12-01T05:10:27Z_
_Operation: service-com-amazonaws-amplifygen3-omega | Class: missing_

> _Note: this issue was identified against the code base at commit `2a5c6010d320bceb6f3bebc95ebf5d499d56ce0f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every one of the 83 operations in this crate is an unmodified scaffold: `src/ops/create_app.rs:173` returns `Err(crate::scaffolded::Scaffolded::not_implemented("CreateApp"))`, and no state is held anywhere. The service has no working emulator.

Implement a SMALL first slice: the App/Environment lifecycle, which is this service's primary resource (`POST /apps`, `GET /apps/{AppName}`, `GET /apps`, `POST /apps/{AppName}/environments`, `GET /apps/{AppName}/environments/{EnvironmentName}`, `DELETE /apps/{AppName}`). Protocol is `restJson1`, sigv4 signing name `amplifygen3` (OPERATIONS.md:10-13).

Happy path, in order (fields from OPERATIONS.md):

1. **CreateApp** — `POST /apps`. Input: `AppName` (required, len 1..40), `DefaultEnvironmentsConfiguration` (required, list len 2..2 of `DefaultEnvironmentConfiguration{EnvironmentType: PRODUCTION|PREVIEW required, EnvironmentPermissionsConfig required, EnvironmentNetworkConfig, Backend}`), `SourceConfig`, `Web`, `Backend`, `Tags`. Output: `AppArn` (required). Must INSERT a new App record keyed by `AppName`, mint a deterministic ARN of the form `arn:aws:amplifygen3:<region>:<account>:app/<AppName>` (the ARN pattern in the model's `BranchArn`/`EnvironmentArn` shapes shows the shape of the namespace), stamp `CreatedAt`, store `SourceConfig`/`Web`/`Backend`/`Tags` as given, and MATERIALISE the two default environments from `DefaultEnvironmentsConfiguration` so they are visible to GetEnvironment/ListEnvironments. A second CreateApp with the same `AppName` must return the modeled `ConflictException` (409).

2. **GetApp** — `GET /apps/{AppName}`. Output: `AppName`, `AppArn`, `SourceConfig`, `Web`, `Backend`, `WafConfigs`, `CreatedAt` (required), `UpdatedAt`. Must be read back FROM the stored App — the same ARN, the same `SourceConfig`/`Web`/`Backend` CreateApp was given, the same `CreatedAt`. Unknown `AppName` -> `ResourceNotFoundException` (404).

3. **ListApps** — `GET /apps`, `@paginated(inputToken=NextToken, outputToken=NextToken, items=Apps)`. Input `MaxResults` (1..50), `NextToken` (len 1..2000). Output `Apps` (list<AppSummary{AppName, AppArn, SourceConfig, CreatedAt required, UpdatedAt}>) + `NextToken`. Must enumerate the stored map in a stable order, truncate at `MaxResults`, and return a `NextToken` that resumes exactly where the previous page stopped (absent `NextToken` on the last page).

4. **CreateEnvironment** — `POST /apps/{AppName}/environments`. Input: `AppName` (@httpLabel required), `EnvironmentName` (required, len 1..40), `EnvironmentRoleArn` (required, len 20..2048), `EnvironmentRolePermissionMode` (FULL|SCOPED), `SourceConfig`, `GradualRolloutConfig`, `Web`, `NetworkConfig`, `Backend`, `Tags`. Output: `EnvironmentArn` (required). Must attach the environment to the EXISTING app (404 `ResourceNotFoundException` when the app is unknown, 409 `ConflictException` when the environment name already exists on that app), default `Type` to `CUSTOM`, and mint `EnvironmentArn` under the app's ARN.

5. **GetEnvironment** — `GET /apps/{AppName}/environments/{EnvironmentName}`. Output: `AppName`, `EnvironmentName`, `EnvironmentArn`, `Type` (CUSTOM|PREVIEW|PRODUCTION required), `EnvironmentRoleArn` (required), `EnvironmentRolePermissionMode`, `SourceConfig`, `GradualRolloutConfig`, `Web`, `Backend`, `NetworkConfig`, `CreatedAt` (required), `UpdatedAt`. Must return the stored environment, including the `EnvironmentRoleArn` and `SourceConfig` passed to CreateEnvironment, and must also serve the two PRODUCTION/PREVIEW environments CreateApp created.

6. **DeleteApp** — `DELETE /apps/{AppName}`, `@idempotent`. No output members. Must REMOVE the app and its environments from the store, so a following GetApp and GetEnvironment both answer 404 and ListApps no longer lists it. Unknown app -> `ResourceNotFoundException` (404).

Every one of these six must compute its response from persisted state held in the shared engine reached via `crate::state::service_state(&*self.engine)` (README.md:90-95). No canned responses, no echoed inputs, no minted-ARN-without-storage: a `CreateApp` followed by `GetApp` must return what was created, and `DeleteApp` must be observable by the next caller. Delete the `//! SCAFFOLDED, NOT IMPLEMENTED:` marker line from each of the six handler files as it is implemented.

## State Model

In `src/state.rs`, on `ComAmazonawsAmplifygen3OmegaState`:

- `apps: BTreeMap<String /*AppName*/, App>` — BTreeMap so ListApps has a stable, resumable order.
- `App { app_name: String, app_arn: String, source_config: Option<AppSourceConfig>, web: Option<AppWebConfig>, backend: Option<AppBackend>, waf_configs: Vec<WafConfig>, tags: BTreeMap<String,String>, created_at: SystemTime, updated_at: Option<SystemTime>, environments: BTreeMap<String /*EnvironmentName*/, Environment> }`
- `Environment { app_name: String, environment_name: String, environment_arn: String, env_type: EnvironmentType /* CUSTOM|PREVIEW|PRODUCTION */, environment_role_arn: String, environment_role_permission_mode: Option<EnvironmentRolePermissionMode>, source_config: Option<EnvironmentSourceConfig>, gradual_rollout_config: Option<GradualRolloutConfig>, web: Option<EnvironmentWebConfig>, backend: Option<EnvironmentBackend>, network_config: Option<EnvironmentNetworkConfig>, tags: BTreeMap<String,String>, created_at: SystemTime, updated_at: Option<SystemTime> }`

Shared helpers to write once and reuse: `app_arn(account, region, app_name)` and `environment_arn(app_arn, env_name)` (the ARN forms the model's `^arn:(aws|aws-cn|aws-us-gov):amplifygen3:...:app/.../environment/...` pattern describes), `lookup_app(&state, app_name) -> Result<&App, ResourceNotFoundException>`, `lookup_environment(..)`, and one opaque-NextToken encode/decode pair so later paginated operations (ListEnvironments, ListDeploymentsForApp, ...) reuse it rather than re-rolling it.

Everything else — deployments, domain associations, branches/aliases, API keys, integrations, network connectors, environment variables, access control, git connections, tagging — stays scaffolded at 501 and will be filed as individual gap issues later. Keep this first slice small.

## Evidence

All-stubs confirmed: `services/service-com-amazonaws-amplifygen3-omega/src/ops/create_app.rs:4` — "//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and" — and `create_app.rs:173` — `Err(crate::scaffolded::Scaffolded::not_implemented("CreateApp"))`.

Happy path derived from OPERATIONS.md:
- OPERATIONS.md:3 — "83 operations from `smithy-model/com-amazonaws-amplifygen3-omega.json`."
- OPERATIONS.md:10-13 — "**Protocol:** `restJson1`", "**sigv4 signing name:** `amplifygen3`".
- OPERATIONS.md:294-299 CreateApp — "**Route:** `POST /apps`"; "**Input:** `AppName` (string, len 1..40, required), `SourceConfig` (AppSourceConfigRequest), `Web` (AppWebConfigRequest), `Backend` (AppBackendRequest), `DefaultEnvironmentsConfiguration` (list<DefaultEnvironmentConfiguration>, len 2..2, required), `Tags` (map<string,string>)"; "**Output:** `AppArn` (string, len 1..512, required)"; errors include "`ConflictException (HTTP 409)`".
- smithy_query shape CreateApp doc (create_app.rs:52): "Creates a new Amplify Gen 3 app." and create_app.rs:59-61 for `DefaultEnvironmentsConfiguration`: "**required** — The settings for the Production and Preview environments that Amplify creates for the app. Specify one entry for each environment." — this is why CreateApp must materialise two environments. `AppEnvironmentType` enum values: `["PRODUCTION", "PREVIEW"]`.
- OPERATIONS.md:255-261 GetApp — "**Route:** `GET /apps/{AppName}`", "**Output:** `AppName` ..., `AppArn` ..., `SourceConfig` (AppSourceConfig), `Web` (AppWebConfig), `Backend` (AppBackend), `WafConfigs` ..., `CreatedAt` (timestamp, required), `UpdatedAt` (timestamp)", errors include "`ResourceNotFoundException (HTTP 404)`".
- OPERATIONS.md:278-284 ListApps — "**Traits:** @paginated(inputToken=NextToken, outputToken=NextToken, items=Apps), @readonly", "**Input:** `MaxResults` (integer, range 1..50, @httpQuery(maxResults)), `NextToken` (string, len 1..2000, @httpQuery(nextToken))", "**Output:** `Apps` (list<AppSummary>, required), `NextToken` (string, len 1..2000)".
- OPERATIONS.md:402-407 CreateEnvironment — "**Route:** `POST /apps/{AppName}/environments`", "**Input:** `AppName` (..., @httpLabel, required), `EnvironmentName` (string, len 1..40, required), `EnvironmentRoleArn` (string, len 20..2048, required), ...", "**Output:** `EnvironmentArn` (string, len 1..512, required)".
- OPERATIONS.md:371-377 GetEnvironment — "**Output:** `AppName` ..., `EnvironmentName` ..., `EnvironmentArn` ..., `Type` (EnvironmentType, one of: CUSTOM | PREVIEW | PRODUCTION, required), `EnvironmentRoleArn` (string, len 20..2048, required), ... `CreatedAt` (timestamp, required), `UpdatedAt` (timestamp)".
- OPERATIONS.md:270-276 DeleteApp — "**Route:** `DELETE /apps/{AppName}`", "**Traits:** @idempotent", "**Output:** (no members)".

State wiring the crate already documents: `services/service-com-amazonaws-amplifygen3-omega/README.md:90-95` — "let Some(state) = crate::state::service_state(&*self.engine) else { ... }; // A LOCKABLE handle, not the value — read and mutate through the guard"; README.md:98-102 — "**Never write `engine::InMemoryEngine::new()` inside a handler.** ... silently gives the request a private, empty store that is dropped when it returns." Existing test scaffold: `tests/all/state_roundtrip.rs` (README.md:21-22, "compiled example of the state API") is where the integration test belongs.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. CreateApp: POST /apps with {"AppName":"demo-app","DefaultEnvironmentsConfiguration":[{"EnvironmentType":"PRODUCTION","EnvironmentPermissionsConfig":{...}},{"EnvironmentType":"PREVIEW","EnvironmentPermissionsConfig":{...}}]} -> expect 200 with a non-empty `AppArn`. Today: HTTP 501 NotImplemented.
3. GetApp: GET /apps/demo-app -> expect 200 whose `AppArn` EQUALS the ARN CreateApp returned, with `CreatedAt` set and the `SourceConfig`/`Web` that were supplied.
4. ListApps: GET /apps?maxResults=1 -> expect `Apps` containing exactly one AppSummary for demo-app plus a `NextToken`; follow the token and expect the remaining apps and no repeats.
5. CreateEnvironment: POST /apps/demo-app/environments with {"EnvironmentName":"staging","EnvironmentRoleArn":"arn:aws:iam::123456789012:role/amplify-demo"} -> expect 200 with `EnvironmentArn`.
6. GetEnvironment: GET /apps/demo-app/environments/staging -> expect 200 with `EnvironmentName`="staging", `EnvironmentRoleArn` echoing the stored role, `Type`="CUSTOM", `CreatedAt` set.
7. GetEnvironment on the auto-created defaults: GET /apps/demo-app/environments/<production env name> -> expect 200 with `Type`="PRODUCTION".
8. CreateApp again with AppName=demo-app -> expect 409 ConflictException, not a second app.
9. DeleteApp: DELETE /apps/demo-app -> expect success; then GET /apps/demo-app -> 404 ResourceNotFoundException, GET /apps/demo-app/environments/staging -> 404, and GET /apps no longer lists demo-app.
10. GetApp on a never-created app -> 404 ResourceNotFoundException (not 501, not 200).
