// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the responsibility-transfer invitation slice:
//! `InviteOrganizationToTransferResponsibility` and `DescribeResponsibilityTransfer`.
//!
//! The rule: a responsibility transfer is state THIS control plane records. The invitation
//! that asks another organization's management account to designate this account with the
//! specified responsibilities for their organization records the transfer it answers
//! with — inbound, because this organization is the one that will manage those
//! responsibilities ("transfers that allow you to manage the specified responsibilities
//! for another organization", `ListInboundResponsibilityTransfers`) — in the handshake
//! state the recipient has not answered yet, and that stored record is what every read of
//! the transfer answers from. An invitation the operation refuses records nothing, so the
//! party it named is still free to be invited.
//!
//! Every case drives the real wire path — `POST /` with
//! `X-Amz-Target: AWSOrganizationsV20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched through the same router the emulator boots — through
//! `organization_hierarchy_lifecycle`'s harness, so these assertions are about the same
//! deserialize → handle → serialize walk a client drives.
//!
//! Asserted over sets rather than over one call: the invited party named by account id and
//! by email address, the transfer's name at both ends of `ResponsibilityTransferName`'s
//! published `@length`, the notes and tags a request may carry, several start instants, and
//! the whole catalogue of refusals the operation declares for its input and for the state
//! it needs — each refusal followed by the invitation that proves nothing was recorded.

