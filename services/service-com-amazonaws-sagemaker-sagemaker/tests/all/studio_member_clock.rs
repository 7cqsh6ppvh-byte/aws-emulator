// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for WHEN the clock-owed provisioning of a Studio domain's MEMBERS
//! becomes observable, and for the Studio chain a client walks with the documented
//! poll-until-settled loop: domain -> user profile -> space -> app.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets. The harness (`Emulator`,
//! `error_code`, `message`, `str_field`) is the one `inference_deployment_lifecycle`
//! defines for this target.
//!
//! The RULE under test: a create that DECIDES its whole resource and whose transient status
//! no other operation's answer depends on owes the move out of that status from the instant
//! it answers, so the FIRST request after the create reports the settled resource and a
//! client polling for the condition spends none of its interval on the transition — which
//! is what `CreateUserProfile` does. Where another answer DOES depend on the transient
//! status, the status keeps a window of its own: a domain is `Pending` for a span after
//! `CreateDomain`, which is the only state its member-creates and its presigned sign-in URL
//! are refused in; a space keeps the window the Studio landing it publishes reports; and an
//! app keeps the launch window its own duplicate-create refusal names. So a chain of Studio
//! creates costs a polling client one interval for the gated links only, and everything past
//! the chain — the duplicate `CreateApp` refused `ResourceInUse`, the listing that still
//! shows one app, the same app name under a second profile — is reachable.
//!
//! Nothing here sleeps for a span or asserts on elapsed time: every wait is a poll for the
//! CONDITION the clock owes, under a generous deadline, and a case that needs a transient
//! status moves the stored due instant instead of racing one.

use std::time::{Instant, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state::{
    self as sm, ComAmazonawsSagemakerSagemakerState, APP_STATUS_IN_SERVICE, APP_STATUS_PENDING,
    DOMAIN_STATUS_PENDING, SPACE_STATUS_IN_SERVICE, SPACE_STATUS_PENDING,
    USER_PROFILE_STATUS_IN_SERVICE, USER_PROFILE_STATUS_PENDING,
};

use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator, ACCOUNT};
use crate::studio_user_profiles::{
    minimal_domain_with_auth, seed_studio_domain, wait_for_domain_in_service, POLL_INTERVAL,
    SETTLE_DEADLINE,
};

/// Which member of a domain a row of the settle table creates.
///
/// Shared with this crate's other Studio suites (`crate::studio_member_clock::Member`): the
/// principal a Studio app hangs off is one of these two, so the suite that walks the whole
/// app lifecycle names the owner kind with this enum rather than keeping a second copy of it.
#[derive(Clone, Copy)]
pub(crate) enum Member {
    /// `CreateUserProfile` / `DescribeUserProfile`, keyed by `UserProfileName`.
    UserProfile,
    /// `CreateSpace` / `DescribeSpace`, keyed by `SpaceName`.
    Space,
}

