// SPDX-License-Identifier: CC0-1.0

//! A billing transfer minted by AWS Organizations is the transfer Billing Conductor
//! resolves.
//!
//! RULE under test: a resource one control plane addresses and ANOTHER owns exists exactly
//! when the owning control plane records it, and is read from that store when the decision
//! is made. A responsibility transfer is an AWS Organizations resource — its ARN spells
//! the management account, the organization, the direction and the transfer id, and no
//! Billing Conductor request creates one — so an Organizations request that records a
//! transfer is what makes every Billing Conductor operation that addresses it resolve
//! that ARN, while an ARN no transfer of the organization is behind stays the modelled
//! not-found (HTTP 404 `ResourceNotFoundException` for the preference pair, the modelled
//! HTTP 400 `ValidationException` for the create that has no not-found of its own).
//!
//! Only a cross-service suite can pin this: the transfer is minted by Organizations'
//! `InviteOrganizationToTransferResponsibility` and read back through its own
//! `DescribeResponsibilityTransfer`, while the preference pair, the billing-group create
//! and the listing that reports a group's type are Billing Conductor's. Both services are
//! mounted on ONE engine, exactly as `core/router/src/lib.rs` mounts them, and every
//! assertion goes over the wire each service publishes (`awsJson1_1` with an
//! `X-Amz-Target` for Organizations, `restJson1` paths for Billing Conductor).
//!
//! The rows span what the rule generalises over: how the invited party is named (by
//! account id and by email address, at both published `Email` length bounds), the name
//! assigned to the transfer (at both ends of `ResponsibilityTransferName`'s published
//! `@length`), whether the invitation carried notes and tags, the instant the transfer
//! starts at, and — for the refusals — which segment of the ARN's identity is wrong (the
//! transfer id, the direction, the organization, the management account).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_organizations_awsorganizationsv20161128::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State as OrganizationsState;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for. Neither service's resources are
/// regional; a Region is needed only because the credential scope is what routes a
/// request.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix AWS Organizations routes on (that crate's `OPERATIONS.md`).
const ORGANIZATIONS_TARGET_PREFIX: &str = "AWSOrganizationsV20161128";

/// `ResponsibilityTransferName`'s published `@length`, from
/// `smithy_query(query="operation", operation="InviteOrganizationToTransferResponsibility")`.
const TRANSFER_NAME_MIN: usize = 1;
const TRANSFER_NAME_MAX: usize = 128;

/// `Email`'s published `@length` (`smithy_query(query="shape",
/// shape="TransferParticipant")`), which bounds the address an `EMAIL` party is named by.
const EMAIL_MIN: usize = 6;
const EMAIL_MAX: usize = 64;

/// The one value `ResponsibilityTransferType` admits (`smithy_query(query="shape",
/// shape="ResponsibilityTransferType")`), spelled out here rather than imported so a wrong
/// value in the implementation cannot make this suite pass.
const TRANSFER_TYPE: &str = "BILLING";

/// The `HandshakeState` and `ActionType` a transfer invitation's handshake carries, and
/// the `ResponsibilityTransferStatus` of the transfer it arranges, from
/// `smithy_query(query="shape", shape="HandshakeState,ActionType,ResponsibilityTransferStatus")`.
const HANDSHAKE_STATE_REQUESTED: &str = "REQUESTED";
const HANDSHAKE_ACTION: &str = "TRANSFER_RESPONSIBILITY";
const TRANSFER_STATUS_REQUESTED: &str = "REQUESTED";

/// The `HandshakeResourceType` that carries the transfer a handshake arranges — how a
/// client learns, from the invitation's own answer, which transfer it created.
const RESPONSIBILITY_TRANSFER_RESOURCE: &str = "RESPONSIBILITY_TRANSFER";

/// The `BillingGroupType` of a billing group that bills through a transfer relationship
/// (`smithy_query(query="shape", shape="BillingGroupType")`).
const TRANSFER_BILLING: &str = "TRANSFER_BILLING";

/// The account every emulated service presents, and so the management account of the
/// organization `CreateOrganization` creates.
fn account_id() -> &'static str {
    engine::emulator_account_id()
}

