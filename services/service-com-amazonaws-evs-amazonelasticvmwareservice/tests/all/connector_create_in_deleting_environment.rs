// SPDX-License-Identifier: CC0-1.0

//! What this service does with a request that would ADD a resource to an environment
//! whose deletion it has already accepted, end to end over awsJson1_0.
//!
//! The rule under test: an environment's deletion deletes the resources that belong to
//! it ("Amazon EVS environment deletion also deletes the associated Amazon EVS VLAN
//! subnets", `DeleteEnvironment` doc), so from the instant this service accepts the
//! deletion there is no environment left to add one to — every operation that would add
//! a resource to it is refused with its modelled `ValidationException` naming
//! `environmentId`, stores nothing and consumes no id. An environment that has already
//! reached `DELETED` is not resolved at all (`tests/all/refused_request_mints_no_id.rs`
//! covers that one); this is the rule for the one that is on its way there.
//!
//! `CreateEnvironmentConnector` is the operation the rows below drive, because a
//! connector minted inside that window never comes to exist: the deletion coming due
//! forces every connector of the environment to `DELETED`, so a 200 reporting a
//! `CREATING` connector would report a connector no later call ever resolves. The second
//! suite drives the rule across the operations it holds for, so it is one rule rather
//! than one handler's special case.
//!
//! The rows differ along what the rule generalises over: the connector type the create
//! asks for (every type of the modelled catalog, each one the environment holds NO
//! connector of, so the refusal cannot come from the type being taken), whether the
//! environment holds another type's connector already or none at all, and the form and
//! length of the appliance FQDN and the `secretIdentifier` the request names. The mirror
//! of every row is the same create against the same environment while it is still
//! `CREATED`, which is served: the refusal is keyed to the environment's state and to
//! nothing else about the request.
//!
//! The harness (`emulator`, `call`, `create_settled`, `settle`) is the one
//! `environment_lifecycle` owns, so every test drives the service the way a client does:
//! `POST /` with `X-Amz-Target: AmazonElasticVMwareService.<Operation>`.

use serde_json::{json, Value};
use service_com_amazonaws_evs_amazonelasticvmwareservice as evs;

use crate::entitlement_connector::connector_in;
use crate::environment_lifecycle::{
    call, create_settled, emulator, error_type, secret_arn_of, settle, Emulator,
};
use crate::hcx_eip_associations::{create_public_hcx, register_elastic_ip};
use crate::held_until_finished::{hold_transitions, settle_held_transitions};

/// Every `ConnectorType` the model declares, from the catalog this crate generated from
/// the model (`smithy_query(query="shape", shape="ConnectorType")`).
const CONNECTOR_TYPES: &[&str] = evs::ops::types::CONNECTOR_TYPE_VALUES;

/// A secret the account holds, named as a full Secrets Manager ARN — one form
/// `secretIdentifier` accepts.
const SECRET_ARN: &str = "arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/vcf-AbCd12";

/// A secret the account holds, named as a bare name — the other form it accepts.
const SECRET_NAME: &str = "evs/vcf-appliance-credentials";

/// A third held secret, so a row can name a secret no other row does.
const OTHER_SECRET_NAME: &str = "evs/appliance";

/// An FQDN at the modelled `ApplianceFqdn` maximum of 253 characters: three 63-byte
/// labels (the longest a DNS label can be under that member's own pattern) and a 61-byte
/// one, dot-separated.
fn longest_fqdn() -> String {
    let label = "a".repeat(63);
    format!("{label}.{label}.{label}.{}", "a".repeat(61))
}

/// A `CreateEnvironmentConnector` request.
fn create_request(
    environment_id: &str,
    connector_type: &str,
    appliance_fqdn: &str,
    secret_identifier: &str,
) -> Value {
    json!({
        "environmentId": environment_id,
        "type": connector_type,
        "applianceFqdn": appliance_fqdn,
        "secretIdentifier": secret_identifier,
    })
}