use serde_json::{json, Value};
use service_com_amazonaws_organizations_awsorganizationsv20161128::state::{
    NOT_IN_USE_MESSAGE, RESPONSIBILITY_TRANSFER_NOT_FOUND_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::organization_hierarchy_lifecycle::{
    account_id, call, matches_id, mounted_router, standalone_router,
};

/// The one value `ResponsibilityTransferType` admits (`smithy_query(query="shape",
/// shape="ResponsibilityTransferType")`), spelled out here rather than imported so a wrong
/// value in the implementation cannot make this suite pass.
const TRANSFER_TYPE: &str = "BILLING";

/// The `HandshakeState` of an invitation awaiting its recipient, the `ActionType` it
/// carries and the `ResponsibilityTransferStatus` of the transfer it arranges
/// (`smithy_query(query="shape",
/// shape="HandshakeState,ActionType,ResponsibilityTransferStatus")`).
const HANDSHAKE_STATE_REQUESTED: &str = "REQUESTED";
const HANDSHAKE_ACTION: &str = "TRANSFER_RESPONSIBILITY";
const TRANSFER_STATUS_REQUESTED: &str = "REQUESTED";

/// The `HandshakeResourceType` that names the transfer a handshake arranges: how a client
/// learns, from the invitation's own answer, which transfer it created.
const RESPONSIBILITY_TRANSFER_RESOURCE: &str = "RESPONSIBILITY_TRANSFER";

/// `ResponsibilityTransferName`'s published `@length`
/// (`smithy_query(query="operation",
/// operation="InviteOrganizationToTransferResponsibility")`).
const TRANSFER_NAME_MIN: usize = 1;
const TRANSFER_NAME_MAX: usize = 128;

/// A `ResponsibilityTransferName` of exactly `length` characters, inside the member's
/// published pattern `^[ -~]+$`.
fn name_of_length(length: usize) -> String {
    "T".repeat(length)
}

/// Create the organization every case below needs, and answer its id.
async fn create_organization(router: &MultiServiceRouter) -> String {
    let created = call(router, "CreateOrganization", &json!({})).await;
    assert_eq!(
        created.status, 200,
        "setup CreateOrganization: expected 200, got {} with {:?}",
        created.status, created.body
    );
    created.string(&["Organization", "Id"], "setup CreateOrganization")
}

/// One invitation request, with the members this suite varies.
fn invitation(party_id: &str, party_type: &str, name: &str, start: i64, extra: Value) -> Value {
    let mut body = json!({
        "Type": TRANSFER_TYPE,
        "Target": {"Id": party_id, "Type": party_type},
        "SourceName": name,
        "StartTimestamp": start,
    });
    for (member, value) in extra.as_object().cloned().unwrap_or_default() {
        body[member] = value;
    }
    body
}

/// The `Resources` entry of `resource_type` in a handshake answer.
fn handshake_resource(handshake: &Value, resource_type: &str) -> Option<String> {
    handshake["Resources"]
        .as_array()?
        .iter()
        .find(|resource| resource["Type"].as_str() == Some(resource_type))
        .and_then(|resource| resource["Value"].as_str())
        .map(str::to_string)
}

/// RULE: the invitation RECORDS the transfer it answers with, and the read of that
/// transfer reports the stored record — the ARN its modelled pattern spells, the name the
/// request assigned, this organization as the participant that manages the
/// responsibilities, the invited party as the one that allows them, the start instant the
/// request asked for, and the handshake that is still awaiting an answer.
#[tokio::test]
async fn an_invitation_records_the_transfer_every_read_then_answers_from() {
    let router = mounted_router();
    let organization = create_organization(&router).await;

    // The rows span what the rule generalises over: how the party is named, the name
    // assigned to the transfer (both published bounds), the optional members the request
    // carries, and the instant the transfer starts at.
    let rows: Vec<(&str, &str, &str, String, i64, Value)> = vec![
        (
            "a party named by account id",
            "111122223333",
            "ACCOUNT",
            "CustomerOne".to_string(),
            1_800_000_000,
            json!({}),
        ),
        (
            "a party named by account id, with notes and tags",
            "444455556666",
            "ACCOUNT",
            name_of_length(TRANSFER_NAME_MAX),
            1_900_000_000,
            json!({
                "Notes": "the provider takes billing over",
                "Tags": [{"Key": "customer", "Value": "two"}],
            }),
        ),
        (
            "a party named by email address",
            "payer@example.com",
            "EMAIL",
            name_of_length(TRANSFER_NAME_MIN),
            2_000_000_000,
            json!({}),
        ),
        (
            "a party named by an address on a multi-label domain",
            "billing+payer@mail.example.co.uk",
            "EMAIL",
            "MultiLabelDomain".to_string(),
            2_100_000_000,
            json!({}),
        ),
    ];

    let mut minted: Vec<String> = Vec::new();
    for (case, party_id, party_type, name, start, extra) in rows {
        let answer = call(
            &router,
            "InviteOrganizationToTransferResponsibility",
            &invitation(party_id, party_type, &name, start, extra),
        )
        .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the invitation to be served, got {} with {:?}",
            answer.status, answer.body
        );
        let handshake = answer.body["Handshake"].clone();
        let handshake_id = answer.string(&["Handshake", "Id"], case);
        assert!(
            matches_id(&handshake_id, "h-", 8, 32),
            "case {case:?}: expected a handshake id matching ^h-[0-9a-z]{{8,32}}$, got \
             {handshake_id:?}"
        );
        assert_eq!(
            handshake["Arn"].as_str(),
            Some(
                format!(
                    "arn:aws:organizations::{}:handshake/{organization}/transfer_responsibility/{handshake_id}",
                    account_id()
                )
                .as_str()
            ),
            "case {case:?}: expected the ARN HandshakeArn's pattern spells, got {handshake}"
        );
        assert_eq!(
            (handshake["State"].as_str(), handshake["Action"].as_str()),
            (Some(HANDSHAKE_STATE_REQUESTED), Some(HANDSHAKE_ACTION)),
            "case {case:?}: an invitation awaits the recipient's answer, got {handshake}"
        );
        let requested = handshake["RequestedTimestamp"].as_f64();
        let expires = handshake["ExpirationTimestamp"].as_f64();
        assert!(
            requested.is_some_and(|at| at > 0.0)
                && expires.zip(requested).is_some_and(|(end, at)| end > at),
            "case {case:?}: a handshake awaiting an answer expires after it was requested, \
             got {handshake}"
        );
        let parties: Vec<(&str, &str)> = handshake["Parties"]
            .as_array()
            .map(|parties| {
                parties
                    .iter()
                    .map(|party| {
                        (
                            party["Id"].as_str().unwrap_or_default(),
                            party["Type"].as_str().unwrap_or_default(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert!(
            parties.contains(&(organization.as_str(), "ORGANIZATION"))
                && parties.contains(&(party_id, party_type)),
            "case {case:?}: expected the inviting organization and the invited party, got \
             {parties:?}"
        );

        // The transfer the handshake arranges, read back through this service's own read.
        let transfer_id = handshake_resource(&handshake, RESPONSIBILITY_TRANSFER_RESOURCE)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the handshake names its transfer, got {handshake}")
            });
        assert!(
            matches_id(&transfer_id, "rt-", 8, 32),
            "case {case:?}: expected a transfer id matching ^rt-[0-9a-z]{{8,32}}$, got \
             {transfer_id:?}"
        );
        assert!(
            !minted.contains(&transfer_id),
            "case {case:?}: every invitation records its own transfer, got {transfer_id:?} \
             among {minted:?}"
        );
        minted.push(transfer_id.clone());

        let described = call(
            &router,
            "DescribeResponsibilityTransfer",
            &json!({"Id": transfer_id}),
        )
        .await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: expected the recorded transfer to be described, got {} with {:?}",
            described.status, described.body
        );
        let transfer = described.body["ResponsibilityTransfer"].clone();
        assert_eq!(
            (
                transfer["Id"].as_str(),
                transfer["Arn"].as_str(),
                transfer["Name"].as_str(),
                transfer["Type"].as_str(),
                transfer["Status"].as_str(),
                transfer["ActiveHandshakeId"].as_str(),
            ),
            (
                Some(transfer_id.as_str()),
                Some(
                    format!(
                        "arn:aws:organizations::{}:transfer/{organization}/billing/inbound/{transfer_id}",
                        account_id()
                    )
                    .as_str()
                ),
                Some(name.as_str()),
                Some(TRANSFER_TYPE),
                Some(TRANSFER_STATUS_REQUESTED),
                Some(handshake_id.as_str()),
            ),
            "case {case:?}: expected the transfer the invitation recorded, got {transfer}"
        );
        assert_eq!(
            transfer["StartTimestamp"].as_f64(),
            Some(start as f64),
            "case {case:?}: expected the start instant the request asked for, got {transfer}"
        );
        assert_eq!(
            transfer["Target"]["ManagementAccountId"].as_str(),
            Some(account_id()),
            "case {case:?}: this organization manages the responsibilities, got {transfer}"
        );
        let source = if party_type == "EMAIL" {
            (
                transfer["Source"]["ManagementAccountEmail"].as_str(),
                transfer["Source"]["ManagementAccountId"].as_str(),
            )
        } else {
            (
                transfer["Source"]["ManagementAccountId"].as_str(),
                transfer["Source"]["ManagementAccountEmail"].as_str(),
            )
        };
        assert_eq!(
            source,
            (Some(party_id), None),
            "case {case:?}: the invited party is the source, and what it did not name stays \
             absent, got {transfer}"
        );
        assert!(
            transfer["EndTimestamp"].is_null(),
            "case {case:?}: nothing has ended this transfer, got {transfer}"
        );

        // A read must not change what the next caller sees.
        let again = call(
            &router,
            "DescribeResponsibilityTransfer",
            &json!({"Id": transfer_id}),
        )
        .await;
        assert_eq!(
            (again.status, &again.body),
            (described.status, &described.body),
            "case {case:?}: a second read must answer the same, got {:?}",
            again.body
        );
    }

    // And every earlier transfer is still readable after the later invitations: an
    // invitation records its own transfer and touches no other.
    for transfer_id in &minted {
        let described = call(
            &router,
            "DescribeResponsibilityTransfer",
            &json!({"Id": transfer_id}),
        )
        .await;
        assert_eq!(
            described.status, 200,
            "case {transfer_id:?}: every recorded transfer stays readable, got {} with {:?}",
            described.status, described.body
        );
    }
}

/// RULE: both operations of the slice are the organization MANAGEMENT account's, so each
/// is refused the modelled `AWSOrganizationsNotInUseException` while the calling account
/// belongs to no organization at all — and a create is what establishes the organization it
/// manages. (The refusal a caller that belongs to an organization it does NOT manage gets
/// is the modelled `AccessDeniedException`, asserted over every operation of that class by
/// the `management_account_only_refusals` suite.)
#[tokio::test]
async fn the_slice_is_refused_while_the_account_is_in_no_organization() {
    let router = standalone_router();
    let rows: Vec<(&str, Value)> = vec![
        (
            "InviteOrganizationToTransferResponsibility",
            invitation(
                "111122223333",
                "ACCOUNT",
                "NoOrganizationYet",
                1_800_000_000,
                json!({}),
            ),
        ),
        (
            "DescribeResponsibilityTransfer",
            json!({"Id": "rt-aaaaaaaa"}),
        ),
    ];
    for (operation, body) in rows {
        // Twice: a refusal is not a one-shot a repeat turns into a 200.
        for attempt in 1..=2 {
            let answer = call(&router, operation, &body).await;
            assert_eq!(
                answer.status, 404,
                "case {operation:?} (attempt {attempt}): expected HTTP 404, got {} with {:?}",
                answer.status, answer.body
            );
            assert!(
                answer.is("AWSOrganizationsNotInUseException"),
                "case {operation:?} (attempt {attempt}): expected the modelled not-in-use \
                 failure, got {:?}",
                answer.body
            );
            assert_eq!(
                answer.body["Message"].as_str(),
                Some(NOT_IN_USE_MESSAGE),
                "case {operation:?} (attempt {attempt}): expected the error's own fixed \
                 sentence, got {:?}",
                answer.body
            );
        }
    }
}

/// RULE: a transfer exists only where this organization has a record of it, so an id no
/// invitation minted is the modelled `ResponsibilityTransferNotFoundException` — whatever
/// `ResponsibilityTransferId`'s pattern admits.
#[tokio::test]
async fn an_id_no_invitation_minted_is_not_found() {
    let router = mounted_router();
    create_organization(&router).await;

    // One real transfer, so the rows differ from a transfer that exists only in the id.
    let invited = call(
        &router,
        "InviteOrganizationToTransferResponsibility",
        &invitation(
            "111122223333",
            "ACCOUNT",
            "TheRealCustomer",
            1_800_000_000,
            json!({}),
        ),
    )
    .await;
    assert_eq!(
        invited.status, 200,
        "setup: expected the invitation to be served, got {} with {:?}",
        invited.status, invited.body
    );
    let held = handshake_resource(&invited.body["Handshake"], RESPONSIBILITY_TRANSFER_RESOURCE)
        .expect("the handshake names its transfer");

    // Each row is well formed for the member's pattern (`^rt-[0-9a-z]{8,32}$`) and names
    // no transfer of this organization: the shortest and the longest id the pattern
    // admits, and one a digit away from the held transfer.
    let mut near = held.clone();
    near.pop();
    near.push(if held.ends_with('z') { 'y' } else { 'z' });
    for candidate in [
        "rt-aaaaaaaa".to_string(),
        format!("rt-{}", "b".repeat(32)),
        near,
    ] {
        let answer = call(
            &router,
            "DescribeResponsibilityTransfer",
            &json!({"Id": candidate}),
        )
        .await;
        assert_eq!(
            answer.status, 404,
            "case {candidate:?}: expected HTTP 404, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            answer.is("ResponsibilityTransferNotFoundException"),
            "case {candidate:?}: expected the modelled not-found failure, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["Message"].as_str(),
            Some(RESPONSIBILITY_TRANSFER_NOT_FOUND_MESSAGE),
            "case {candidate:?}: expected the error's own fixed sentence, got {:?}",
            answer.body
        );
    }

    // The transfer that IS recorded is still the one read, after every miss.
    let described = call(
        &router,
        "DescribeResponsibilityTransfer",
        &json!({"Id": held}),
    )
    .await;
    assert_eq!(
        described.status, 200,
        "case \"the held transfer after every miss\": expected 200, got {} with {:?}",
        described.status, described.body
    );
}

/// RULE: an invitation the operation refuses records NOTHING — neither a transfer nor a
/// handshake — so the party it named is still free to be invited, and the duplicate rule
/// fires only for a party that really holds one.
#[tokio::test]
async fn a_refused_invitation_records_neither_transfer_nor_handshake() {
    let router = mounted_router();
    create_organization(&router).await;
    // The management account's own email, read off the organization's record rather than
    // spelled here, so the row below names the address this service itself reports.
    let described = call(&router, "DescribeOrganization", &json!({})).await;
    let own_email = described.string(
        &["Organization", "MasterAccountEmail"],
        "setup DescribeOrganization",
    );

    // (case, request, HTTP status, modelled failure, the reason it carries)
    let rows: Vec<(&str, Value, u16, &str, &str)> = vec![
        (
            "a target party type that is a response value alone",
            invitation(
                "o-aaaaaaaaaa",
                "ORGANIZATION",
                "BadPartyType",
                1_800_000_000,
                json!({}),
            ),
            400,
            "InvalidInputException",
            "INVALID_PARTY_TYPE_TARGET",
        ),
        (
            "an account party whose id is not an account id",
            invitation("12345", "ACCOUNT", "BadAccountId", 1_800_000_000, json!({})),
            400,
            "InvalidInputException",
            "INVALID_PATTERN_TARGET_ID",
        ),
        (
            "an email party whose id is not an address",
            invitation(
                "not-an-address",
                "EMAIL",
                "BadAddress",
                1_800_000_000,
                json!({}),
            ),
            400,
            "InvalidInputException",
            "INVALID_EMAIL_ADDRESS_TARGET",
        ),
        (
            "an email party whose id carries no domain label",
            invitation("payer@example", "EMAIL", "NoLabel", 1_800_000_000, json!({})),
            400,
            "InvalidInputException",
            "INVALID_EMAIL_ADDRESS_TARGET",
        ),
        (
            "the caller's own management account as the target",
            invitation(account_id(), "ACCOUNT", "Ourselves", 1_800_000_000, json!({})),
            409,
            "HandshakeConstraintViolationException",
            "SOURCE_AND_TARGET_CANNOT_MATCH",
        ),
        (
            "the caller's own management account named by email",
            invitation(
                &own_email,
                "EMAIL",
                "OurselvesByEmail",
                1_800_000_000,
                json!({}),
            ),
            409,
            "HandshakeConstraintViolationException",
            "SOURCE_AND_TARGET_CANNOT_MATCH",
        ),
    ];

    for (case, body, status, failure, reason) in rows {
        let answer = call(
            &router,
            "InviteOrganizationToTransferResponsibility",
            &body,
        )
        .await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected HTTP {status}, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            answer.is(failure),
            "case {case:?}: expected the modelled {failure}, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["Reason"].as_str(),
            Some(reason),
            "case {case:?}: expected the reason {reason}, got {:?}",
            answer.body
        );
    }

    // A party that nothing recorded an invitation for is invitable, which is what shows
    // the refusals above wrote nothing: the first invitation is served...
    let served = call(
        &router,
        "InviteOrganizationToTransferResponsibility",
        &invitation(
            "777788889999",
            "ACCOUNT",
            "TheOnlyOne",
            1_800_000_000,
            json!({}),
        ),
    )
    .await;
    assert_eq!(
        served.status, 200,
        "case \"the first invitation to a party\": expected 200, got {} with {:?}",
        served.status, served.body
    );
    // ...and the second, to the same party, is the duplicate the model declares.
    let duplicate = call(
        &router,
        "InviteOrganizationToTransferResponsibility",
        &invitation(
            "777788889999",
            "ACCOUNT",
            "TheSecondOne",
            1_900_000_000,
            json!({}),
        ),
    )
    .await;
    assert_eq!(
        duplicate.status, 409,
        "case \"a second invitation to the same party\": expected HTTP 409, got {} with {:?}",
        duplicate.status, duplicate.body
    );
    assert!(
        duplicate.is("DuplicateHandshakeException"),
        "case \"a second invitation to the same party\": expected the modelled duplicate, got \
         {:?}",
        duplicate.body
    );
    // Another party, of the same form, is unaffected: the duplicate is about the TARGET.
    let other = call(
        &router,
        "InviteOrganizationToTransferResponsibility",
        &invitation(
            "777788889998",
            "ACCOUNT",
            "AnotherCustomer",
            1_800_000_000,
            json!({}),
        ),
    )
    .await;
    assert_eq!(
        other.status, 200,
        "case \"an invitation to another party\": expected 200, got {} with {:?}",
        other.status, other.body
    );
}
