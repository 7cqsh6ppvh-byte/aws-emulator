// SPDX-License-Identifier: CC0-1.0

//! The two facts about a Managed Microsoft AD directory that only the CONTROL plane holds
//! and the DATA plane answers from, driven across both planes over one shared engine: the
//! TRUSTS the directory holds, which decide which realms its data plane can be asked about,
//! and the ACTIVITY of a directory account, which the control plane's password reset and the
//! data plane's deactivation both move.
//!
//! Every call goes through the router the way a client's does — `awsJson1_1` with an
//! `X-Amz-Target` for `ds`, `restJson1` with `?DirectoryId=` for `ds-data` — so nothing here
//! reaches into either store and every answer is computed from what the other plane
//! persisted.
//!
//! RULE 1 (the realm scope): a realm-valued member of the data plane names the domain the
//! objects a call is about live in, and it reaches outside the directory's own domain only
//! across a trust the directory HOLDS — so the domain of a trust the control plane has
//! established is served (this plane holds the objects of the directory's own domain, so
//! such a call reports none of them), while a domain the directory neither owns nor trusts
//! is refused with the modelled `ValidationException` and the `Reason` the model declares
//! for it, `INVALID_REALM`. The reachable set follows the trust: the same realm that is
//! served while the relationship is held is refused again once the teardown has taken it
//! away.
//!
//! RULE 2 (the account's activity): an account of the directory is active exactly while it
//! has a password and has not been deactivated since — `ds:ResetUserPassword` sets the
//! password that makes it usable ("Disabled users will become enabled and can be
//! authenticated following the API call"), and `ds-data:DisableUser` deactivates it — and
//! neither call replaces the account: its `SID` and the names derived from the directory's
//! domain are the same before and after.
//!
//! Every state either rule waits for is POLLED for through the API the way a client's waiter
//! polls, so no case depends on how fast the host runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The signing names that claim a request for each plane.
const DS: &str = "ds";
const DS_DATA: &str = "ds-data";

/// The `X-Amz-Target` prefix Directory Service names an operation under: its service shape's
/// name. (`ds-data` is `restJson1` and carries none.)
const DS_TARGET_PREFIX: &str = "DirectoryService_20150416";

/// The domain the directory under test is created in, and the domain of the relationship it
/// establishes — neither under a top-level domain nothing can resolve, so the trust the
/// control plane establishes settles rather than failing.
const OWN_DOMAIN: &str = "corp.sim2real.net";
const TRUSTED_DOMAIN: &str = "trusted.sim2real.net";

/// A domain no trust of the directory names, so it stays a domain the directory cannot
/// reach.
const UNTRUSTED_DOMAIN: &str = "elsewhere.sim2real.net";

/// Passwords the modelled patterns admit: the directory's administrator, the trust's own, and
/// the one the control plane resets a user's to.
const PASSWORD: &str = "Sim2Real#Pass99";
const TRUST_PASSWORD: &str = "Tru5t-P@ssword 1";
const USER_PASSWORD: &str = "Sim2Real#User77";

/// The account the activity rules are about, and a name the directory never holds.
const USER: &str = "jdoe";
const ABSENT_USER: &str = "never.created";

/// The stage a directory in service reports, and the data-access status an enabled directory
/// reports (`smithy_query(query="shape", shape="DirectoryStage")`,
/// `smithy_query(query="shape", shape="DataAccessStatus")`).
const STAGE_ACTIVE: &str = "Active";
const DATA_ACCESS_ENABLED: &str = "Enabled";

/// The `TrustState` a relationship that is established reports
/// (`smithy_query(query="shape", shape="TrustState")`).
const TRUST_STATE_CREATED: &str = "Created";

/// The modelled error shapes and reason these cases expect
/// (`smithy_query(query="operation",operation="ListGroups")`,
/// `smithy_query(query="shape",shape="ValidationExceptionReason")`).
const VALIDATION_EXCEPTION: &str = "ValidationException";
const NOT_FOUND: &str = "ResourceNotFoundException";
const INVALID_REALM: &str = "INVALID_REALM";

