// SPDX-License-Identifier: CC0-1.0

//! Cross-service tests for WHEN multi-party approval decides a refusal it reads off the
//! REQUEST ALONE, against the refusals it reads off its own STORE.
//!
//! The rule these tables span: on every write path of this service, a refusal that is
//! settled by the request's own content — an ARN member that is in no grammar of this
//! service, an approver list that names one identity twice or one the request repeats, a
//! cross-field comparison the request carries both sides of, a tag map outside what a
//! caller may write, a union member the request leaves unnamed, a Region that does not
//! exist — is decided BEFORE every refusal that depends on what the store holds (a name a
//! live resource already holds, an idempotency token already answered, a store at its
//! ceiling, a reference the catalog cannot resolve, an ARN nothing is stored under, a
//! status the stored resource is in). So the SAME faulty request earns the SAME status,
//! the SAME error code and the SAME sentence whatever the store holds, and one and the
//! same doubly-bad request is never classified by WHICH of its members carries the fault.
//! Nothing is written either way.
//!
//! The rows differ along the WRITE PATH (`CreateApprovalTeam`, `CreateIdentitySource`,
//! `UpdateApprovalTeam`, `StartApprovalTeamBaseline`), along WHICH request-only rule the
//! body breaks, and along WHICH store-state refusal would otherwise apply — a 409
//! conflict, a 402 quota, a 404 not-found, an answered idempotency token, a catalog
//! reference, a resource status. Each table's first column is the answer the same fault
//! earns against a store that holds nothing competing, and every other column is asserted
//! equal to it; a control table pins that each store condition really does answer for
//! itself when the body breaks no request-only rule, so the equality above is an ordering
//! and not a coincidence.
//!
//! This suite is cross-service because the creates it drives are reserved to the
//! organization's MANAGEMENT ACCOUNT, which is AWS Organizations' own record: the
//! organization is established over the wire with `Organizations:CreateOrganization`, as
//! a client does, and only then does the mpa write plane answer for itself.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Map, Value};
use service_com_amazonaws_mpa_awsfluffycoreservice::state;
use smithy_server_runtime::MultiServiceRouter;

// The percent-encoder a non-greedy `@httpLabel` needs is this test crate's own, shared by
// every suite that addresses a resource by ARN.
use crate::cloudfront_key_value_store_handshake::segment as encode_label;
// The mpa and Organizations wire helpers, the bodies they build, the Region they sign for
// and the organization they establish are the ONE copy the mpa suites of this crate share.
use crate::mpa_create_plane_needs_the_organizations_management_account::{
    approver, error_code, given_an_organization, identity_source_body, message, mpa,
    published_policy_version, team_body, INSTANCE_ARN, REGION,
};

/// A `QualifiedPolicyArn` the pattern admits — `arn:.{1,63}:mpa:::aws:policy/<category>/
/// <name>/(?:[\d]+|$DEFAULT)` — naming a policy no catalog of this service holds, so it is
/// the STORE that refuses it.
const UNRESOLVABLE_POLICY: &str =
    "arn:aws:mpa:::aws:policy/IdentityCenter/NoSuchPolicyAtAll/$DEFAULT";

/// The `Name` every probe create asks for.
const PROBE_NAME: &str = "probe-team";

/// The `ClientToken` the replay column shares between the create it arranges and the
/// probe. `Token` is `@length(max: 4096)` with no pattern.
const SHARED_TOKEN: &str = "shared-client-token";

/// How long a clock-owed transition is waited for before the test gives up. Generous: the
/// test polls for the CONDITION and this only bounds a hang.
const SETTLE_DEADLINE: Duration = Duration::from_secs(30);

/// How often the poll above looks again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The answer a request earns, as a client reads it: the HTTP status, the error code
/// `restJson1` carries in `__type` and the modelled `Message`, both read through this
/// crate's shared readers. Two requests that earn the same `Answer` were refused the same
/// way.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    status: u16,
    code: String,
    message: String,
}

