// SPDX-License-Identifier: CC0-1.0

//! Deleting a connector that carries the SAME `applianceFqdn` as the environment's
//! vCenter Server connector, end to end over awsJson1_0.
//!
//! The rule under test: the entitlement precondition of `DeleteEnvironmentConnector` —
//! "Before deleting a connector, you must remove all entitlements that are associated
//! with the same vCenter" (`smithy_query(query="doc",
//! shape="DeleteEnvironmentConnector")`) — is scoped to a vCenter, and a vCenter is
//! reached only through a connector of the `VCENTER` type ("`VCENTER`: Connector to a
//! vCenter Server appliance. Required for features that depend on vCenter, such as
//! Windows Server license-included", `smithy_query(query="doc",
//! shape="CreateEnvironmentConnectorRequest", member="type")`). An entitlement exists
//! only through such a connector ("using the provided vCenter Server connector",
//! `CreateEntitlement` doc, which refuses every other type), so a connector of any other
//! appliance type is associated with no vCenter and no entitlement can stand in the way
//! of its deletion — whatever DNS name it happens to carry.
//!
//! Two connectors of one environment CAN carry one `applianceFqdn`:
//! `CreateEnvironmentConnector`'s uniqueness rule is "You can create only one connector
//! of each type per environment", so a `VCENTER` and an `SDDC_MANAGER` connector for one
//! appliance name are both admitted (`tests/all/connectors.rs` owns that rule).
//!
//! The complement is pinned in each row too: the vCenter connector's OWN delete is still
//! refused while its entitlements are live, and accepted once they are removed with
//! `DeleteEntitlement` the way the doc sentence says.
//!
//! The harness (`emulator`, `call`, `create_settled`, `settle`, `error_type`) is the one
//! `environment_lifecycle` owns, and the connector/entitlement helpers are
//! `connector_deletion`'s, so every test drives the service the way a client does:
//! `POST /` with `X-Amz-Target: AmazonElasticVMwareService.<Operation>`.

use serde_json::{json, Value};
use service_com_amazonaws_evs_amazonelasticvmwareservice as evs;

use crate::connector_deletion::{create_connector, create_entitlements, stored_connector};
use crate::environment_lifecycle::{call, create_settled, emulator, error_type, settle, Emulator};

/// Every `ConnectorType` the model declares, from the catalog this crate generated from
/// the model (`smithy_query(query="shape", shape="ConnectorType")`).
const CONNECTOR_TYPES: &[&str] = evs::ops::types::CONNECTOR_TYPE_VALUES;

/// The type of connector an entitlement is created through.
const VCENTER: &str = "VCENTER";

/// The only `EntitlementType` the model declares
/// (`smithy_query(query="shape", shape="EntitlementType")`).
const WINDOWS_SERVER: &str = "WINDOWS_SERVER";

/// A secret given as a full Secrets Manager ARN, one form `secretIdentifier` accepts.
const SECRET_ARN: &str = "arn:aws:secretsmanager:us-west-2:000000000000:secret:evs/vcf-AbCd12";

/// A secret given as a bare name, the other form it accepts.
const SECRET_NAME: &str = "evs/vcf-appliance-credentials";

/// The appliance name the vCenter connector of every row below targets.
const VCENTER_FQDN: &str = "vc.evs.example.com";

/// One row of the table: a connector of a NON-vCenter type sharing the vCenter's
/// appliance name.
struct Row {
    /// What the row is, for every assertion message.
    case: &'static str,
    /// The `ConnectorType` of the connector whose deletion is under test.
    connector_type: &'static str,
    /// The spelling of [`VCENTER_FQDN`] that connector carries — a DNS name is
    /// case-insensitive, so each of these names the same appliance.
    appliance_fqdn: &'static str,
    /// The form of the secret it names.
    secret_identifier: &'static str,
    /// How many virtual machines are entitled through the vCenter connector.
    vm_count: usize,
    /// Whether the entitlements' `CREATING` -> `CREATED` change has come due before the
    /// delete under test: an entitlement still being validated is as present as one that
    /// is tracking usage.
    settle_first: bool,
}

/// A `DeleteEnvironmentConnector` call.
async fn delete_connector(
    router: &Emulator,
    environment_id: &str,
    connector_id: &str,
) -> (u16, Value) {
    call(
        router,
        "DeleteEnvironmentConnector",
        &json!({
            "environmentId": environment_id,
            "connectorId": connector_id,
        }),
    )
    .await
}

/// The `connectorId` of a reported connector record.
fn connector_id_of(case: &str, connector: &Value) -> String {
    connector["connectorId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no connectorId in {connector}"))
        .to_string()
}

