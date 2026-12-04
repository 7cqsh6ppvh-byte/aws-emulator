// SPDX-License-Identifier: CC0-1.0

//! The account gate of the account this emulator serves, end to end over HTTP on a FRESHLY
//! started emulator.
//!
//! THE RULE UNDER TEST: this service refuses, with `UninitializedAccountException` (HTTP 400)
//! and ahead of every per-resource check, every operation acting on an account this
//! service is not initialized in — and the account this emulator SERVES is initialized in it
//! from the moment its store exists, that onboarding being an account-level act already done
//! for the one account this emulator presents credentials for. So the first gated call of a
//! fresh emulator is the operation's OWN answer, whether the request names that account
//! explicitly or names none at all; taking that record back out closes the gate again, and
//! `InitializeService` — which initializes only the account the request was signed for —
//! reopens it, while an account this emulator does not serve stays refused.
//!
//! The rows differ along what the rule generalises over: which operation the gate is read by
//! (a create, a list, an update, a delete, a read, across waves, applications, connectors,
//! replication configuration templates and source servers), whether the request names the
//! served account explicitly, names none at all or names an account this emulator does not
//! serve, and whether the served account's initialization is recorded. The second test
//! walks the whole wave/application control plane a client builds a migration plan with, so
//! what is asserted is that the plan is reachable rather than that one call answered.
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives, and reads the service's state back
//! only through its own operations. The harness (`Mgn`, `error_code`, the account constants)
//! is the one `application_lifecycle.rs` defines; `InitializeService`'s own idempotence is
//! `probe.rs`.

use serde_json::{json, Value};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, OTHER_ACCOUNT};

/// The modelled refusal for an account that has not been initialized, and the status the
/// model states for it (`smithy_query(query="operation",operation="CreateWave")`:
/// `UninitializedAccountException`, `httpError` 400).
const UNINITIALIZED: &str = "UninitializedAccountException";
const UNINITIALIZED_STATUS: u16 = 400;

