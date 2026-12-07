// SPDX-License-Identifier: CC0-1.0

//! What `CreateEntitlement` answers once this service has ACCEPTED the deletion of the
//! environment the request names, end to end over awsJson1_0.
//!
//! The rule under test: an environment's deletion deletes the resources that belong to it
//! ("Amazon EVS environment deletion also deletes the associated Amazon EVS VLAN
//! subnets", `DeleteEnvironment` doc), and an entitlement is such a resource
//! (`VmEntitlement$environmentId`), so from the instant the deletion is accepted there is
//! no environment left to track a virtual machine's usage in: the create is refused with
//! the operation's modelled `ValidationException` naming `environmentId` and the state the
//! environment is in, and nothing is persisted for it. It is the one gate every operation
//! that adds a resource to an environment applies
//! (`tests/all/connector_create_in_deleting_environment.rs` owns the rule across the
//! operations), asked BEFORE the connector the entitlement would be created through —
//! because the accepted deletion has already moved that connector out of its live states
//! while `ListEnvironmentConnectors` and `ListVmEntitlements` still report the record, so
//! the environment's deletion and not a missing connector is the reason the create cannot
//! be carried out.
//!
//! The rows differ along what the rule generalises over: how many virtual machines the
//! request names (one, several, the modelled `vmIds` maximum of 100) and whether they are
//! distinct, whether the request would MINT a record or is the `@idempotent` repeat for a
//! virtual machine the environment already holds an entitlement for, and whether the
//! `connectorId` names a connector of the environment at all. The mirror of every row is
//! the same request against a CREATED environment, which is served — so the refusal is
//! keyed to the environment's state and to nothing else about the request.
//!
//! The harness (`emulator`, `call`, `settle`) is the one `environment_lifecycle` owns, and
//! the deletion window, the refusal assertion and the id counter are the ones the
//! cross-operation suite owns, so this suite drives the service the way a client does:
//! `POST /` with `X-Amz-Target: AmazonElasticVMwareService.<Operation>`.

use serde_json::{json, Value};
use service_com_amazonaws_evs_amazonelasticvmwareservice as evs;

use crate::connector_create_in_deleting_environment::{
    assert_refused_for_the_deletion, delete_and_hold_the_window_open, get_environment,
    listed_connectors, minted_ids,
};
use crate::entitlement_connector::connector_in;
use crate::environment_lifecycle::{call, create_settled, emulator, error_type, settle, Emulator};
use crate::held_until_finished::settle_held_transitions;

/// Every `EntitlementType` the model declares, from the catalog this crate generated from
/// the model (`smithy_query(query="shape", shape="EntitlementType")`).
const ENTITLEMENT_TYPES: &[&str] = evs::ops::types::ENTITLEMENT_TYPE_VALUES;

/// The type of connector an entitlement is created through.
const VCENTER: &str = "VCENTER";

/// A `connectorId` that is well formed (`^(cnctr-[a-zA-Z0-9]{10})$`) and names no
/// connector of any environment.
const ABSENT_CONNECTOR: &str = "cnctr-0123456789";

/// What the same request answers while the environment is still `CREATED`, which is what
/// makes the refusal below the environment state's answer rather than the request's.
#[derive(Clone, Copy, Debug)]
enum Mirror {
    /// The request is served: it names a connector of its environment.
    Served,
    /// The request is refused for the connector it names, which no environment holds —
    /// the answer the DELETING environment must NOT give, because that environment does
    /// hold its connector and still reports it.
    ConnectorNotFound,
}

/// One case of the table below.
#[derive(Clone, Debug)]
struct Row {
    /// The case, named in every assertion message.
    case: &'static str,
    /// The virtual machines the environment already holds entitlements for before its
    /// deletion is accepted.
    already_entitled: Vec<&'static str>,
    /// The virtual machines the refused create names.
    asked_vms: Vec<String>,
    /// Whether the request carries the environment's OWN vCenter Server connector.
    own_connector: bool,
    /// What the same request answers while the environment is still `CREATED`.
    mirror: Mirror,
}

/// A `CreateEntitlement` request.
fn create_request(
    environment_id: &str,
    connector_id: &str,
    entitlement_type: &str,
    vm_ids: &[String],
) -> Value {
    json!({
        "environmentId": environment_id,
        "connectorId": connector_id,
        "entitlementType": entitlement_type,
        "vmIds": vm_ids,
    })
}

