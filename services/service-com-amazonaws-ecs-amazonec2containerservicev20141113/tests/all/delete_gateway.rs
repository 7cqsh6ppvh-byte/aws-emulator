// SPDX-License-Identifier: CC0-1.0

//! `DeleteGateway`, driven end to end over HTTP: the delete of ONE gateway of this account, and
//! what the reads beside it answer about a gateway it removed.
//!
//! The rules under test, each asserted over a table that spans its class rather than over the
//! one request that exposed it:
//!
//! 1. "DeleteGateway is a synchronous operation. After you delete a gateway, subsequent
//!    requests for it return a GatewayNotFoundException" — so the delete answers HTTP 200 with
//!    the gateway's own ARN and name and the status a carried-out delete leaves ("After a
//!    successful delete, the status is DELETED"), and the gateway is GONE when the call
//!    answers: `DescribeGateway` of either of the two forms that name it is refused the one
//!    sentence this surface publishes for a gateway it will not act on, `ListGateways` stops
//!    reporting it (unfiltered, filtered by its
//!    name, and filtered by every status the enum publishes), a repeat of the delete answers
//!    the same missing-gateway class, and the name it held is free for a new gateway.
//! 2. The delete acts on the ONE gateway the request names and on no other: the gateways
//!    beside it are reported exactly as they were.
//! 3. A delete the service will not carry out removes nothing: "Before you can delete a
//!    gateway, deletion protection must be disabled", so a gateway whose own
//!    `deletionProtection` is on is refused as the client action it is, and a reference this
//!    account resolves no gateway of its own for — or one whose ARN names another Region or
//!    account — is refused for what it is; after every one of them the gateway is still there,
//!    still `ACTIVE`, and still listed.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so nothing reaches into the state struct and a response that is not computed
//! from persisted state cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{answered, list, ok, refusal, service, string, ACCOUNT, SIGNED_REGION};
use crate::express_gateway_services::infrastructure_role;

/// `GatewayStatus` of a gateway a create left — `CreateGateway`: "the gateway is returned with
/// a status of ACTIVE".
const ACTIVE: &str = "ACTIVE";

/// `GatewayStatus` a carried-out delete reports — `DeleteGatewayResponse$status`: "After a
/// successful delete, the status is DELETED."
const DELETED: &str = "DELETED";

/// Every value `GatewayStatus` publishes
/// (`smithy_query(query="shape",shape="GatewayStatus")` -> ACTIVE, UPDATE_IN_PROGRESS,
/// UPDATE_COMPLETE, UPDATE_FAILED, DELETED), so the listing is asked for the deleted gateway
/// under each of them and not only under the one it was in.
const EVERY_STATUS: [&str; 5] = [
    "ACTIVE",
    "UPDATE_IN_PROGRESS",
    "UPDATE_COMPLETE",
    "UPDATE_FAILED",
    "DELETED",
];

/// The error code a missing gateway earns from the DELETE that could not act on it.
const GATEWAY_NOT_FOUND_CODE: &str = "GatewayNotFoundException";

/// The sentence the DELETE of a gateway this account deleted is refused with: the fixed text
/// with the identifier the request addressed after it.
fn delete_not_found(reference: &str) -> String {
    format!("Gateway not found: {reference}")
}

/// The error code a parameter this call cannot act on earns.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The error code a client action this service will not carry out earns.
const CLIENT_EXCEPTION: &str = "ClientException";

/// The error code a gateway reference this account resolves nothing for earns.
const ACCESS_DENIED_CODE: &str = "AccessDeniedException";

/// The sentence a gateway reference this account resolves nothing for is refused with.
const REFERENCE_DENIED: &str = "You are not authorized to perform this operation on the \
                                specified gateway, or it does not exist.";

/// The sentence a delete of a gateway whose deletion protection is still on is refused with.
const DELETION_PROTECTED: &str = "Gateway has deletion protection enabled. Disable it before \
                                  deleting.";

/// How long a gateway name may be — `CreateGatewayRequest$name`: "The name must be unique
/// within your account and can be up to 255 characters."
const MAX_NAME_LENGTH: usize = 255;

/// The ARN a gateway of `name` carries, as a client builds one to address it by.
fn gateway_arn(name: &str) -> String {
    format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:gateway/{name}")
}