/// What one request answered: the HTTP status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code, taken off the `__type` both front ends carry, or the empty
    /// string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"]
            .as_str()
            .unwrap_or_default()
            .rsplit(['#', ':'])
            .next()
            .unwrap_or_default()
    }

    /// The status and the error code together, which is what a refused row asserts.
    fn refusal(&self) -> (u16, &str) {
        (self.status, self.error_code())
    }

    /// The `Reason` an Organizations refusal carries, or the empty string.
    fn reason(&self) -> &str {
        self.body["Reason"].as_str().unwrap_or_default()
    }
}

/// Billing Conductor and AWS Organizations on one engine.
struct Emulator {
    engine: Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    /// Both services mounted on one fresh engine, and nothing else: no request has been
    /// made yet, so this account is in no organization and owns no transfer.
    fn mounted() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These callers sign nothing, so they must not be refused for it; the credential
        // scope below is what routes each request and names its Region.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_billingconductor_awsbillingconductor::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { engine, router }
    }

    /// Dispatch `request` and read the answer off it.
    async fn dispatch(&self, called: &str, request: ::http::Request<Bytes>) -> Answer {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "case {called:?}: the answer is not JSON ({error}): {:?}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Answer { status, body }
    }

    /// One AWS Organizations `awsJson1_1` call, routed by its `X-Amz-Target`.
    async fn organizations(&self, operation: &str, body: &Value) -> Answer {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("organizations.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                format!("{ORGANIZATIONS_TARGET_PREFIX}.{operation}"),
            )
            .header("authorization", credential_scope("organizations"))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.dispatch(operation, request).await
    }

    /// One Billing Conductor `restJson1` call: the operation IS the path, and the method
    /// is the one the model binds to it.
    async fn billingconductor(&self, method: &str, path: &str, body: &Value) -> Answer {
        let request = ::http::Request::builder()
            .method(method)
            .uri(format!(
                "https://billingconductor.{REGION}.amazonaws.com{path}"
            ))
            .header("host", format!("billingconductor.{REGION}.amazonaws.com"))
            .header("content-type", "application/json")
            .header("authorization", credential_scope("billingconductor"))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.dispatch(&format!("{method} {path}"), request).await
    }

    /// Create the organization, which is what makes this account its management account —
    /// and so the payer account Billing Conductor's control plane is reserved to. Answers
    /// the organization's id.
    async fn create_organization(&self) -> String {
        let created = self.organizations("CreateOrganization", &json!({})).await;
        assert_eq!(
            created.status, 200,
            "setup CreateOrganization: expected 200, got {} with {}",
            created.status, created.body
        );
        created.body["Organization"]["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("CreateOrganization reports an Id, got {}", created.body))
            .to_string()
    }

    /// A pricing plan over the wire: an enabled preference and a billing group both name
    /// one.
    async fn create_pricing_plan(&self, name: &str) -> String {
        let created = self
            .billingconductor("POST", "/create-pricing-plan", &json!({"Name": name}))
            .await;
        assert_eq!(
            created.status, 200,
            "setup CreatePricingPlan {name}: expected 200, got {} with {}",
            created.status, created.body
        );
        created.body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("the created plan carries an Arn, got {}", created.body))
            .to_string()
    }

    /// How many responsibility transfers the Organizations store holds: the count a
    /// refused invitation must leave alone, read from the store the handlers themselves
    /// answer from, because this slice publishes no listing of them yet.
    fn recorded_transfers(&self) -> usize {
        self.engine
            .state::<OrganizationsState>()
            .lock()
            .responsibility_transfers
            .len()
    }
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in
/// [`REGION`] — the signal the router resolves a request's service from. The signature is
/// never checked: this suite runs with request authentication off.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// A `ResponsibilityTransferName` of exactly `length` characters, inside the member's
/// published pattern `^[ -~]+$`.
fn name_of_length(length: usize) -> String {
    "T".repeat(length)
}

/// An email address of exactly `length` characters, inside `Email`'s published pattern
/// `^[^\s@]+@[^\s@]+\.[^\s@]+$`: the domain keeps it an address, so only the length
/// varies.
fn address_of_length(length: usize) -> String {
    let domain = "@e.co";
    assert!(
        length > domain.len(),
        "case length {length}: an address needs a local part before {domain}"
    );
    format!("{}{domain}", "a".repeat(length - domain.len()))
}