/// How long a polled state may take to settle before a case fails: far longer than any span
/// either plane publishes, so a loaded or faster host changes nothing about the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a poll asks again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Both Directory Service planes over ONE shared engine, as the production router mounts
/// them.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise handler behaviour, not request signing.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_directoryservice_directoryservice_20150416::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_directoryservicedata_directoryservicedata::EmulatedService::new(
                engine,
            ),
        );
        Self { router }
    }

    async fn dispatch(
        &self,
        signing_name: &str,
        uri: &str,
        target: Option<String>,
        body: Value,
    ) -> (u16, Value) {
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/{REGION}/{signing_name}/aws4_request, \
             SignedHeaders=host, Signature=0000"
        );
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://localhost:9297{uri}"))
            .header("host", "localhost:9297")
            .header("authorization", authorization)
            .header("content-type", "application/x-amz-json-1.1");
        if let Some(target) = target {
            request = request.header("x-amz-target", target);
        }
        let response = self
            .router
            .dispatch(
                request
                    .body(Bytes::from(body.to_string()))
                    .expect("a well-formed request"),
            )
            .await;
        let status = response.status().as_u16();
        let raw = response.into_body();
        let parsed = if raw.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&raw).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One control-plane call: its status and its parsed body.
    async fn ds_call(&self, operation: &str, body: Value) -> (u16, Value) {
        self.dispatch(DS, "/", Some(format!("{DS_TARGET_PREFIX}.{operation}")), body)
            .await
    }

    /// One control-plane call that must succeed.
    async fn ds(&self, operation: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self.ds_call(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ds {operation} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One data-plane call: its status and its parsed body.
    async fn data_call(&self, route: &str, directory_id: &str, body: Value) -> (u16, Value) {
        self.dispatch(
            DS_DATA,
            &format!("{route}?DirectoryId={directory_id}"),
            None,
            body,
        )
        .await
    }

    /// One data-plane call that must succeed.
    async fn data(&self, route: &str, directory_id: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self.data_call(route, directory_id, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ds-data {route} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// The `Stage` the control plane reports for `directory_id`.
    async fn stage(&self, directory_id: &str, case: &str) -> String {
        let answer = self
            .ds(
                "DescribeDirectories",
                json!({ "DirectoryIds": [directory_id] }),
                case,
            )
            .await;
        answer["DirectoryDescriptions"][0]["Stage"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The `DataAccessStatus` the control plane reports for `directory_id`.
    async fn data_access(&self, directory_id: &str, case: &str) -> String {
        let answer = self
            .ds(
                "DescribeDirectoryDataAccess",
                json!({ "DirectoryId": directory_id }),
                case,
            )
            .await;
        answer["DataAccessStatus"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The `TrustState` the control plane reports for `trust_id`, or `None` once the id names
    /// no relationship it holds.
    async fn trust_state(&self, trust_id: &str) -> Option<String> {
        let (status, parsed) = self
            .ds_call("DescribeTrusts", json!({ "TrustIds": [trust_id] }))
            .await;
        if status != 200 {
            return None;
        }
        Some(
            parsed["Trusts"][0]["TrustState"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        )
    }

    /// The whole `DescribeUser` projection of `USER`.
    async fn described_user(&self, directory_id: &str, case: &str) -> Value {
        self.data(
            "/Users/DescribeUser",
            directory_id,
            json!({ "SAMAccountName": USER }),
            case,
        )
        .await
    }

    /// A directory in service with its data API on, created and enabled through the control
    /// plane the way a client does, with every transition either call owes polled for.
    async fn directory_in_service(&self, case: &str) -> String {
        let created = self
            .ds(
                "CreateMicrosoftAD",
                json!({
                    "Name": OWN_DOMAIN,
                    "Password": PASSWORD,
                    "Edition": "Standard",
                    "VpcSettings": {
                        "VpcId": "vpc-0a1b2c3d",
                        "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
                    },
                }),
                case,
            )
            .await;
        let directory_id = created["DirectoryId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a DirectoryId, got {created}"))
            .to_string();

        poll_until(
            case,
            &format!("{directory_id} to report itself in service"),
            || self.stage(&directory_id, case),
            |observed: &String| observed == STAGE_ACTIVE,
        )
        .await;

        self.ds(
            "EnableDirectoryDataAccess",
            json!({ "DirectoryId": &directory_id }),
            case,
        )
        .await;
        poll_until(
            case,
            &format!("the data API of {directory_id} to report itself enabled"),
            || self.data_access(&directory_id, case),
            |observed: &String| observed == DATA_ACCESS_ENABLED,
        )
        .await;

        directory_id
    }
}

/// Poll `probe` until the value it answers satisfies `settled` — the CONDITION is what is
/// waited for rather than a span of time, which is how a client's waiter drives a chain the
/// clock owes.
async fn poll_until<T, P, F>(case: &str, awaited: &str, probe: P, settled: impl Fn(&T) -> bool) -> T
where
    T: std::fmt::Debug,
    P: Fn() -> F,
    F: std::future::Future<Output = T>,
{
    let started = Instant::now();
    loop {
        let observed = probe().await;
        if settled(&observed) {
            return observed;
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: expected {awaited} within {SETTLE_DEADLINE:?}, last observed \
             {observed:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The sentence the data plane states for a realm the directory cannot answer about.
fn invalid_realm(directory_id: &str) -> String {
    format!("Invalid realm for directory {directory_id}.")
}

/// The sentence it states for a user object the directory does not hold.
fn user_absent(directory_id: &str) -> String {
    format!("User not found in directory {directory_id}.")
}

/// The reads a realm-valued member scopes, as `(route, body)` — one per projection that
/// reports a realm and holds objects of the directory's own domain only.
fn realm_scoped_reads() -> Vec<(&'static str, Value)> {
    vec![
        ("/Groups/ListGroups", json!({})),
        ("/Users/ListUsers", json!({})),
        (
            "/Groups/SearchGroups",
            json!({ "SearchString": "any", "SearchAttributes": ["SAMAccountName"] }),
        ),
        (
            "/Users/SearchUsers",
            json!({ "SearchString": "any", "SearchAttributes": ["SAMAccountName"] }),
        ),
    ]
}

/// RULE 1: the realms the data plane can be asked about are the directory's own domain and
/// the domains of the trusts the control plane holds for it — and that set follows the
/// trust, so a realm served while the relationship is held is refused once it is gone.
#[tokio::test]
async fn the_realms_the_data_plane_answers_about_are_the_directorys_own_and_the_ones_it_trusts() {
    let emulator = Emulator::new();
    let case = "a Managed Microsoft AD with one trust";
    let directory_id = emulator.directory_in_service(case).await;

    // Before any trust exists, the trusted domain is a domain the directory cannot reach,
    // exactly like one no trust will ever name.
    for domain in [TRUSTED_DOMAIN, UNTRUSTED_DOMAIN] {
        for (route, body) in realm_scoped_reads() {
            let mut asked = body;
            asked["Realm"] = json!(domain);
            let (status, parsed) = emulator.data_call(route, &directory_id, asked).await;
            assert_eq!(
                status, 400,
                "case {case:?}: {route} must refuse {domain:?} before any trust names it, \
                 got {status} with {parsed}"
            );
            assert_eq!(
                parsed["__type"], json!(VALIDATION_EXCEPTION),
                "case {case:?}: expected {VALIDATION_EXCEPTION} from {route}, got {parsed}"
            );
            assert_eq!(
                parsed["Reason"], json!(INVALID_REALM),
                "case {case:?}: expected Reason {INVALID_REALM} from {route}, got {parsed}"
            );
            assert_eq!(
                parsed["Message"],
                json!(invalid_realm(&directory_id)),
                "case {case:?}: expected the sentence the data plane states for an invalid \
                 realm, got {parsed}"
            );
        }
    }

    // The control plane establishes the relationship, and the state it settles on is polled
    // for the way a client waits for it.
    let created = emulator
        .ds(
            "CreateTrust",
            json!({
                "DirectoryId": &directory_id,
                "RemoteDomainName": TRUSTED_DOMAIN,
                "TrustPassword": TRUST_PASSWORD,
                "TrustDirection": "Two-Way",
            }),
            case,
        )
        .await;
    let trust_id = created["TrustId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a TrustId, got {created}"))
        .to_string();
    poll_until(
        case,
        &format!("{trust_id} to report itself established"),
        || emulator.trust_state(&trust_id),
        |observed: &Option<String>| observed.as_deref() == Some(TRUST_STATE_CREATED),
    )
    .await;

    // Now the trusted domain is one the data plane answers about — and it holds none of this
    // directory's objects, because the objects of a directory live in its OWN domain.
    for (route, body) in realm_scoped_reads() {
        let mut asked = body;
        asked["Realm"] = json!(TRUSTED_DOMAIN);
        let answer = emulator
            .data(route, &directory_id, asked, case)
            .await;
        assert_eq!(
            answer["Realm"],
            json!(TRUSTED_DOMAIN),
            "case {case:?}: {route} must report the realm it was asked about, got {answer}"
        );
        for member in ["Groups", "Users"] {
            if let Some(reported) = answer.get(member).and_then(Value::as_array) {
                assert!(
                    reported.is_empty(),
                    "case {case:?}: {route} must report none of this directory's objects in \
                     a trusted domain, got {answer}"
                );
            }
        }
    }

    // A domain no trust names is still refused, so what the relationship changed is the one
    // realm it established.
    for (route, body) in realm_scoped_reads() {
        let mut asked = body;
        asked["Realm"] = json!(UNTRUSTED_DOMAIN);
        let (status, parsed) = emulator.data_call(route, &directory_id, asked).await;
        assert_eq!(
            status, 400,
            "case {case:?}: {route} must still refuse {UNTRUSTED_DOMAIN:?}, got {status} with \
             {parsed}"
        );
        assert_eq!(
            parsed["Reason"], json!(INVALID_REALM),
            "case {case:?}: expected Reason {INVALID_REALM} from {route}, got {parsed}"
        );
    }

    // And the reachable set follows the trust: once the teardown has taken the relationship
    // away, the realm it established is refused again.
    emulator
        .ds("DeleteTrust", json!({ "TrustId": &trust_id }), case)
        .await;
    poll_until(
        case,
        &format!("{trust_id} to leave the account's records"),
        || emulator.trust_state(&trust_id),
        |observed: &Option<String>| observed.is_none(),
    )
    .await;
    let (status, parsed) = emulator
        .data_call(
            "/Groups/ListGroups",
            &directory_id,
            json!({ "Realm": TRUSTED_DOMAIN }),
        )
        .await;
    assert_eq!(
        status, 400,
        "case {case:?}: the realm of a torn-down relationship must be refused again, got \
         {status} with {parsed}"
    );
    assert_eq!(
        parsed["Reason"], json!(INVALID_REALM),
        "case {case:?}: expected Reason {INVALID_REALM} once the trust is gone, got {parsed}"
    );
}

/// RULE 2: an account is active exactly while it has a password and has not been deactivated
/// since, and neither plane's call replaces the account — the SID the create minted and the
/// names derived from the domain stand throughout.
#[tokio::test]
async fn an_accounts_activity_follows_the_password_reset_and_the_deactivation() {
    let emulator = Emulator::new();
    let case = "a directory account driven across both planes";
    let directory_id = emulator.directory_in_service(case).await;

    // A deactivation of a name the directory holds no user under is refused, and creates
    // nothing: the read that follows is refused in the same words.
    for route in ["/Users/DisableUser", "/Users/DescribeUser"] {
        let (status, parsed) = emulator
            .data_call(
                route,
                &directory_id,
                json!({ "SAMAccountName": ABSENT_USER }),
            )
            .await;
        assert_eq!(
            status, 404,
            "case {case:?}: {route} on a name the directory lacks must answer 404, got \
             {status} with {parsed}"
        );
        assert_eq!(
            parsed["__type"], json!(NOT_FOUND),
            "case {case:?}: expected {NOT_FOUND} from {route}, got {parsed}"
        );
        assert_eq!(
            parsed["Message"],
            json!(user_absent(&directory_id)),
            "case {case:?}: expected the sentence the data plane states for a user it does \
             not hold, got {parsed}"
        );
    }

    // The account the data plane creates carries no password — its create models none — so
    // the directory leaves it inactive until the control plane sets one.
    let created = emulator
        .data(
            "/Users/CreateUser",
            &directory_id,
            json!({ "SAMAccountName": USER }),
            case,
        )
        .await;
    let sid = created["SID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a SID, got {created}"))
        .to_string();
    let fresh = emulator.described_user(&directory_id, case).await;
    assert_eq!(
        fresh["Enabled"],
        json!(false),
        "case {case:?}: an account with no password must be inactive, got {fresh}"
    );

    // (what the row does, which plane does it, what the account's activity becomes)
    let walk: [(&str, bool); 4] = [
        ("the control plane's password reset", true),
        ("the data plane's deactivation", false),
        ("the password reset that reactivates it", true),
        ("the deactivation again", false),
    ];
    for (what, active) in walk {
        if active {
            emulator
                .ds(
                    "ResetUserPassword",
                    json!({
                        "DirectoryId": &directory_id,
                        "UserName": USER,
                        "NewPassword": USER_PASSWORD,
                    }),
                    what,
                )
                .await;
        } else {
            emulator
                .data(
                    "/Users/DisableUser",
                    &directory_id,
                    json!({ "SAMAccountName": USER }),
                    what,
                )
                .await;
        }

        let described = emulator.described_user(&directory_id, case).await;
        assert_eq!(
            described["Enabled"],
            json!(active),
            "case {case:?}: after {what} the account must report Enabled {active}, got \
             {described}"
        );
        // The account is the same account: neither plane re-mints it.
        assert_eq!(
            described["SID"],
            json!(&sid),
            "case {case:?}: after {what} the account must keep the SID its create minted, \
             got {described}"
        );
        for member in [
            "DistinguishedName",
            "UserPrincipalName",
            "SAMAccountName",
            "Realm",
        ] {
            assert_eq!(
                described[member], fresh[member],
                "case {case:?}: after {what} {member} must stand as the create left it, got \
                 {described}"
            );
        }
    }
}
