// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for `CreateIpamRoutingPolicyRegistration`, driven over `ec2Query`
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! The rules under test:
//!
//! * Publishing a Route Origin Authorization needs the internet registry association ENABLED:
//!   "after enabling, you can create Route Origin Authorizations (ROAs) for prefixes
//!   registered with the internet registry" (`EnableIpamInternetRegistryAssociation`), so an
//!   association in any state but `enable-complete` is refused for the STATE it is in — HTTP
//!   400 `IncorrectState`, naming the association the request named and the state the store
//!   holds it in — and NOTHING is stored.
//! * A create against an enabled association stores the registration in the transient
//!   `create-in-progress` state with the clock owing it `create-complete`, records the change
//!   as a delta that starts `pending` and reaches `published`, and the registration it stored
//!   is the one the delete then withdraws.
//! * The request's own form is read before anything is resolved: an id outside the form this
//!   service ISSUES is `InvalidIpamInternetRegistryAssociationId.Malformed`, one of that form
//!   naming nothing is its `.NotFound`, a `Cidr` that is no prefix and an `Asns` entry that is
//!   no ASN are `InvalidParameterValue`, and so is a `MaxLength` below the prefix length —
//!   "must be greater than or equal to the prefix length of the CIDR" (`MaxLength`). `DryRun`
//!   answers the permission question and writes nothing.
//!
//! The rows are distinct inputs along what those rules generalise over: which non-enabled
//! state the association sits in, the address family and prefix length of the registration,
//! how many ASNs it authorizes, whether it carries a maximum length and a description, and
//! whether the request names the prefix in canonical form.

use std::time::Duration;

use ec2::ops::types::{
    IpamInternetRegistryAssociation, IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_VALUES,
    IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_VALUES,
    IPAM_ROUTING_POLICY_REGISTRATION_STATE_VALUES,
};
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State, INCORRECT_STATE, INVALID_CIDR_NOT_FOUND,
    INVALID_IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_MALFORMED,
    INVALID_IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_NOT_FOUND, INVALID_PARAMETER_VALUE,
    IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_PREFIX,
    IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_ENABLE_COMPLETE,
    IPAM_ROUTING_POLICY_REGISTRATION_DELTA_ID_PREFIX,
    IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_PENDING,
    IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_PUBLISHED,
    IPAM_ROUTING_POLICY_REGISTRATION_STATE_CREATE_COMPLETE,
    IPAM_ROUTING_POLICY_REGISTRATION_STATE_CREATE_IN_PROGRESS, TRANSITION_DELAY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The HTTP status EC2 answers `DryRunOperation` with.
const DRY_RUN_STATUS: u16 = 412;

/// The IPAM the seeded association belongs to.
const IPAM_ID: &str = "ipam-0123456789abcdef0";

/// The Regional Internet Registry the seeded association is with: the modelled `Rir` catalog's
/// `ripe` member (`ec2::ops::types::RIR_VALUES`).
const RIR_RIPE: &str = "ripe";

/// Long enough past [`TRANSITION_DELAY`] that a move the clock owes is certainly due.
fn past_the_transition() -> Duration {
    TRANSITION_DELAY + Duration::from_millis(250)
}

/// One call of `action` signed for the Region above.
async fn invoke(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// The form fields of one `CreateIpamRoutingPolicyRegistration` request.
fn create_params(
    association_id: &str,
    cidr: &str,
    asns: &[&str],
    extra: &[(&str, &str)],
) -> Vec<(String, String)> {
    let mut params = vec![
        (
            "IpamInternetRegistryAssociationId".to_string(),
            association_id.to_string(),
        ),
        ("Cidr".to_string(), cidr.to_string()),
    ];
    for (index, asn) in asns.iter().enumerate() {
        params.push((format!("Asn.{}", index + 1), (*asn).to_string()));
    }
    params.extend(
        extra
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
    );
    params
}

/// Seed one internet registry association in `state` and answer its id.
fn seed_association(engine: &engine::InMemoryEngine, state: &str) -> String {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    let association_id = guard
        .insert_ipam_internet_registry_association(IpamInternetRegistryAssociation {
            ipam_id: Some(IPAM_ID.to_string()),
            ipam_region: Some(REGION.to_string()),
            rir: Some(RIR_RIPE.to_string()),
            organization_handle: Some("EXAMPLE-ORG".to_string()),
            state: Some(state.to_string()),
            ..Default::default()
        })
        .expect("the store holds the seeded association");
    assert!(
        association_id.starts_with(&format!("{IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_PREFIX}-")),
        "the minted association id {association_id:?} must carry the issued prefix \
         {IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_PREFIX:?}"
    );
    association_id
}

/// The stored registration as the assertions below read it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StoredRegistration {
    state: String,
    latest_delta_id: Option<String>,
    asns: Vec<String>,
    max_length: Option<i32>,
    permit_more_specific_announcements: Option<bool>,
}

