// SPDX-License-Identifier: CC0-1.0

//! End-to-end wire tests for the WHOLE Studio app walk a polling client makes, teardown
//! included: `CreateDomain` -> the owner the app hangs off (`CreateUserProfile` or
//! `CreateSpace`) -> `CreateApp` -> the duplicate create the walk's verdict hangs on ->
//! `DeleteApp` -> the terminal record the teardown leaves.
//!
//! Every case goes over the wire (`POST /` with `X-Amz-Target: SageMaker.<Op>`,
//! `awsJson1_1`) through the same `MultiServiceRouter` the production router uses, so what
//! these tests exercise is what a real SDK client gets. The owner kind, the ARN builder and
//! the 200-or-fail call are `studio_member_clock`'s (`Member`, `member_arn`, `ok_in`), and
//! the domain helpers are `studio_user_profiles`' — nothing is re-implemented here.
//!
//! The RULE under test: every clock-owed Studio transition is materialised by the next
//! request that runs at or after a STORED instant — a read decides nothing, so the same read
//! repeated answers identically — and a transition is owed from the instant the call that
//! started it answers unless another operation's answer depends on the transient status, in
//! which case that status keeps a window of its own. A client that drives the chain with the
//! documented poll-until-settled loop therefore spends a probe on the gated links only (a
//! domain's provisioning, which is the one state its member-creates are refused in; a
//! space's, which the Studio landing it publishes reports; an app's launch and its teardown,
//! which its own duplicate-create and second-delete refusals name), reaches the END of the
//! walk, and gets the answers past it.
//!
//! What this suite adds beyond the sibling Studio suites: `studio_member_clock` walks the
//! chain as far as the app's launch and `studio_app_lifecycle` drives the teardown of apps
//! seeded under a seeded domain — neither walks CreateDomain -> owner -> CreateApp ->
//! DeleteApp -> `Deleted` as ONE client journey, which is what a Studio flow is and what has
//! to end in a verdict: the app settles `InService`, a second `CreateApp` for the same five
//! members is refused `ResourceInUse` naming the app's ARN and the status it is in while the
//! listing still shows exactly that one app, the same `AppType`/`AppName` under another owner
//! of the same domain is its own app, and the app the walk deletes settles on the terminal
//! `Deleted` with its record STILL describable under the ARN the create minted — never a
//! not-found. The rows span both owner kinds, three Regions, three app types and the name
//! shapes the modelled patterns admit.
//!
//! Nothing here sleeps for a span or asserts on elapsed time: every wait is a poll for the
//! CONDITION the clock owes, under a generous deadline.

use std::time::Instant;

use serde_json::{json, Value};
use service_com_amazonaws_sagemaker_sagemaker::state::{APP_STATUS_DELETED, APP_STATUS_IN_SERVICE};

use crate::inference_deployment_lifecycle::{error_code, message, str_field, Emulator};
use crate::studio_member_clock::{member_arn, ok_in, Member};
use crate::studio_user_profiles::{
    minimal_domain_with_auth, wait_for_domain_in_service, POLL_INTERVAL, SETTLE_DEADLINE,
};

/// The `<kind>` segment an app's ARN carries, fixed by `AppArn`'s modelled pattern
/// (`^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:app/`).
const APP_ARN_KIND: &str = "app";

/// One row of the walk table: the Region the client signs for, the domain it creates, the
/// kind of principal the app hangs off, the owner names (the app's own, and the second owner
/// the same-name control uses when the row has one) and the app type and name the remaining
/// two identifying members carry.
struct WalkRow {
    case: &'static str,
    region: &'static str,
    /// Inside `DomainName`'s modelled `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`.
    domain_name: &'static str,
    owner: Member,
    /// Inside the owner members' modelled `^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`.
    owner_name: &'static str,
    /// The other owner of the SAME domain the same `AppType`/`AppName` is launched under,
    /// or `None` for a row that weighs one owner only.
    second_owner: Option<&'static str>,
    /// A member of `AppType` the service still serves.
    app_type: &'static str,
    /// Inside `AppName`'s modelled `len 0..63, ^[a-zA-Z0-9](-*[a-zA-Z0-9]){0,62}$`.
    app_name: String,
}

impl WalkRow {
    /// The five members that identify one of this row's apps, i.e. the whole input of
    /// `DescribeApp` and `DeleteApp` and the identifying part of `CreateApp`'s.
    fn app(&self, domain_id: &str, owner_name: &str) -> Value {
        json!({
            "DomainId": domain_id,
            self.owner.name_member(): owner_name,
            "AppType": self.app_type,
            "AppName": self.app_name,
        })
    }