impl Answer {
    fn read((status, body): (u16, Value)) -> Self {
        Self {
            status,
            code: error_code(&body),
            message: message(&body).to_string(),
        }
    }

    /// The modelled refusal of an input the service will not accept: `ValidationException`,
    /// `@httpError(400)`.
    fn is_validation(&self) -> bool {
        self.status == 400 && self.code == "ValidationException"
    }
}

/// mpa and AWS Organizations mounted on ONE engine, as `core/router/src/lib.rs` mounts
/// them, with the engine kept so a table can read what the store really holds.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    /// The emulator with the calling account recorded as its organization's management
    /// account — the only state in which the gated creates answer for themselves. The
    /// organization is established by a REQUEST, as a client establishes it.
    async fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_mpa_awsfluffycoreservice::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        let emulator = Self { router, engine };
        given_an_organization(&emulator.router).await;
        emulator
    }

    async fn create_team(&self, body: &Value) -> (u16, Value) {
        mpa(&self.router, "POST", "/approval-teams", Some(body)).await
    }

    async fn get_team(&self, arn: &str) -> (u16, Value) {
        mpa(
            &self.router,
            "GET",
            &format!("/approval-teams/{}", encode_label(arn)),
            None,
        )
        .await
    }

    async fn update_team(&self, arn: &str, body: &Value) -> (u16, Value) {
        mpa(
            &self.router,
            "PATCH",
            &format!("/approval-teams/{}", encode_label(arn)),
            Some(body),
        )
        .await
    }

    async fn start_baseline(&self, arn: &str, body: &Value) -> (u16, Value) {
        mpa(
            &self.router,
            "POST",
            &format!("/approval-teams/{}/baseline", encode_label(arn)),
            Some(body),
        )
        .await
    }

    async fn create_identity_source(&self, body: &Value) -> (u16, Value) {
        mpa(&self.router, "POST", "/identity-sources", Some(body)).await
    }

    /// The qualified ARN of a policy version the catalog publishes, discovered the way a
    /// client discovers it.
    async fn published_policy_version(&self) -> String {
        published_policy_version(&self.router).await
    }

    /// How many approval teams the store really holds.
    fn stored_teams(&self) -> usize {
        let store = state::service_state(&*self.engine).expect("the mpa store");
        let guard = store.lock();
        guard.approval_teams.len()
    }

    /// How many identity sources the store really holds.
    fn stored_identity_sources(&self) -> usize {
        let store = state::service_state(&*self.engine).expect("the mpa store");
        let guard = store.lock();
        guard.identity_sources.len()
    }

    /// Fill the team store to the ceiling the handler enforces
    /// ([`state::MAX_APPROVAL_TEAMS`]) by copying the team already stored, so the test does
    /// not have to make that many requests. Each copy differs from the template only in the
    /// three members that identify it — its ARN, its `Name` and the creation-order id the
    /// store hands out — and the bound itself stays the handler's.
    fn fill_the_team_store(&self) {
        let store = state::service_state(&*self.engine).expect("the mpa store");
        let mut guard = store.lock();
        let template = guard
            .approval_teams
            .values()
            .next()
            .cloned()
            .expect("a stored team to copy");
        let mut filler = 0usize;
        while guard.approval_teams.len() < state::MAX_APPROVAL_TEAMS {
            filler += 1;
            let name = format!("filler-team-{filler:05}");
            let seq = guard.next_team_seq();
            let mut copy = template.clone();
            copy.arn = state::team_arn(REGION, &name);
            copy.name = name;
            copy.seq = seq;
            guard.insert_team(copy);
        }
    }

    /// Poll a stored team until it reports `ACTIVE`, which the clock owes once its invited
    /// approvers have answered. Waits for the CONDITION, not for a span.
    async fn team_once_active(&self, arn: &str) -> Value {
        let deadline = ::std::time::Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, team) = self.get_team(arn).await;
            assert_eq!(
                status, 200,
                "reading the team back returned {status} with {team:?}"
            );
            if team["Status"].as_str() == Some("ACTIVE") {
                return team;
            }
            assert!(
                ::std::time::Instant::now() < deadline,
                "the team never reached ACTIVE: {team:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }
}

