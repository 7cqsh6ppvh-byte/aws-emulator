Issue-Severity: CRITICAL
Issue-Gap-Class: missing
Issue-Commit: dd7f46ee04890cca7cab76b9273fea556f7db727

# Bootstrap the AWS Backup External (backup-external) emulator

_Filed: 2026-11-30T04:35:11Z_
_Operation: service-com-amazonaws-backupexternal-backupexternal | Class: missing_

> _Note: this issue was identified against the code base at commit `dd7f46ee04890cca7cab76b9273fea556f7db727`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every operation in this crate is an unmodified scaffold: `src/ops/create_appliance.rs:175` returns `Err(crate::scaffolded::Scaffolded::not_implemented("CreateAppliance"))` and `src/state.rs:8` still carries `// TODO: add service-specific state fields`, so the service holds zero state and answers HTTP 501 for all 31 modeled operations.

Implement a FIRST, SMALL, stateful slice: the lifecycle of the service's primary resource, the **appliance** (restJson1, sigv4 name `backup-external`). Operations in scope, in order:

1. **CreateAppliance** — `POST /appliances/appliance -> 201`. Input: `ApplianceName` (required), `EnvironmentType` (EC2|VMWARE, required), `ApplianceIamRoleArn` (required), `NodeFaultTolerance` (required), `NetworkConfiguration` (ApplianceNetworkConfigurationForCreate, required), optional `ClientToken` (@idempotencyToken), `Tags`. Must MINT and STORE a new appliance: generate `ApplianceArn` matching the modeled pattern `^arn:aws[a-z0-9-]{0,30}:backup-external:[a-z0-9-]{1,30}:[0-9]{12}:appliance:[a-zA-Z0-9-]{36}$` (a UUID as the 36-char id), record `CreatedAt`, mint `ActivationToken` + `ActivationTokenExpiresAt`, and return them. Initial `ApplianceManagementStatus` = `PENDING`, `ApplianceOperationMode` = `PENDING`. Being `@idempotent` with an `@idempotencyToken`, a repeat with the same `ClientToken` must return the SAME stored appliance rather than creating a second one.
2. **GetAppliance** — `GET /appliances/appliance/{ApplianceArn} -> 200`. Must return the stored record: `ApplianceArn`, `ApplianceName`, `EnvironmentType`, `ApplianceIamRoleArn`, `NodeFaultTolerance`, `NetworkConfiguration` (as ApplianceNetworkConfigurationForGetAppliance), `ApplianceManagementStatus`, `ApplianceOperationMode`, `CreatedAt`, `Tags`. For an unknown ARN it must NOT return a hollow 200 — refuse (`Scaffolded::validation(..)`, since the model declares no per-op errors).
3. **ListAppliances** — `GET /appliances/appliance -> 200`, `@paginated(inputToken=NextToken, outputToken=NextToken, items=Appliances)`. Must list every stored appliance as `ApplianceListMember`, honour `MaxResults`/`NextToken` (opaque token matching `^[!-~]+$`), and omit `NextToken` on the last page.
4. **UpdateAppliance** — `PATCH /appliances/appliance/{ApplianceArn} -> 200`. Mutate only the members present: `ApplianceName`, `ApplianceIamRoleArn`, `NodeFaultTolerance`, `NetworkConfiguration`, `ApplianceOperationMode` (PAUSED|RUNNING). Return `ApplianceArn`, `ApplianceName`, `ApplianceOperationMode` read back from the mutated record; a following GetAppliance must observe the change.
5. **DeleteAppliance** — `DELETE /appliances/appliance/{ApplianceArn} -> 200` (+ `Force` via `@httpQuery(force)`). Must mark the stored appliance deleted (set `ApplianceManagementStatus` = `DELETED`, set `DeletedAt`) and return `ApplianceArn` + `ApplianceManagementStatus` from state. After it, ListAppliances must no longer return the appliance as live, and GetAppliance must reflect the deleted status (or refuse) — not a canned success.

No canned, echoed or hardcoded responses: every field above must be computed from the persisted record. In particular a random ARN returned without storing the appliance (so that GetAppliance/ListAppliances cannot see it) is a failure, not an implementation.

## State Model

In `src/state.rs`, replace the TODO with:

```rust
pub struct ComAmazonawsBackupexternalBackupexternalState {
    /// appliance ARN -> appliance record
    pub appliances: BTreeMap<String, Appliance>,
    /// ClientToken -> appliance ARN, for @idempotent CreateAppliance replays
    pub create_tokens: BTreeMap<String, String>,
}

pub struct Appliance {
    pub arn: String,                       // minted, matches the modeled ApplianceArn pattern
    pub name: String,                      // ApplianceName
    pub environment_type: String,          // EC2 | VMWARE
    pub iam_role_arn: String,              // ApplianceIamRoleArn
    pub node_fault_tolerance: i32,
    pub network_configuration: ApplianceNetworkConfig, // subnet/ip/dns members as modeled
    pub management_status: String,          // ApplianceManagementStatus
    pub operation_mode: String,             // ApplianceOperationMode
    pub health_status: Option<String>,       // ApplianceHealthStatus
    pub software_version: Option<String>,
    pub created_at: DateTime,
    pub deleted_at: Option<DateTime>,
    pub activation_token: String,
    pub activation_token_expires_at: DateTime,
    pub image: Option<String>,
    pub tags: BTreeMap<String, String>,     // AwsTagMap
}
```