/// A full `ResponsibilityTransferArn` out of the four segments that ARE a transfer's
/// identity, so a row can vary any one of them.
fn transfer_arn(management_account: &str, organization: &str, direction: &str, id: &str) -> String {
    format!(
        "arn:aws:organizations::{management_account}:transfer/{organization}/billing/{direction}/{id}"
    )
}

/// One invitation this suite drives: the case it stands for, the request, and the party
/// and name the records it writes must report.
struct Invitation {
    case: &'static str,
    party_id: String,
    party_type: &'static str,
    name: String,
    start_timestamp: i64,
    body: Value,
}

/// The invitations, spanning what the rule generalises over: the party kind and spelling,
/// the transfer's name at both published bounds, the notes and tags the request carried,
/// and the instant the transfer starts at.
fn invitations() -> Vec<Invitation> {
    let rows: Vec<(&'static str, String, &'static str, String, i64, Value)> = vec![
        (
            "a party named by account id",
            "111122223333".to_string(),
            "ACCOUNT",
            "CustomerOne".to_string(),
            1_800_000_000,
            json!({}),
        ),
        (
            "a party named by account id, with notes and tags",
            "444455556666".to_string(),
            "ACCOUNT",
            name_of_length(TRANSFER_NAME_MAX),
            1_900_000_000,
            json!({
                "Notes": "the managed service provider takes over billing",
                "Tags": [{"Key": "customer", "Value": "one"}],
            }),
        ),
        (
            "a party named by email address",
            "payer@example.com".to_string(),
            "EMAIL",
            name_of_length(TRANSFER_NAME_MIN),
            2_000_000_000,
            json!({}),
        ),
        (
            "a party named by an address at the shortest published length",
            address_of_length(EMAIL_MIN),
            "EMAIL",
            "ShortAddress".to_string(),
            2_100_000_000,
            json!({}),
        ),
        (
            "a party named by an address at the longest published length",
            address_of_length(EMAIL_MAX),
            "EMAIL",
            "LongAddress".to_string(),
            2_200_000_000,
            json!({}),
        ),
    ];
    rows.into_iter()
        .map(
            |(case, party_id, party_type, name, start_timestamp, extra)| {
                let mut body = json!({
                    "Type": TRANSFER_TYPE,
                    "Target": {"Id": party_id, "Type": party_type},
                    "SourceName": name,
                    "StartTimestamp": start_timestamp,
                });
                for (member, value) in extra.as_object().cloned().unwrap_or_default() {
                    body[member] = value;
                }
                Invitation {
                    case,
                    party_id,
                    party_type,
                    name,
                    start_timestamp,
                    body,
                }
            },
        )
        .collect()
}

/// The `Resources` value of `resource_type` in a handshake answer, or `None`.
fn handshake_resource(handshake: &Value, resource_type: &str) -> Option<String> {
    handshake["Resources"]
        .as_array()?
        .iter()
        .find(|resource| resource["Type"].as_str() == Some(resource_type))
        .and_then(|resource| resource["Value"].as_str())
        .map(str::to_string)
}

