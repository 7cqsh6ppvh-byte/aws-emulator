// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for `StartVirtualMachinesMetadataSync`.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the
//! `MultiServiceRouter`, reusing the harness of `gateway_lifecycle`, so what is asserted
//! is the wire behaviour and the only way a later request can see what an earlier one
//! wrote is the shared store.
//!
//! The rules under test:
//!
//! 1. A metadata sync has ONE precondition, the property mappings of the hypervisor the
//!    ARN resolves to: a record whose mappings are configured is synced whatever they say,
//!    and every `HypervisorArn` this store holds no mappings under — a record that never
//!    had them, one whose mappings were cleared, and an ARN naming no record at all — is
//!    refused with the modelled `AccessDeniedException` (`ErrorCode`
//!    `MappingsNotConfigured`, at the recorded `MAPPINGS_NOT_CONFIGURED_STATUS`), the
//!    answer that reveals nothing about whether the resource exists. That refusal is the
//!    RECORDED behaviour of this operation, pinned by the unit
//!    `backup-gateway.start-metadata-sync-state-transition`
//!    (`issues/things-that-now-work/20261023T110543Z-backup-gateway-startvirtualmachinesmetadatasync-stub.md`,
//!    whose check asserts that answer for a nonexistent `HypervisorArn`), and not a rule
//!    this emulator chose.
//! 2. Starting a metadata sync PERSISTS it on the hypervisor the ARN resolves to, and the
//!    `SyncMetadataStatus` a later read reports is a function of that record and the
//!    clock — `CREATED`, then `RUNNING`, then `SUCCEEDED` dated at the instant it fell
//!    due — so no call has to poll for the transition and no read moves it.
//!
//! The tables below span those classes: hypervisors differing in the mappings they carry
//! (none, several, an empty list, mappings since cleared) and in the role those mappings
//! name, ARNs differing in resource type, partition, id and length (including each
//! published bound of `ServerArn`), and every point of the sync's span.
//!
//! Where a case needs the clock to have moved on, the stored instant the sync started at
//! is moved BACK instead of sleeping ([`rewind_sync`]): nothing but the clock carries a
//! sync along, so a sync that started earlier and one observed later are the same
//! observation. One case waits for real ([`a_real_wait_alone_carries_the_sync_to_succeeded`])
//! to prove that no further call is what moves it.
//!
//! `PutHypervisorPropertyMappings` is the operation that SETS mappings; the cases here
//! seed them straight into the `property_mappings` field it writes, so a sync is asserted
//! against a known store whatever that handler does. The workflow a client walks with wire
//! calls only — import, create and associate a gateway, put the mappings, start the sync —
//! is covered end-to-end by the sibling `metadata_sync_over_the_wire` suite, and the
//! sibling `metadata_sync_requires_property_mappings` suite pins the precondition itself
//! over the wire.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_backupgateway_backuponpremises_v20210101 as backup_gateway;

use backup_gateway::state::{
    service_state, StoredPropertyMappings, VmwareToAwsTagMapping, HYPERVISOR_NOT_FOUND,
    MAPPINGS_NOT_CONFIGURED, MAPPINGS_NOT_CONFIGURED_MESSAGE, MAPPINGS_NOT_CONFIGURED_STATUS,
    METADATA_SYNC_CREATED_MESSAGE, METADATA_SYNC_RUNNING_AFTER, METADATA_SYNC_RUNNING_MESSAGE,
    METADATA_SYNC_SUCCEEDED_MESSAGE, METADATA_SYNC_SUCCEEDS_AFTER, SYNC_METADATA_CREATED,
    SYNC_METADATA_RUNNING, SYNC_METADATA_SUCCEEDED,
};

use crate::gateway_lifecycle::{build_engine, build_router, call, create, epoch_secs, Reply, REGION};
// One refusal of a sync is read one way across this crate's suites, the ARN deciding which
// condition it states.
use crate::metadata_sync_requires_property_mappings::sync_refusal;

