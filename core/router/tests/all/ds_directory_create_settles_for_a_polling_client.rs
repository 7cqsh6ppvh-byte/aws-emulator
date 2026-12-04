// SPDX-License-Identifier: CC0-1.0

//! The directory create Directory Service answers BEFORE the directory exists, and the data
//! plane that becomes reachable once that create has settled — driven across both services
//! over ONE shared engine, the way `core/router` mounts them.
//!
//! RULE 1 (the walk a create owes): a create is answered while the directory is still being
//! built, so it reports a NON-TERMINAL value of the modelled `DirectoryStage` walk to its
//! first reader and reaches the terminal `Active` on the CLOCK alone. A client that issues
//! nothing but `ds:DescribeDirectories` therefore observes that walk — every stage it reads
//! belongs to the walk, the stages only ever move forwards through it, the transient build
//! stage is passed THROUGH rather than skipped, and the stage it settles on stays put
//! however often it is read afterwards. Asserted over every create this control plane
//! answers early, not over one of them.
//!
//! RULE 2 (what a settled directory fronts): once a directory reports itself in service,
//! `ds:EnableDirectoryDataAccess` settles `DataAccessStatus` on `Enabled` and the Directory
//! Service DATA plane answers for the objects inside that directory — serving the names it
//! holds, and refusing every name it does not with the modelled `ResourceNotFoundException`
//! sentence of the object class the call named, and a realm the directory neither owns nor
//! trusts with the modelled `ValidationException` and its `INVALID_REALM` reason, while
//! creating nothing and leaving the objects it does hold exactly as they were.
//!
//! Every state either rule waits for is POLLED for through the API the way a client's waiter
//! polls — never slept through — so no case depends on how fast the host runs.
//!
//! Neighbours, so no rule is pinned twice: `directory_data_access_cycle` owns the DISABLE
//! direction of the feature switch, `directory_data_plane_authorization` owns which
//! `DirectoryId` the data plane answers for at all, and
//! `ds_data_realm_trust_and_account_activity` owns the realms a trust adds to the reachable
//! set. What is this suite's own is the JOIN: that a create's walk settles for a client that
//! only polls, and that the whole absent-name surface of the data plane is gradable once it
//! has.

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

/// The stages a create's walk goes through, in the order it goes through them: the request
/// is accepted, the directory's servers are built, and only then is it in service. All three
/// are values of the modelled `DirectoryStage` enum
/// (`smithy_query(query="shape", shape="DirectoryStage")`).
const STAGE_REQUESTED: &str = "Requested";
const STAGE_CREATING: &str = "Creating";
const STAGE_ACTIVE: &str = "Active";
const CREATE_WALK: [&str; 3] = [STAGE_REQUESTED, STAGE_CREATING, STAGE_ACTIVE];

/// The `DataAccessStatus` a directory whose data API is in service reports
/// (`smithy_query(query="shape", shape="DataAccessStatus")`).
const DATA_ACCESS_ENABLED: &str = "Enabled";

/// The modelled error shapes and the reason these cases expect
/// (`smithy_query(query="operation", operation="ListGroupsForMember")`,
/// `smithy_query(query="shape", shape="ValidationExceptionReason")`).
const NOT_FOUND: &str = "ResourceNotFoundException";
const VALIDATION_EXCEPTION: &str = "ValidationException";
const INVALID_REALM: &str = "INVALID_REALM";

/// How long a polled state may take to settle before a case fails: far longer than any span
/// either plane publishes, so a loaded or a faster host changes nothing about the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How often a poll asks again: short against the spans the control plane publishes, so each
/// stage of the walk is looked for several times inside the window it lasts.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The domain the directory of RULE 2 is created in, and a domain no trust of it names, so
/// that one stays a realm the directory cannot be asked about.
const OWN_DOMAIN: &str = "corp.sim2real.net";
const UNTRUSTED_DOMAIN: &str = "elsewhere.sim2real.net";

/// The administrator password every create below is made with: 8–64 characters from three of
/// the four classes the directory's own policy counts, naming no account.
const PASSWORD: &str = "Sim2Real#Pass99";

/// The password the control plane resets a directory account's to, which is what makes that
/// account usable. Like the administrator's, it names no account and carries three of the
/// four character classes the directory's policy counts.
const USER_PASSWORD: &str = "Sim2Real#User77";