/// Whether `id` is of the form a pattern spells as `prefix` plus 8..32 lowercase
/// alphanumerics (`HandshakeId`'s `^h-[0-9a-z]{8,32}$`, `ResponsibilityTransferId`'s
/// `^rt-[0-9a-z]{8,32}$`).
fn is_minted_id(id: &str, prefix: &str) -> bool {
    let Some(body) = id.strip_prefix(prefix) else {
        return false;
    };
    (8..=32).contains(&body.len())
        && body
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

/// RULE: the Organizations request that invites another organization's management account
/// to designate this account with its billing responsibilities RECORDS the transfer, so
/// the transfer reads back through Organizations' own describe and every Billing Conductor
/// operation that addresses that ARN resolves it — the preference pair over its documented
/// "never set" answer and the set that follows, and the billing group that bills through
/// the transfer relationship, reported as a `TRANSFER_BILLING` group carrying the ARN.
#[tokio::test]
async fn a_transfer_minted_by_organizations_is_resolved_by_every_billing_conductor_reader() {
    let emulator = Emulator::mounted();
    let organization = emulator.create_organization().await;
    let plan = emulator.create_pricing_plan("TransferPlan").await;

    let mut seen: Vec<String> = Vec::new();
    for (index, invitation) in invitations().into_iter().enumerate() {
        let case = invitation.case;

        // Before the invitation nothing can resolve the transfer it is about to create,
        // because no transfer exists yet to resolve.
        let invited = emulator
            .organizations(
                "InviteOrganizationToTransferResponsibility",
                &invitation.body,
            )
            .await;
        assert_eq!(
            invited.status, 200,
            "case {case:?}: expected the invitation to be served, got {} with {}",
            invited.status, invited.body
        );
        let handshake = invited.body["Handshake"].clone();
        let handshake_id = handshake["Id"].as_str().unwrap_or_default().to_string();
        assert!(
            is_minted_id(&handshake_id, "h-"),
            "case {case:?}: expected a handshake id matching ^h-[0-9a-z]{{8,32}}$, got {:?}",
            handshake["Id"]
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
            "case {case:?}: expected the handshake ARN the model's pattern spells, got {handshake}"
        );
        assert_eq!(
            (
                handshake["State"].as_str(),
                handshake["Action"].as_str()
            ),
            (Some(HANDSHAKE_STATE_REQUESTED), Some(HANDSHAKE_ACTION)),
            "case {case:?}: an invitation awaits the recipient's answer, got {handshake}"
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
            parties.contains(&(organization.as_str(), "ORGANIZATION")),
            "case {case:?}: expected the inviting organization among the parties, got \
             {parties:?}"
        );
        assert!(
            parties.contains(&(invitation.party_id.as_str(), invitation.party_type)),
            "case {case:?}: expected the invited party among the parties, got {parties:?}"
        );

        // The transfer the handshake arranges, as the answer itself names it.
        let transfer_id = handshake_resource(&handshake, RESPONSIBILITY_TRANSFER_RESOURCE)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the handshake names the transfer it arranges, got {handshake}")
            });
        assert!(
            is_minted_id(&transfer_id, "rt-"),
            "case {case:?}: expected a transfer id matching ^rt-[0-9a-z]{{8,32}}$, got \
             {transfer_id:?}"
        );
        assert!(
            !seen.contains(&transfer_id),
            "case {case:?}: every invitation mints its own transfer, got {transfer_id:?} among \
             {seen:?}"
        );
        seen.push(transfer_id.clone());

        // Organizations' own describe reports the stored record...
        let described = emulator
            .organizations(
                "DescribeResponsibilityTransfer",
                &json!({"Id": transfer_id}),
            )
            .await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: expected the recorded transfer to be described, got {} with {}",
            described.status, described.body
        );
        let transfer = described.body["ResponsibilityTransfer"].clone();
        let expected_arn = transfer_arn(account_id(), &organization, "inbound", &transfer_id);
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
                Some(expected_arn.as_str()),
                Some(invitation.name.as_str()),
                Some(TRANSFER_TYPE),
                Some(TRANSFER_STATUS_REQUESTED),
                Some(handshake_id.as_str()),
            ),
            "case {case:?}: expected the transfer the invitation recorded, got {transfer}"
        );
        assert_eq!(
            transfer["StartTimestamp"].as_f64(),
            Some(invitation.start_timestamp as f64),
            "case {case:?}: expected the start instant the request asked for, got {transfer}"
        );
        assert_eq!(
            transfer["Target"]["ManagementAccountId"].as_str(),
            Some(account_id()),
            "case {case:?}: this organization manages the transferred responsibilities, got \
             {transfer}"
        );
        let source = if invitation.party_type == "EMAIL" {
            transfer["Source"]["ManagementAccountEmail"].as_str()
        } else {
            transfer["Source"]["ManagementAccountId"].as_str()
        };
        assert_eq!(
            source,
            Some(invitation.party_id.as_str()),
            "case {case:?}: expected the invited party as the transfer's source, got {transfer}"
        );
        assert!(
            transfer["EndTimestamp"].is_null(),
            "case {case:?}: nothing has ended this transfer, got {transfer}"
        );

        // ...and the same read twice reports the same thing: a describe writes nothing.
        let again = emulator
            .organizations(
                "DescribeResponsibilityTransfer",
                &json!({"Id": transfer_id}),
            )
            .await;
        assert_eq!(
            (again.status, &again.body),
            (described.status, &described.body),
            "case {case:?}: a second describe must report the same transfer, got {}",
            again.body
        );

        // Billing Conductor resolves the ARN: the documented answer for a transfer that
        // exists and whose preference was never set — disabled, no pricing plan, and NO
        // `LastModifiedTime` at all.
        let preference = emulator
            .billingconductor(
                "POST",
                "/get-billing-transfer-preference",
                &json!({"ResponsibilityTransferArn": expected_arn}),
            )
            .await;
        assert_eq!(
            preference.status, 200,
            "case {case:?}: expected the minted transfer to be resolved, got {} with {}",
            preference.status, preference.body
        );
        assert_eq!(
            (
                preference.body["ResponsibilityTransferArn"].as_str(),
                preference.body["AutoBillingTransferBillingGroupCreation"]["Enabled"].as_bool(),
            ),
            (Some(expected_arn.as_str()), Some(false)),
            "case {case:?}: expected the documented default preference, got {}",
            preference.body
        );
        assert!(
            preference.body["AutoBillingTransferBillingGroupCreation"]["PricingPlanArn"].is_null()
                && preference.body["LastModifiedTime"].is_null(),
            "case {case:?}: a preference nobody set carries no plan and no instant, got {}",
            preference.body
        );

        // The set the 404 made unreachable before: it is served, and what it stored is
        // what the read then reports.
        let updated = emulator
            .billingconductor(
                "PUT",
                "/update-billing-transfer-preference",
                &json!({
                    "ResponsibilityTransferArn": expected_arn,
                    "AutoBillingTransferBillingGroupCreation": {
                        "Enabled": true,
                        "PricingPlanArn": plan,
                    },
                }),
            )
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected the preference to be set, got {} with {}",
            updated.status, updated.body
        );
        let last_modified = updated.body["LastModifiedTime"].as_i64();
        assert!(
            last_modified.is_some_and(|instant| instant > 0),
            "case {case:?}: a set preference carries the instant it was modified at, got {}",
            updated.body
        );
        let read_back = emulator
            .billingconductor(
                "POST",
                "/get-billing-transfer-preference",
                &json!({"ResponsibilityTransferArn": expected_arn}),
            )
            .await;
        assert_eq!(
            (
                read_back.status,
                read_back.body["AutoBillingTransferBillingGroupCreation"]["Enabled"].as_bool(),
                read_back.body["AutoBillingTransferBillingGroupCreation"]["PricingPlanArn"]
                    .as_str(),
                read_back.body["LastModifiedTime"].as_i64(),
            ),
            (200, Some(true), Some(plan.as_str()), last_modified),
            "case {case:?}: the read reports what the set stored, got {}",
            read_back.body
        );

        // And the billing group that bills through the transfer relationship: it needs no
        // primary account, and it is reported as a transfer-billing group carrying the
        // ARN.
        let group_name = format!("TransferGroup{index}");
        let created = emulator
            .billingconductor(
                "POST",
                "/create-billing-group",
                &json!({
                    "Name": group_name,
                    "AccountGrouping": {"ResponsibilityTransferArn": expected_arn},
                    "ComputationPreference": {"PricingPlanArn": plan},
                }),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the transfer-billing group to be created, got {} with {}",
            created.status, created.body
        );
        let group_arn = created.body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the created group carries an Arn"))
            .to_string();
        let filtered = emulator
            .billingconductor(
                "POST",
                "/list-billing-groups",
                &json!({"Filters": {"ResponsibilityTransferArns": [expected_arn]}}),
            )
            .await;
        assert_eq!(
            filtered.status, 200,
            "case {case:?}: expected the filtered listing to be served, got {} with {}",
            filtered.status, filtered.body
        );
        let listed = filtered.body["BillingGroups"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected exactly the group that names this transfer, got {}",
            filtered.body
        );
        assert_eq!(
            (
                listed[0]["Arn"].as_str(),
                listed[0]["BillingGroupType"].as_str(),
                listed[0]["AccountGrouping"]["ResponsibilityTransferArn"].as_str(),
            ),
            (
                Some(group_arn.as_str()),
                Some(TRANSFER_BILLING),
                Some(expected_arn.as_str()),
            ),
            "case {case:?}: expected a transfer-billing group carrying the transfer, got {}",
            filtered.body
        );
    }

    // Every invitation recorded exactly one transfer, and nothing else did.
    assert_eq!(
        emulator.recorded_transfers(),
        seen.len(),
        "expected one recorded transfer per invitation, got {}",
        emulator.recorded_transfers()
    );

    // And the branch that was unreachable while no transfer existed: an ENABLED preference
    // holds its pricing plan back from deletion — "While a pricing plan is specified in an
    // enabled preference, you can't delete that pricing plan" — and disabling the
    // preference releases it.
    let held_plan = emulator.create_pricing_plan("PreferenceOnlyPlan").await;
    let first_transfer = transfer_arn(
        account_id(),
        &organization,
        "inbound",
        seen.first().expect("the table drives at least one invitation"),
    );
    for (case, preference, expected) in [
        (
            "the plan named by an enabled preference",
            json!({"Enabled": true, "PricingPlanArn": held_plan}),
            (409, "ConflictException"),
        ),
        (
            "the plan released by disabling that preference",
            json!({"Enabled": false}),
            (200, ""),
        ),
    ] {
        let set = emulator
            .billingconductor(
                "PUT",
                "/update-billing-transfer-preference",
                &json!({
                    "ResponsibilityTransferArn": first_transfer,
                    "AutoBillingTransferBillingGroupCreation": preference,
                }),
            )
            .await;
        assert_eq!(
            set.status, 200,
            "case {case:?}: expected the preference to be set, got {} with {}",
            set.status, set.body
        );
        let deleted = emulator
            .billingconductor("POST", "/delete-pricing-plan", &json!({"Arn": held_plan}))
            .await;
        assert_eq!(
            deleted.refusal(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?} with {}",
            deleted.refusal(),
            deleted.body
        );
        if expected.0 == 409 {
            assert_eq!(
                deleted.body["Reason"].as_str(),
                Some("PRICING_PLAN_REFERENCED_BY_PREFERENCE_DELETE_CONFLICT"),
                "case {case:?}: expected the reason the model enumerates for a plan a \
                 preference holds, got {}",
                deleted.body
            );
        }
    }
}