/// A hypervisor ARN in `partition` naming `id`, so the rows span every partition the
/// modelled `ServerArn` pattern accepts (`aws`, `aws-cn`, `aws-us-gov`).
fn hypervisor_arn_in(partition: &str, id: &str) -> String {
    format!(
        "arn:{partition}:backup-gateway:{REGION}:{}:hypervisor/{id}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// A `ServerArn`-shaped ARN of exactly `len` characters, for the published length bounds
/// of the modelled shape: `@length(min: 50, max: 500)`
/// (`smithy_query(query="shape",shape="ServerArn")`).
fn arn_of_length(len: usize) -> String {
    let prefix = format!(
        "arn:aws:backup-gateway:{REGION}:{}:h/",
        engine::EMULATOR_ACCOUNT_ID
    );
    assert!(
        len > prefix.len(),
        "a {len}-character ARN cannot hold the {}-character prefix",
        prefix.len()
    );
    format!("{prefix}{}", "x".repeat(len - prefix.len()))
}

/// One modelled `VmwareToAwsTagMapping`
/// (`smithy_query(query="shape",shape="VmwareToAwsTagMapping")`: every member required).
fn mapping(category: &str, tag_name: &str, key: &str, value: &str) -> VmwareToAwsTagMapping {
    VmwareToAwsTagMapping {
        vmware_category: category.to_string(),
        vmware_tag_name: tag_name.to_string(),
        aws_tag_key: key.to_string(),
        aws_tag_value: value.to_string(),
    }
}

/// Import a hypervisor over the wire and hand back the ARN the import minted.
async fn import(router: &MultiServiceRouter, name: &str, host: &str) -> String {
    let reply = call(
        router,
        "ImportHypervisorConfiguration",
        &json!({ "Name": name, "Host": host }),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "ImportHypervisorConfiguration must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    reply
        .str_at("/HypervisorArn")
        .unwrap_or_else(|| panic!("no HypervisorArn in {:?}", reply.body))
        .to_string()
}

async fn start_sync(router: &MultiServiceRouter, arn: &str) -> Reply {
    call(
        router,
        "StartVirtualMachinesMetadataSync",
        &json!({ "HypervisorArn": arn }),
    )
    .await
}

async fn get_hypervisor(router: &MultiServiceRouter, arn: &str) -> Reply {
    call(router, "GetHypervisor", &json!({ "HypervisorArn": arn })).await
}

/// Set `mappings` on the stored hypervisor — the one field
/// `PutHypervisorPropertyMappings` will write (see the module docs).
fn set_mappings(
    engine: &Arc<engine::InMemoryEngine>,
    arn: &str,
    mappings: Option<StoredPropertyMappings>,
) {
    let state = service_state(&**engine).expect("the in-memory engine must expose this state");
    state
        .lock()
        .hypervisor_mut(arn)
        .unwrap_or_else(|| panic!("no hypervisor stored under {arn}"))
        .property_mappings = mappings;
}

/// The instant the sync in flight on `arn` started at, as the store holds it.
fn sync_started(engine: &Arc<engine::InMemoryEngine>, arn: &str) -> Option<SystemTime> {
    let state = service_state(&**engine).expect("the in-memory engine must expose this state");
    let store = state.lock();
    store
        .hypervisor(arn)
        .unwrap_or_else(|| panic!("no hypervisor stored under {arn}"))
        .metadata_sync_started
}

/// Move the stored instant the sync on `arn` started at BACK by `by`, so a read observes
/// the point of the sync's span that lies `by` after it started.
///
/// The sync's progress is derived from that one instant and the clock, so this is the
/// same observation as waiting `by` — and it is what lets the table below span the whole
/// span without spending it.
fn rewind_sync(engine: &Arc<engine::InMemoryEngine>, arn: &str, by: Duration) {
    let state = service_state(&**engine).expect("the in-memory engine must expose this state");
    let mut store = state.lock();
    let record = store
        .hypervisor_mut(arn)
        .unwrap_or_else(|| panic!("no hypervisor stored under {arn}"));
    let started = record
        .metadata_sync_started
        .unwrap_or_else(|| panic!("no sync in flight on {arn}"));
    record.metadata_sync_started = Some(started - by);
}

/// The `LastSuccessfulMetadataSyncTime` a reply reports, in epoch seconds.
fn reported_success_time(reply: &Reply) -> Option<f64> {
    reply
        .body
        .pointer("/Hypervisor/LastSuccessfulMetadataSyncTime")
        .and_then(Value::as_f64)
}

/// A started sync is persisted on the hypervisor the ARN resolves to, and the status a
/// read reports walks the sync's span on the clock alone: `CREATED`, `RUNNING`, then
/// `SUCCEEDED` dated at the instant it fell due.
///
/// The rows differ in the mappings the sync runs under — their count, the partition and
/// shape of the IAM role, an empty mapping list — none of which the sync's progress keys
/// on.
#[tokio::test]
async fn a_started_sync_is_persisted_and_the_clock_carries_it_to_succeeded() {
    let engine = build_engine();
    let router = build_router(&engine);

    // (case, Host, IamRoleArn, the mappings set for it)
    let rows: Vec<(&str, &str, String, Vec<VmwareToAwsTagMapping>)> = vec![
        (
            "one mapping, a plain role",
            "198.51.100.10",
            format!(
                "arn:aws:iam::{}:role/backup-gateway-sync",
                engine::EMULATOR_ACCOUNT_ID
            ),
            vec![mapping("department", "finance", "Department", "Finance")],
        ),
        (
            "three mappings and a service-role path",
            "hypervisor.example.com",
            format!(
                "arn:aws:iam::{}:role/service-role/backup-gateway",
                engine::EMULATOR_ACCOUNT_ID
            ),
            vec![
                mapping("department", "finance", "Department", "Finance"),
                mapping("department", "legal", "Department", "Legal"),
                mapping("tier", "gold", "Tier", "Gold"),
            ],
        ),
        (
            "an empty mapping list, set in the aws-cn partition",
            "203.0.113.7",
            format!(
                "arn:aws-cn:iam::{}:role/cn-sync",
                engine::EMULATOR_ACCOUNT_ID
            ),
            vec![],
        ),
        (
            "the shortest role the modelled IamRoleArn allows",
            "198.51.100.11",
            // `IamRoleArn` is `@length(min: 20, max: 2048)` with pattern
            // `^arn:(aws|aws-cn|aws-us-gov):iam::([0-9]+):role/(\S+)$`.
            "arn:aws:iam::1:role/r".to_string(),
            vec![mapping("c", "t", "k", "")],
        ),
    ];

    for (index, (case, host, iam_role_arn, mappings)) in rows.iter().enumerate() {
        let arn = import(&router, &format!("hv-{index}"), host).await;
        set_mappings(
            &engine,
            &arn,
            Some(StoredPropertyMappings {
                iam_role_arn: iam_role_arn.clone(),
                vmware_to_aws_tag_mappings: mappings.clone(),
            }),
        );

        // Nothing is in flight before the start call, so the record reports no sync at
        // all: the members below are what this operation wrote.
        let before = get_hypervisor(&router, &arn).await;
        assert_eq!(
            (
                before.status,
                before.str_at("/Hypervisor/LatestMetadataSyncStatus"),
                reported_success_time(&before)
            ),
            (200, None, None),
            "case {case:?}: a hypervisor no sync was started on must report none, got {} {:?}",
            before.status,
            before.body
        );

        let reply = start_sync(&router, &arn).await;
        assert_eq!(
            (reply.status, reply.str_at("/HypervisorArn")),
            (200, Some(arn.as_str())),
            "case {case:?}: the start must answer 200 with the record's own ARN, got {} {:?}",
            reply.status,
            reply.body
        );
        assert!(
            sync_started(&engine, &arn).is_some(),
            "case {case:?}: the start must persist the instant the sync was requested"
        );

        // Straight after the start call the sync exists and has not begun.
        let created = get_hypervisor(&router, &arn).await;
        assert_eq!(
            (
                created.status,
                created.str_at("/Hypervisor/LatestMetadataSyncStatus"),
                created.str_at("/Hypervisor/LatestMetadataSyncStatusMessage"),
                reported_success_time(&created)
            ),
            (
                200,
                Some(SYNC_METADATA_CREATED),
                Some(METADATA_SYNC_CREATED_MESSAGE),
                None
            ),
            "case {case:?}: a sync just requested must read back as CREATED with no \
             successful sync yet, got {} {:?}",
            created.status,
            created.body
        );

        // ... at the instant it begins, it is RUNNING, and still nothing has succeeded.
        rewind_sync(&engine, &arn, METADATA_SYNC_RUNNING_AFTER);
        let running = get_hypervisor(&router, &arn).await;
        assert_eq!(
            (
                running.status,
                running.str_at("/Hypervisor/LatestMetadataSyncStatus"),
                running.str_at("/Hypervisor/LatestMetadataSyncStatusMessage"),
                reported_success_time(&running)
            ),
            (
                200,
                Some(SYNC_METADATA_RUNNING),
                Some(METADATA_SYNC_RUNNING_MESSAGE),
                None
            ),
            "case {case:?}: a sync past its start must read back as RUNNING, got {} {:?}",
            running.status,
            running.body
        );

        // ... and once it falls due it has SUCCEEDED, dated at that instant.
        rewind_sync(
            &engine,
            &arn,
            METADATA_SYNC_SUCCEEDS_AFTER - METADATA_SYNC_RUNNING_AFTER,
        );
        let succeeded = get_hypervisor(&router, &arn).await;
        let expected_success = epoch_secs(
            sync_started(&engine, &arn).expect("the sync must still be on the record")
                + METADATA_SYNC_SUCCEEDS_AFTER,
        );
        assert_eq!(
            (
                succeeded.status,
                succeeded.str_at("/Hypervisor/LatestMetadataSyncStatus"),
                succeeded.str_at("/Hypervisor/LatestMetadataSyncStatusMessage"),
            ),
            (
                200,
                Some(SYNC_METADATA_SUCCEEDED),
                Some(METADATA_SYNC_SUCCEEDED_MESSAGE),
            ),
            "case {case:?}: a sync past its due instant must read back as SUCCEEDED, got {} {:?}",
            succeeded.status,
            succeeded.body
        );
        let reported = reported_success_time(&succeeded);
        assert!(
            reported.is_some_and(|secs| (secs - expected_success).abs() < 0.002),
            "case {case:?}: the successful sync must be dated at the instant it fell due \
             ({expected_success}), got {reported:?}"
        );
    }
}

/// Waiting for real, with no further call, is what carries the sync along: the status a
/// read reports changes on the clock alone.
#[tokio::test]
async fn a_real_wait_alone_carries_the_sync_to_succeeded() {
    let engine = build_engine();
    let router = build_router(&engine);

    let arn = import(&router, "hv-waited", "198.51.100.20").await;
    set_mappings(
        &engine,
        &arn,
        Some(StoredPropertyMappings {
            iam_role_arn: format!("arn:aws:iam::{}:role/waited", engine::EMULATOR_ACCOUNT_ID),
            vmware_to_aws_tag_mappings: vec![mapping("tier", "gold", "Tier", "Gold")],
        }),
    );

    let reply = start_sync(&router, &arn).await;
    assert_eq!(
        reply.status, 200,
        "the start must answer 200, got {} {:?}",
        reply.status, reply.body
    );
    let immediately = get_hypervisor(&router, &arn).await;
    assert_eq!(
        immediately.str_at("/Hypervisor/LatestMetadataSyncStatus"),
        Some(SYNC_METADATA_CREATED),
        "a caller reading straight after the start must still see the sync it requested, \
         got {:?}",
        immediately.body
    );

    // Blocking `std::thread::sleep` rather than `tokio::time::sleep`: this workspace pins
    // tokio with the `macros`/`rt` features only, so there is no `tokio::time` to await.
    std::thread::sleep(METADATA_SYNC_SUCCEEDS_AFTER + Duration::from_millis(100));

    let later = get_hypervisor(&router, &arn).await;
    assert_eq!(
        later.str_at("/Hypervisor/LatestMetadataSyncStatus"),
        Some(SYNC_METADATA_SUCCEEDED),
        "waiting alone must carry the sync to SUCCEEDED, got {:?}",
        later.body
    );
    assert!(
        reported_success_time(&later).is_some(),
        "a succeeded sync must report the time it succeeded at, got {:?}",
        later.body
    );
}

/// A sync is refused with the modelled `AccessDeniedException` — `ErrorCode`
/// `MappingsNotConfigured` at [`MAPPINGS_NOT_CONFIGURED_STATUS`] — for an ARN this store
/// holds no property mappings under: a never-imported hypervisor ARN in any partition,
/// each published bound of `ServerArn`, and an ARN that really names another resource of
/// this service. Nothing is written for any of them.
#[tokio::test]
async fn a_sync_is_refused_for_every_arn_no_hypervisor_is_stored_under() {
    let engine = build_engine();
    let router = build_router(&engine);

    // A gateway that really exists, so its refusal is about the hypervisor the sync
    // resolves and not about an empty store.
    let live_gateway = create(&router, "gw-live").await;

    let rows: Vec<(&str, String)> = vec![
        (
            "a hypervisor ARN that was never imported",
            hypervisor_arn_in("aws", "hv-ffffffffffffff01"),
        ),
        (
            "a never-imported ARN in the aws-cn partition",
            hypervisor_arn_in("aws-cn", "hv-ffffffffffffff02"),
        ),
        (
            "a never-imported ARN in the aws-us-gov partition",
            hypervisor_arn_in("aws-us-gov", "hv-ffffffffffffff03"),
        ),
        (
            "a gateway ARN that really names a gateway",
            live_gateway.clone(),
        ),
        (
            "the 50-character minimum of the modelled ServerArn",
            arn_of_length(50),
        ),
        (
            "the 500-character maximum of the modelled ServerArn",
            arn_of_length(500),
        ),
    ];

    for (case, arn) in &rows {
        let reply = start_sync(&router, arn).await;
        assert_eq!(
            (
                reply.status,
                reply.code.as_deref(),
                reply.str_at("/ErrorCode"),
                reply.str_at("/Message")
            ),
            sync_refusal(arn),
            "case {case:?}: a sync for an ARN no hypervisor is stored under must be \
             refused as the condition that ARN states, got {} {:?}",
            reply.status,
            reply.body
        );
    }

    // The refusals wrote nothing: no sync materialised an inventory anywhere.
    let listed = call(&router, "ListVirtualMachines", &json!({})).await;
    let machines = listed
        .body
        .get("VirtualMachines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        listed.status == 200 && machines.is_empty(),
        "a refused sync must materialise no inventory, got {} {:?}",
        listed.status,
        listed.body
    );
}

/// The hypervisor's property mappings are the sync's precondition, and the only one: a
/// record whose mappings are configured is synced whatever they say — several of them or an
/// empty list — and each such sync is persisted and carried along by the clock, where a
/// record carrying no mappings at all (never set, or set and then cleared) and an ARN this
/// store holds no record under take the one refusal instead.
#[tokio::test]
async fn a_configured_hypervisor_syncs_and_an_unconfigured_one_is_refused() {
    let engine = build_engine();
    let router = build_router(&engine);

    let bare = import(&router, "hv-bare", "198.51.100.40").await;
    let mapped = import(&router, "hv-mapped", "198.51.100.41").await;
    set_mappings(
        &engine,
        &mapped,
        Some(StoredPropertyMappings {
            iam_role_arn: format!("arn:aws:iam::{}:role/mapped", engine::EMULATOR_ACCOUNT_ID),
            vmware_to_aws_tag_mappings: vec![
                mapping("department", "finance", "Department", "Finance"),
                mapping("tier", "gold", "Tier", "Gold"),
            ],
        }),
    );
    let empty_mappings = import(&router, "hv-empty-mappings", "198.51.100.42").await;
    set_mappings(
        &engine,
        &empty_mappings,
        Some(StoredPropertyMappings {
            iam_role_arn: format!("arn:aws-cn:iam::{}:role/empty", engine::EMULATOR_ACCOUNT_ID),
            vmware_to_aws_tag_mappings: vec![],
        }),
    );
    let cleared = import(&router, "hv-cleared", "198.51.100.43").await;
    set_mappings(
        &engine,
        &cleared,
        Some(StoredPropertyMappings {
            iam_role_arn: format!(
                "arn:aws:iam::{}:role/temporary",
                engine::EMULATOR_ACCOUNT_ID
            ),
            vmware_to_aws_tag_mappings: vec![mapping("c", "t", "k", "v")],
        }),
    );
    set_mappings(&engine, &cleared, None);

    let rows: Vec<(&str, &String)> = vec![
        ("a hypervisor carrying two mappings", &mapped),
        (
            "a hypervisor carrying an empty mapping list",
            &empty_mappings,
        ),
    ];

    for (case, arn) in &rows {
        let reply = start_sync(&router, arn).await;
        assert_eq!(
            (reply.status, reply.str_at("/HypervisorArn")),
            (200, Some(arn.as_str())),
            "case {case:?}: the sync must answer 200 with the record's own ARN, got {} {:?}",
            reply.status,
            reply.body
        );
        assert!(
            sync_started(&engine, arn).is_some(),
            "case {case:?}: the start must persist the instant the sync was requested"
        );

        // The sync is in flight and nothing has succeeded yet. WHICH point of its span a
        // read lands in is the clock's answer, so both are accepted here; the table above
        // pins each point exactly by moving the stored instant.
        let in_flight = get_hypervisor(&router, arn).await;
        let reported = (
            in_flight.status,
            in_flight.str_at("/Hypervisor/LatestMetadataSyncStatus"),
            reported_success_time(&in_flight),
        );
        assert!(
            reported == (200, Some(SYNC_METADATA_CREATED), None)
                || reported == (200, Some(SYNC_METADATA_RUNNING), None),
            "case {case:?}: a sync just started must read back as CREATED or RUNNING with \
             no successful sync yet, got {reported:?} in {:?}",
            in_flight.body
        );

        // ... and once it falls due it has SUCCEEDED, on the clock alone.
        rewind_sync(&engine, arn, METADATA_SYNC_SUCCEEDS_AFTER);
        let succeeded = get_hypervisor(&router, arn).await;
        assert_eq!(
            (
                succeeded.status,
                succeeded.str_at("/Hypervisor/LatestMetadataSyncStatus"),
                succeeded.str_at("/Hypervisor/LatestMetadataSyncStatusMessage"),
            ),
            (
                200,
                Some(SYNC_METADATA_SUCCEEDED),
                Some(METADATA_SYNC_SUCCEEDED_MESSAGE)
            ),
            "case {case:?}: a sync past its due instant must read back as SUCCEEDED, got \
             {} {:?}",
            succeeded.status,
            succeeded.body
        );
    }

    // A record with no mappings configured is refused exactly like an ARN this store holds
    // no record under, and the refusal persists no sync.
    let ghost = hypervisor_arn_in("aws", "hv-ffffffffffffff04");
    let refused: Vec<(&str, &String)> = vec![
        ("a hypervisor carrying no mappings at all", &bare),
        (
            "a hypervisor whose mappings were set and then cleared",
            &cleared,
        ),
        ("an ARN naming no hypervisor at all", &ghost),
    ];
    for (case, arn) in &refused {
        let reply = start_sync(&router, arn).await;
        assert_eq!(
            (
                reply.status,
                reply.code.as_deref(),
                reply.str_at("/ErrorCode"),
                reply.str_at("/Message")
            ),
            (
                MAPPINGS_NOT_CONFIGURED_STATUS,
                Some("AccessDeniedException"),
                Some(MAPPINGS_NOT_CONFIGURED),
                Some(MAPPINGS_NOT_CONFIGURED_MESSAGE)
            ),
            "case {case:?}: a sync with no configured mappings must be refused \
             {MAPPINGS_NOT_CONFIGURED_STATUS} AccessDeniedException, got {} {:?}",
            reply.status,
            reply.body
        );
        if arn != &&ghost {
            assert!(
                sync_started(&engine, arn).is_none(),
                "case {case:?}: a refused sync must persist no instant"
            );
        }
    }

    // And an operation that reports the resource answers the same missing ARN as a missing
    // hypervisor, so the refusal above is this operation's own.
    let read = get_hypervisor(&router, &ghost).await;
    assert_eq!(
        (read.status, read.str_at("/ErrorCode")),
        (400, Some(HYPERVISOR_NOT_FOUND)),
        "GetHypervisor must still refuse the ghost ARN as a missing hypervisor, got {} {:?}",
        read.status,
        read.body
    );
}

/// Reading the hypervisor never moves the sync, and a second sync restarts it: the status
/// goes back to `CREATED` while the time of the sync that already succeeded stands until
/// the new one falls due.
#[tokio::test]
async fn reads_never_move_the_sync_and_a_second_start_restarts_it() {
    let engine = build_engine();
    let router = build_router(&engine);

    let arn = import(&router, "hv-stable", "198.51.100.50").await;
    set_mappings(
        &engine,
        &arn,
        Some(StoredPropertyMappings {
            iam_role_arn: format!("arn:aws:iam::{}:role/stable", engine::EMULATOR_ACCOUNT_ID),
            vmware_to_aws_tag_mappings: vec![mapping("tier", "gold", "Tier", "Gold")],
        }),
    );

    assert_eq!(
        start_sync(&router, &arn).await.status,
        200,
        "the first start must answer 200"
    );

    // Repeated reads of a sync in flight agree, and none of them advances it.
    let mut in_flight = Vec::new();
    for read in 0..3 {
        let reply = get_hypervisor(&router, &arn).await;
        assert_eq!(
            reply.str_at("/Hypervisor/LatestMetadataSyncStatus"),
            Some(SYNC_METADATA_CREATED),
            "read {read}: a read must not advance the sync, got {:?}",
            reply.body
        );
        in_flight.push(reply.body);
    }
    assert!(
        in_flight.windows(2).all(|pair| pair[0] == pair[1]),
        "repeated reads of a sync in flight must agree, got {in_flight:?}"
    );

    // Past the due instant the success time is stable however often it is read.
    rewind_sync(&engine, &arn, METADATA_SYNC_SUCCEEDS_AFTER);
    let first = get_hypervisor(&router, &arn).await;
    let again = get_hypervisor(&router, &arn).await;
    let first_success = reported_success_time(&first);
    assert_eq!(
        (
            first.str_at("/Hypervisor/LatestMetadataSyncStatus"),
            first_success
        ),
        (
            again.str_at("/Hypervisor/LatestMetadataSyncStatus"),
            reported_success_time(&again)
        ),
        "a succeeded sync must read the same every time, got {:?} then {:?}",
        first.body,
        again.body
    );
    assert_eq!(
        first.str_at("/Hypervisor/LatestMetadataSyncStatus"),
        Some(SYNC_METADATA_SUCCEEDED),
        "the first sync must have succeeded, got {:?}",
        first.body
    );

    // A second start begins a new sync: CREATED again, with the previous success still
    // standing because the new sync has not finished.
    assert_eq!(
        start_sync(&router, &arn).await.status,
        200,
        "the second start must answer 200"
    );
    let restarted = get_hypervisor(&router, &arn).await;
    assert_eq!(
        restarted.str_at("/Hypervisor/LatestMetadataSyncStatus"),
        Some(SYNC_METADATA_CREATED),
        "a second start must put the record back to CREATED, got {:?}",
        restarted.body
    );
    let restarted_success = reported_success_time(&restarted);
    assert!(
        restarted_success.is_some_and(|secs| first_success
            .is_some_and(|first| (secs - first).abs() < 0.002)),
        "a sync in flight must not touch the time the previous one succeeded at \
         ({first_success:?}), got {restarted_success:?}"
    );

    // And once the new sync falls due, the success time it reports is its own.
    rewind_sync(&engine, &arn, METADATA_SYNC_SUCCEEDS_AFTER);
    let finished = get_hypervisor(&router, &arn).await;
    let finished_success = reported_success_time(&finished);
    assert!(
        finished_success.is_some_and(|secs| first_success.is_some_and(|first| secs > first)),
        "the second sync must date its own success later than the first \
         ({first_success:?}), got {finished_success:?}"
    );
}

/// A `HypervisorArn` outside the modelled constraints never reaches the gate: it is
/// refused with HTTP 400 `ValidationException`, one past each published bound of
/// `ServerArn` (`@length(min: 50, max: 500)`, pattern
/// `^arn:(aws|aws-cn|aws-us-gov):backup-gateway(:[a-zA-Z-0-9]+){3}\/[a-zA-Z-0-9]+$`).
#[tokio::test]
async fn a_sync_refuses_an_arn_outside_the_modelled_constraints() {
    let engine = build_engine();
    let router = build_router(&engine);

    let rows: Vec<(&str, Value)> = vec![
        (
            "one character under the 50-character minimum",
            json!({ "HypervisorArn": arn_of_length(49) }),
        ),
        (
            "one character over the 500-character maximum",
            json!({ "HypervisorArn": arn_of_length(501) }),
        ),
        (
            "a partition the pattern does not accept",
            json!({ "HypervisorArn": hypervisor_arn_in("aws-iso", "hv-0000000000000003") }),
        ),
        (
            "another service's ARN",
            json!({ "HypervisorArn": format!(
                "arn:aws:backup:{REGION}:{}:hypervisor/hv-0000000000000004",
                engine::EMULATOR_ACCOUNT_ID
            ) }),
        ),
        ("no HypervisorArn at all", json!({})),
    ];

    for (case, body) in &rows {
        let reply = call(&router, "StartVirtualMachinesMetadataSync", body).await;
        assert_eq!(
            (reply.status, reply.code.as_deref()),
            (400, Some("ValidationException")),
            "case {case:?}: an ARN outside the modelled constraints must be refused with \
             400 ValidationException, got {} {:?}",
            reply.status,
            reply.body
        );
    }

    assert_eq!(
        service_state(&*engine)
            .expect("the in-memory engine must expose this state")
            .lock()
            .hypervisor_count(),
        0,
        "a refused request must not have created anything"
    );
}