/// How many entitlements `ListVmEntitlements` reports for one connector of one
/// environment — the records the precondition counts, read back the way a client does.
async fn listed_entitlements(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    connector_id: &str,
) -> usize {
    let (status, body) = call(
        router,
        "ListVmEntitlements",
        &json!({
            "environmentId": environment_id,
            "connectorId": connector_id,
            "entitlementType": WINDOWS_SERVER,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: listing the entitlements expected 200, got {status} {body}"
    );
    body["entitlements"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no entitlements list in {body}"))
        .len()
}

/// Remove `vm_ids`' entitlements the documented way: "all entitlements that are
/// associated with the same vCenter must be removed with `DeleteEntitlement`".
async fn delete_entitlements(
    router: &Emulator,
    case: &str,
    environment_id: &str,
    connector_id: &str,
    vm_ids: &[String],
) {
    let (status, body) = call(
        router,
        "DeleteEntitlement",
        &json!({
            "environmentId": environment_id,
            "connectorId": connector_id,
            "entitlementType": WINDOWS_SERVER,
            "vmIds": vm_ids,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: removing {} entitlement(s) expected 200, got {status} {body}",
        vm_ids.len()
    );
}

#[tokio::test]
async fn a_connector_of_another_type_sharing_the_vcenter_appliance_name_is_deleted() {
    let router = emulator();

    // The rows differ along what the rule generalises over — the `ConnectorType` of the
    // connector being deleted (every modelled type an entitlement cannot be created
    // through), the spelling of the shared appliance name (identical, upper case and
    // mixed case, all one DNS name), the form of the secret, the number of entitlements
    // the vCenter holds, and the `EntitlementStatus` those entitlements are in.
    let rows = [
        Row {
            case: "an SDDC Manager connector for the vCenter's own appliance name",
            connector_type: "SDDC_MANAGER",
            appliance_fqdn: VCENTER_FQDN,
            secret_identifier: SECRET_NAME,
            vm_count: 1,
            settle_first: false,
        },
        Row {
            case: "an Operations Manager connector for that name in upper case",
            connector_type: "OPERATIONS_MANAGER",
            appliance_fqdn: "VC.EVS.EXAMPLE.COM",
            secret_identifier: SECRET_ARN,
            vm_count: 3,
            settle_first: true,
        },
        Row {
            case: "an SDDC Manager connector for that name in mixed case",
            connector_type: "SDDC_MANAGER",
            appliance_fqdn: "Vc.Evs.Example.Com",
            secret_identifier: SECRET_ARN,
            vm_count: 7,
            settle_first: true,
        },
        Row {
            case: "an Operations Manager connector for that name, one entitlement in flight",
            connector_type: "OPERATIONS_MANAGER",
            appliance_fqdn: VCENTER_FQDN,
            secret_identifier: SECRET_NAME,
            vm_count: 1,
            settle_first: false,
        },
    ];
    // Every modelled type is covered: the rows above delete each type an entitlement
    // cannot be created through, and the VCENTER type is the connector holding the
    // entitlements in every row, whose own refusal each row pins.
    for connector_type in CONNECTOR_TYPES {
        assert!(
            *connector_type == VCENTER
                || rows.iter().any(|row| row.connector_type == *connector_type),
            "the table must cover the modelled connector type {connector_type:?}"
        );
    }

    for row in rows {
        let case = row.case;
        // A fresh environment per row, so each row reads back only its own records.
        let environment = create_settled(&router, None).await;
        let vcenter = create_connector(
            &router,
            case,
            &environment,
            VCENTER,
            VCENTER_FQDN,
            SECRET_ARN,
        )
        .await;
        let vcenter_id = connector_id_of(case, &vcenter);
        let vm_ids: Vec<String> = (1..=row.vm_count)
            .map(|ordinal| format!("vm-{ordinal}"))
            .collect();
        create_entitlements(&router, case, &environment, &vcenter_id, &vm_ids).await;

        // The connector under test: another appliance TYPE, reached at the very name the
        // vCenter connector carries. The one-per-type rule admits it.
        let sharing = create_connector(
            &router,
            case,
            &environment,
            row.connector_type,
            row.appliance_fqdn,
            row.secret_identifier,
        )
        .await;
        let sharing_id = connector_id_of(case, &sharing);
        if row.settle_first {
            settle(&router);
        }

        // It targets no vCenter, so the entitlements of the vCenter connector are not in
        // the way of its deletion: the delete is accepted and the teardown starts.
        let (status, body) = delete_connector(&router, &environment, &sharing_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: deleting a {} connector expected 200, got {status} {body}",
            row.connector_type
        );
        let deleted = body["connector"].clone();
        for (member, expected) in [
            ("connectorId", json!(sharing_id)),
            ("type", json!(row.connector_type)),
            ("applianceFqdn", json!(row.appliance_fqdn)),
            ("state", json!("DELETING")),
        ] {
            assert_eq!(
                deleted[member], expected,
                "case {case:?}: {member}: expected {expected}, got {}",
                deleted[member]
            );
        }

        // The teardown the clock owes it finishes, so the record really leaves: the
        // caller is not left with a connector nothing can delete.
        settle(&router);
        let settled = stored_connector(&router, case, &environment, &sharing_id).await;
        assert_eq!(
            settled["state"],
            json!("DELETED"),
            "case {case:?}: the deleted connector must settle to DELETED, got {settled}"
        );

        // Nothing about the vCenter or its entitlements changed with it.
        assert_eq!(
            listed_entitlements(&router, case, &environment, &vcenter_id).await,
            row.vm_count,
            "case {case:?}: the vCenter's entitlements must be untouched"
        );
        let vcenter_before = stored_connector(&router, case, &environment, &vcenter_id).await;

        // The complement: the vCenter connector's OWN delete is still refused while
        // those entitlements are live, so the gate is scoped, not switched off.
        let (status, body) = delete_connector(&router, &environment, &vcenter_id).await;
        assert_eq!(
            status, 400,
            "case {case:?}: deleting the vCenter connector expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            error_type(&body).rsplit(['#', '/']).next().unwrap_or(""),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {}",
            error_type(&body)
        );
        assert_eq!(
            body["fieldList"][0]["name"],
            json!("connectorId"),
            "case {case:?}: the refusal must name the member it refuses, got {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert!(
            message.contains(&row.vm_count.to_string()) && message.contains("DeleteEntitlement"),
            "case {case:?}: the message must count the entitlements in the way and say how \
             to remove them, got {message:?}"
        );
        assert_eq!(
            stored_connector(&router, case, &environment, &vcenter_id).await,
            vcenter_before,
            "case {case:?}: the refused delete must change nothing about the vCenter connector"
        );

        // And once they are removed the way the doc sentence says, it is accepted.
        delete_entitlements(&router, case, &environment, &vcenter_id, &vm_ids).await;
        let (status, body) = delete_connector(&router, &environment, &vcenter_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: with the entitlements removed the vCenter delete expected 200, \
             got {status} {body}"
        );
        assert_eq!(
            body["connector"]["state"],
            json!("DELETING"),
            "case {case:?}: the accepted delete must start the teardown, got {body}"
        );
    }
}

#[tokio::test]
async fn a_sharing_connector_is_deletable_after_the_vcenter_connector_has_gone() {
    // The dead end the scoped gate closes: the vCenter connector reaches its terminal
    // state with its entitlements still live — the records the store keeps under the
    // appliance name — and a connector of another type for that same name must still be
    // deletable, since no entitlement was ever created through it.
    let router = emulator();
    let case = "a sharing connector outliving the vCenter connector";
    let environment = create_settled(&router, None).await;
    let vcenter = create_connector(
        &router,
        case,
        &environment,
        VCENTER,
        VCENTER_FQDN,
        SECRET_ARN,
    )
    .await;
    let vcenter_id = connector_id_of(case, &vcenter);
    create_entitlements(
        &router,
        case,
        &environment,
        &vcenter_id,
        &["vm-1".to_string(), "vm-2".to_string()],
    )
    .await;
    let sharing = create_connector(
        &router,
        case,
        &environment,
        "SDDC_MANAGER",
        VCENTER_FQDN,
        SECRET_NAME,
    )
    .await;
    let sharing_id = connector_id_of(case, &sharing);
    settle(&router);

    // Only the store can get the vCenter connector there, because the rule under test is
    // what refuses the delete that would otherwise do it.
    {
        let store = evs::state::service_state(&*router.engine)
            .expect("the in-memory engine carries this service's store");
        let mut store = store.lock();
        let environment = store
            .environments
            .get_mut(&environment)
            .expect("the store holds the environment under test");
        let connector = environment
            .connectors
            .get_mut(&vcenter_id)
            .expect("the environment holds the vCenter connector under test");
        connector.state = evs::state::CONNECTOR_DELETED.to_string();
        connector.pending = None;
    }

    let (status, body) = delete_connector(&router, &environment, &sharing_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: deleting the sharing connector expected 200, got {status} {body}"
    );
    settle(&router);
    let settled = stored_connector(&router, case, &environment, &sharing_id).await;
    assert_eq!(
        settled["state"],
        json!("DELETED"),
        "case {case:?}: the sharing connector must reach DELETED, got {settled}"
    );
}