impl Member {
    /// The member the request names the resource by.
    pub(crate) fn name_member(self) -> &'static str {
        match self {
            Self::UserProfile => "UserProfileName",
            Self::Space => "SpaceName",
        }
    }

    /// The operation that creates it.
    pub(crate) fn create(self) -> &'static str {
        match self {
            Self::UserProfile => "CreateUserProfile",
            Self::Space => "CreateSpace",
        }
    }

    /// The operation that reads it back.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Self::UserProfile => "DescribeUserProfile",
            Self::Space => "DescribeSpace",
        }
    }

    /// The output member carrying the resource's own ARN.
    fn arn_member(self) -> &'static str {
        match self {
            Self::UserProfile => "UserProfileArn",
            Self::Space => "SpaceArn",
        }
    }

    /// The `<kind>` segment the member's ARN carries, fixed by the modelled patterns of
    /// `UserProfileArn` (`…:user-profile/`) and `SpaceArn` (`…:space/`).
    fn arn_kind(self) -> &'static str {
        match self {
            Self::UserProfile => "user-profile",
            Self::Space => "space",
        }
    }

    /// The `Status` value the member settles on: the `InService` member of
    /// `UserProfileStatus` and of `SpaceStatus`.
    pub(crate) fn settled(self) -> &'static str {
        match self {
            Self::UserProfile => USER_PROFILE_STATUS_IN_SERVICE,
            Self::Space => SPACE_STATUS_IN_SERVICE,
        }
    }

    /// The `Status` value the member is created in, i.e. the `Pending` member of its own
    /// status enum.
    fn launching(self) -> &'static str {
        match self {
            Self::UserProfile => USER_PROFILE_STATUS_PENDING,
            Self::Space => SPACE_STATUS_PENDING,
        }
    }

    /// Whether the member's transient status is one ANOTHER answer depends on, so it keeps
    /// a window of its own: a space's is — the Studio landing a space publishes serves
    /// nothing while the space is not `InService` and reports that status instead — and a
    /// user profile's is not.
    pub(crate) fn window_is_weighed(self) -> bool {
        match self {
            Self::UserProfile => false,
            Self::Space => true,
        }
    }

    /// `ListApps`'s member that filters a listing to the apps this kind of member owns.
    ///
    /// Each of the two excludes the other, because an app has exactly one owner
    /// (`crate::state::APP_SEARCH_OWNER_EXCLUSIVE`).
    pub(crate) fn list_filter(self) -> &'static str {
        match self {
            Self::UserProfile => "UserProfileNameEquals",
            Self::Space => "SpaceNameEquals",
        }
    }
}

/// One row of the member-settle table.
struct MemberRow {
    case: &'static str,
    region: &'static str,
    /// A `DomainId` inside the modelled `^d-(-*[a-z0-9]){1,61}$`, seeded for the row.
    domain_id: &'static str,
    /// The member's own name, inside the modelled
    /// `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`.
    name: String,
    member: Member,
    /// The optional members the create carries beyond the two required ones.
    extra: Value,
}

/// The ARN the member `name` of `domain_id` resolves to in `region`.
pub(crate) fn member_arn(region: &str, kind: &str, domain_id: &str, name: &str) -> String {
    format!("arn:aws:sagemaker:{region}:{ACCOUNT}:{kind}/{domain_id}/{name}")
}

/// Call `target` in `region` and require a 200, returning the parsed output.
pub(crate) async fn ok_in(
    emulator: &Emulator,
    case: &str,
    region: &str,
    target: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = emulator.call_in(region, target, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target} {body}, got {status} with {parsed}"
    );
    parsed
}