/// A tag map of `count` keys, none of them in the namespace AWS reserves. `TagKey` is
/// `@length(1..128)`, `TagValue` `@length(0..256)`.
fn tag_map(count: usize) -> Value {
    let mut tags = Map::new();
    for key in 0..count {
        tags.insert(format!("key-{key:04}"), json!("value"));
    }
    Value::Object(tags)
}

/// A rule of `CreateApprovalTeam` the request's OWN CONTENT settles — nothing the store
/// holds changes any of these answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeamFault {
    /// `Policies` naming a value that is in no policy-reference grammar.
    PolicyReferenceInNoGrammar,
    /// An approver's `PrimaryIdentitySourceArn` that is no identity source's ARN.
    ApproverSourceInNoGrammar,
    /// `Approvers` naming one identity twice.
    OneIdentityTwice,
    /// `MinApprovalsRequired` above the number of approvers the request brings.
    MoreApprovalsThanApprovers,
    /// `Tags` naming a key in the namespace AWS reserves for its own tags.
    ReservedTagKey,
    /// `Tags` naming more tags than a resource may hold.
    MoreTagsThanTheCeiling,
}

impl TeamFault {
    fn all() -> [Self; 6] {
        [
            Self::PolicyReferenceInNoGrammar,
            Self::ApproverSourceInNoGrammar,
            Self::OneIdentityTwice,
            Self::MoreApprovalsThanApprovers,
            Self::ReservedTagKey,
            Self::MoreTagsThanTheCeiling,
        ]
    }

    fn label(self) -> &'static str {
        match self {
            Self::PolicyReferenceInNoGrammar => "a PolicyArn in no policy-reference grammar",
            Self::ApproverSourceInNoGrammar => {
                "a PrimaryIdentitySourceArn that is no identity source's ARN"
            }
            Self::OneIdentityTwice => "Approvers naming one identity twice",
            Self::MoreApprovalsThanApprovers => "MinApprovalsRequired above the approver count",
            Self::ReservedTagKey => "a tag key in the namespace AWS reserves",
            Self::MoreTagsThanTheCeiling => "more tags than a resource may hold",
        }
    }

    /// Whether this fault is the malformed-ARN class, which this service answers with ONE
    /// sentence ([`state::INVALID_ARN_MESSAGE`]) wherever it is raised.
    fn is_malformed_arn(self) -> bool {
        matches!(
            self,
            Self::PolicyReferenceInNoGrammar | Self::ApproverSourceInNoGrammar
        )
    }

    /// Break `body`, which every rule accepted until now.
    fn apply(self, body: &mut Value) {
        match self {
            Self::PolicyReferenceInNoGrammar => {
                body["Policies"] = json!([{ "PolicyArn": "not-an-arn" }]);
            }
            Self::ApproverSourceInNoGrammar => {
                body["Approvers"] = json!([{
                    "PrimaryIdentityId": "identity-0001",
                    "PrimaryIdentitySourceArn": "not-an-arn",
                }]);
            }
            Self::OneIdentityTwice => {
                body["Approvers"] = json!([approver(1), approver(1)]);
            }
            Self::MoreApprovalsThanApprovers => {
                body["Approvers"] = json!([approver(1)]);
                body["ApprovalStrategy"] = json!({ "MofN": { "MinApprovalsRequired": 2 } });
            }
            Self::ReservedTagKey => {
                body["Tags"] =
                    json!({ format!("{}owner", state::RESERVED_TAG_KEY_PREFIX): "aws" });
            }
            Self::MoreTagsThanTheCeiling => {
                body["Tags"] = tag_map(state::MAX_TAGS_PER_RESOURCE + 1);
            }
        }
    }
}