/// Create one gateway of `name`, stating `deletion_protection` when the row names one.
async fn create_gateway(
    router: &MultiServiceRouter,
    name: &str,
    deletion_protection: Option<bool>,
    case: &str,
) {
    let mut request = json!({
        "name": name,
        "infrastructureRoleArn": infrastructure_role(),
        "configuration": { "hostSharedAlb": {} },
    });
    if let Some(protection) = deletion_protection {
        request["deletionProtection"] = json!(protection);
    }
    ok(router, "CreateGateway", request, case).await;
}

/// Every gateway name `request` selects, in the order the listing reported them.
async fn listed_names(router: &MultiServiceRouter, request: Value, case: &str) -> Vec<String> {
    let body = ok(router, "ListGateways", request, case).await;
    list(&body, "gateways", case)
        .iter()
        .map(|gateway| string(gateway, "name", case))
        .collect()
}

/// The `status` `DescribeGateway` reports for `reference`, and `None` when the read refuses the
/// reference instead — so a case can assert either without panicking on the other.
///
/// A read that resolves no gateway publishes the ONE sentence this surface has for a gateway it
/// will not act on, whichever provenance the identifier has; the DELETE is what tells a gateway
/// this account deleted from one it never held.
async fn described_status(
    router: &MultiServiceRouter,
    reference: &str,
    case: &str,
) -> Option<String> {
    let (status, body) = answered(router, "DescribeGateway", json!({ "gateway": reference })).await;
    if status == 200 {
        return Some(string(&body["gateway"], "status", case));
    }
    assert_eq!(
        (
            body["__type"].as_str().unwrap_or_default(),
            body["message"].as_str().unwrap_or_default()
        ),
        (ACCESS_DENIED_CODE, REFERENCE_DENIED),
        "case {case:?}: expected the conflated refusal from the read, got {status} with {body}"
    );
    None
}

/// One row of the delete table: which of the two documented forms the request names the gateway
/// by, and the name of the gateway it deletes.
type DeleteRow = (&'static str, String, bool);

#[tokio::test]
async fn a_delete_removes_the_gateway_it_names_in_the_call_that_answers() {
    // The rows differ along what the rule generalises over: the FORM the request names the
    // gateway by (its name, its ARN) and the shape of that name (plain, the hyphen and
    // underscore the name rule admits, one at the published length bound, digits alone).
    let rows: [DeleteRow; 4] = [
        ("by name", "edge".to_string(), false),
        ("by ARN", "store_front-1".to_string(), true),
        ("a name at the published length bound", "g".repeat(MAX_NAME_LENGTH), false),
        ("a name of digits alone", "20261130".to_string(), true),
    ];

    for (case, name, by_arn) in rows {
        let router = service();
        // A second gateway, so the delete below is shown to act on the one it names alone.
        const BYSTANDER: &str = "left-alone";
        create_gateway(&router, &name, Some(false), case).await;
        create_gateway(&router, BYSTANDER, Some(false), case).await;
        let reference = if by_arn {
            gateway_arn(&name)
        } else {
            name.clone()
        };

        let deleted = ok(
            &router,
            "DeleteGateway",
            json!({ "gateway": reference }),
            case,
        )
        .await;
        assert_eq!(
            string(&deleted, "gatewayArn", case),
            gateway_arn(&name),
            "case {case:?}: expected the deleted gateway's own ARN, got {deleted}"
        );
        assert_eq!(
            string(&deleted, "name", case),
            name,
            "case {case:?}: expected the deleted gateway's own name, got {deleted}"
        );
        assert_eq!(
            string(&deleted, "status", case),
            DELETED,
            "case {case:?}: expected a carried-out delete to report {DELETED}, got {deleted}"
        );

        // "After you delete a gateway, subsequent requests for it return a
        // GatewayNotFoundException" — whichever of the two forms names it, and however often.
        for reference in [name.clone(), gateway_arn(&name)] {
            assert_eq!(
                described_status(&router, &reference, case).await,
                None,
                "case {case:?}: expected the deleted gateway to be gone, read by {reference:?}"
            );
            let (code, message) = refusal(
                &router,
                "DeleteGateway",
                json!({ "gateway": reference }),
                case,
            )
            .await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (
                    GATEWAY_NOT_FOUND_CODE,
                    delete_not_found(&reference).as_str()
                ),
                "case {case:?}: expected a repeat of the delete to find nothing, got {code} with \
                 {message:?}"
            );
        }

        // And no listing reports it any more: not the unfiltered one, not one filtered by its
        // own name, and not one filtered by any status the enum publishes.
        assert_eq!(
            listed_names(&router, json!({}), case).await,
            vec![BYSTANDER.to_string()],
            "case {case:?}: expected only the gateway the delete did not name to be listed"
        );
        assert!(
            listed_names(&router, json!({ "names": [name.clone()] }), case)
                .await
                .is_empty(),
            "case {case:?}: expected the deleted gateway's name to select nothing"
        );
        for status in EVERY_STATUS {
            assert!(
                !listed_names(&router, json!({ "status": [status] }), case)
                    .await
                    .contains(&name),
                "case {case:?}: expected the deleted gateway to be out of the {status} listing"
            );
        }

        // The gateway beside it is untouched, and the name the delete freed takes a new
        // gateway: the record went rather than being hidden from one read.
        assert_eq!(
            described_status(&router, BYSTANDER, case).await,
            Some(ACTIVE.to_string()),
            "case {case:?}: expected the gateway the delete did not name to stand"
        );
        create_gateway(&router, &name, Some(false), case).await;
        assert_eq!(
            described_status(&router, &name, case).await,
            Some(ACTIVE.to_string()),
            "case {case:?}: expected the freed name to take a new gateway"
        );
    }
}