/// The entitlement records one environment holds through one connector, as
/// `ListVmEntitlements` reports them — the read-back that says what a refused create did
/// or did not persist. A connector whose deletion has not come due yet is a resource this
/// service still reports, so this resolves inside the deletion window too.
async fn listed_entitlements(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    connector_id: &str,
    entitlement_type: &str,
) -> Vec<Value> {
    let (status, body) = call(
        router,
        "ListVmEntitlements",
        &json!({
            "environmentId": environment_id,
            "connectorId": connector_id,
            "entitlementType": entitlement_type,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the entitlement list expected 200, got {status} {body}"
    );
    body["entitlements"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no entitlements list in {body}"))
        .clone()
}

/// A fresh settled environment with its own settled vCenter Server connector: the setup
/// an entitlement create needs, with no transition left outstanding, so any later state is
/// the deletion's doing.
async fn environment_with_settled_vcenter(router: &Emulator, case: &str) -> (String, String) {
    let environment = create_settled(router, None).await;
    let connector = connector_in(router, case, &environment, VCENTER).await;
    settle(router);
    (environment, connector)
}

#[tokio::test]
async fn an_entitlement_create_in_an_environment_whose_deletion_was_accepted_is_refused() {
    let router = emulator();
    // The modelled catalog has one entitlement type, so every row drives it; the
    // assertion is what keeps the table and the catalog from drifting apart.
    assert_eq!(
        ENTITLEMENT_TYPES,
        ["WINDOWS_SERVER"],
        "the modelled entitlement type catalog moved, got {ENTITLEMENT_TYPES:?}"
    );
    let entitlement_type = ENTITLEMENT_TYPES[0];

    // The virtual machines a row names, as the request carries them.
    let vms = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<String>>();
    // The modelled maximum of `vmIds` is 100 entries, so a row drives the create at that
    // bound.
    let at_the_vm_ids_bound: Vec<String> =
        (1..=100).map(|ordinal| format!("vm-{ordinal}")).collect();

    let rows: Vec<Row> = vec![
        Row {
            case: "one virtual machine, in an environment holding no entitlement",
            already_entitled: vec![],
            asked_vms: vms(&["vm-1"]),
            own_connector: true,
            mirror: Mirror::Served,
        },
        Row {
            case: "three virtual machines, beside an entitlement the environment already holds",
            already_entitled: vec!["vm-9"],
            asked_vms: vms(&["vm-1", "vm-2", "vm-3"]),
            own_connector: true,
            mirror: Mirror::Served,
        },
        Row {
            case: "the same virtual machine named twice",
            already_entitled: vec![],
            asked_vms: vms(&["vm-7", "vm-7"]),
            own_connector: true,
            mirror: Mirror::Served,
        },
        Row {
            // `@idempotent`: the repeat for a virtual machine already entitled of this
            // type through this connector would report the stored record rather than mint
            // one, and it is refused too — the record the deletion stopped is not a
            // created entitlement.
            case: "the idempotent repeat for a virtual machine already entitled",
            already_entitled: vec!["vm-4"],
            asked_vms: vms(&["vm-4"]),
            own_connector: true,
            mirror: Mirror::Served,
        },
        Row {
            case: "virtual machines at the modelled vmIds maximum",
            already_entitled: vec![],
            asked_vms: at_the_vm_ids_bound,
            own_connector: true,
            mirror: Mirror::Served,
        },
        Row {
            // The environment's accepted deletion is answered before the connector is
            // looked up, so it is the answer whatever connector the request names.
            case: "a connector id no environment holds",
            already_entitled: vec![],
            asked_vms: vms(&["vm-1"]),
            own_connector: false,
            mirror: Mirror::ConnectorNotFound,
        },
    ];

    for Row {
        case,
        already_entitled,
        asked_vms,
        own_connector,
        mirror,
    } in rows
    {
        let (environment, connector) = environment_with_settled_vcenter(&router, case).await;
        let asked_connector = if own_connector {
            connector.clone()
        } else {
            ABSENT_CONNECTOR.to_string()
        };

        // THE MIRROR, first, in an environment of its own so the refused call below is
        // made against a store the mirror did not touch.
        let (mirror_environment, mirror_connector) =
            environment_with_settled_vcenter(&router, case).await;
        let mirror_asked = if own_connector {
            mirror_connector.as_str()
        } else {
            ABSENT_CONNECTOR
        };
        let (status, body) = call(
            &router,
            "CreateEntitlement",
            &create_request(
                &mirror_environment,
                mirror_asked,
                entitlement_type,
                &asked_vms,
            ),
        )
        .await;
        match mirror {
            Mirror::Served => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: the same create in a CREATED environment expected 200, \
                     got {status} {body}"
                );
                assert!(
                    body["entitlements"]
                        .as_array()
                        .is_some_and(|created| !created.is_empty()),
                    "case {case:?}: the served create must report the records it made, got \
                     {body}"
                );
            }
            Mirror::ConnectorNotFound => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a create naming no connector expected HTTP 400, got \
                     {status} {body}"
                );
                assert_eq!(
                    error_type(&body).rsplit(['#', '/']).next().unwrap_or(""),
                    "ResourceNotFoundException",
                    "case {case:?}: a CREATED environment answers for the connector, got {}",
                    error_type(&body)
                );
            }
        }

        // The entitlements the environment under test holds before its deletion.
        for vm_id in &already_entitled {
            let (status, body) = call(
                &router,
                "CreateEntitlement",
                &create_request(
                    &environment,
                    &connector,
                    entitlement_type,
                    &[(*vm_id).to_string()],
                ),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the fixture entitlement for {vm_id:?} expected 200, got \
                 {status} {body}"
            );
        }
        settle(&router);

        delete_and_hold_the_window_open(&router, case, &environment).await;
        // The connector the create would be tracked through is a record this service STILL
        // reports in this window, which is why a refusal naming it would be the wrong
        // answer.
        let reported_connectors = listed_connectors(&router, case, &environment).await;
        assert!(
            reported_connectors
                .iter()
                .any(|reported| reported["connectorId"] == json!(connector)),
            "case {case:?}: the environment still reports its connector in the deletion \
             window, got {reported_connectors:?}"
        );
        let before_entitlements =
            listed_entitlements(&router, case, &environment, &connector, entitlement_type).await;
        let before_environment = get_environment(&router, case, &environment).await;
        let before_ids = minted_ids(&router);

        // THE POINT: the create addressed to an environment this service has already
        // agreed to destroy is refused for that environment, whatever it asks for.
        let (status, body) = call(
            &router,
            "CreateEntitlement",
            &create_request(&environment, &asked_connector, entitlement_type, &asked_vms),
        )
        .await;
        assert_refused_for_the_deletion(case, status, &body);
        assert!(
            body["entitlements"].is_null(),
            "case {case:?}: a refused create reports no entitlement, got {body}"
        );

        // Nothing was persisted for it: the environment holds exactly the entitlements the
        // deletion left it with, its own record was not re-stamped, and the counter every
        // id this service mints is drawn from stands where it stood.
        let after_entitlements =
            listed_entitlements(&router, case, &environment, &connector, entitlement_type).await;
        assert_eq!(
            after_entitlements, before_entitlements,
            "case {case:?}: a refused create must store no entitlement, got \
             {after_entitlements:?}"
        );
        let after_environment = get_environment(&router, case, &environment).await;
        assert_eq!(
            after_environment, before_environment,
            "case {case:?}: a refused create must not change the environment, got \
             {after_environment}"
        );
        let after_ids = minted_ids(&router);
        assert_eq!(
            after_ids, before_ids,
            "case {case:?}: a refused create must consume no id, but the store had minted \
             {before_ids} before it and reports {after_ids} after it"
        );

        // And the deletion the service already owed still comes due — the refused create
        // neither delayed nor dropped it, and the environment it was addressed to is gone
        // (every modelled client error of this awsJson1_0 surface is reported with HTTP
        // 400; `tests/all/error_wire_status.rs` owns that rule).
        settle_held_transitions(&router);
        let (status, body) = call(
            &router,
            "ListVmEntitlements",
            &json!({
                "environmentId": environment,
                "connectorId": connector,
                "entitlementType": entitlement_type,
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a DELETED environment resolves to nothing, got {status} {body}"
        );
        assert_eq!(
            error_type(&body).rsplit(['#', '/']).next().unwrap_or(""),
            "ResourceNotFoundException",
            "case {case:?}: a DELETED environment is not found, got {}",
            error_type(&body)
        );
    }
}