/// What the STORE holds when the probe arrives — each one a refusal (or, for an answered
/// token, an answer) this service reads off the store and not off the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeamStore {
    /// Nothing competing: the column every other column is compared against.
    HoldsNothingCompeting,
    /// A live team already holds the `Name` the probe asks for (the 409 conflict).
    HoldsTheName,
    /// The `ClientToken` the probe carries has already been answered (the replay).
    HasAnsweredTheToken,
    /// The store is at the team ceiling the handler enforces (the 402 quota).
    IsAtItsTeamCeiling,
    /// The probe also attaches a well-formed reference the catalog cannot resolve.
    CannotResolveAPolicyTheProbeNames,
}

impl TeamStore {
    fn all() -> [Self; 5] {
        [
            Self::HoldsNothingCompeting,
            Self::HoldsTheName,
            Self::HasAnsweredTheToken,
            Self::IsAtItsTeamCeiling,
            Self::CannotResolveAPolicyTheProbeNames,
        ]
    }

    fn label(self) -> &'static str {
        match self {
            Self::HoldsNothingCompeting => "a store that holds nothing competing",
            Self::HoldsTheName => "a live team already holding the Name",
            Self::HasAnsweredTheToken => "a ClientToken the store has already answered",
            Self::IsAtItsTeamCeiling => "a store at its approval-team ceiling",
            Self::CannotResolveAPolicyTheProbeNames => "a policy reference the catalog cannot \
                                                        resolve",
        }
    }

    /// How many teams the store holds once this condition is arranged, which a refused
    /// probe may not change.
    fn arranged_teams(self) -> usize {
        match self {
            Self::HoldsNothingCompeting | Self::CannotResolveAPolicyTheProbeNames => 0,
            Self::HoldsTheName | Self::HasAnsweredTheToken => 1,
            Self::IsAtItsTeamCeiling => state::MAX_APPROVAL_TEAMS,
        }
    }
}

/// Arrange the store in `condition` and return it beside the body the probe sends — a
/// body every rule accepts until a fault is applied to it.
async fn arranged(condition: TeamStore) -> (Emulator, Value) {
    let emulator = Emulator::new().await;
    let policy = emulator.published_policy_version().await;
    let mut probe = team_body(PROBE_NAME, 1, vec![approver(1)], &policy);
    match condition {
        TeamStore::HoldsNothingCompeting => {}
        TeamStore::HoldsTheName => {
            let (status, created) = emulator
                .create_team(&team_body(PROBE_NAME, 1, vec![approver(2)], &policy))
                .await;
            assert_eq!(
                status, 200,
                "arranging the taken Name returned {status} with {created:?}"
            );
        }
        TeamStore::HasAnsweredTheToken => {
            let mut first = team_body("token-holder", 1, vec![approver(2)], &policy);
            first["ClientToken"] = json!(SHARED_TOKEN);
            let (status, created) = emulator.create_team(&first).await;
            assert_eq!(
                status, 200,
                "arranging the answered token returned {status} with {created:?}"
            );
            probe["ClientToken"] = json!(SHARED_TOKEN);
        }
        TeamStore::IsAtItsTeamCeiling => {
            let (status, created) = emulator
                .create_team(&team_body("seed-team", 1, vec![approver(2)], &policy))
                .await;
            assert_eq!(
                status, 200,
                "arranging the ceiling returned {status} with {created:?}"
            );
            emulator.fill_the_team_store();
        }
        TeamStore::CannotResolveAPolicyTheProbeNames => {
            probe["Policies"]
                .as_array_mut()
                .expect("the probe's Policies list")
                .push(json!({ "PolicyArn": UNRESOLVABLE_POLICY }));
        }
    }
    (emulator, probe)
}