/// RULE: it is the RECORD that makes a transfer exist, and the record's identity is the
/// whole ARN — so an ARN differing in any one segment from a transfer the organization has
/// names no transfer, and every Billing Conductor operation that addresses it answers the
/// refusal the model declares for a resource that does not exist.
#[tokio::test]
async fn an_arn_no_recorded_transfer_is_behind_stays_the_modelled_not_found() {
    let emulator = Emulator::mounted();
    let organization = emulator.create_organization().await;
    let plan = emulator.create_pricing_plan("StrangerPlan").await;

    // One transfer the organization really has, so each row below differs from a real one
    // in exactly one segment.
    let invited = emulator
        .organizations(
            "InviteOrganizationToTransferResponsibility",
            &json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "111122223333", "Type": "ACCOUNT"},
                "SourceName": "TheRealCustomer",
                "StartTimestamp": 1_800_000_000,
            }),
        )
        .await;
    assert_eq!(
        invited.status, 200,
        "setup: expected the invitation to be served, got {} with {}",
        invited.status, invited.body
    );
    let held = handshake_resource(&invited.body["Handshake"], RESPONSIBILITY_TRANSFER_RESOURCE)
        .expect("the handshake names the transfer it arranges");
    let held_arn = transfer_arn(account_id(), &organization, "inbound", &held);

    // The rows: each one changes ONE segment of the identity the pattern spells.
    let another_organization = format!("o-{}", "z".repeat(10));
    let rows: Vec<(String, String)> = vec![
        (
            "a transfer id nobody minted".to_string(),
            transfer_arn(account_id(), &organization, "inbound", "rt-zzzzzzzz"),
        ),
        (
            "the held transfer in the other direction".to_string(),
            transfer_arn(account_id(), &organization, "outbound", &held),
        ),
        (
            "the held transfer id under another organization".to_string(),
            transfer_arn(account_id(), &another_organization, "inbound", &held),
        ),
        (
            "the held transfer id under another management account".to_string(),
            transfer_arn("111122223333", &organization, "inbound", &held),
        ),
    ];

    for (case, stranger) in rows {
        let read = emulator
            .billingconductor(
                "POST",
                "/get-billing-transfer-preference",
                &json!({"ResponsibilityTransferArn": stranger}),
            )
            .await;
        assert_eq!(
            read.refusal(),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the modelled 404, got {:?} with {}",
            read.refusal(),
            read.body
        );
        let set = emulator
            .billingconductor(
                "PUT",
                "/update-billing-transfer-preference",
                &json!({
                    "ResponsibilityTransferArn": stranger,
                    "AutoBillingTransferBillingGroupCreation": {"Enabled": false},
                }),
            )
            .await;
        assert_eq!(
            set.refusal(),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected the modelled 404, got {:?} with {}",
            set.refusal(),
            set.body
        );
        let created = emulator
            .billingconductor(
                "POST",
                "/create-billing-group",
                &json!({
                    "Name": "StrangerGroup",
                    "AccountGrouping": {"ResponsibilityTransferArn": stranger},
                    "ComputationPreference": {"PricingPlanArn": plan},
                }),
            )
            .await;
        assert_eq!(
            created.refusal(),
            (400, "ValidationException"),
            "case {case:?}: a create has no not-found of its own, so the input is at fault, \
             got {:?} with {}",
            created.refusal(),
            created.body
        );
    }

    // The transfer the organization DOES have is still resolved after every refusal, and
    // none of them recorded anything.
    let held_read = emulator
        .billingconductor(
            "POST",
            "/get-billing-transfer-preference",
            &json!({"ResponsibilityTransferArn": held_arn}),
        )
        .await;
    assert_eq!(
        held_read.status, 200,
        "case \"the held transfer after every refusal\": expected 200, got {} with {}",
        held_read.status, held_read.body
    );
    assert_eq!(
        emulator.recorded_transfers(),
        1,
        "case \"the held transfer after every refusal\": a refusal records no transfer, got {}",
        emulator.recorded_transfers()
    );
}