/// `^wave-[0-9a-zA-Z]{17}$` — the model's `WaveID` pattern (length 22..22).
fn is_wave_id(value: &str) -> bool {
    value.len() == 22
        && value.starts_with("wave-")
        && value[5..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// `^app-[0-9a-zA-Z]{17}$` — the model's `ApplicationID` pattern (length 21..21).
fn is_application_id(value: &str) -> bool {
    value.len() == 21
        && value.starts_with("app-")
        && value[4..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// One account-gated call: the case, the operation, the request, the status an INITIALIZED
/// account must be answered with, and whether the operation's model carries an `accountID`
/// member at all (`smithy_query(query="operation",...)`) — only such an operation can be
/// asked about an account other than the one the emulator serves.
struct GatedCall {
    case: &'static str,
    operation: &'static str,
    body: Value,
    initialized_status: u16,
    addresses_an_account: bool,
}

/// The gated calls this suite spans: one per operation that reads the account gate in a
/// different resource family and a different shape of request, each well formed, so the only
/// thing that can refuse it is the gate.
///
/// `account` names the account the request addresses, for the operations whose model carries
/// an `accountID` member (`smithy_query(query="operation",...)`); a request that names none
/// acts on the account the emulator serves.
fn gated_calls(account: Option<&str>) -> Vec<GatedCall> {
    let scoped = |mut body: Value| -> Value {
        if let Some(account) = account {
            body["accountID"] = json!(account);
        }
        body
    };
    vec![
        GatedCall {
            case: "CreateWave, a fresh name",
            operation: "CreateWave",
            body: scoped(json!({"name": "first-wave"})),
            initialized_status: 201,
            addresses_an_account: true,
        },
        GatedCall {
            case: "CreateApplication, a fresh name",
            operation: "CreateApplication",
            body: scoped(json!({"name": "first-application", "description": "demo"})),
            initialized_status: 201,
            addresses_an_account: true,
        },
        GatedCall {
            case: "ListWaves, no members",
            operation: "ListWaves",
            body: scoped(json!({})),
            initialized_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            case: "ListApplications, a page size",
            operation: "ListApplications",
            body: scoped(json!({"maxResults": 10})),
            initialized_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            case: "DescribeSourceServers, no filters",
            operation: "DescribeSourceServers",
            body: scoped(json!({})),
            initialized_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            // `ListConnectors` models no `accountID`, so it always acts on the account the
            // emulator serves.
            case: "ListConnectors, no filters",
            operation: "ListConnectors",
            body: json!({}),
            initialized_status: 200,
            addresses_an_account: false,
        },
        GatedCall {
            case: "ListRemoteSourceActions, no filters",
            operation: "ListRemoteSourceActions",
            body: scoped(json!({})),
            initialized_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            // `CreateConnector` models no `accountID` either. The `ssmInstanceID` is
            // well formed (the model's pattern `(^i-[0-9a-zA-Z]{17}$)|(^mi-...$)`) but
            // names no instance: the modelled field constraints are refused at the
            // boundary, so such a request clears validation and meets the gate.
            case: "CreateConnector, a well-formed ssmInstanceID",
            operation: "CreateConnector",
            body: json!({
                "name": "migration-connector",
                "ssmInstanceID": "i-0123456789abcdefg",
            }),
            initialized_status: 201,
            addresses_an_account: false,
        },
        GatedCall {
            // The replication configuration template operations model no `accountID`, so
            // this row always acts on the account the emulator serves.
            case: "CreateReplicationConfigurationTemplate, every required member",
            operation: "CreateReplicationConfigurationTemplate",
            body: json!({
                "stagingAreaSubnetId": "subnet-0123456789abcdef",
                "associateDefaultSecurityGroup": true,
                "replicationServersSecurityGroupsIDs": [],
                "replicationServerInstanceType": "t3.small",
                "useDedicatedReplicationServer": false,
                "defaultLargeStagingDiskType": "GP3",
                "ebsEncryption": "DEFAULT",
                "bandwidthThrottling": 0,
                "dataPlaneRouting": "PRIVATE_IP",
                "createPublicIP": false,
                "stagingAreaTags": {},
            }),
            initialized_status: 201,
            addresses_an_account: false,
        },
        GatedCall {
            // A well-formed id of a resource nothing holds: the gate is read ahead of the
            // per-resource lookup, so an initialized account gets the per-resource answer
            // and an uninitialized one is told about the account instead.
            case: "UpdateApplication, an id nothing holds",
            operation: "UpdateApplication",
            body: scoped(json!({"applicationID": "app-00000000000000000", "name": "renamed"})),
            initialized_status: 404,
            addresses_an_account: true,
        },
        GatedCall {
            case: "DeleteApplication, an id nothing holds",
            operation: "DeleteApplication",
            body: scoped(json!({"applicationID": "app-00000000000000000"})),
            initialized_status: 404,
            addresses_an_account: true,
        },
    ]
}

/// A freshly started emulator SERVES every gated operation of the account it serves — that
/// account's initialization is recorded from the moment the store exists — whether the
/// request names that account explicitly or names none at all; withdrawing that record is
/// what closes the gate, and `InitializeService` reopens it.
#[tokio::test]
async fn a_fresh_emulator_serves_its_own_account_and_the_record_is_what_decides() {
    // The account the request names explicitly, and the account it leaves to the signature:
    // both are the account this emulator serves, so both are gated on the same record.
    for account in [None, Some(EMULATOR_ACCOUNT)] {
        for call in gated_calls(account) {
            // A fresh emulator per row: the rule is about the FIRST gated call of a store
            // nothing has called, which only an untouched store can be asked.
            let mgn = Mgn::new();
            let (status, answer) = mgn.call(call.operation, &call.body).await;
            assert_eq!(
                status,
                call.initialized_status,
                "case {:?} (accountID {account:?}): the first gated call of a fresh emulator \
                 must be answered {}, got {status} with {answer:?}",
                call.case,
                call.initialized_status
            );
            assert_ne!(
                error_code(&answer),
                UNINITIALIZED,
                "case {:?} (accountID {account:?}): the served account must never be told it \
                 is uninitialized, got {answer:?}",
                call.case
            );

            // Withdrawing that record closes the gate, which is what shows the answer above
            // is the record's doing and nothing else's.
            let withdrawn = Mgn::new();
            withdrawn.withdraw_initialization();
            let (status, answer) = withdrawn.call(call.operation, &call.body).await;
            assert_eq!(
                (status, error_code(&answer)),
                (UNINITIALIZED_STATUS, UNINITIALIZED),
                "case {:?} (accountID {account:?}): a gated call on an account nothing has \
                 initialized must be refused, got {status} with {answer:?}",
                call.case
            );

            // And `InitializeService` records it again, so the answer is the operation's own
            // once more — including the per-resource answer for a row whose id names nothing,
            // the gate being read ahead of that lookup, so the two cannot be confused.
            withdrawn.initialize().await;
            let (status, answer) = withdrawn.call(call.operation, &call.body).await;
            assert_eq!(
                status,
                call.initialized_status,
                "case {:?} (accountID {account:?}): an initialized account must be answered {}, \
                 got {status} with {answer:?}",
                call.case,
                call.initialized_status
            );
            assert_ne!(
                error_code(&answer),
                UNINITIALIZED,
                "case {:?} (accountID {account:?}): an initialized account must never be told it \
                 is uninitialized, got {answer:?}",
                call.case
            );
        }
    }

    // An account this emulator does NOT serve — the linked-account path an `accountID` member
    // addresses — is in no such position: nothing has initialized it and `InitializeService`
    // initializes only the account the request was signed for, so it stays refused.
    let mgn = Mgn::new();
    mgn.initialize().await;
    for call in gated_calls(Some(OTHER_ACCOUNT)) {
        if !call.addresses_an_account {
            continue;
        }
        let (status, answer) = mgn.call(call.operation, &call.body).await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {:?}: an account this emulator does not serve must be refused, got {status} \
             with {answer:?}",
            call.case
        );
    }
}

/// The whole wave/application control plane a client builds a migration plan with runs once
/// the account is initialized: the two creates, their listings, an update and a delete, each
/// read back through this service's own operations.
///
/// The plan's remaining steps (`ArchiveWave`, `UnarchiveWave`, `DeleteWave`) are still
/// scaffold stubs of this crate, each with its own issue, so they are left out rather than
/// asserted about here; its membership steps are `wave_application_membership.rs`.
#[tokio::test]
async fn the_wave_and_application_plan_runs_on_an_initialized_account() {
    let mgn = Mgn::new();
    mgn.initialize().await;

    // (case, the wave's members, the application's members) — the plan is built for rows
    // differing in how much of each record the request supplies.
    let rows: Vec<(&str, Value, Value)> = vec![
        (
            "names only",
            json!({"name": "wave-one"}),
            json!({"name": "app-one"}),
        ),
        (
            "names, descriptions and tags",
            json!({"name": "wave two", "description": "the second wave", "tags": {"env": "dev"}}),
            json!({"name": "app two", "description": "the second app", "tags": {"tier": "web"}}),
        ),
    ];

    for (case, wave_request, application_request) in rows {
        let (status, wave) = mgn.call("CreateWave", &wave_request).await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateWave expected 201, got {status} with {wave:?}"
        );
        let wave_id = wave["waveID"].as_str().unwrap_or_default().to_string();
        assert!(
            is_wave_id(&wave_id),
            "case {case:?}: the minted waveID must be in the modelled shape, got {wave_id:?}"
        );

        // The wave is state, so it is read back through the listing.
        let (status, waves) = mgn
            .call("ListWaves", &json!({"filters": {"waveIDs": [wave_id.clone()]}}))
            .await;
        assert_eq!(
            (status, listed_ids(&waves, "waveID").as_slice()),
            (200, [wave_id.clone()].as_slice()),
            "case {case:?}: the created wave must be the one the listing reports, got {status} \
             with {waves:?}"
        );

        let (status, application) = mgn.call("CreateApplication", &application_request).await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateApplication expected 201, got {status} with {application:?}"
        );
        let application_id = application["applicationID"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            is_application_id(&application_id),
            "case {case:?}: the minted applicationID must be in the modelled shape, got \
             {application_id:?}"
        );

        let (status, renamed) = mgn
            .call(
                "UpdateApplication",
                &json!({"applicationID": application_id, "name": format!("{case} renamed")}),
            )
            .await;
        assert_eq!(
            (status, renamed["name"].as_str()),
            (200, Some(format!("{case} renamed").as_str())),
            "case {case:?}: UpdateApplication must answer the renamed application, got {status} \
             with {renamed:?}"
        );

        let (status, listed) = mgn
            .call(
                "ListApplications",
                &json!({"filters": {"applicationIDs": [application_id.clone()]}}),
            )
            .await;
        assert_eq!(
            (status, listed_ids(&listed, "applicationID").as_slice()),
            (200, [application_id.clone()].as_slice()),
            "case {case:?}: the update must be what the listing reports, got {status} with \
             {listed:?}"
        );

        let (status, deleted) = mgn
            .call(
                "DeleteApplication",
                &json!({"applicationID": application_id}),
            )
            .await;
        assert_eq!(
            status, 204,
            "case {case:?}: DeleteApplication expected 204, got {status} with {deleted:?}"
        );
        let (status, remaining) = mgn.call("ListApplications", &json!({})).await;
        assert!(
            !listed_ids(&remaining, "applicationID").contains(&application_id),
            "case {case:?}: the deleted application must be gone from the listing, got {status} \
             with {remaining:?}"
        );
    }
}

/// The ids a listing reports under `member`, in the order it reported them.
fn listed_ids(listing: &Value, member: &str) -> Vec<String> {
    listing["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item[member].as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}