/// The registration the association `association_id` holds for `cidr`, read straight out of
/// the store; `None` when it holds none for that prefix.
fn stored_registration(
    engine: &engine::InMemoryEngine,
    association_id: &str,
    cidr: &str,
) -> Option<StoredRegistration> {
    engine
        .state::<Ec2State>()
        .lock()
        .ipam_routing_policy_registration(association_id, cidr)
        .map(|record| StoredRegistration {
            state: record.state().to_string(),
            latest_delta_id: record.view.latest_delta_id.clone(),
            asns: record.view.asns.clone().unwrap_or_default(),
            max_length: record.view.max_length,
            permit_more_specific_announcements: record
                .view
                .permit_more_specific_announcements,
        })
}

/// The state the stored delta `delta_id` is in right now.
fn stored_delta_state(engine: &engine::InMemoryEngine, delta_id: &str) -> Option<String> {
    engine
        .state::<Ec2State>()
        .lock()
        .ipam_routing_policy_registration_delta(delta_id)
        .and_then(|record| record.view.state.clone())
}

/// How many registrations the association `association_id` holds, and how many deltas the
/// store holds — what a refused create must leave untouched.
fn stored_counts(engine: &engine::InMemoryEngine, association_id: &str) -> (usize, usize) {
    let store = engine.state::<Ec2State>();
    let guard = store.lock();
    (
        guard
            .ipam_internet_registry_association(association_id)
            .map(|record| record.registrations.len())
            .unwrap_or_default(),
        guard.ipam_routing_policy_registration_deltas.len(),
    )
}

/// The state words this suite asserts on are the model's own: each is a member of the catalog
/// the model publishes for its enum, so no row can pin a word the API does not have.
#[test]
fn the_asserted_state_words_are_the_models_own() {
    for (case, word, catalog) in [
        (
            "the association state a registration may be made from",
            IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_ENABLE_COMPLETE,
            IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_VALUES,
        ),
        (
            "a registration being published",
            IPAM_ROUTING_POLICY_REGISTRATION_STATE_CREATE_IN_PROGRESS,
            IPAM_ROUTING_POLICY_REGISTRATION_STATE_VALUES,
        ),
        (
            "a registration in service",
            IPAM_ROUTING_POLICY_REGISTRATION_STATE_CREATE_COMPLETE,
            IPAM_ROUTING_POLICY_REGISTRATION_STATE_VALUES,
        ),
        (
            "a delta that has not been published",
            IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_PENDING,
            IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_VALUES,
        ),
        (
            "a published delta",
            IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_PUBLISHED,
            IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_VALUES,
        ),
    ] {
        assert!(
            catalog.contains(&word),
            "case {case:?}: expected {word:?} to be a member of the modelled catalog, which \
             carries {catalog:?}"
        );
    }
}

/// Every state but `enable-complete` is refused for the state the association is in, with the
/// code and sentence that refusal carries, and nothing is stored.
///
/// The rows are the states a create can find an association in: the one it is created in, the
/// one the clock then owes it, the two the enabling walks through, and the two a deletion
/// leaves — every one of them a member of the modelled catalog.
#[tokio::test]
async fn a_registration_needs_an_enabled_association() {
    let states = [
        "create-in-progress",
        "pending-enable",
        "enable-in-progress",
        "enable-failed",
        "disable-complete",
        "delete-in-progress",
    ];
    for state in states {
        assert!(
            IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_VALUES.contains(&state),
            "case {state:?}: the row must name a member of the modelled catalog, which carries \
             {IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_VALUES:?}"
        );
        let (router, engine) = super::ec2_query::emulator();
        let association_id = seed_association(&engine, state);
        let (status, body) = invoke(
            &router,
            "CreateIpamRoutingPolicyRegistration",
            &create_params(&association_id, "198.51.100.0/24", &["64512"], &[]),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INCORRECT_STATE),
            "case {state:?}: expected the state refusal, got {status} with body {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "The specified action is not valid. The Internet Registry association \
                 {association_id} is in an invalid state {state}."
            ),
            "case {state:?}: the refusal must name the association and the state it is in, got \
             {body}"
        );
        assert_eq!(
            stored_counts(&engine, &association_id),
            (0, 0),
            "case {state:?}: a refused create stores neither a registration nor a delta"
        );
    }
}