/// Each store condition answers for ITSELF when the body breaks no request-only rule —
/// so the equality the table below asserts is an ordering, not two rules that happen to
/// agree.
#[tokio::test]
async fn each_store_condition_answers_a_conforming_create_for_itself() {
    for condition in TeamStore::all() {
        let case = condition.label();
        let (emulator, probe) = arranged(condition).await;
        let answer = Answer::read(emulator.create_team(&probe).await);
        match condition {
            TeamStore::HoldsNothingCompeting => assert_eq!(
                answer.status, 200,
                "case {case:?}: a conforming create is served, got {answer:?}"
            ),
            TeamStore::HoldsTheName => assert_eq!(
                (answer.status, answer.code.as_str()),
                (409, "ConflictException"),
                "case {case:?}: a taken Name conflicts, got {answer:?}"
            ),
            TeamStore::HasAnsweredTheToken => assert_eq!(
                answer.status, 200,
                "case {case:?}: an answered token replays, got {answer:?}"
            ),
            TeamStore::IsAtItsTeamCeiling => assert_eq!(
                (answer.status, answer.code.as_str()),
                (402, "ServiceQuotaExceededException"),
                "case {case:?}: the ceiling is a quota refusal, got {answer:?}"
            ),
            TeamStore::CannotResolveAPolicyTheProbeNames => {
                assert!(
                    answer.is_validation() && answer.message.contains(UNRESOLVABLE_POLICY),
                    "case {case:?}: an unresolvable reference is refused and quoted, got \
                     {answer:?}"
                );
            }
        }
    }
}

/// The table: every request-only refusal of `CreateApprovalTeam` is the answer whatever
/// the store holds — same status, same code, same sentence — and nothing is written.
#[tokio::test]
async fn a_request_only_refusal_of_a_team_create_is_the_answer_whatever_the_store_holds() {
    for fault in TeamFault::all() {
        // The column every other column is compared against: the same fault against a
        // store that holds nothing competing.
        let (emulator, mut probe) = arranged(TeamStore::HoldsNothingCompeting).await;
        fault.apply(&mut probe);
        let baseline = Answer::read(emulator.create_team(&probe).await);
        let case = fault.label();
        assert!(
            baseline.is_validation(),
            "case {case:?}: expected HTTP 400 ValidationException, got {baseline:?}"
        );
        assert!(
            !baseline.message.is_empty(),
            "case {case:?}: the refusal carries no Message, got {baseline:?}"
        );
        if fault.is_malformed_arn() {
            assert_eq!(
                baseline.message,
                state::INVALID_ARN_MESSAGE,
                "case {case:?}: expected this service's one malformed-ARN sentence, got \
                 {baseline:?}"
            );
        }
        assert_eq!(
            emulator.stored_teams(),
            0,
            "case {case:?}: the refused create stored a team"
        );

        for condition in TeamStore::all() {
            if condition == TeamStore::HoldsNothingCompeting {
                continue;
            }
            let case = format!("{case} against {}", condition.label());
            let (emulator, mut probe) = arranged(condition).await;
            fault.apply(&mut probe);
            let answer = Answer::read(emulator.create_team(&probe).await);
            assert_eq!(
                answer, baseline,
                "case {case:?}: expected the request-only refusal {baseline:?}, got {answer:?}"
            );
            assert_eq!(
                emulator.stored_teams(),
                condition.arranged_teams(),
                "case {case:?}: the refused create changed what the store holds"
            );
        }
    }
}

/// A rule of `CreateIdentitySource` the request's own content settles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceFault {
    /// `IdentitySourceParameters` naming no member at all.
    NoParametersMemberNamed,
    /// An `InstanceArn` that is no IAM Identity Center instance's ARN.
    InstanceArnInNoGrammar,
    /// A `Region` that names no AWS Region.
    RegionThatDoesNotExist,
    /// `Tags` naming a key in the namespace AWS reserves.
    ReservedTagKey,
}

impl SourceFault {
    fn all() -> [Self; 4] {
        [
            Self::NoParametersMemberNamed,
            Self::InstanceArnInNoGrammar,
            Self::RegionThatDoesNotExist,
            Self::ReservedTagKey,
        ]
    }

