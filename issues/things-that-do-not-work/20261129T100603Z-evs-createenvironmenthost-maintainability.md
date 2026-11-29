Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 58cf08315543d23e87618bc44eae57466e08d147

# The "is this record finished with" rule is single-homed as is_live()/is_finished() and then re-spelled inline eight times in state.rs

_Filed: 2026-11-29T10:06:03Z_
_Operation: CreateEnvironmentHost | Class: maintainability_

> _Note: this issue was identified against the code base at commit `58cf08315543d23e87618bc44eae57466e08d147`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states "which stored records this service is finished with" in two single-homed predicates: `StoredEnvironment::is_live`, documented as "The one predicate behind [`live_environment_in_region`] and its three siblings, so every path that resolves the environment a request ACTS ON resolves exactly the same records", and the `FinishedRecord` trait, whose doc says the rule "lives in one place" and whose impls spell `state == STATE_DELETED` / `state == CONNECTOR_DELETED` / `state == HOST_DELETED` once per record kind.

Eight further sites in the same file compute the identical comparison inline instead of asking those predicates: `name_is_taken`, `vpc_is_in_use`, `host_name_is_taken`, `recompute_environment_checks` and `eip_allocation_holder` re-spell the environment rule; `live_hosts` and `live_connector_of_type` re-spell the host and connector rules; and `finish_dependent_deletions` re-spells the connector one. The copies can drift: moving a record kind's terminal value, or adding a second terminal value (the `EntitlementStatus` enum already has two — `DELETED` and `ENTITLEMENT_REMOVED` — which is exactly why entitlements got the single-homed `tracks_usage` predicate), updates the predicate while leaving these scans behind, so a DELETED environment would keep its name and its VPC reserved, keep counting as a license-key carrier, and keep its hosts' DNS hostnames taken.

Routing the eight sites through `StoredEnvironment::is_live()` / `!record.is_finished()` changes no response and no stored value: each is byte-for-byte the same boolean today.

## Evidence

The two single-homed predicates.

services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/state.rs:1842-1848:
```
    /// The one predicate behind
    /// [`ComAmazonawsEvsAmazonelasticvmwareserviceState::live_environment_in_region`]
    /// and its three siblings, so every path that resolves the environment a request
    /// ACTS ON resolves exactly the same records.
    pub fn is_live(&self) -> bool {
        self.state != STATE_DELETED
    }
```

src/state.rs:2647-2693:
```
/// Everything the retention rule [`MAX_ENVIRONMENTS`] states needs to know about a
/// record, and nothing else — whether the record is finished with, and when it was
/// finished — so that the rule itself lives in one place
/// ([`purge_finished_records`]) however many record kinds are subject to it.
pub trait FinishedRecord {
...
impl FinishedRecord for StoredEnvironment {
    fn is_finished(&self) -> bool {
        self.state == STATE_DELETED
...
impl FinishedRecord for StoredConnector {
    fn is_finished(&self) -> bool {
        self.state == CONNECTOR_DELETED
...
impl FinishedRecord for StoredHost {
    fn is_finished(&self) -> bool {
        self.state == HOST_DELETED
```

The eight inline copies, all in the same file.

src/state.rs:3750-3757 (`host_name_is_taken`, the one `CreateEnvironmentHost` calls at src/ops/create_environment_host.rs:278) re-spells BOTH rules at once:
```
    pub fn host_name_is_taken(&self, host_name: &str) -> bool {
        self.environments.values().any(|environment| {
            environment.state != STATE_DELETED
                && environment
                    .live_hosts()
                    .any(|host| same_dns_name(&host.host_name, host_name))
        })
    }
```
src/state.rs:2121-2125:
```
    pub fn live_hosts(&self) -> impl Iterator<Item = &StoredHost> {
        self.hosts
            .values()
            .filter(|host| host.state != HOST_DELETED)
    }
```
src/state.rs:3678-3684:
```
    pub fn name_is_taken(&self, region: &str, name: &str) -> bool {
        self.environments.values().any(|environment| {
            environment.region == region
                && environment.environment_name.as_deref() == Some(name)
                && environment.state != STATE_DELETED
```
src/state.rs:3692-3697:
```
    pub fn vpc_is_in_use(&self, region: &str, vpc_id: &str) -> bool {
        self.environments.values().any(|environment| {
            environment.region == region
                && environment.vpc_id == vpc_id
                && environment.state != STATE_DELETED
```
src/state.rs:3444-3446:
```
            if environment.state == STATE_DELETED {
                continue;
            }
```
src/state.rs:3716-3718:
```
            .filter(|environment| {
                environment.state != STATE_DELETED && environment.state != STATE_DELETING
            })
```
src/state.rs:3964-3966:
```
    environment.connectors.values().find(|connector| {
        connector.connector_type == connector_type && connector.state != CONNECTOR_DELETED
    })
```
src/state.rs:1973-1976:
```
        for connector in self.connectors.values_mut() {
            if connector.state == CONNECTOR_DELETED {
                continue;
            }
```

That the crate treats this exact duplication as a defect is already on record: the FIXED issue 20261029T162730Z-evs-createenvironmentconnector-maintainability.md — "The 'a DELETED environment is gone for addressing purposes' rule is written out inline in thirteen handlers, while the crate single-homes the same rule" — removed the handler-side copies and left these state.rs copies.

Tests that cover the behaviour these eight sites decide, and that must stay unchanged: tests/all/deleted_environment_lists.rs, tests/all/environment_deletion_cascade.rs, tests/all/environment_addressing_rule.rs, tests/all/host_deletion.rs, tests/all/host_name_case.rs, tests/all/vcf_hostname_uniqueness.rs, tests/all/connector_deletion.rs, tests/all/eip_association_existence.rs, tests/all/environment_health_checks.rs, tests/all/finished_record_retention.rs.

## Steps to Reproduce

1. Open services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/state.rs and read `StoredEnvironment::is_live` (:1846) and the three `FinishedRecord` impls (:2665-2693) — the rule is stated once per record kind.
2. Grep the same file for the same comparison spelled inline: `rg -n 'state (!=|==) (STATE_DELETED|CONNECTOR_DELETED|HOST_DELETED)' src/state.rs` returns the eight further sites listed above (:1974, :2124, :3444, :3682, :3696, :3717, :3752, :3965).
3. Confirm the copies are the same boolean: each is `is_live()` / `!is_finished()` for its record kind, so replacing them changes no response.
4. Confirm the drift hazard: change `FinishedRecord for StoredHost::is_finished` to also treat a second terminal `HostState` as finished and `live_hosts` (:2124) keeps the old answer, so a host the retention rule considers gone still occupies its environment's DNS hostname and management address.