/// The account and the group the data plane really holds, the account it held until a delete
/// took it away, and the names it never held at all.
const USER: &str = "jdoe";
const DELETED_USER: &str = "tmp.user";
const ABSENT_USER: &str = "ghost.user";
const GROUP: &str = "crew";
const ABSENT_GROUP: &str = "ghostcrew";

/// The group every account of an Active Directory domain belongs to from the moment it is
/// created — its primary group — which is therefore part of what a membership projection
/// reports for the account below.
const PRIMARY_USER_GROUP: &str = "Domain Users";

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

    /// One control-plane call that must be served.
    async fn ds(&self, operation: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self
            .dispatch(DS, "/", Some(format!("{DS_TARGET_PREFIX}.{operation}")), body)
            .await;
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

    /// One data-plane call that must be served.
    async fn data(&self, route: &str, directory_id: &str, body: Value, case: &str) -> Value {
        let (status, parsed) = self.data_call(route, directory_id, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ds-data {route} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// The `Stage` the control plane reports for `directory_id` — the one read a waiting
    /// client issues.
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

    /// The `DirectoryId` a create answered with.
    async fn create(&self, operation: &str, body: Value, case: &str) -> String {
        let answer = self.ds(operation, body, case).await;
        answer["DirectoryId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a DirectoryId, got {answer}"))
            .to_string()
    }

    /// Poll the control plane until `directory_id` reports itself in service, the way a
    /// client that waits for its own create does, and answer every stage that was observed.
    async fn await_service(&self, directory_id: &str, case: &str) -> Vec<String> {
        let started = Instant::now();
        let mut observed: Vec<String> = Vec::new();
        let mut reached = 0usize;
        loop {
            let seen = self.stage(directory_id, case).await;
            let position = CREATE_WALK
                .iter()
                .position(|stage| *stage == seen)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected a stage of the walk {CREATE_WALK:?}, got \
                         {seen:?} after {observed:?}"
                    )
                });
            assert!(
                position >= reached,
                "case {case:?}: expected the walk to move forwards, got {seen:?} after \
                 {observed:?}"
            );
            reached = position;
            observed.push(seen);
            if reached + 1 == CREATE_WALK.len() {
                return observed;
            }
            assert!(
                started.elapsed() < SETTLE_DEADLINE,
                "case {case:?}: expected the walk to settle on {STAGE_ACTIVE} within \
                 {SETTLE_DEADLINE:?}, observed {observed:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// A directory in service with its data API on, created and opened through the control
    /// plane the way a client does, with every transition either call owes polled for.
    async fn directory_in_service(&self, case: &str) -> String {
        let directory_id = self
            .create("CreateMicrosoftAD", microsoft_ad(OWN_DOMAIN), case)
            .await;
        self.await_service(&directory_id, case).await;

        self.ds(
            "EnableDirectoryDataAccess",
            json!({ "DirectoryId": &directory_id }),
            case,
        )
        .await;
        let started = Instant::now();
        loop {
            let status = self.data_access(&directory_id, case).await;
            if status == DATA_ACCESS_ENABLED {
                return directory_id;
            }
            assert!(
                started.elapsed() < SETTLE_DEADLINE,
                "case {case:?}: expected the data API of {directory_id} to report \
                 {DATA_ACCESS_ENABLED} within {SETTLE_DEADLINE:?}, last observed {status:?}"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    /// Every `SAMAccountName` a data-plane listing reports, following every `NextToken`.
    async fn every_name(
        &self,
        route: &str,
        directory_id: &str,
        items: &str,
        required: &Value,
        case: &str,
    ) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        let mut next: Option<String> = None;
        loop {
            let mut body = required.clone();
            if let Some(token) = &next {
                body["NextToken"] = json!(token);
            }
            let page = self.data(route, directory_id, body, case).await;
            if let Some(listed) = page[items].as_array() {
                names.extend(
                    listed
                        .iter()
                        .filter_map(|item| item["SAMAccountName"].as_str())
                        .map(str::to_string),
                );
            }
            next = page["NextToken"].as_str().map(str::to_string);
            if next.is_none() {
                names.sort();
                return names;
            }
        }
    }
}

/// A well-formed `CreateMicrosoftAD` body for `name`: the three members the operation
/// requires, with one directory server per subnet.
fn microsoft_ad(name: &str) -> Value {
    json!({
        "Name": name,
        "Password": PASSWORD,
        "VpcSettings": {
            "VpcId": "vpc-0a1b2c3d",
            "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
        },
    })
}

/// A well-formed `CreateDirectory` body — a Simple AD directory — for `name` at `size`.
fn simple_ad(name: &str, size: &str) -> Value {
    json!({
        "Name": name,
        "Password": PASSWORD,
        "Size": size,
        "VpcSettings": {
            "VpcId": "vpc-0a1b2c3d",
            "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
        },
    })
}

/// A well-formed `ConnectDirectory` body — an AD Connector — for `name`.
fn ad_connector(name: &str) -> Value {
    json!({
        "Name": name,
        "Password": PASSWORD,
        "Size": "Small",
        "ConnectSettings": {
            "VpcId": "vpc-0a1b2c3d",
            "SubnetIds": ["subnet-0a1b2c3d", "subnet-1a2b3c4d"],
            "CustomerDnsIps": ["10.7.0.10", "10.7.1.10"],
            "CustomerUserName": "ad-connector-svc",
        },
    })
}

/// The names a listing is expected to report, in the order a listing of this plane answers
/// them, so an expectation is written as the SET it is about.
fn sorted(names: &[&str]) -> Vec<String> {
    let mut sorted: Vec<String> = names.iter().map(|name| (*name).to_string()).collect();
    sorted.sort();
    sorted
}

/// The sentence the data plane states for a user object the directory does not hold.
fn user_absent(directory_id: &str) -> String {
    format!("User not found in directory {directory_id}.")
}

/// The sentence it states for the MEMBER object a membership projection asks about.
fn member_object_absent(directory_id: &str) -> String {
    format!("Member object not found in directory {directory_id}.")
}

/// The sentence it states for a group object the directory does not hold.
fn group_absent(directory_id: &str) -> String {
    format!("Group not found in directory {directory_id}.")
}

/// The sentence it states for a membership — a member AND a group — that does not exist.
fn membership_absent(directory_id: &str) -> String {
    format!("Member, group, or membership does not exist in directory {directory_id}.")
}

/// The sentence it states for a realm the directory cannot be asked about.
fn invalid_realm(directory_id: &str) -> String {
    format!("Invalid realm for directory {directory_id}.")
}

/// What a refused data-plane call has to answer: the route it was made on, the HTTP status,
/// the modelled error class and the whole sentence that class is stated in — the three a
/// client branches on, kept together so a row names them once.
struct Refusal<'a> {
    case: &'a str,
    route: &'a str,
    status: u16,
    code: &'a str,
    message: &'a str,
}

/// One data-plane call that must be refused exactly as `expected` describes, so a client
/// that branches on the status, on the error class or on the sentence reads what the service
/// states for the class. Answers the refusal, for the cases that read a further member off
/// it.
async fn refused_with(
    emulator: &Emulator,
    directory_id: &str,
    body: Value,
    expected: &Refusal<'_>,
) -> Value {
    let Refusal {
        case,
        route,
        status: status_wanted,
        code: code_wanted,
        message: message_wanted,
    } = *expected;
    let (status, parsed) = emulator.data_call(route, directory_id, body).await;
    assert_eq!(
        status, status_wanted,
        "case {case:?}: expected {route} to answer {status_wanted}, got {status} with {parsed}"
    );
    assert_eq!(
        parsed["__type"],
        json!(code_wanted),
        "case {case:?}: expected {code_wanted} from {route}, got {parsed}"
    );
    assert_eq!(
        parsed["Message"],
        json!(message_wanted),
        "case {case:?}: expected the sentence {message_wanted:?} from {route}, got {parsed}"
    );
    parsed
}

/// RULE 1: a create is answered before the directory exists, so its first reader sees a
/// stage the walk has still to leave, and a client that does nothing but poll
/// `DescribeDirectories` observes that walk run forwards through the transient build stage
/// and settle on the one stage it ends on — for every create this control plane answers
/// early.
#[tokio::test]
async fn every_create_settles_on_active_for_a_client_that_only_polls() {
    let emulator = Emulator::new();

    // The rows span every directory type this control plane creates and both Managed
    // Microsoft AD editions, so the walk is a rule about a directory build rather than about
    // one create. (What each TYPE reports about itself is the control plane's own suite,
    // `directory_build_stages`; what these rows add is that the walk settles for a client
    // that issues nothing but the read, over the router both planes are mounted on.)
    let rows: [(&str, &str, Value); 4] = [
        (
            "Simple AD",
            "CreateDirectory",
            simple_ad("small.sim2real.net", "Small"),
        ),
        (
            "AD Connector",
            "ConnectDirectory",
            ad_connector("connected.sim2real.net"),
        ),
        (
            "Managed Microsoft AD, default edition",
            "CreateMicrosoftAD",
            microsoft_ad("managed.sim2real.net"),
        ),
        ("Managed Microsoft AD, Enterprise", "CreateMicrosoftAD", {
            let mut body = microsoft_ad("enterprise.sim2real.net");
            body["Edition"] = json!("Enterprise");
            body
        }),
    ];

    // Each row's walk is watched from its OWN create on, because what is asserted is the
    // walk a create owes rather than where a directory stands at some later moment.
    for (case, operation, body) in rows {
        let directory_id = emulator.create(operation, body, case).await;
        let opening = emulator.stage(&directory_id, case).await;
        assert_eq!(
            opening, STAGE_REQUESTED,
            "case {case:?}: expected the stage the walk opens with straight after the \
             create, got {opening:?}"
        );

        let observed = emulator.await_service(&directory_id, case).await;
        // The walk was WALKED, not skipped: the stage a directory's servers come up in was
        // observed between the one the request was accepted in and the one it ends on.
        assert!(
            observed.iter().any(|stage| stage == STAGE_CREATING),
            "case {case:?}: expected the walk to pass through {STAGE_CREATING}, observed \
             {observed:?}"
        );
        // And the stage it ends on is settled: reading it again does not move it on, because
        // only the clock ever did.
        for probe in 0..3 {
            let again = emulator.stage(&directory_id, case).await;
            assert_eq!(
                again, STAGE_ACTIVE,
                "case {case:?}: expected read {probe} after the walk settled to report \
                 {STAGE_ACTIVE}, got {again:?}"
            );
        }
    }
}

/// RULE 2: a directory that has settled in service fronts a data plane its control plane
/// opens, and that plane answers for the names the directory holds while refusing every name
/// it does not with the sentence of the object class the call named — creating nothing and
/// leaving what it holds untouched.
#[tokio::test]
async fn a_settled_directory_fronts_a_data_plane_that_grades_its_absent_names() {
    let emulator = Emulator::new();
    let case = "a Managed Microsoft AD in service";
    let directory_id = emulator.directory_in_service(case).await;

    // The objects the directory really holds: an account, a group, and the membership
    // between them — the positive control every refusal below is read against.
    let created_user = emulator
        .data(
            "/Users/CreateUser",
            &directory_id,
            json!({ "SAMAccountName": USER, "GivenName": "Jane" }),
            case,
        )
        .await;
    let sid = created_user["SID"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a SID, got {created_user}"))
        .to_string();
    // An account of a directory is usable once it HAS a password, which the control plane is
    // what sets ("Disabled users will become enabled and can be authenticated following the
    // API call" — `ds:ResetUserPassword`), so the account the refusals below are read
    // against is an active one.
    emulator
        .ds(
            "ResetUserPassword",
            json!({
                "DirectoryId": &directory_id,
                "UserName": USER,
                "NewPassword": USER_PASSWORD,
            }),
            case,
        )
        .await;
    emulator
        .data(
            "/Groups/CreateGroup",
            &directory_id,
            json!({ "SAMAccountName": GROUP }),
            case,
        )
        .await;
    emulator
        .data(
            "/GroupMemberships/AddGroupMember",
            &directory_id,
            json!({ "GroupName": GROUP, "MemberName": USER }),
            case,
        )
        .await;

    // An account the directory held until a delete took it away: a name that WAS there is
    // refused exactly like one that never was.
    emulator
        .data(
            "/Users/CreateUser",
            &directory_id,
            json!({ "SAMAccountName": DELETED_USER }),
            case,
        )
        .await;
    emulator
        .data(
            "/Users/DeleteUser",
            &directory_id,
            json!({ "SAMAccountName": DELETED_USER }),
            case,
        )
        .await;

    // The names the directory holds are SERVED, so no refusal below can pass by refusing
    // every name.
    let groups_of_user = emulator
        .every_name(
            "/GroupMemberships/ListGroupsForMember",
            &directory_id,
            "Groups",
            &json!({ "SAMAccountName": USER, "MaxResults": 1 }),
            case,
        )
        .await;
    // An account of an AD domain holds its primary group from the moment it is created, and
    // the add put it in one more, so those two are exactly what the projection reports.
    assert_eq!(
        groups_of_user,
        sorted(&[PRIMARY_USER_GROUP, GROUP]),
        "case {case:?}: expected the member's own groups across every page, got \
         {groups_of_user:?}"
    );
    let members_of_group = emulator
        .every_name(
            "/GroupMemberships/ListGroupMembers",
            &directory_id,
            "Members",
            &json!({ "SAMAccountName": GROUP, "MaxResults": 1 }),
            case,
        )
        .await;
    assert_eq!(
        members_of_group,
        vec![USER.to_string()],
        "case {case:?}: expected the group's own members across every page, got \
         {members_of_group:?}"
    );

    // The sentences the classes below are stated in, built once from the directory the
    // request names — the only variable part any of them has.
    let member_object_absent = member_object_absent(&directory_id);
    let user_absent = user_absent(&directory_id);
    let group_absent = group_absent(&directory_id);
    let membership_absent = membership_absent(&directory_id);
    let invalid_realm = invalid_realm(&directory_id);

    // One row per object class a call can name and not find, including the name a delete has
    // just taken away: what WAS there is refused exactly like what never was.
    let rows: [(Refusal<'_>, Value); 7] = [
        (
            Refusal {
                case: "a member object the directory never held",
                route: "/GroupMemberships/ListGroupsForMember",
                status: 404,
                code: NOT_FOUND,
                message: &member_object_absent,
            },
            json!({ "SAMAccountName": ABSENT_USER }),
        ),
        (
            Refusal {
                case: "a member object a delete has taken away",
                route: "/GroupMemberships/ListGroupsForMember",
                status: 404,
                code: NOT_FOUND,
                message: &member_object_absent,
            },
            json!({ "SAMAccountName": DELETED_USER }),
        ),
        (
            Refusal {
                case: "a user object the directory never held",
                route: "/Users/DescribeUser",
                status: 404,
                code: NOT_FOUND,
                message: &user_absent,
            },
            json!({ "SAMAccountName": ABSENT_USER }),
        ),
        (
            Refusal {
                case: "a user object a delete has taken away",
                route: "/Users/DescribeUser",
                status: 404,
                code: NOT_FOUND,
                message: &user_absent,
            },
            json!({ "SAMAccountName": DELETED_USER }),
        ),
        (
            Refusal {
                case: "a delete repeated once the account is gone",
                route: "/Users/DeleteUser",
                status: 404,
                code: NOT_FOUND,
                message: &user_absent,
            },
            json!({ "SAMAccountName": DELETED_USER }),
        ),
        (
            Refusal {
                case: "a deactivation of an account the directory never held",
                route: "/Users/DisableUser",
                status: 404,
                code: NOT_FOUND,
                message: &user_absent,
            },
            json!({ "SAMAccountName": ABSENT_USER }),
        ),
        (
            Refusal {
                case: "a listing of a group the directory never held",
                route: "/GroupMemberships/ListGroupMembers",
                status: 404,
                code: NOT_FOUND,
                message: &group_absent,
            },
            json!({ "SAMAccountName": ABSENT_GROUP }),
        ),
    ];
    for (expected, body) in &rows {
        refused_with(&emulator, &directory_id, body.clone(), expected).await;
    }

    // A membership names a member AND a group, so the call that drops one is refused with
    // the sentence that says so rather than with either object's own — over every way the
    // membership can be missing.
    for (row, body) in [
        (
            "a removal from a group the directory never held",
            json!({ "GroupName": ABSENT_GROUP, "MemberName": USER }),
        ),
        (
            "a removal of a member the directory never held",
            json!({ "GroupName": GROUP, "MemberName": ABSENT_USER }),
        ),
    ] {
        refused_with(
            &emulator,
            &directory_id,
            body,
            &Refusal {
                case: row,
                route: "/GroupMemberships/RemoveGroupMember",
                status: 404,
                code: NOT_FOUND,
                message: &membership_absent,
            },
        )
        .await;
    }

    // A realm the directory neither owns nor trusts is a different refusal class: the
    // request named no object of this directory at all.
    let refused_realm = refused_with(
        &emulator,
        &directory_id,
        json!({ "SAMAccountName": USER, "Realm": UNTRUSTED_DOMAIN }),
        &Refusal {
            case: "a realm the directory neither owns nor trusts",
            route: "/GroupMemberships/ListGroupsForMember",
            status: 400,
            code: VALIDATION_EXCEPTION,
            message: &invalid_realm,
        },
    )
    .await;
    assert_eq!(
        refused_realm["Reason"],
        json!(INVALID_REALM),
        "case {case:?}: expected Reason {INVALID_REALM} for an unreachable realm, got \
         {refused_realm}"
    );

    // Not one of those refusals created anything, and none of them touched what the
    // directory holds: the inventories carry the objects the creates made and none of the
    // names the refusals quoted.
    let users = emulator
        .every_name(
            "/Users/ListUsers",
            &directory_id,
            "Users",
            &json!({ "MaxResults": 1 }),
            case,
        )
        .await;
    assert!(
        users.iter().any(|name| name == USER),
        "case {case:?}: expected the account the create made to still be listed, got {users:?}"
    );
    for absent in [ABSENT_USER, DELETED_USER] {
        assert!(
            !users.iter().any(|name| name == absent),
            "case {case:?}: expected the refusals to have created no account {absent:?}, got \
             {users:?}"
        );
    }
    let groups = emulator
        .every_name(
            "/Groups/ListGroups",
            &directory_id,
            "Groups",
            &json!({ "MaxResults": 1 }),
            case,
        )
        .await;
    assert!(
        groups.iter().any(|name| name == GROUP),
        "case {case:?}: expected the group the create made to still be listed, got {groups:?}"
    );
    assert!(
        !groups.iter().any(|name| name == ABSENT_GROUP),
        "case {case:?}: expected the refusals to have created no group {ABSENT_GROUP:?}, got \
         {groups:?}"
    );
    let members_after = emulator
        .every_name(
            "/GroupMemberships/ListGroupMembers",
            &directory_id,
            "Members",
            &json!({ "SAMAccountName": GROUP, "MaxResults": 1 }),
            case,
        )
        .await;
    assert_eq!(
        members_after,
        vec![USER.to_string()],
        "case {case:?}: expected the refused removals to have left the membership intact, \
         got {members_after:?}"
    );

    // And the account they quoted is the same account it was: still active, still the same
    // identity — while the deactivation of a name the directory DOES hold is served and
    // moves exactly that one flag.
    let described = emulator
        .data(
            "/Users/DescribeUser",
            &directory_id,
            json!({ "SAMAccountName": USER }),
            case,
        )
        .await;
    assert_eq!(
        described["Enabled"],
        json!(true),
        "case {case:?}: expected the refusals to have left the account active, got {described}"
    );
    assert_eq!(
        described["SID"],
        json!(&sid),
        "case {case:?}: expected the account's identity to be the one the create minted, got \
         {described}"
    );

    emulator
        .data(
            "/Users/DisableUser",
            &directory_id,
            json!({ "SAMAccountName": USER }),
            case,
        )
        .await;
    let disabled = emulator
        .data(
            "/Users/DescribeUser",
            &directory_id,
            json!({ "SAMAccountName": USER }),
            case,
        )
        .await;
    assert_eq!(
        disabled["Enabled"],
        json!(false),
        "case {case:?}: expected the deactivation to be reported, got {disabled}"
    );
    assert_eq!(
        disabled["SID"],
        json!(&sid),
        "case {case:?}: expected the deactivation to keep the same account rather than \
         replace it, got {disabled}"
    );
}