    fn label(self) -> &'static str {
        match self {
            Self::NoParametersMemberNamed => "IdentitySourceParameters naming no member",
            Self::InstanceArnInNoGrammar => "an InstanceArn in no instance-ARN grammar",
            Self::RegionThatDoesNotExist => "a Region that does not exist",
            Self::ReservedTagKey => "a tag key in the namespace AWS reserves",
        }
    }

    /// The body this fault sends.
    fn body(self) -> Value {
        match self {
            Self::NoParametersMemberNamed => json!({ "IdentitySourceParameters": {} }),
            Self::InstanceArnInNoGrammar => identity_source_body("not-an-arn", REGION),
            Self::RegionThatDoesNotExist => identity_source_body(INSTANCE_ARN, "not-a-region"),
            Self::ReservedTagKey => {
                let mut body = identity_source_body(INSTANCE_ARN, REGION);
                body["Tags"] =
                    json!({ format!("{}owner", state::RESERVED_TAG_KEY_PREFIX): "aws" });
                body
            }
        }
    }
}

/// The sibling create holds the same order: its request-only refusals are the answer at
/// the store's ceiling and for a token the store has already answered alike.
#[tokio::test]
async fn a_request_only_refusal_of_a_source_create_precedes_the_stores_own() {
    for fault in SourceFault::all() {
        let case = fault.label();
        let baseline = {
            let emulator = Emulator::new().await;
            let answer = Answer::read(emulator.create_identity_source(&fault.body()).await);
            assert!(
                answer.is_validation(),
                "case {case:?}: expected HTTP 400 ValidationException, got {answer:?}"
            );
            assert!(
                !answer.message.is_empty(),
                "case {case:?}: the refusal carries no Message, got {answer:?}"
            );
            assert_eq!(
                emulator.stored_identity_sources(),
                0,
                "case {case:?}: the refused create stored an identity source"
            );
            answer
        };

        // At the store's ceiling, where a conforming body earns the 402 below.
        {
            let emulator = Emulator::new().await;
            for n in 0..state::MAX_IDENTITY_SOURCES {
                let (status, created) = emulator
                    .create_identity_source(&identity_source_body(INSTANCE_ARN, REGION))
                    .await;
                assert_eq!(
                    status, 200,
                    "filling the identity-source store (source {n}) returned {status} with \
                     {created:?}"
                );
            }
            let control =
                Answer::read(emulator.create_identity_source(&identity_source_body(
                    INSTANCE_ARN,
                    REGION,
                )).await);
            assert_eq!(
                (control.status, control.code.as_str()),
                (402, "ServiceQuotaExceededException"),
                "case {case:?}: the ceiling is a quota refusal for a conforming body, got \
                 {control:?}"
            );
            let answer = Answer::read(emulator.create_identity_source(&fault.body()).await);
            assert_eq!(
                answer, baseline,
                "case {case:?}: at the ceiling, expected the request-only refusal \
                 {baseline:?}, got {answer:?}"
            );
            assert_eq!(
                emulator.stored_identity_sources(),
                state::MAX_IDENTITY_SOURCES,
                "case {case:?}: the refused create changed what the store holds"
            );
        }

        // For a `ClientToken` the store has already answered, where a conforming body is
        // replayed.
        {
            let emulator = Emulator::new().await;
            let mut first = identity_source_body(INSTANCE_ARN, REGION);
            first["ClientToken"] = json!(SHARED_TOKEN);
            let (status, created) = emulator.create_identity_source(&first).await;
            assert_eq!(
                status, 200,
                "arranging the answered token returned {status} with {created:?}"
            );
            let control = Answer::read(emulator.create_identity_source(&first).await);
            assert_eq!(
                control.status, 200,
                "case {case:?}: an answered token replays a conforming body, got {control:?}"
            );
            let mut faulty = fault.body();
            faulty["ClientToken"] = json!(SHARED_TOKEN);
            let answer = Answer::read(emulator.create_identity_source(&faulty).await);
            assert_eq!(
                answer, baseline,
                "case {case:?}: with an answered token, expected the request-only refusal \
                 {baseline:?}, got {answer:?}"
            );
            assert_eq!(
                emulator.stored_identity_sources(),
                1,
                "case {case:?}: the refused create changed what the store holds"
            );
        }
    }
}