/// A `CreateEntitlement` request. `connectorId` is left empty for the caller to fill in
/// with the vCenter Server connector of the environment under test, exactly as
/// `environmentId` is.
fn entitlement_request(vm_ids: &[&str]) -> Value {
    json!({
        "environmentId": "",
        "connectorId": "",
        "entitlementType": "WINDOWS_SERVER",
        "vmIds": vm_ids,
    })
}

/// An `AssociateEipToVlan` request for the public HCX VLAN of one environment.
fn associate_request(environment_id: &str, allocation_id: &str) -> Value {
    json!({
        "environmentId": environment_id,
        "vlanName": "hcx",
        "allocationId": allocation_id,
    })
}

/// How many ids this service's store has minted so far — the counter every mint draws
/// from, and so what says whether a refused call consumed one
/// (`tests/all/refused_request_mints_no_id.rs` owns that rule).
pub(crate) fn minted_ids(router: &Emulator) -> u64 {
    let state = evs::state::service_state(&*router.engine)
        .expect("the in-memory engine carries this service's store");
    let store = state.lock();
    store.minted_id_count()
}

/// The environment record `GetEnvironment` reports.
pub(crate) async fn get_environment(router: &Emulator, case: &str, environment_id: &str) -> Value {
    let (status, body) = call(
        router,
        "GetEnvironment",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetEnvironment expected 200, got {status} {body}"
    );
    body["environment"].clone()
}