/// RULE: an invitation that is refused records NOTHING, so the transfer it would have
/// created is resolved by nobody — every refusal the operation declares for its own input
/// and for the state it needs, over the whole catalogue of them.
#[tokio::test]
async fn a_refused_invitation_records_no_transfer() {
    let emulator = Emulator::mounted();

    // Before any organization exists there is nothing to arrange a transfer for, and
    // nothing to describe either: mounting records no membership, so the caller belongs to
    // no organization and that is the refusal its membership earns.
    let refused = emulator
        .organizations(
            "InviteOrganizationToTransferResponsibility",
            &json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "111122223333", "Type": "ACCOUNT"},
                "SourceName": "NoOrganizationYet",
                "StartTimestamp": 1_800_000_000,
            }),
        )
        .await;
    assert_eq!(
        refused.refusal(),
        (404, "AWSOrganizationsNotInUseException"),
        "case \"an invitation from an account in no organization\": expected the modelled 404, \
         got {:?} with {}",
        refused.refusal(),
        refused.body
    );
    let described = emulator
        .organizations(
            "DescribeResponsibilityTransfer",
            &json!({"Id": "rt-aaaaaaaa"}),
        )
        .await;
    assert_eq!(
        described.refusal(),
        (404, "AWSOrganizationsNotInUseException"),
        "case \"a describe from an account in no organization\": expected the modelled 404, got \
         {:?} with {}",
        described.refusal(),
        described.body
    );

    let organization = emulator.create_organization().await;
    let _ = organization;

    // An id that names no transfer of this organization, now that one exists.
    let missing = emulator
        .organizations(
            "DescribeResponsibilityTransfer",
            &json!({"Id": "rt-aaaaaaaa"}),
        )
        .await;
    assert_eq!(
        missing.refusal(),
        (404, "ResponsibilityTransferNotFoundException"),
        "case \"a describe of a transfer nobody minted\": expected the modelled 404, got {:?} \
         with {}",
        missing.refusal(),
        missing.body
    );

    // The management account of this organization, by both spellings: the two sides of a
    // transfer are two organizations.
    let own_email = emulator
        .engine
        .state::<OrganizationsState>()
        .lock()
        .organization
        .as_ref()
        .expect("the organization exists")
        .master_account_email
        .clone();

    // (case, the request, the refusal it earns, the reason it carries)
    let rows: Vec<(&str, Value, (u16, &str), &str)> = vec![
        (
            "a transfer type outside the model's enum",
            json!({
                "Type": "COMPUTE",
                "Target": {"Id": "111122223333", "Type": "ACCOUNT"},
                "SourceName": "BadType",
                "StartTimestamp": 1_800_000_000,
            }),
            // `Type` is modelled as an enum, so this never reaches the handler: the
            // boundary validator refuses it with the framework's own 400 and no
            // `InvalidInputExceptionReason` beside it.
            (400, "ValidationException"),
            "",
        ),
        (
            "a target party type that is a response value alone",
            json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "o-aaaaaaaaaa", "Type": "ORGANIZATION"},
                "SourceName": "BadPartyType",
                "StartTimestamp": 1_800_000_000,
            }),
            (400, "InvalidInputException"),
            "INVALID_PARTY_TYPE_TARGET",
        ),
        (
            "an account party whose id is not an account id",
            json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "12345", "Type": "ACCOUNT"},
                "SourceName": "BadAccountId",
                "StartTimestamp": 1_800_000_000,
            }),
            (400, "InvalidInputException"),
            "INVALID_PATTERN_TARGET_ID",
        ),
        (
            "an email party whose id is not an address",
            json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "not-an-address", "Type": "EMAIL"},
                "SourceName": "BadAddress",
                "StartTimestamp": 1_800_000_000,
            }),
            (400, "InvalidInputException"),
            "INVALID_EMAIL_ADDRESS_TARGET",
        ),
        (
            "the caller's own management account as the target",
            json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": account_id(), "Type": "ACCOUNT"},
                "SourceName": "Ourselves",
                "StartTimestamp": 1_800_000_000,
            }),
            (409, "HandshakeConstraintViolationException"),
            "SOURCE_AND_TARGET_CANNOT_MATCH",
        ),
        (
            "the caller's own management account named by email",
            json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": own_email, "Type": "EMAIL"},
                "SourceName": "OurselvesByEmail",
                "StartTimestamp": 1_800_000_000,
            }),
            (409, "HandshakeConstraintViolationException"),
            "SOURCE_AND_TARGET_CANNOT_MATCH",
        ),
    ];

    for (case, body, refusal, reason) in rows {
        let answer = emulator
            .organizations("InviteOrganizationToTransferResponsibility", &body)
            .await;
        assert_eq!(
            answer.refusal(),
            refusal,
            "case {case:?}: expected {refusal:?}, got {:?} with {}",
            answer.refusal(),
            answer.body
        );
        assert_eq!(
            answer.reason(),
            reason,
            "case {case:?}: expected the reason {reason}, got {}",
            answer.body
        );
        assert_eq!(
            emulator.recorded_transfers(),
            0,
            "case {case:?}: a refused invitation records no transfer"
        );
    }

    // A party that already has an invitation awaiting its answer: a second one is the
    // duplicate the model declares, and it records no second transfer.
    let first = emulator
        .organizations(
            "InviteOrganizationToTransferResponsibility",
            &json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "111122223333", "Type": "ACCOUNT"},
                "SourceName": "TheOnlyOne",
                "StartTimestamp": 1_800_000_000,
            }),
        )
        .await;
    assert_eq!(
        first.status, 200,
        "case \"the first invitation to a party\": expected 200, got {} with {}",
        first.status, first.body
    );
    let duplicate = emulator
        .organizations(
            "InviteOrganizationToTransferResponsibility",
            &json!({
                "Type": TRANSFER_TYPE,
                "Target": {"Id": "111122223333", "Type": "ACCOUNT"},
                "SourceName": "TheSecondOne",
                "StartTimestamp": 1_900_000_000,
            }),
        )
        .await;
    assert_eq!(
        duplicate.refusal(),
        (409, "DuplicateHandshakeException"),
        "case \"a second invitation to the same party\": expected the modelled 409, got {:?} \
         with {}",
        duplicate.refusal(),
        duplicate.body
    );
    assert_eq!(
        emulator.recorded_transfers(),
        1,
        "case \"a second invitation to the same party\": the duplicate records no transfer, got \
         {}",
        emulator.recorded_transfers()
    );
}