/// The write path that CHANGES a team holds the same order: the two refusals an
/// `Approvers` list earns from its own content are the answer for an ARN no team is stored
/// under, where a conforming change is a 404.
#[tokio::test]
async fn a_request_only_refusal_of_a_team_update_precedes_the_lookup() {
    // (case, the `Approvers` list the update asks for)
    let faults: [(&str, Value); 2] = [
        (
            "a PrimaryIdentitySourceArn that is no identity source's ARN",
            json!([{
                "PrimaryIdentityId": "identity-0001",
                "PrimaryIdentitySourceArn": "not-an-arn",
            }]),
        ),
        (
            "Approvers naming one identity twice",
            json!([approver(1), approver(1)]),
        ),
    ];

    for (case, approvers) in faults {
        let emulator = Emulator::new().await;
        let policy = emulator.published_policy_version().await;
        let (status, created) = emulator
            .create_team(&team_body(PROBE_NAME, 1, vec![approver(2)], &policy))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: creating the team returned {status} with {created:?}"
        );
        let stored_arn = created["Arn"].as_str().expect("the created team's ARN").to_string();
        let stored_version = created["VersionId"]
            .as_str()
            .expect("the created team's version")
            .to_string();

        // The column the others are compared against: the fault against the team the
        // store really holds.
        let patch = json!({ "Approvers": approvers });
        let baseline = Answer::read(emulator.update_team(&stored_arn, &patch).await);
        assert!(
            baseline.is_validation(),
            "case {case:?}: expected HTTP 400 ValidationException, got {baseline:?}"
        );

        // A well-formed team ARN of this account that no team is stored under: a
        // conforming change earns the 404, the faulty one earns the refusal above.
        let absent_arn = state::team_arn(REGION, "no-such-team");
        let control = Answer::read(
            emulator
                .update_team(&absent_arn, &json!({ "Description": "a conforming change" }))
                .await,
        );
        assert_eq!(
            (control.status, control.code.as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: a conforming change to an absent team is not found, got {control:?}"
        );
        let answer = Answer::read(emulator.update_team(&absent_arn, &patch).await);
        assert_eq!(
            answer, baseline,
            "case {case:?}: expected the request-only refusal {baseline:?}, got {answer:?}"
        );

        // Neither refused change touched the team the store holds.
        let (status, read) = emulator.get_team(&stored_arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: reading the team back returned {status} with {read:?}"
        );
        assert_eq!(
            read["VersionId"].as_str(),
            Some(stored_version.as_str()),
            "case {case:?}: a refused change moved the team's version: {read:?}"
        );
        assert!(
            read.get("PendingUpdate").is_none_or(Value::is_null),
            "case {case:?}: a refused change left a version waiting on the team: {read:?}"
        );
    }
}