/// One registration a row publishes.
struct Row {
    case: &'static str,
    /// The prefix the ROA authorizes, in canonical form.
    cidr: &'static str,
    /// The prefix as the REQUEST names it — the same prefix, written the way a caller might.
    requested_cidr: &'static str,
    /// The ASNs authorized to originate it.
    asns: &'static [&'static str],
    /// `MaxLength` as the request names it, when it names one.
    max_length: Option<i32>,
    /// What the stored registration's `MaxLength` has to be: the one the request named, and
    /// the prefix's own length otherwise ("if not specified, defaults to the prefix length of
    /// the CIDR").
    expected_max_length: i32,
    /// `PermitMoreSpecificAnnouncements` as the request names it, when it names one.
    permit: Option<bool>,
    /// Its description, when it carries one.
    description: Option<&'static str>,
}

/// The rows: both address families, one and several ASNs, with and without a maximum length, a
/// description and the more-specific flag, and a prefix the request names with its host bits
/// set.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one asn, an ipv4 /24, an exact maximum length and a description",
            cidr: "203.0.113.0/24",
            requested_cidr: "203.0.113.0/24",
            asns: &["64512"],
            max_length: Some(24),
            expected_max_length: 24,
            permit: Some(false),
            description: Some("primary allocation"),
        },
        Row {
            case: "three asns, an ipv4 /22 named with host bits set, no maximum length",
            cidr: "198.51.100.0/22",
            requested_cidr: "198.51.100.37/22",
            asns: &["64512", "64513", "65000"],
            max_length: None,
            expected_max_length: 22,
            permit: None,
            description: None,
        },
        Row {
            case: "one asn, an ipv4 /20 permitting more specific announcements up to /24",
            cidr: "192.0.2.0/20",
            requested_cidr: "192.0.2.0/20",
            asns: &["64515"],
            max_length: Some(24),
            expected_max_length: 24,
            permit: Some(true),
            description: Some("aggregate"),
        },
        Row {
            case: "one asn, an ipv6 /48",
            cidr: "2001:db8::/48",
            requested_cidr: "2001:db8::/48",
            asns: &["64520"],
            max_length: Some(48),
            expected_max_length: 48,
            permit: Some(true),
            description: Some("ipv6 roa"),
        },
    ]
}

/// Every row: the create answers a `pending` delta, stores the registration in the transient
/// state with the clock owing it the terminal one, and the registration it stored is the one
/// the delete then withdraws.
#[tokio::test]
async fn a_create_publishes_the_registration_and_records_the_delta() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let association_id = seed_association(
            &engine,
            IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_ENABLE_COMPLETE,
        );
        let mut extra: Vec<(&str, String)> = Vec::new();
        if let Some(max_length) = row.max_length {
            extra.push(("MaxLength", max_length.to_string()));
        }
        if let Some(permit) = row.permit {
            extra.push(("PermitMoreSpecificAnnouncements", permit.to_string()));
        }
        if let Some(description) = row.description {
            extra.push(("Description", description.to_string()));
        }
        let extra: Vec<(&str, &str)> = extra
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let (status, body) = invoke(
            &router,
            "CreateIpamRoutingPolicyRegistration",
            &create_params(&association_id, row.requested_cidr, row.asns, &extra),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create to be served, got {status} with body {body}"
        );
        let delta_id = element(&body, "deltaId")
            .unwrap_or_else(|| panic!("case {case:?}: no <deltaId> in {body}"));
        assert!(
            delta_id.starts_with(&format!("{IPAM_ROUTING_POLICY_REGISTRATION_DELTA_ID_PREFIX}-")),
            "case {case:?}: expected a delta id this service mints, got {delta_id:?}"
        );
        assert_eq!(
            element(&body, "state").as_deref(),
            Some(IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_PENDING),
            "case {case:?}: a delta AWS hands back is not published yet, got {body}"
        );

        // The registration the create stored, under the CANONICAL prefix however the request
        // spelled it: the transient state, the delta that recorded the change, the ASNs the
        // request authorized and the two defaults the model documents.
        assert_eq!(
            stored_registration(&engine, &association_id, row.cidr),
            Some(StoredRegistration {
                state: IPAM_ROUTING_POLICY_REGISTRATION_STATE_CREATE_IN_PROGRESS.to_string(),
                latest_delta_id: Some(delta_id.clone()),
                asns: row.asns.iter().map(|asn| (*asn).to_string()).collect(),
                max_length: Some(row.expected_max_length),
                permit_more_specific_announcements: Some(row.permit.unwrap_or(false)),
            }),
            "case {case:?}: expected the registration the create stored for {cidr}",
            cidr = row.cidr
        );

        // The clock, not a caller, finishes both: the registration reaches `create-complete`
        // and the delta `published`, whether or not anybody called again — the move is applied
        // at the instant it was owed, which the next call through this service observes.
        tokio::time::sleep(past_the_transition()).await;
        let (status, body) = invoke(&router, "DescribeIpamInternetRegistryAssociations", &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 reading the associations back, got {status} with \
             body {body}"
        );
        assert_eq!(
            stored_registration(&engine, &association_id, row.cidr).map(|held| held.state),
            Some(IPAM_ROUTING_POLICY_REGISTRATION_STATE_CREATE_COMPLETE.to_string()),
            "case {case:?}: expected the clock to finish the registration"
        );
        assert_eq!(
            stored_delta_state(&engine, &delta_id).as_deref(),
            Some(IPAM_ROUTING_POLICY_REGISTRATION_DELTA_STATE_PUBLISHED),
            "case {case:?}: expected the clock to publish the delta"
        );

        // What the create stored is what the delete withdraws: the authorization is there to
        // be taken away, named by the same association and prefix.
        let (status, body) = invoke(
            &router,
            "DeleteIpamRoutingPolicyRegistration",
            &[
                (
                    "IpamInternetRegistryAssociationId".to_string(),
                    association_id.clone(),
                ),
                ("Cidr".to_string(), row.cidr.to_string()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the registration the create stored must be deletable, got {status} \
             with body {body}"
        );

        // And a prefix no create registered is not there to delete, so the create is what put
        // the one above in the store.
        let (status, body) = invoke(
            &router,
            "DeleteIpamRoutingPolicyRegistration",
            &[
                (
                    "IpamInternetRegistryAssociationId".to_string(),
                    association_id.clone(),
                ),
                ("Cidr".to_string(), "100.64.0.0/24".to_string()),
            ],
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INVALID_CIDR_NOT_FOUND),
            "case {case:?}: expected a prefix nothing registered to be unknown, got {status} \
             with body {body}"
        );
    }
}