/// One row of the refusal table: what the request names, the error code and the sentence it
/// earns, and whether the gateway the case created is protected.
struct RefusalRow {
    case: &'static str,
    /// What the `gateway` member carries, built from the name of the gateway the row created.
    reference: Box<dyn Fn(&str) -> String>,
    deletion_protection: Option<bool>,
    code: &'static str,
    message: &'static str,
}
#[tokio::test]
async fn a_delete_the_service_will_not_carry_out_removes_nothing() {
    const NAME: &str = "edge";
    // The rows differ along WHY the delete is refused: the gateway's deletion protection (left
    // to its documented default of true, and asked for explicitly), and a reference that names
    // no gateway of this account — a name nothing was created under, and the gateway's own ARN
    // with the Region and then the account swapped, each of which identifies another account's
    // or Region's gateway.
    let rows = [
        RefusalRow {
            case: "deletion protection left to its documented default",
            reference: Box::new(|name| name.to_string()),
            deletion_protection: None,
            code: CLIENT_EXCEPTION,
            message: DELETION_PROTECTED,
        },
        RefusalRow {
            case: "deletion protection asked for explicitly",
            reference: Box::new(|name| name.to_string()),
            deletion_protection: Some(true),
            code: CLIENT_EXCEPTION,
            message: DELETION_PROTECTED,
        },
        RefusalRow {
            case: "a protected gateway named by its ARN",
            reference: Box::new(gateway_arn),
            deletion_protection: Some(true),
            code: CLIENT_EXCEPTION,
            message: DELETION_PROTECTED,
        },
        RefusalRow {
            case: "a name this account holds no gateway under",
            reference: Box::new(|_| "nothing-holds-this".to_string()),
            deletion_protection: Some(false),
            code: ACCESS_DENIED_CODE,
            message: REFERENCE_DENIED,
        },
        RefusalRow {
            case: "an ARN naming another Region's gateway",
            reference: Box::new(|name| format!("arn:aws:ecs:eu-west-1:{ACCOUNT}:gateway/{name}")),
            deletion_protection: Some(false),
            code: INVALID_PARAMETER,
            message: "Invalid Region in ARN",
        },
        RefusalRow {
            case: "an ARN naming another account's gateway",
            reference: Box::new(|name| {
                format!("arn:aws:ecs:{SIGNED_REGION}:210987654321:gateway/{name}")
            }),
            deletion_protection: Some(false),
            code: INVALID_PARAMETER,
            message: "AccountIDs mismatch",
        },
    ];

    for row in rows {
        let case = row.case;
        let router = service();
        create_gateway(&router, NAME, row.deletion_protection, case).await;

        let (code, message) = refusal(
            &router,
            "DeleteGateway",
            json!({ "gateway": (row.reference)(NAME) }),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (row.code, row.message),
            "case {case:?}: expected {} with {:?}, got {code} with {message:?}",
            row.code,
            row.message
        );

        // Nothing was removed: the gateway is still there, still ACTIVE, and still listed.
        assert_eq!(
            described_status(&router, NAME, case).await,
            Some(ACTIVE.to_string()),
            "case {case:?}: expected the refused delete to have left the gateway alone"
        );
        assert_eq!(
            listed_names(&router, json!({}), case).await,
            vec![NAME.to_string()],
            "case {case:?}: expected the refused delete to leave the listing as it was"
        );
    }
}