/// `StartApprovalTeamBaseline` holds it too: an `ApproverIds` list that names one approver
/// twice is refused the same way whatever the store holds — for an ACTIVE team, for an ARN
/// no team is stored under, for a team that is not ACTIVE, and for an id the team does not
/// carry.
#[tokio::test]
async fn a_request_only_refusal_of_a_baseline_start_precedes_the_stores_own() {
    let emulator = Emulator::new().await;
    let policy = emulator.published_policy_version().await;
    let (status, created) = emulator
        .create_team(&team_body(
            PROBE_NAME,
            1,
            vec![approver(1)],
            &policy,
        ))
        .await;
    assert_eq!(
        status, 200,
        "creating the team returned {status} with {created:?}"
    );
    let active_arn = created["Arn"].as_str().expect("the created team's ARN").to_string();
    let team = emulator.team_once_active(&active_arn).await;
    let approver_id = team["Approvers"][0]["ApproverId"]
        .as_str()
        .expect("the active team's approver id")
        .to_string();

    // The column the others are compared against: the same approver named twice, on the
    // ACTIVE team that really carries it.
    let repeated = json!({ "ApproverIds": [approver_id.clone(), approver_id.clone()] });
    let baseline = Answer::read(emulator.start_baseline(&active_arn, &repeated).await);
    assert!(
        baseline.is_validation(),
        "expected HTTP 400 ValidationException for a repeated ApproverId, got {baseline:?}"
    );

    // A second team of the same store, left in the status a create leaves it in, so a
    // conforming start earns the status refusal below.
    let (status, pending) = emulator
        .create_team(&team_body("pending-team", 1, vec![approver(3)], &policy))
        .await;
    assert_eq!(
        status, 200,
        "creating the pending team returned {status} with {pending:?}"
    );
    let pending_arn = pending["Arn"].as_str().expect("the pending team's ARN").to_string();
    let absent_arn = state::team_arn(REGION, "no-such-team");

    // One row of the baseline-start table.
    struct BaselineRow<'a> {
        case: &'a str,
        /// The team the start addresses.
        arn: &'a str,
        /// The body a start that breaks no request-only rule sends there.
        conforming: Value,
        /// The body carrying the request-only fault: one approver named twice.
        faulty: Value,
        /// The answer the conforming start earns, which the faulty one must NOT be
        /// classified by.
        store_refusal: (u16, &'a str),
        /// The id the faulty body repeats — the only part of the request-only sentence
        /// that moves with the row.
        repeats: &'a str,
    }

    let rows = [
        BaselineRow {
            case: "an ARN no team is stored under",
            arn: absent_arn.as_str(),
            conforming: json!({ "ApproverIds": [approver_id.clone()] }),
            faulty: repeated.clone(),
            store_refusal: (404, "ResourceNotFoundException"),
            repeats: approver_id.as_str(),
        },
        BaselineRow {
            case: "a team that is not ACTIVE",
            arn: pending_arn.as_str(),
            conforming: json!({ "ApproverIds": [approver_id.clone()] }),
            faulty: repeated.clone(),
            store_refusal: (400, "ValidationException"),
            repeats: approver_id.as_str(),
        },
        BaselineRow {
            case: "an approver id the team does not carry",
            arn: active_arn.as_str(),
            conforming: json!({ "ApproverIds": ["approver-no-such"] }),
            faulty: json!({ "ApproverIds": ["approver-no-such", "approver-no-such"] }),
            store_refusal: (400, "ValidationException"),
            repeats: "approver-no-such",
        },
    ];

    for row in rows {
        let case = row.case;
        let (control_status, control_code) = row.store_refusal;
        let control = Answer::read(emulator.start_baseline(row.arn, &row.conforming).await);
        assert_eq!(
            (control.status, control.code.as_str()),
            (control_status, control_code),
            "case {case:?}: expected a start the store refuses for itself to earn \
             ({control_status}, {control_code}), got {control:?}"
        );
        assert_ne!(
            control, baseline,
            "case {case:?}: the store's own refusal must differ from the request-only one, \
             got {control:?}"
        );
        // The request-only refusal, which quotes the id the request repeated and nothing
        // else: the same status, the same code and the same sentence as the baseline.
        let expected = Answer {
            status: baseline.status,
            code: baseline.code.clone(),
            message: baseline.message.replace(approver_id.as_str(), row.repeats),
        };
        let answer = Answer::read(emulator.start_baseline(row.arn, &row.faulty).await);
        assert_eq!(
            answer, expected,
            "case {case:?}: expected the request-only refusal {expected:?}, got {answer:?}"
        );
    }
}