/// One request whose FORM, or whose caller's permissions, the service reads before anything is
/// stored.
struct FormRow {
    case: &'static str,
    /// The `IpamInternetRegistryAssociationId` the request names.
    association_id: String,
    cidr: &'static str,
    asns: &'static [&'static str],
    /// The further fields the request carries.
    extra: Vec<(&'static str, &'static str)>,
    status: u16,
    code: &'static str,
}

/// The request's own form, and the caller's permissions, are read before anything is stored.
#[tokio::test]
async fn the_request_is_read_before_anything_is_stored() {
    let (router, engine) = super::ec2_query::emulator();
    let association_id = seed_association(
        &engine,
        IPAM_INTERNET_REGISTRY_ASSOCIATION_STATE_ENABLE_COMPLETE,
    );
    let unknown_association =
        format!("{IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_PREFIX}-0123456789abcdef0");

    let rows = vec![
        FormRow {
            case: "an id under no prefix this service issues",
            association_id: "ipam-ira-0123456789abcdef0".to_string(),
            cidr: "198.51.100.0/24",
            asns: &["64512"],
            extra: vec![],
            status: 400,
            code: INVALID_IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_MALFORMED,
        },
        FormRow {
            case: "an issued id naming no association of this account",
            association_id: unknown_association,
            cidr: "198.51.100.0/24",
            asns: &["64512"],
            extra: vec![],
            status: 400,
            code: INVALID_IPAM_INTERNET_REGISTRY_ASSOCIATION_ID_NOT_FOUND,
        },
        FormRow {
            case: "a Cidr that is no address prefix",
            association_id: association_id.clone(),
            cidr: "198.51.100.0",
            asns: &["64512"],
            extra: vec![],
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        FormRow {
            case: "an Asns entry that is no ASN",
            association_id: association_id.clone(),
            cidr: "198.51.100.0/24",
            asns: &["sixty-four-thousand"],
            extra: vec![],
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        FormRow {
            case: "a MaxLength shorter than the prefix it authorizes",
            association_id: association_id.clone(),
            cidr: "198.51.100.0/24",
            asns: &["64512"],
            extra: vec![("MaxLength", "20")],
            status: 400,
            code: INVALID_PARAMETER_VALUE,
        },
        FormRow {
            case: "a dry run of a request that would have worked",
            association_id: association_id.clone(),
            cidr: "198.51.100.0/24",
            asns: &["64512"],
            extra: vec![("DryRun", "true")],
            status: DRY_RUN_STATUS,
            code: "DryRunOperation",
        },
    ];

    for row in rows {
        let case = row.case;
        let (status, body) = invoke(
            &router,
            "CreateIpamRoutingPolicyRegistration",
            &create_params(&row.association_id, row.cidr, row.asns, &row.extra),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (row.status, row.code),
            "case {case:?}: expected {expected_status} {expected_code}, got {status} with body \
             {body}",
            expected_status = row.status,
            expected_code = row.code,
        );
        assert_eq!(
            stored_counts(&engine, &association_id),
            (0, 0),
            "case {case:?}: a refused request stores neither a registration nor a delta"
        );
    }
}