/// Every connector record one environment holds, as `ListEnvironmentConnectors` reports
/// them. The suites here hold far fewer than one page, so a `nextToken` would be a defect
/// of the list rather than a page to follow.
pub(crate) async fn listed_connectors(
    router: &Emulator,
    case: &str,
    environment_id: &str,
) -> Vec<Value> {
    let (status, body) = call(
        router,
        "ListEnvironmentConnectors",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the list expected 200, got {status} {body}"
    );
    assert!(
        body["nextToken"].is_null(),
        "case {case:?}: the whole population fits one page, got {body}"
    );
    body["connectors"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no connectors list in {body}"))
        .clone()
}

/// Accept the deletion of `environment_id` and hold the teardown window open: the
/// transition the clock owes the environment — and the ones its deletion started on the
/// connectors that belong to it — stay owed for the rest of the case
/// ([`hold_transitions`]), so a row is driven inside the `DELETING` window however slow
/// or loaded the host is. Nothing waits for an instant: an owed transition is made due by
/// [`settle_held_transitions`].
pub(crate) async fn delete_and_hold_the_window_open(
    router: &Emulator,
    case: &str,
    environment_id: &str,
) {
    let (status, body) = call(
        router,
        "DeleteEnvironment",
        &json!({ "environmentId": environment_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the environment delete expected 200, got {status} {body}"
    );
    hold_transitions(router);
    let reported = get_environment(router, case, environment_id).await;
    assert_eq!(
        reported["environmentState"],
        json!(evs::state::STATE_DELETING),
        "case {case:?}: the accepted deletion must leave the environment DELETING, got {reported}"
    );
}

/// Assert that `body` is the refusal this service answers a request addressed to an
/// environment whose deletion it has already accepted: the modelled `ValidationException`
/// naming `environmentId` and saying which state the environment is in, reported with the
/// awsJson front end's HTTP 400 (the body's `__type` is what tells one modelled client
/// error apart; see `tests/all/error_wire_status.rs`).
pub(crate) fn assert_refused_for_the_deletion(case: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} {body}"
    );
    assert_eq!(
        error_type(body).rsplit(['#', '/']).next().unwrap_or(""),
        "ValidationException",
        "case {case:?}: expected a ValidationException, got {}",
        error_type(body)
    );
    assert_eq!(
        body["fieldList"][0]["name"],
        json!("environmentId"),
        "case {case:?}: the refusal must name the `environmentId` member, got {body}"
    );
    let message = body["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(evs::state::STATE_DELETING),
        "case {case:?}: the refusal must say the environment is {}, got {message:?}",
        evs::state::STATE_DELETING
    );
}

#[tokio::test]
async fn a_create_in_an_environment_whose_deletion_was_accepted_is_refused() {
    let router = emulator();

    // Each row: the case, the type the create asks for, the type of a connector the
    // environment already holds (none for a row that holds no connector at all), the
    // appliance FQDN and the `secretIdentifier` the create names. The type asked for is
    // always one the environment holds NO connector of, so nothing but the environment's
    // state can refuse the create.
    let rows: Vec<(&str, &str, Option<&str>, String, &str)> = vec![
        (
            "an SDDC Manager connector in an environment that holds none",
            "SDDC_MANAGER",
            None,
            "sddc-manager.evs.example.com".to_string(),
            SECRET_ARN,
        ),
        (
            "a vCenter connector beside an SDDC Manager connector of the same environment",
            "VCENTER",
            Some("SDDC_MANAGER"),
            "vcenter.evs.example.com".to_string(),
            SECRET_NAME,
        ),
        (
            "an Operations Manager connector named by a single-label appliance",
            "OPERATIONS_MANAGER",
            None,
            "operations-manager".to_string(),
            OTHER_SECRET_NAME,
        ),
        (
            "a vCenter connector at the modelled 253-character FQDN maximum",
            "VCENTER",
            Some("OPERATIONS_MANAGER"),
            longest_fqdn(),
            SECRET_ARN,
        ),
    ];
    // Every type the model declares is asked for by some row, so the table and the
    // modelled catalog cannot drift apart.
    for connector_type in CONNECTOR_TYPES {
        assert!(
            rows.iter().any(|(_, asked, ..)| asked == connector_type),
            "the table must cover the modelled connector type {connector_type:?}"
        );
    }

    for (case, asked_type, held_type, appliance_fqdn, secret_identifier) in rows {
        // THE MIRROR, first: the very same create against an environment that is still
        // CREATED is SERVED, so what the refusal below answers is the environment's state
        // and not anything about the request.
        let live = create_settled(&router, None).await;
        let (status, body) = call(
            &router,
            "CreateEnvironmentConnector",
            &create_request(&live, asked_type, &appliance_fqdn, secret_identifier),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the same create in a CREATED environment expected 200, got \
             {status} {body}"
        );
        assert_eq!(
            body["connector"]["secretArn"],
            json!(secret_arn_of(secret_identifier)),
            "case {case:?}: the served create must carry the requested secret, got {body}"
        );

        // The environment the row's create is addressed to, with whatever connector it
        // holds before the delete — settled, so any later state is the delete's doing.
        let environment = create_settled(&router, None).await;
        if let Some(held_type) = held_type {
            let (status, body) = call(
                &router,
                "CreateEnvironmentConnector",
                &create_request(&environment, held_type, "held.evs.example.com", SECRET_ARN),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: the fixture create expected 200, got {status} {body}"
            );
            settle(&router);
        }

        delete_and_hold_the_window_open(&router, case, &environment).await;
        let before_connectors = listed_connectors(&router, case, &environment).await;
        let before_environment = get_environment(&router, case, &environment).await;
        let before_ids = minted_ids(&router);

        // THE POINT: the create addressed to an environment this service has already
        // agreed to destroy is refused, whatever free type it asks for.
        let (status, body) = call(
            &router,
            "CreateEnvironmentConnector",
            &create_request(&environment, asked_type, &appliance_fqdn, secret_identifier),
        )
        .await;
        assert_refused_for_the_deletion(case, status, &body);
        assert!(
            body["connector"].is_null(),
            "case {case:?}: a refused create reports no connector, got {body}"
        );

        // Nothing was stored for it: the environment holds exactly the records the
        // deletion left it with, its own record was not re-stamped, and the counter every
        // id this service mints is drawn from stands where it stood.
        let after_connectors = listed_connectors(&router, case, &environment).await;
        assert_eq!(
            after_connectors, before_connectors,
            "case {case:?}: a refused create must store no connector, got {after_connectors:?}"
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
            "ListEnvironmentConnectors",
            &json!({ "environmentId": environment }),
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

#[tokio::test]
async fn every_operation_that_adds_a_resource_to_an_environment_applies_the_same_deletion_gate() {
    let router = emulator();
    // The Elastic IP allocations the association rows name, in the account's own Amazon
    // EC2 store: one for the served mirror and one for the refused call, so neither row
    // is refused for an allocation some VLAN is already using.
    let served_allocation = "eipalloc-00000000000000011";
    let refused_allocation = "eipalloc-00000000000000012";
    register_elastic_ip(&router.engine, served_allocation, Some("198.51.100.11"));
    register_elastic_ip(&router.engine, refused_allocation, Some("198.51.100.12"));

    // Each row: the case, the operation, the request that is SERVED while the environment
    // is CREATED, the request made once its deletion has been accepted, and whether the
    // request addresses a resource THROUGH the environment's vCenter Server connector
    // (whose id the row's requests carry once it is minted). Each operation of this
    // service that adds a resource TO an environment is a row, because the rule is about
    // the environment's state and not about one handler.
    let rows: Vec<(&str, &str, Value, Value, bool)> = vec![
        (
            "a connector create",
            "CreateEnvironmentConnector",
            create_request("", "VCENTER", "vcenter.evs.example.com", SECRET_ARN),
            create_request(
                "",
                "SDDC_MANAGER",
                "sddc-manager.evs.example.com",
                SECRET_NAME,
            ),
            false,
        ),
        (
            "an Elastic IP association",
            "AssociateEipToVlan",
            associate_request("", served_allocation),
            associate_request("", refused_allocation),
            false,
        ),
        (
            // An entitlement is a sub-resource of one environment
            // (`VmEntitlement$environmentId`) exactly as a connector is, so the same gate
            // answers it; the refused call names a virtual machine the served one did not,
            // so nothing but the environment's state can refuse it.
            "an entitlement create",
            "CreateEntitlement",
            entitlement_request(&["vm-1"]),
            entitlement_request(&["vm-2"]),
            true,
        ),
    ];

    for (case, operation, served, refused, through_vcenter) in rows {
        // A public HCX VLAN, because that is the VLAN an Elastic IP address is associated
        // with; the connector rows are indifferent to it.
        let environment = create_public_hcx(&router, &format!("deletion-gate-{operation}")).await;
        // The vCenter Server connector an entitlement is created THROUGH, settled before
        // the row runs so any later state of it is the deletion's doing.
        let connector = if through_vcenter {
            let id = connector_in(&router, case, &environment, "VCENTER").await;
            settle(&router);
            Some(id)
        } else {
            None
        };
        let fill = |request: &Value| {
            let mut request = request.clone();
            request["environmentId"] = json!(environment);
            if let Some(connector) = connector.as_deref() {
                request["connectorId"] = json!(connector);
            }
            request
        };

        let request = fill(&served);
        let (status, body) = call(&router, operation, &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: {operation} in a CREATED environment expected 200, got {status} \
             {body}"
        );
        settle(&router);

        delete_and_hold_the_window_open(&router, case, &environment).await;
        let before_ids = minted_ids(&router);
        let request = fill(&refused);
        let (status, body) = call(&router, operation, &request).await;
        assert_refused_for_the_deletion(case, status, &body);
        let after_ids = minted_ids(&router);
        assert_eq!(
            after_ids, before_ids,
            "case {case:?}: a refused {operation} must consume no id, but the store had minted \
             {before_ids} before it and reports {after_ids} after it"
        );
    }
}