/// RULE: a Studio member's create decides the whole member, so its move to `InService` is
/// owed from the instant that call answers — the FIRST request after the create reports the
/// settled member and a client polling for the condition pays none of its interval — unless
/// another answer depends on the transient status, in which case it keeps a window of its
/// own and the move falls due a span later. A user profile's `Pending` gates nothing; a
/// space's is reported by the Studio landing that space publishes, which serves nothing
/// while it holds. Either way the move is the CLOCK's: a read decides nothing, so the same
/// read repeated answers identically.
#[tokio::test]
async fn a_studio_member_settles_for_the_next_request_unless_its_window_is_weighed() {
    // Rows differ along what the rule generalises over: which member is created, the Region
    // signed for, the name shape the modelled pattern admits (one character, hyphenated,
    // mixed case, digits, the 63-character maximum) and which optional members the create
    // carries.
    let rows: Vec<MemberRow> = vec![
        MemberRow {
            case: "a minimal user profile",
            region: "us-east-1",
            domain_id: "d-settle1",
            name: "researcher".to_string(),
            member: Member::UserProfile,
            extra: json!({}),
        },
        MemberRow {
            case: "a single-character profile name in another Region",
            region: "eu-west-1",
            domain_id: "d-settle2",
            name: "a".to_string(),
            member: Member::UserProfile,
            extra: json!({ "Tags": [{ "Key": "team", "Value": "research" }] }),
        },
        MemberRow {
            case: "the longest profile name the pattern admits",
            region: "ap-southeast-2",
            domain_id: "d-settle3",
            name: format!("a{}", "b".repeat(62)),
            member: Member::UserProfile,
            extra: json!({}),
        },
        MemberRow {
            case: "a minimal space",
            region: "us-west-2",
            domain_id: "d-settle4",
            name: "team-space".to_string(),
            member: Member::Space,
            extra: json!({}),
        },
        MemberRow {
            case: "a digits-only space name carrying settings",
            region: "eu-central-1",
            domain_id: "d-settle5",
            name: "2024".to_string(),
            member: Member::Space,
            extra: json!({ "SpaceSharingSettings": { "SharingType": "Private" } }),
        },
        MemberRow {
            case: "the longest space name the pattern admits",
            region: "us-east-2",
            domain_id: "d-settle6",
            name: format!("S{}", "p".repeat(62)),
            member: Member::Space,
            extra: json!({}),
        },
    ];

    for row in &rows {
        let MemberRow {
            case,
            region,
            domain_id,
            name,
            member,
            extra,
        } = row;
        let emulator = Emulator::new();
        // The domain is seeded already provisioned: what this table weighs is the MEMBER's
        // own transition, and the domain's window has a test of its own below.
        seed_studio_domain(&emulator, region, domain_id);

        let mut request = json!({ "DomainId": domain_id, member.name_member(): name });
        for (field, value) in extra.as_object().expect("the extra members form an object") {
            request[field] = value.clone();
        }
        let created = ok_in(&emulator, case, region, member.create(), &request).await;
        let expected_arn = member_arn(region, member.arn_kind(), domain_id, name);
        assert_eq!(
            str_field(&created, member.arn_member()),
            expected_arn,
            "case {case:?}: the create mints the member's own ARN, got {created}"
        );

        // EXACTLY ONE read, taken straight after the create, the way a polling client's
        // first probe is: the member whose window nothing weighs must already report
        // settled, and the one whose window is weighed must still report launching.
        let read = json!({ "DomainId": domain_id, member.name_member(): name });
        let described = ok_in(&emulator, case, region, member.describe(), &read).await;
        let expected_status = if member.window_is_weighed() {
            member.launching()
        } else {
            member.settled()
        };
        assert_eq!(
            str_field(&described, "Status"),
            expected_status,
            "case {case:?}: the first request after the create must report \
             {expected_status}, got {described}"
        );
        assert_eq!(
            str_field(&described, member.arn_member()),
            expected_arn,
            "case {case:?}: the reader replays the stored ARN, got {described}"
        );

        // A read materialises only what the clock had already made due, so reading again
        // answers identically for a member whose transition is not due yet, and the member
        // that keeps a window reaches the same settled status on the clock.
        if member.window_is_weighed() {
            let deadline = Instant::now() + SETTLE_DEADLINE;
            loop {
                let read_again = ok_in(&emulator, case, region, member.describe(), &read).await;
                if str_field(&read_again, "Status") == member.settled() {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "case {case:?}: the member must reach {} on the clock, last read \
                     {read_again}",
                    member.settled()
                );
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
        let again = ok_in(&emulator, case, region, member.describe(), &read).await;
        let settled = ok_in(&emulator, case, region, member.describe(), &read).await;
        assert_eq!(
            settled, again,
            "case {case:?}: a settled member must read back identically, got {settled}"
        );
        assert_eq!(
            str_field(&settled, "Status"),
            member.settled(),
            "case {case:?}: every member reaches {} on the clock, got {settled}",
            member.settled()
        );
    }
}

/// RULE: the links of the Studio chain whose transient status another answer depends on keep
/// a window of their own — a domain is `Pending` for a span after `CreateDomain`, the only
/// state its member-creates are refused in — while the links whose transient status gates
/// nothing are settled for the next request, so a client walking domain -> profile -> space
/// -> app reaches the end of the chain and the assertions past it: a second `CreateApp` for
/// the same five members is refused `ResourceInUse` naming the app and the status it is in,
/// the listing still shows exactly one app for that owner, and the same `AppType`/`AppName`
/// under another profile of the same domain is admitted.
#[tokio::test]
async fn the_studio_chain_is_walked_without_a_poll_interval_per_member() {
    let region = "us-west-2";
    let emulator = Emulator::new();

    let created = ok_in(
        &emulator,
        "chain",
        region,
        "CreateDomain",
        &minimal_domain_with_auth("studio-chain", "IAM"),
    )
    .await;
    let domain_id = str_field(&created, "DomainId");

    // The domain's own provisioning keeps its window: the request that follows the create
    // reads it, which is what makes the refusals that exist only in that state reachable.
    let described = ok_in(
        &emulator,
        "chain",
        region,
        "DescribeDomain",
        &json!({ "DomainId": domain_id }),
    )
    .await;
    assert_eq!(
        str_field(&described, "Status"),
        DOMAIN_STATUS_PENDING,
        "case chain: the read after CreateDomain must report the provisioning domain, got \
         {described}"
    );
    wait_for_domain_in_service(&emulator, region, &domain_id).await;

    // Both profiles of the domain: each is settled for the FIRST request after its create,
    // so this part of the walk takes one probe per profile and sleeps for none.
    let profiles = ["scientist", "analyst"];
    for profile in profiles {
        ok_in(
            &emulator,
            profile,
            region,
            "CreateUserProfile",
            &json!({ "DomainId": domain_id, "UserProfileName": profile }),
        )
        .await;
        let read = ok_in(
            &emulator,
            profile,
            region,
            "DescribeUserProfile",
            &json!({ "DomainId": domain_id, "UserProfileName": profile }),
        )
        .await;
        assert_eq!(
            str_field(&read, "Status"),
            USER_PROFILE_STATUS_IN_SERVICE,
            "case {profile}: the first request after CreateUserProfile must report \
             {USER_PROFILE_STATUS_IN_SERVICE}, got {read}"
        );
    }
    // The space of the same domain keeps a window of its own, because the landing it
    // publishes reports that status: the read after the create still sees it launching, and
    // the client polls for the condition.
    let space = json!({ "DomainId": domain_id, "SpaceName": "shared" });
    ok_in(&emulator, "space", region, "CreateSpace", &space).await;
    let read = ok_in(&emulator, "space", region, "DescribeSpace", &space).await;
    assert_eq!(
        str_field(&read, "Status"),
        SPACE_STATUS_PENDING,
        "case space: the read after CreateSpace must report the launching space, got {read}"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = ok_in(&emulator, "space", region, "DescribeSpace", &space).await;
        if str_field(&described, "Status") == SPACE_STATUS_IN_SERVICE {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case space: the space must reach {SPACE_STATUS_IN_SERVICE} on the clock, last \
             read {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // The app the chain ends in, launched for the first profile and polled for the
    // CONDITION its launch window owes.
    let app = json!({
        "DomainId": domain_id,
        "UserProfileName": profiles[0],
        "AppType": "JupyterServer",
        "AppName": "default"
    });
    ok_in(&emulator, "app", region, "CreateApp", &app).await;
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let described = ok_in(&emulator, "app", region, "DescribeApp", &app).await;
        if str_field(&described, "Status") == APP_STATUS_IN_SERVICE {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case app: the app must reach {APP_STATUS_IN_SERVICE} on the clock, last read \
             {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }

    // Everything past the chain, which a client that paid an interval per member never
    // reached: the duplicate create is refused, nothing was stored for it, and the same app
    // under the OTHER profile of the domain is admitted.
    let (status, refused) = emulator.call_in(region, "CreateApp", &app).await;
    let expected = format!(
        "App [{}] is currently in [{APP_STATUS_IN_SERVICE}] status. To restart the App, wait \
         until it is in Deleted or Failed status.",
        member_arn(
            region,
            "app",
            &domain_id,
            &format!("{}/JupyterServer/default", profiles[0])
        )
    );
    assert_eq!(
        (status, error_code(&refused).as_str()),
        (400, "ResourceInUse"),
        "case duplicate-app: a second create of a running app must be refused in use, got \
         {status} with {refused}"
    );
    assert_eq!(
        message(&refused),
        expected,
        "case duplicate-app: expected {expected:?}, got {:?}",
        message(&refused)
    );
    let listed = ok_in(
        &emulator,
        "duplicate-app",
        region,
        "ListApps",
        &json!({ "DomainIdEquals": domain_id, "UserProfileNameEquals": profiles[0] }),
    )
    .await;
    let apps = listed
        .get("Apps")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected an Apps list in {listed}"));
    assert_eq!(
        apps.len(),
        1,
        "case duplicate-app: the refused create stored nothing, so one app is listed for \
         that owner, got {listed}"
    );
    let under_other_profile = json!({
        "DomainId": domain_id,
        "UserProfileName": profiles[1],
        "AppType": "JupyterServer",
        "AppName": "default"
    });
    let accepted = ok_in(
        &emulator,
        "other-profile",
        region,
        "CreateApp",
        &under_other_profile,
    )
    .await;
    assert_eq!(
        str_field(&accepted, "AppArn"),
        member_arn(
            region,
            "app",
            &domain_id,
            &format!("{}/JupyterServer/default", profiles[1])
        ),
        "case other-profile: the same app name under another profile is its own app, got \
         {accepted}"
    );
}

/// RULE: the status a duplicate `CreateApp` reports is the one the addressed app is in at
/// that instant, read from state — the app's own launch window is observable, so both the
/// status it launches in and the one it settles on reach that refusal.
#[tokio::test]
async fn a_duplicate_app_create_reports_whichever_status_the_app_is_in() {
    // Rows differ along the status the app is in when the duplicate arrives — the two
    // members of `AppStatus` a launched app passes through
    // (`smithy_query(query="shape", shape="AppStatus")`: `Deleted | Deleting | Failed |
    // InService | Pending`) — and along the `AppType` and owner name shapes.
    for (case, app_type, app_name, status) in [
        (
            "a launching JupyterServer app",
            "JupyterServer",
            "default",
            APP_STATUS_PENDING,
        ),
        (
            "a running JupyterLab app",
            "JupyterLab",
            "lab",
            APP_STATUS_IN_SERVICE,
        ),
        (
            "a launching CodeEditor app under a one-character name",
            "CodeEditor",
            "c",
            APP_STATUS_PENDING,
        ),
    ] {
        let region = "us-east-1";
        let domain_id = "d-dupapp";
        let profile = "owner";
        let emulator = Emulator::new();
        crate::studio_user_profiles::seed_studio_owner(&emulator, region, domain_id, profile);

        let app = json!({
            "DomainId": domain_id,
            "UserProfileName": profile,
            "AppType": app_type,
            "AppName": app_name
        });
        ok_in(&emulator, case, region, "CreateApp", &app).await;

        // The stored launch instant is moved rather than raced: a row that weighs the
        // launching status holds it well ahead, and one that weighs the settled status
        // brings it into the past.
        {
            let store = emulator
                .engine
                .state::<ComAmazonawsSagemakerSagemakerState>();
            let mut store = store.lock();
            let key = sm::app_key(
                domain_id,
                Some(profile),
                None,
                app_type,
                app_name,
            )
            .unwrap_or_else(|refusal| panic!("case {case:?}: the app key resolves, got {refusal}"));
            let stored = store
                .apps
                .get_mut(&key)
                .unwrap_or_else(|| panic!("case {case:?}: the created app must be stored"));
            stored.in_service_at = if status == APP_STATUS_PENDING {
                SystemTime::now() + SETTLE_DEADLINE
            } else {
                SystemTime::now()
            };
        }

        let described = ok_in(&emulator, case, region, "DescribeApp", &app).await;
        assert_eq!(
            str_field(&described, "Status"),
            status,
            "case {case:?}: the app must be read in the status the row weighs, got {described}"
        );

        let (http, refused) = emulator.call_in(region, "CreateApp", &app).await;
        let expected = format!(
            "App [{}] is currently in [{status}] status. To restart the App, wait until it is \
             in Deleted or Failed status.",
            member_arn(
                region,
                "app",
                domain_id,
                &format!("{profile}/{app_type}/{app_name}")
            )
        );
        assert_eq!(
            (http, error_code(&refused).as_str()),
            (400, "ResourceInUse"),
            "case {case:?}: the duplicate create must be refused in use, got {http} with \
             {refused}"
        );
        assert_eq!(
            message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            message(&refused)
        );
    }
}
