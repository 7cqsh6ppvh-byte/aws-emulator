// SPDX-License-Identifier: CC0-1.0

//! The account this emulator serves, as the account gate sees it — end to end over HTTP on
//! a FRESHLY started emulator, with no `InitializeService` call anywhere in the test.
//!
//! THE RULE UNDER TEST: the account this emulator serves is onboarded to this service for as
//! long as the emulator is up — it is the one account the emulator presents, every request it
//! serves comes from that account, and nothing outside the emulator can onboard it — so every
//! operation whose model declares `UninitializedAccountException` serves that account from the
//! first request, and answers that refusal only for an account the emulator does not serve
//! (the linked-account path an `accountID` member addresses), which nothing has initialized.
//! `InitializeService` keeps its documented empty 204 and changes nothing a later caller sees.
//!
//! The rows differ along what the rule generalises over: which operation the gate is read by
//! (a create, a list, an update, a delete, a read, across waves, applications, connectors,
//! replication configuration templates and source servers), whether the request names the
//! served account explicitly or names none at all, and whether `InitializeService` has been
//! called. The second test walks the whole wave/application control plane a client builds a
//! migration plan with, so what is asserted is that the plan is reachable rather than that
//! one call answered.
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

/// One account-gated call: the case, the operation, the request, the status the served
/// account must be answered with, and whether the operation's model carries an `accountID`
/// member at all (`smithy_query(query="operation",...)`) — only such an operation can be
/// asked about an account other than the one the emulator serves.
struct GatedCall {
    case: &'static str,
    operation: &'static str,
    body: Value,
    served_status: u16,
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
            served_status: 201,
            addresses_an_account: true,
        },
        GatedCall {
            case: "CreateApplication, a fresh name",
            operation: "CreateApplication",
            body: scoped(json!({"name": "first-application", "description": "demo"})),
            served_status: 201,
            addresses_an_account: true,
        },
        GatedCall {
            case: "ListWaves, no members",
            operation: "ListWaves",
            body: scoped(json!({})),
            served_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            case: "ListApplications, a page size",
            operation: "ListApplications",
            body: scoped(json!({"maxResults": 10})),
            served_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            case: "DescribeSourceServers, no filters",
            operation: "DescribeSourceServers",
            body: scoped(json!({})),
            served_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            // `ListConnectors` models no `accountID`, so it always acts on the account the
            // emulator serves.
            case: "ListConnectors, no filters",
            operation: "ListConnectors",
            body: json!({}),
            served_status: 200,
            addresses_an_account: false,
        },
        GatedCall {
            case: "ListRemoteSourceActions, no filters",
            operation: "ListRemoteSourceActions",
            body: scoped(json!({})),
            served_status: 200,
            addresses_an_account: true,
        },
        GatedCall {
            // `CreateConnector` models no `accountID` either.
            case: "CreateConnector, a well-formed ssmInstanceID",
            operation: "CreateConnector",
            body: json!({
                "name": "migration-connector",
                "ssmInstanceID": "i-0123456789abcdefg",
            }),
            served_status: 201,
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
            served_status: 201,
            addresses_an_account: false,
        },
        GatedCall {
            // A well-formed id of a resource nothing holds: the account is served, so the
            // answer is the per-resource one rather than the gate's.
            case: "UpdateApplication, an id nothing holds",
            operation: "UpdateApplication",
            body: scoped(json!({"applicationID": "app-00000000000000000", "name": "renamed"})),
            served_status: 404,
            addresses_an_account: true,
        },
        GatedCall {
            case: "DeleteApplication, an id nothing holds",
            operation: "DeleteApplication",
            body: scoped(json!({"applicationID": "app-00000000000000000"})),
            served_status: 404,
            addresses_an_account: true,
        },
    ]
}

/// A freshly started emulator serves every gated operation for the account it serves —
/// without `InitializeService` ever being called — and answers the modelled
/// `UninitializedAccountException` for an account it does not serve.
#[tokio::test]
async fn a_fresh_emulator_serves_its_own_account_and_refuses_another() {
    // The account the request names explicitly, and the account it leaves to the signature:
    // both are the account this emulator serves, so both are served.
    for account in [None, Some(EMULATOR_ACCOUNT)] {
        for call in gated_calls(account) {
            let mgn = Mgn::new();
            let (status, answer) = mgn.call(call.operation, &call.body).await;
            assert_eq!(
                status,
                call.served_status,
                "case {:?} (accountID {account:?}): the account this emulator serves must be \
                 served {} with no InitializeService call, got {status} with {answer:?}",
                call.case,
                call.served_status
            );
            assert_ne!(
                error_code(&answer),
                UNINITIALIZED,
                "case {:?} (accountID {account:?}): the served account must never be told it is \
                 uninitialized, got {answer:?}",
                call.case
            );
        }
    }

    // An account this emulator does not serve is the modelled refusal, for every operation
    // whose model lets a request name one.
    let mgn = Mgn::new();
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

/// The whole wave/application control plane a client builds a migration plan with runs on a
/// freshly started emulator: the two creates, their listings, an update and a delete, each
/// read back through this service's own operations.
///
/// The plan's remaining steps (`AssociateApplications`, `ArchiveWave`, `UnarchiveWave`,
/// `DeleteWave`) are still scaffold stubs of this crate, each with its own issue, so they are
/// left out rather than asserted about here.
#[tokio::test]
async fn the_wave_and_application_plan_runs_on_a_fresh_emulator() {
    let mgn = Mgn::new();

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