The store is reached only through `crate::state::service_state(&*self.engine)` and mutated under its guard (never `engine::InMemoryEngine::new()` inside a handler, per README.md:98).

Everything else (resource providers/targets, nodes, disks, tagging, sizing, agent download/upgrade, sync/migration) stays 501 and will be filed as individual gap issues later. Keep this first slice to the five operations above.

Done = an integration test drives Create -> Get -> List -> Update -> Get -> Delete -> List end-to-end against one running emulator process and asserts response BODIES (names, ARNs, statuses, tags), not just 2xx.

## Evidence

Scaffold proof — `services/service-com-amazonaws-backupexternal-backupexternal/src/ops/create_appliance.rs:4`: "//! SCAFFOLDED, NOT IMPLEMENTED: this operation answers HTTP 501 `NotImplemented` and asserts NOTHING about `CreateAppliance`'s real behaviour." and line 175: `Err(crate::scaffolded::Scaffolded::not_implemented("CreateAppliance"))`.

No state — `src/state.rs:7-9`: "pub struct ComAmazonawsBackupexternalBackupexternalState { // TODO: add service-specific state fields }".

Contract (OPERATIONS.md):
- line 35-39 CreateAppliance: "**Route:** `POST /appliances/appliance -> 201`", "**Traits:** @idempotent", input "`ApplianceName` (string, required), `EnvironmentType` (ApplianceEnvironmentType, one of: EC2 | VMWARE, required), `ApplianceIamRoleArn` ... `NodeFaultTolerance` (integer, required), `NetworkConfiguration` (ApplianceNetworkConfigurationForCreate, required), `ClientToken` (string, len 1..64, pattern ^[!-~]+$, @idempotencyToken), `Tags` (map<string,string>, len ..200)", output "`ApplianceArn` ... required), `CreatedAt` (timestamp, required), `Image` (string), `AwsOvaImageRootCertificateDownloadUrl` (string), `ActivationToken` (string, required), `ActivationTokenExpiresAt` (timestamp, required)".
- line 107-110 GetAppliance: "**Route:** `GET /appliances/appliance/{ApplianceArn} -> 200`" with output including "`ApplianceManagementStatus` (ApplianceManagementStatus, one of: AVAILABLE | DELETED | DELETE_FAILED | DELETING | DISCONNECTED | PENDING | SUSPENDED | UPDATING, required), `ApplianceOperationMode` ... `CreatedAt` (timestamp, required), `DeletedAt` (timestamp) ... `Tags` (map<string,string>, len ..200)".
- line 147-150 ListAppliances: "**Traits:** @paginated(inputToken=NextToken, outputToken=NextToken, items=Appliances), @readonly", input "`MaxResults` (integer, @httpQuery(maxResults)), `NextToken` (string, len 1..5000, pattern ^[!-~]+$, @httpQuery(nextToken))".
- line 243-246 UpdateAppliance: "**Route:** `PATCH /appliances/appliance/{ApplianceArn} -> 200`", output "`ApplianceArn` ... `ApplianceName` (string), `ApplianceOperationMode`".
- line 51-54 DeleteAppliance: "**Route:** `DELETE /appliances/appliance/{ApplianceArn} -> 200`", input "`Force` (boolean, @httpQuery(force))", output "`ApplianceArn` ... required), `ApplianceManagementStatus` ... required)".

Model doc for the create op (create_appliance.rs:52-53): "Creates an appliance with the specified network configuration and returns its activation information."

Wire protocol (OPERATIONS.md:10-13): "**Protocol:** `restJson1`", "**sigv4 signing name:** `backup-external`", "**Endpoint prefix:** `backup-external`".

Test coverage today: only `tests/all/state_roundtrip.rs` (a compiled example of the state API, per README.md:21-22) — no operation is exercised.

## Steps to Reproduce

1. Start the emulator and point an SDK/CLI client at it with signing name `backup-external`.
2. CreateAppliance with ApplianceName="demo-appliance", EnvironmentType=EC2, ApplianceIamRoleArn="arn:aws:iam::123456789012:role/BackupExternalRole", NodeFaultTolerance=1, a valid NetworkConfiguration, Tags={env:dev}, ClientToken="tok-1" — expect 201 with an ApplianceArn matching ^arn:aws...:appliance:[a-zA-Z0-9-]{36}$, a CreatedAt, an ActivationToken and ActivationTokenExpiresAt (today: HTTP 501).
3. Repeat the identical CreateAppliance with ClientToken="tok-1" — expect the SAME ApplianceArn back and still exactly one appliance in state.
4. GetAppliance with that ApplianceArn — expect ApplianceName="demo-appliance", EnvironmentType=EC2, NodeFaultTolerance=1, Tags={env:dev}, ApplianceManagementStatus/ApplianceOperationMode from state.
5. ListAppliances with MaxResults=1 — expect the appliance in Appliances; with two appliances created, expect a NextToken and the second page to return the other one and no NextToken.
6. UpdateAppliance with ApplianceName="demo-renamed" and ApplianceOperationMode=PAUSED — expect those values echoed from state, then GetAppliance must report ApplianceName="demo-renamed" and ApplianceOperationMode=PAUSED.
7. DeleteAppliance with Force=true — expect ApplianceArn plus ApplianceManagementStatus reflecting deletion; then ListAppliances must no longer return it as live and GetAppliance must show the deleted status or refuse.
8. GetAppliance on a never-created but pattern-valid ARN — must be refused (400 ValidationException), not a hollow 200.