    /// The ARN that app resolves to: an app is identified by five members, so its ARN names
    /// the domain, the owner, the type and the name.
    fn app_arn(&self, domain_id: &str, owner_name: &str) -> String {
        member_arn(
            self.region,
            APP_ARN_KIND,
            domain_id,
            &format!("{owner_name}/{}/{}", self.app_type, self.app_name),
        )
    }
}

/// Poll `target` in `region` for the resource `body` names until it reports `expected`,
/// answering the read that observed it.
///
/// The one poll loop this suite waits with: every transition of the walk is the clock's, so
/// what a client waits for is the CONDITION rather than a span, under a deadline far longer
/// than any span the state owes. Every probe must be ANSWERED — a record the walk is still
/// polling is a record that stays describable — so a refusal on the way fails the case
/// rather than spinning.
async fn wait_for_status(
    emulator: &Emulator,
    case: &str,
    region: &str,
    target: &str,
    body: &Value,
    expected: &str,
) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = ok_in(emulator, case, region, target, body).await;
        if str_field(&read, "Status") == expected {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {target} must report {expected} on the clock, last read {read}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Create the owner `owner_name` of `domain_id` and leave it settled.
///
/// The link whose transient status gates nothing is asserted settled on EXACTLY ONE read,
/// taken straight after the create the way a polling client's first probe is, so the client
/// spends none of its interval there; the link that keeps a window is polled for the
/// condition.
async fn settled_owner(
    emulator: &Emulator,
    case: &str,
    region: &str,
    domain_id: &str,
    owner: Member,
    owner_name: &str,
) {
    let body = json!({ "DomainId": domain_id, owner.name_member(): owner_name });
    ok_in(emulator, case, region, owner.create(), &body).await;
    if owner.window_is_weighed() {
        wait_for_status(
            emulator,
            case,
            region,
            owner.describe(),
            &body,
            owner.settled(),
        )
        .await;
        return;
    }
    let read = ok_in(emulator, case, region, owner.describe(), &body).await;
    assert_eq!(
        str_field(&read, "Status"),
        owner.settled(),
        "case {case:?}: the first request after {} must report {}, got {read}",
        owner.create(),
        owner.settled()
    );
}

/// RULE: a client that polls each link of the Studio chain for the CONDITION the clock owes
/// it walks the whole chain — domain, the owner the app hangs off, the app's launch, the
/// app's teardown — and reaches the answers past it: the app settles `InService`, a second
/// `CreateApp` for the same five members is refused `ResourceInUse` naming the app's ARN and
/// the status it is in while the listing still shows exactly that one app, the same
/// `AppType`/`AppName` under another owner of the same domain is its own app, and the deleted
/// app settles on the terminal `Deleted` with its record still describable under the ARN the
/// create minted. Every transition is the clock's: each read answers what a stored instant
/// had already made due, so repeating a read answers identically.
#[tokio::test]
async fn the_studio_app_walk_reaches_its_verdict_for_a_polling_client() {
    // Rows differ along what the rule generalises over: the kind of principal the app hangs
    // off (one whose window nothing weighs, one whose window is weighed), the Region signed
    // for, the `AppType`, the name shapes the modelled patterns admit (ordinary, a single
    // character, the 63-character maximum) and whether a second owner of the same domain
    // takes the same app name.
    let rows: Vec<WalkRow> = vec![
        WalkRow {
            case: "a JupyterServer app under a user profile",
            region: "us-east-1",
            domain_name: "studio-walk-profiles",
            owner: Member::UserProfile,
            owner_name: "scientist",
            second_owner: Some("analyst"),
            app_type: "JupyterServer",
            app_name: "default".to_string(),
        },
        WalkRow {
            case: "a JupyterLab app under a one-character profile name in another Region",
            region: "eu-west-1",
            domain_name: "studio-walk-lab",
            owner: Member::UserProfile,
            owner_name: "a",
            second_owner: Some("b"),
            app_type: "JupyterLab",
            // The longest `AppName` the modelled pattern admits.
            app_name: format!("l{}", "a".repeat(62)),
        },
        WalkRow {
            case: "a CodeEditor app owned by a space",
            region: "ap-southeast-2",
            domain_name: "studio-walk-space",
            owner: Member::Space,
            owner_name: "team-space",
            second_owner: None,
            app_type: "CodeEditor",
            app_name: "editor-1".to_string(),
        },
    ];

    for row in &rows {
        let case = row.case;
        let region = row.region;
        let emulator = Emulator::new();

        // The domain the chain starts at: its provisioning keeps a window of its own, because
        // the refusal its member-creates take exists in no other state, so the client polls
        // for the condition.
        let created = ok_in(
            &emulator,
            case,
            region,
            "CreateDomain",
            &minimal_domain_with_auth(row.domain_name, "IAM"),
        )
        .await;
        let domain_id = str_field(&created, "DomainId");
        wait_for_domain_in_service(&emulator, region, &domain_id).await;

        // The owner the app hangs off, and the second owner the same-name control uses.
        settled_owner(&emulator, case, region, &domain_id, row.owner, row.owner_name).await;
        if let Some(second) = row.second_owner {
            settled_owner(&emulator, case, region, &domain_id, row.owner, second).await;
        }

        // The app itself, polled for the condition its launch window owes.
        let app = row.app(&domain_id, row.owner_name);
        let arn = row.app_arn(&domain_id, row.owner_name);
        let launched = ok_in(&emulator, case, region, "CreateApp", &app).await;
        assert_eq!(
            str_field(&launched, "AppArn"),
            arn,
            "case {case:?}: CreateApp mints the ARN the five members give, got {launched}"
        );
        let in_service = wait_for_status(
            &emulator,
            case,
            region,
            "DescribeApp",
            &app,
            APP_STATUS_IN_SERVICE,
        )
        .await;
        assert_eq!(
            str_field(&in_service, "AppArn"),
            arn,
            "case {case:?}: the reader replays the stored ARN, got {in_service}"
        );
        let again = ok_in(&emulator, case, region, "DescribeApp", &app).await;
        assert_eq!(
            again, in_service,
            "case {case:?}: a settled app must read back identically, got {again}"
        );

        // Everything past the launch, which a client that never reached the end of the walk
        // could not ask: the duplicate create is refused over the status the app is in, and
        // it stored nothing.
        let (status, refused) = emulator.call_in(region, "CreateApp", &app).await;
        let expected = format!(
            "App [{arn}] is currently in [{APP_STATUS_IN_SERVICE}] status. To restart the \
             App, wait until it is in Deleted or Failed status."
        );
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ResourceInUse"),
            "case {case:?}: a second create of a running app must be refused in use, got \
             {status} with {refused}"
        );
        assert_eq!(
            message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            message(&refused)
        );
        let listed = ok_in(
            &emulator,
            case,
            region,
            "ListApps",
            &json!({
                "DomainIdEquals": domain_id,
                row.owner.list_filter(): row.owner_name,
            }),
        )
        .await;
        let apps = listed
            .get("Apps")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case:?}: expected an Apps list in {listed}"));
        assert_eq!(
            apps.len(),
            1,
            "case {case:?}: the refused create stored nothing, so one app is listed for that \
             owner, got {listed}"
        );
        assert_eq!(
            (
                str_field(&apps[0], "AppName"),
                str_field(&apps[0], "AppType")
            ),
            (row.app_name.clone(), row.app_type.to_string()),
            "case {case:?}: the listed app is the one the walk launched, got {listed}"
        );

        // The same type and name under the OTHER owner of the same domain is a different
        // app, which reaches its own settled status.
        if let Some(second) = row.second_owner {
            let other = row.app(&domain_id, second);
            let accepted = ok_in(&emulator, case, region, "CreateApp", &other).await;
            assert_eq!(
                str_field(&accepted, "AppArn"),
                row.app_arn(&domain_id, second),
                "case {case:?}: the same app name under another owner is its own app, got \
                 {accepted}"
            );
            wait_for_status(
                &emulator,
                case,
                region,
                "DescribeApp",
                &other,
                APP_STATUS_IN_SERVICE,
            )
            .await;
        }

        // The teardown the walk ends in: the app settles on the terminal status and its
        // record keeps answering for it under the ARN the create minted.
        ok_in(&emulator, case, region, "DeleteApp", &app).await;
        let deleted = wait_for_status(
            &emulator,
            case,
            region,
            "DescribeApp",
            &app,
            APP_STATUS_DELETED,
        )
        .await;
        assert_eq!(
            str_field(&deleted, "AppArn"),
            arn,
            "case {case:?}: a deleted app stays describable under its original ARN, got \
             {deleted}"
        );
        let again = ok_in(&emulator, case, region, "DescribeApp", &app).await;
        assert_eq!(
            again, deleted,
            "case {case:?}: the terminal record must read back identically, got {again}"
        );
    }
}
