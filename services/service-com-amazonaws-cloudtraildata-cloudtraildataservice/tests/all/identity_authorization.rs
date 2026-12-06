// SPDX-License-Identifier: CC0-1.0

//! WHO may ingest audit events into a CloudTrail Lake channel, driven end to end over the
//! real wire path (a restJson1 request through the multi-service router into the mounted
//! service), so what is asserted is what a client holding those credentials sees.
//!
//! THE RULE UNDER TEST: `PutAuditEvents` is authorized against the identity-based IAM
//! policies in force on the principal its credentials name, for the action
//! `cloudtrail-data:PutAuditEvents` — this service's own action namespace, which is
//! DISJOINT from the CloudTrail control plane's `cloudtrail:` — on the channel reference
//! the request carried, BEFORE the channel is resolved. A request no readable statement
//! allows (IAM's default deny), or one an explicit `Deny` covers, is answered HTTP 403
//! `AccessDeniedException` with IAM's own sentence, carries neither `successful` nor
//! `failed`, and stores nothing; a request a matching `Allow` covers reaches the service's
//! own verdict.
//!
//! The role, the user, their policies and the session live in the IAM and STS stores of the
//! SAME shared engine — the stores those services' own handlers write — so the documents
//! under test are the ones `iam:PutRolePolicy` / `iam:PutUserPolicy` store and the principal
//! a refusal blames is the one `sts:GetCallerIdentity` answers for the key the request
//! signed with.
//!
//! The tables span what the rule generalises over: the document in force (none at all, the
//! whole CloudTrail control-plane namespace, this operation's own name under that wrong
//! namespace, another service, exactly this action, that action in another case, this whole
//! service, everything, an explicit deny beside an allow), the resource an allow is scoped
//! to (every resource, the channel the request names, another channel of the same account,
//! the same channel id in another Region), the kind of principal (an assumed-role session,
//! an IAM user's long-term key, the account's own published credential) and whether the
//! channel the request names is registered here at all.
//!
//! One of those tables is about the ACCOUNT the channel reference names: a resource of
//! another account is reachable from no document of this one, so it is refused here too —
//! with the same sentence closed by the RESOURCE-based-policy clause, since only a document
//! attached to the resource could grant across that boundary, and never with a verdict about
//! whether that channel exists.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;

use serde_json::{json, Value};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;

use crate::channel_arn_refusals::{channel_not_found, message_of, CHANNEL_NOT_OWNED};
use crate::put_audit_events::{channel_arn, ev, Harness, Reply, DEFAULT_ACCESS_KEY_ID, REGION};
use service_com_amazonaws_cloudtraildata_cloudtraildataservice::state::Channel;

/// The action namespace this service's operations are published under: its `sigv4Name`
/// (`smithy_query(query="service_info")`), which is not the control plane's `cloudtrail`.
const ACTION_PREFIX: &str = "cloudtrail-data";

/// The action every row below is judged against.
pub(crate) const ACTION: &str = "cloudtrail-data:PutAuditEvents";

/// The access key id of the assumed-role session the role rows sign with.
pub(crate) const SESSION_KEY_ID: &str = "ASIAEXAMPLECTDATASESS";

/// The access key id of the IAM user the long-term rows sign with.
const USER_KEY_ID: &str = "AKIAEXAMPLECTDATAUSER";

/// The role the session is assumed from, the session's own name, the IAM user, and the name
/// of the inline policy each of them carries.
const ROLE: &str = "audit-event-publisher";
const SESSION: &str = "publish-session";
const USER: &str = "audit-event-writer";
const POLICY_NAME: &str = "inline";

/// How long the seeded session lasts: an hour, STS's own default.
const SESSION_SECONDS: i32 = 3_600;

/// A JSON audit event that passes per-event validation, so nothing but authorization and
/// the channel reference decides these calls: the one payload carrying the content
/// CloudTrail's open audit event schema requires, from the suite that owns this crate's
/// test client.
pub(crate) const GOOD_EVENT: &str = crate::put_audit_events::AUDIT_EVENT;

/// The error code and status the authorization layer answers an unauthorized call with.
const ACCESS_DENIED: (u16, &str) = (403, "AccessDeniedException");

/// The principal ARN the seeded session speaks for — what a refusal must name.
pub(crate) fn session_arn() -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{ROLE}/{SESSION}",
        engine::emulator_account_id()
    )
}

/// The ARN the account holds the role under, which is the identity whose policies an
/// assumed-role session's request is judged on.
pub(crate) fn role_arn() -> String {
    format!("arn:aws:iam::{}:role/{ROLE}", engine::emulator_account_id())
}

/// The ARN the account holds the IAM user under, which a refusal names as that caller.
fn user_arn() -> String {
    format!("arn:aws:iam::{}:user/{USER}", engine::emulator_account_id())
}

/// Record the role and the assumed-role session [`SESSION_KEY_ID`] speaks for, as
/// `iam:CreateRole` and `sts:AssumeRole` record them, with NO session policy scoping the
/// session — the position of a credential whose mint passed none.
pub(crate) fn given_session(engine: &Arc<engine::InMemoryEngine>) {
    given_scoped_session(engine, sts::SessionPolicies::default());
}

/// The same, for a session whose mint passed `scope` — the session policies that cap what
/// the role's own policies grant, recorded exactly where `sts:AssumeRole` records them.
pub(crate) fn given_scoped_session(
    engine: &Arc<engine::InMemoryEngine>,
    scope: sts::SessionPolicies,
) {
    let role_arn = role_arn();
    let iam_store = iam::service_state(&**engine).expect("the IAM store");
    iam_store.lock().roles.insert(
        iam::name_key(ROLE),
        service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::Role {
            path: "/".to_string(),
            role_name: ROLE.to_string(),
            role_id: "AROAEXAMPLECTDATAPUBLISH".to_string(),
            arn: role_arn.clone(),
            create_date: aws_smithy_types::DateTime::from_secs(0),
            assume_role_policy_document: None,
            description: None,
            max_session_duration: None,
            max_signin_session_duration: None,
            permissions_boundary: None,
            tags: None,
            role_last_used: None,
            source_role_template: None,
        },
    );
    let vend = sts::NewSession {
        role_arn: Some(role_arn.clone()),
        policies: scope,
        ..sts::NewSession::new(
            sts::Identity {
                user_id: sts::role_id(&role_arn),
                account: engine::emulator_account_id().to_string(),
                arn: session_arn(),
            },
            sts::SessionKind::AssumedRole,
            SESSION_SECONDS,
        )
    };
    let store = sts::service_state(&**engine).expect("the STS store");
    store
        .lock()
        .insert(vend.into_session(SESSION_KEY_ID, SystemTime::now()))
        .expect("the session is recorded");
}

/// Record the IAM user [`USER_KEY_ID`] belongs to, as `iam:CreateUser` and
/// `iam:CreateAccessKey` record one: the user, and the key record that maps the access key
/// id to it.
fn given_user(engine: &Arc<engine::InMemoryEngine>) {
    let minted = aws_smithy_types::DateTime::from_secs(0);
    let store = iam::service_state(&**engine).expect("the IAM store");
    let mut store = store.lock();
    store.users.insert(
        iam::name_key(USER),
        service_com_amazonaws_iam_awsidentitymanagementv20100508::ops::types::User {
            path: "/".to_string(),
            user_name: USER.to_string(),
            user_id: "AIDAEXAMPLECTDATAWRITER1".to_string(),
            arn: user_arn(),
            create_date: minted,
            password_last_used: None,
            permissions_boundary: None,
            tags: None,
        },
    );
    store.access_keys.insert(
        USER_KEY_ID.to_string(),
        iam::AccessKeyRecord {
            user_key: iam::name_key(USER),
            status: iam::ACCESS_KEY_ACTIVE_STATUS.to_string(),
            create_date: minted,
        },
    );
}

/// Put `document` in force as the role's inline policy, replacing whatever it carried —
/// what `iam:PutRolePolicy` does. `None` takes every policy off it, as
/// `iam:DeleteRolePolicy` does.
pub(crate) fn given_role_policy(engine: &Arc<engine::InMemoryEngine>, document: Option<&Value>) {
    put_inline_policy(engine, Target::Role, document);
}

/// The same for the IAM user, which is what `iam:PutUserPolicy` writes.
fn given_user_policy(engine: &Arc<engine::InMemoryEngine>, document: Option<&Value>) {
    put_inline_policy(engine, Target::User, document);
}

/// Which identity an inline policy is attached to.
#[derive(Debug, Clone, Copy)]
enum Target {
    Role,
    User,
}

fn put_inline_policy(
    engine: &Arc<engine::InMemoryEngine>,
    target: Target,
    document: Option<&Value>,
) {
    let store = iam::service_state(&**engine).expect("the IAM store");
    let mut store = store.lock();
    let (key, attached) = match target {
        Target::Role => (iam::name_key(ROLE), &mut store.role_inline_policies),
        Target::User => (iam::name_key(USER), &mut store.user_inline_policies),
    };
    match document {
        None => {
            attached.remove(&key);
        }
        Some(document) => {
            attached.insert(
                key,
                BTreeMap::from([(
                    iam::name_key(POLICY_NAME),
                    iam::InlinePolicy {
                        policy_name: POLICY_NAME.to_string(),
                        policy_document: document.to_string(),
                    },
                )]),
            );
        }
    }
}

/// A policy allowing `actions` on every resource.
pub(crate) fn allow(actions: Value) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }]
    })
}

/// A policy allowing this operation's action on `resource` alone.
fn allow_on(resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": ACTION, "Resource": resource }]
    })
}

/// Which of IAM's refusals a row expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The default deny of a request no readable statement allows.
    DefaultDeny,
    /// The explicit deny of a request a `Deny` statement covers.
    ExplicitDeny,
    /// The grant the SESSION POLICIES the credential was minted with withheld.
    SessionWithheld,
    /// The explicit deny of a request a `Deny` in one of those session policies covers.
    SessionExplicitDeny,
    /// The grant the principal's PERMISSIONS BOUNDARY withheld.
    BoundaryWithheld,
    /// The explicit deny of a request a `Deny` in that boundary covers.
    BoundaryExplicitDeny,
    /// The grant only a policy ATTACHED TO THE RESOURCE could have given: the refusal of a
    /// request naming a resource of another account, which no document of the caller's own
    /// account reaches.
    ResourceWithheld,
}

impl Refusal {
    /// The clause IAM closes the refusal with.
    fn reason(self) -> String {
        match self {
            Self::DefaultDeny => {
                format!("because no identity-based policy allows the {ACTION} action")
            }
            Self::ExplicitDeny => "with an explicit deny in an identity-based policy".to_string(),
            Self::SessionWithheld => {
                format!("because no session policy allows the {ACTION} action")
            }
            Self::SessionExplicitDeny => "with an explicit deny in a session policy".to_string(),
            Self::BoundaryWithheld => {
                format!("because no permissions boundary allows the {ACTION} action")
            }
            Self::BoundaryExplicitDeny => {
                "with an explicit deny in a permissions boundary".to_string()
            }
            Self::ResourceWithheld => {
                format!("because no resource-based policy allows the {ACTION} action")
            }
        }
    }
}

/// IAM's whole sentence for a refusal: who was refused, which action, on which resource,
/// and which of IAM's rules refused it. Spelled out here rather than built from the helpers
/// the implementation calls, so a change to either half of the wording fails this test.
fn denial(principal: &str, resource: &str, refusal: Refusal) -> String {
    format!(
        "User: {principal} is not authorized to perform: {ACTION} on resource: {resource} {}",
        refusal.reason()
    )
}

/// Assert that `reply` is the authorization refusal naming `principal` and `resource`, and
/// that it reports nothing of the batch it refused.
pub(crate) fn assert_refused(
    case: &str,
    reply: &Reply,
    principal: &str,
    resource: &str,
    refusal: Refusal,
) {
    assert_eq!(
        (reply.status, reply.error_code().as_str()),
        ACCESS_DENIED,
        "case {case:?}: expected {ACCESS_DENIED:?}, got {} with body {}",
        reply.status,
        reply.body
    );
    let stated = message_of(reply);
    assert_eq!(
        stated,
        denial(principal, resource, refusal),
        "case {case:?}: expected IAM's wording, got {stated:?}"
    );
    assert!(
        reply.body.get("successful").is_none() && reply.body.get("failed").is_none(),
        "case {case:?}: a denied call reports no per-event outcome, got {}",
        reply.body
    );
}

/// The documents a row puts in force, and which of IAM's refusals the request then meets —
/// `None` for a request a matching `Allow` permits.
fn documents_in_force() -> Vec<(&'static str, Option<Value>, Option<Refusal>)> {
    vec![
        ("no policy at all", None, Some(Refusal::DefaultDeny)),
        (
            // The recorded arm: the CloudTrail control plane's whole namespace, which
            // publishes no action of this service.
            "every action of the CloudTrail control plane",
            Some(allow(json!("cloudtrail:*"))),
            Some(Refusal::DefaultDeny),
        ),
        (
            // The right action name under the wrong service prefix.
            "this operation's name under the control plane's namespace",
            Some(allow(json!("cloudtrail:PutAuditEvents"))),
            Some(Refusal::DefaultDeny),
        ),
        (
            "every action of another service entirely",
            Some(allow(json!("s3:*"))),
            Some(Refusal::DefaultDeny),
        ),
        (
            "an allow of a prefix that only starts like this one",
            Some(allow(json!("cloudtrail-datax:*"))),
            Some(Refusal::DefaultDeny),
        ),
        (
            "an explicit deny of this action beside an allow of it",
            Some(json!({
                "Statement": [
                    { "Effect": "Allow", "Action": ACTION, "Resource": "*" },
                    { "Effect": "Deny", "Action": ACTION, "Resource": "*" },
                ],
            })),
            Some(Refusal::ExplicitDeny),
        ),
        (
            "an explicit deny of this whole service beside an allow of the action",
            Some(json!({
                "Statement": [
                    { "Effect": "Allow", "Action": ACTION, "Resource": "*" },
                    { "Effect": "Deny", "Action": format!("{ACTION_PREFIX}:*"), "Resource": "*" },
                ],
            })),
            Some(Refusal::ExplicitDeny),
        ),
        ("an allow of exactly this action", Some(allow(json!(ACTION))), None),
        (
            // IAM compares action names case-insensitively, so the spelling of the allow is
            // not what decides the request.
            "an allow of this action spelled in lower case",
            Some(allow(json!(ACTION.to_lowercase()))),
            None,
        ),
        (
            "an allow listing this action beside the control plane's",
            Some(allow(json!(["cloudtrail:LookupEvents", ACTION]))),
            None,
        ),
        (
            "an allow of every action of this service",
            Some(allow(json!(format!("{ACTION_PREFIX}:*")))),
            None,
        ),
        ("an allow of every action", Some(allow(json!("*"))), None),
    ]
}

/// THE RULE: the verdict depends on the caller's identity-based policies, judged against
/// `cloudtrail-data:PutAuditEvents` — a grant of the CloudTrail control plane's actions
/// covers none of it — and a refusal is IAM's 403 naming the principal, the action and the
/// channel the request carried. An allowed call falls through to the service's own verdict,
/// which for a registered channel is the ingest and for an unregistered one
/// `ChannelNotFound`.
#[tokio::test]
async fn put_audit_events_is_authorized_against_the_cloudtrail_data_action() {
    // (case suffix, is the channel registered here?, the status an allowed call gets)
    let targets: [(&str, bool, u16); 2] = [
        ("a registered channel", true, 200),
        ("a channel nothing registered", false, 400),
    ];

    for (target, registered, allowed_status) in targets {
        for (row, document, refused) in documents_in_force() {
            let case = format!("{row} / {target}");
            // A fresh engine per row: no row can pass on another's write.
            let harness = Harness::new();
            given_session(harness.engine());
            given_role_policy(harness.engine(), document.as_ref());
            let arn = channel_arn("3f2e1d0c-9b8a-4756-8463-52413a2b1c0d");
            if registered {
                harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));
            }

            let reply = harness
                .put_as(SESSION_KEY_ID, &arn, None, &[ev("evt-1", GOOD_EVENT)])
                .await;
            match refused {
                Some(refusal) => {
                    assert_refused(&case, &reply, &session_arn(), &arn, refusal);
                    assert!(
                        harness.ingest_log(&arn).is_empty(),
                        "case {case:?}: a denied call must persist nothing, got {:?}",
                        harness.ingest_log(&arn)
                    );
                }
                None => {
                    assert_eq!(
                        reply.status, allowed_status,
                        "case {case:?}: an allowed call reaches the service's own verdict, got \
                         {} with body {}",
                        reply.status, reply.body
                    );
                    assert_ne!(
                        reply.error_code(),
                        ACCESS_DENIED.1,
                        "case {case:?}: an allowed call is not an authorization refusal, got \
                         body {}",
                        reply.body
                    );
                }
            }
        }
    }
}

/// RULE: the refusal is the SAME whether or not the channel exists here, so it cannot be
/// read as an answer about what the emulator holds.
#[tokio::test]
async fn a_denial_says_nothing_about_whether_the_channel_exists() {
    let registered = channel_arn("1c2d3e4f-5061-4273-8495-a6b7c8d9e0f1");
    let absent = channel_arn("2d3e4f50-6172-4384-95a6-b7c8d9e0f1a2");

    let mut bodies: Vec<(&str, String)> = Vec::new();
    for (case, arn, register) in [
        ("a channel registered here", &registered, true),
        ("a channel nothing registered", &absent, false),
    ] {
        let harness = Harness::new();
        given_session(harness.engine());
        // The wrong namespace, which is the policy the recorded client held.
        given_role_policy(harness.engine(), Some(&allow(json!("cloudtrail:*"))));
        if register {
            harness.register(Channel::from_arn(arn, "Custom").expect("a channel ARN"));
        }
        let reply = harness
            .put_as(SESSION_KEY_ID, arn, None, &[ev("evt-1", GOOD_EVENT)])
            .await;
        assert_refused(case, &reply, &session_arn(), arn, Refusal::DefaultDeny);
        bodies.push((case, reply.body.to_string().replace(arn.as_str(), "<resource>")));
    }
    let (first_case, first) = &bodies[0];
    for (case, body) in &bodies[1..] {
        assert_eq!(
            body, first,
            "case {case:?}: the denial must not differ from case {first_case:?} by anything \
             but the resource it names, got {body}"
        );
    }
}

/// RULE: the decision is taken against the CHANNEL the request named, so an allow scoped to
/// one channel ARN covers that channel and no other.
#[tokio::test]
async fn an_allow_is_scoped_to_the_channel_it_names() {
    let addressed = channel_arn("4f506172-8394-45a6-b7c8-d9e0f1a2b3c4");
    let other = channel_arn("50617283-94a5-46b7-88d9-e0f1a2b3c4d5");
    let other_region = engine::emulator_arn(
        "cloudtrail",
        "eu-west-3",
        "channel/4f506172-8394-45a6-b7c8-d9e0f1a2b3c4",
    );

    // (case, the Resource the allow is scoped to, whether it covers the addressed channel)
    let rows: Vec<(&str, String, bool)> = vec![
        ("every resource", "*".to_string(), true),
        ("the channel the request names", addressed.clone(), true),
        (
            "every channel of this account and Region",
            engine::emulator_arn("cloudtrail", REGION, "channel/*"),
            true,
        ),
        ("another channel of the same account", other, false),
        ("the same channel id in another Region", other_region, false),
    ];

    for (case, resource, covers) in rows {
        let harness = Harness::new();
        given_session(harness.engine());
        given_role_policy(harness.engine(), Some(&allow_on(&resource)));
        harness.register(Channel::from_arn(&addressed, "Custom").expect("a channel ARN"));

        let reply = harness
            .put_as(SESSION_KEY_ID, &addressed, None, &[ev("evt-1", GOOD_EVENT)])
            .await;
        if covers {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: an allow of that resource must cover this call, got {} with \
                 body {}",
                reply.status, reply.body
            );
        } else {
            assert_refused(
                case,
                &reply,
                &session_arn(),
                &addressed,
                Refusal::DefaultDeny,
            );
        }
    }
}

/// One way a request can write the query that binds `channelArn`, where `{bound}` stands
/// for the channel the request BINDS and `{other}` for a channel it carries but does not.
///
/// A query-bound member's NAME is matched DECODED, as one
/// `application/x-www-form-urlencoded` component, and the FIRST pair binding that name
/// carries the member's value. So an escape in the name resolves before the match, an
/// escape resolving to another name binds nothing for this member, and a malformed escape
/// stands for the characters it is written with.
struct BoundQuery {
    case: &'static str,
    /// The query string as the request line writes it.
    written: &'static str,
}

/// The queries below, with the two channels written in.
fn query_of(row: &BoundQuery, bound: &str, other: &str) -> String {
    row.written
        .replace("{bound}", bound)
        .replace("{other}", other)
}

/// Ways of writing one request's query that bind the SAME channel, well past the spelling
/// the issue cited: the plain name alone and twice, an escape at the end of the name, at its
/// start, in lower-case hex and over every letter, with the escaped spelling before and
/// after the plain one and with another parameter between them, plus the three spellings
/// that bind nothing at all for this member and so leave the plain one binding.
///
/// Every row carries the parameter name as written at least once, because the framework
/// routes a REST request by the `@required` query bindings its route declares compared as
/// the request line writes them (see the test below for a request that does not).
fn bound_queries() -> Vec<BoundQuery> {
    vec![
        BoundQuery {
            case: "the name as written, and nothing else",
            written: "channelArn={bound}",
        },
        BoundQuery {
            case: "the plain name twice",
            written: "channelArn={bound}&channelArn={other}",
        },
        BoundQuery {
            case: "an escaped name first, the plain one second (%6E is `n`)",
            written: "channelAr%6E={bound}&channelArn={other}",
        },
        BoundQuery {
            case: "the plain name first, an escaped one second",
            written: "channelArn={bound}&channelAr%6E={other}",
        },
        BoundQuery {
            case: "that escape in lower-case hex, first",
            written: "channelAr%6e={bound}&channelArn={other}",
        },
        BoundQuery {
            case: "the first letter escaped, first (%63 is `c`)",
            written: "%63hannelArn={bound}&channelArn={other}",
        },
        BoundQuery {
            case: "every letter of the name escaped, first",
            written: "%63%68%61%6E%6E%65%6C%41%72%6E={bound}&channelArn={other}",
        },
        BoundQuery {
            case: "another parameter between the two spellings",
            written: "channelAr%6E={bound}&externalId=ingest-probe&channelArn={other}",
        },
        BoundQuery {
            case: "a name whose escape resolves to another member (%6D is `m`)",
            written: "channelAr%6D={other}&channelArn={bound}",
        },
        BoundQuery {
            case: "a name carrying a malformed escape",
            written: "channelAr%6={other}&channelArn={bound}",
        },
        BoundQuery {
            case: "the same letters of the name in another case",
            written: "channelarn={other}&channelArn={bound}",
        },
    ]
}

/// A policy granting every action of this service on every resource, with an explicit DENY
/// of this operation's action scoped to `resource` alone: the position in which the channel
/// the gate reads off the request is what decides the call.
fn allow_every_resource_but_deny_on(resource: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": format!("{ACTION_PREFIX}:*"), "Resource": "*" },
            { "Effect": "Deny", "Action": ACTION, "Resource": resource },
        ]
    })
}

/// THE RULE: the resource the gate judges is the channel reference the request BINDS, bound
/// the way the protocol's own deserializer binds a query-bound member — the parameter name
/// matched DECODED, the first pair binding it winning — so the gate and the handler cannot
/// read one request as naming two different channels, whatever spelling the client wrote
/// that name in.
///
/// Every row writes a query that binds one channel and carries another, and is judged under
/// three documents: a grant scoped to the channel it binds SERVES it and the events land in
/// THAT channel's log; a grant scoped to the other channel refuses it, naming the channel it
/// binds; and an explicit deny scoped to the channel it binds refuses it as well and stores
/// nothing — so neither a grant nor a deny can be read for a channel the request does not
/// bind.
#[tokio::test]
async fn the_gate_judges_the_channel_the_deserializer_binds() {
    let bound = channel_arn("5e6f7081-92a3-44b5-86c7-d8e9f0a1b2c3");
    let other = channel_arn("6f708192-a3b4-45c6-97d8-e9f0a1b2c3d4");
    // (case suffix, the document in force, what the request then meets)
    let documents: [(&str, Value, Option<Refusal>); 3] = [
        (
            "an allow scoped to the channel it binds",
            allow_on(&bound),
            None,
        ),
        (
            "an allow scoped to the other channel",
            allow_on(&other),
            Some(Refusal::DefaultDeny),
        ),
        (
            "a deny scoped to the channel it binds",
            allow_every_resource_but_deny_on(&bound),
            Some(Refusal::ExplicitDeny),
        ),
    ];

    for (document_case, document, refused) in documents {
        for row in bound_queries() {
            let case = format!("{} / {document_case}", row.case);
            // A fresh engine per row: no row can pass on another's write.
            let harness = Harness::new();
            given_session(harness.engine());
            given_role_policy(harness.engine(), Some(&document));
            for channel in [&bound, &other] {
                harness.register(Channel::from_arn(channel, "Custom").expect("a channel ARN"));
            }

            let reply = harness
                .put_with_query(
                    SESSION_KEY_ID,
                    &query_of(&row, &bound, &other),
                    &[ev("evt-1", GOOD_EVENT)],
                )
                .await;
            let ingested = harness.ingest_log(&bound);
            let elsewhere = harness.ingest_log(&other);

            match refused {
                None => {
                    assert_eq!(
                        reply.status, 200,
                        "case {case:?}: the grant covers the channel this request binds, got \
                         {} with body {}",
                        reply.status, reply.body
                    );
                    assert_eq!(
                        ingested.len(),
                        1,
                        "case {case:?}: the event must be ingested into the channel the \
                         request binds, got {ingested:?}"
                    );
                }
                Some(refusal) => {
                    assert_refused(&case, &reply, &session_arn(), &bound, refusal);
                    assert!(
                        ingested.is_empty(),
                        "case {case:?}: a refused call must persist nothing, got {ingested:?}"
                    );
                }
            }
            assert!(
                elsewhere.is_empty(),
                "case {case:?}: nothing may be ingested into the channel the request does \
                 not bind, got {elsewhere:?}"
            );
        }
    }
}

/// WHERE this service's rule stops: a REST request is routed by its method, its path and
/// the `@required` query bindings the route declares, each compared as the request line
/// writes it — so a request that writes the name of this operation's required query member
/// ONLY with an escape names no route of this service, reaches no operation of it, and
/// stores nothing whatever the caller's policies say.
///
/// That routing decision is the FRAMEWORK's, taken before anything of this crate runs, and
/// what this test records is the framework's behaviour as it stands, NOT what the model
/// binds: the operation's `@http` URI carries no query literal, so the service being
/// emulated would route such a request and bind the member once the name is decoded. The
/// rows are here so the parity rule above is not read as a claim about such a request, and
/// the caller is granted every action so nothing of the decision can explain the answer.
#[tokio::test]
async fn a_request_naming_the_required_member_only_escaped_reaches_no_operation() {
    let arn = channel_arn("708192a3-b4c5-46d7-98e9-f0a1b2c3d4e5");
    // (case, the parameter name as the request line writes it)
    let rows: [(&str, &str); 3] = [
        ("the last letter escaped (%6E is `n`)", "channelAr%6E"),
        ("the first letter escaped (%63 is `c`)", "%63hannelArn"),
        (
            "every letter of the name escaped",
            "%63%68%61%6E%6E%65%6C%41%72%6E",
        ),
    ];

    for (case, written) in rows {
        let harness = Harness::new();
        given_session(harness.engine());
        given_role_policy(harness.engine(), Some(&allow(json!("*"))));
        harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));

        let reply = harness
            .put_with_query(
                SESSION_KEY_ID,
                &format!("{written}={arn}"),
                &[ev("evt-1", GOOD_EVENT)],
            )
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (501, "NotImplemented"),
            "case {case:?}: such a request names no route of this service, got {} with body \
             {}",
            reply.status,
            reply.body
        );
        assert!(
            harness.ingest_log(&arn).is_empty(),
            "case {case:?}: a request that reaches no operation must persist nothing, got {:?}",
            harness.ingest_log(&arn)
        );
    }
}

/// RULE: the gate is about the caller's policies and nothing else — the identical call,
/// once the action is granted, is ingested and shows up in the channel's log; and the
/// decision is re-read per request, so revoking the grant refuses the very call it served.
#[tokio::test]
async fn granting_the_action_serves_the_very_call_that_was_refused() {
    let harness = Harness::new();
    given_session(harness.engine());
    let arn = channel_arn("61728394-a5b6-47c8-99e0-f1a2b3c4d5e6");
    harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));
    let batch = [ev("evt-1", GOOD_EVENT)];

    // Everything of the CloudTrail control plane, which grants no action of this service.
    given_role_policy(harness.engine(), Some(&allow(json!("cloudtrail:*"))));
    let refused = harness.put_as(SESSION_KEY_ID, &arn, None, &batch).await;
    assert_refused(
        "the control plane's namespace",
        &refused,
        &session_arn(),
        &arn,
        Refusal::DefaultDeny,
    );
    assert!(
        harness.ingest_log(&arn).is_empty(),
        "case \"the control plane's namespace\": the refused call must store nothing, got {:?}",
        harness.ingest_log(&arn)
    );

    given_role_policy(harness.engine(), Some(&allow(json!(ACTION))));
    let served = harness.put_as(SESSION_KEY_ID, &arn, None, &batch).await;
    assert_eq!(
        served.status, 200,
        "case \"the action granted\": the identical call must be served, got {} with body {}",
        served.status, served.body
    );
    let log = harness.ingest_log(&arn);
    assert_eq!(
        log.len(),
        1,
        "case \"the action granted\": the served call must be stored once, got {log:?}"
    );

    // Revoked again: the decision is read per request, not cached from the served one.
    given_role_policy(harness.engine(), None);
    let refused_again = harness.put_as(SESSION_KEY_ID, &arn, None, &batch).await;
    assert_refused(
        "the grant revoked",
        &refused_again,
        &session_arn(),
        &arn,
        Refusal::DefaultDeny,
    );
    assert_eq!(
        harness.ingest_log(&arn).len(),
        1,
        "case \"the grant revoked\": the refused call must store nothing more, got {:?}",
        harness.ingest_log(&arn)
    );
}

/// RULE: the rule holds for every kind of principal a request can present — an assumed-role
/// session is judged on the ROLE's policies, an IAM user's long-term key on the USER's, and
/// the account's own published credential (a key neither store holds a record for) is not a
/// principal the IAM store holds policies for and is served.
#[tokio::test]
async fn each_kind_of_principal_is_judged_on_its_own_policies() {
    let arn = channel_arn("728394a5-b6c7-48d9-a0f1-a2b3c4d5e6f7");

    // (case, the key id the call signs with, the principal a refusal names, whether a
    // policy on this principal decides the call at all)
    let principals: [(&str, &str, Option<String>); 3] = [
        (
            "an assumed-role session",
            SESSION_KEY_ID,
            Some(session_arn()),
        ),
        ("an IAM user's long-term key", USER_KEY_ID, Some(user_arn())),
        (
            "the account's own published credential",
            DEFAULT_ACCESS_KEY_ID,
            None,
        ),
    ];

    for (case, key_id, principal) in principals {
        // Nothing is granted to either identity, so only the kind of principal differs.
        let harness = Harness::new();
        given_session(harness.engine());
        given_user(harness.engine());
        given_role_policy(harness.engine(), None);
        given_user_policy(harness.engine(), None);
        harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));

        let reply = harness
            .put_as(key_id, &arn, None, &[ev("evt-1", GOOD_EVENT)])
            .await;
        match &principal {
            Some(principal) => {
                assert_refused(case, &reply, principal, &arn, Refusal::DefaultDeny);
            }
            None => assert_eq!(
                reply.status, 200,
                "case {case:?}: the account's own credential holds no IAM policy and must be \
                 served, got {} with body {}",
                reply.status, reply.body
            ),
        }
    }

    // The same two identities, each granted the action on its own: the grant in force is
    // the one attached to the principal that signed, not to the other.
    for (case, key_id, grant_role) in [
        ("the role granted, signed by the session", SESSION_KEY_ID, true),
        ("the role granted, signed by the user", USER_KEY_ID, false),
    ] {
        let harness = Harness::new();
        given_session(harness.engine());
        given_user(harness.engine());
        given_role_policy(harness.engine(), Some(&allow(json!(ACTION))));
        given_user_policy(harness.engine(), None);
        harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));

        let reply = harness
            .put_as(key_id, &arn, None, &[ev("evt-1", GOOD_EVENT)])
            .await;
        if grant_role {
            assert_eq!(
                reply.status, 200,
                "case {case:?}: the signing principal holds the grant and must be served, got \
                 {} with body {}",
                reply.status, reply.body
            );
        } else {
            assert_refused(case, &reply, &user_arn(), &arn, Refusal::DefaultDeny);
        }
    }
}

/// The resource a refusal names for a request that carried no channel reference at all:
/// IAM's own resource wildcard, which is how it writes the resource of a request that
/// addresses none.
const ANY_CHANNEL: &str = "*";

/// One request whose fault is found BEFORE any handler of this service runs, with what each
/// of the two callers must be answered with.
struct PreHandlerFault {
    case: &'static str,
    /// The `channelArn` the request carries.
    channel: String,
    /// The batch it carries.
    events: Vec<crate::put_audit_events::Ev>,
    /// The resource a refusal of this request names.
    resource: String,
    /// `(status, error code)` the call is answered with once the action is GRANTED — the
    /// service's own verdict, `""` for a served call.
    granted: (u16, &'static str),
}

/// Every class of fault this service finds before a handler runs, each at a size and a
/// spelling the issue did not cite as well as the ones it did: the two spellings of "not a
/// channel ARN" (one outside the member's modelled `@pattern ^arn:.*$`, one inside it that
/// names no channel), a reference the request binds with no value at all, the batch member's
/// `@length` broken in both directions (`AuditEvents`, 1..100), an element id outside
/// `AuditEvent$id`'s `@pattern ^[-_A-Za-z0-9]+$` and one past its `@length` maximum (128) —
/// `smithy_query(query="shape", shape="AuditEvents,AuditEvent,Uuid")` — plus a request with
/// no fault at all as the control.
fn pre_handler_faults(registered: &str) -> Vec<PreHandlerFault> {
    let good = || vec![ev("evt-1", GOOD_EVENT)];
    vec![
        PreHandlerFault {
            case: "no fault at all",
            channel: registered.to_string(),
            events: good(),
            resource: registered.to_string(),
            granted: (200, ""),
        },
        PreHandlerFault {
            case: "a channel reference outside the member's modelled pattern",
            channel: "not-an-arn".to_string(),
            events: good(),
            resource: "not-an-arn".to_string(),
            granted: (400, "InvalidChannelARN"),
        },
        PreHandlerFault {
            case: "an arn: value that names no channel",
            channel: "arn:aws:s3:::a-bucket-name".to_string(),
            events: good(),
            resource: "arn:aws:s3:::a-bucket-name".to_string(),
            granted: (400, "InvalidChannelARN"),
        },
        PreHandlerFault {
            case: "a bare channel id, which is no ARN",
            channel: "1a2b3c4d-5e6f-7081-92a3-b4c5d6e7f809".to_string(),
            events: good(),
            resource: "1a2b3c4d-5e6f-7081-92a3-b4c5d6e7f809".to_string(),
            granted: (400, "InvalidChannelARN"),
        },
        PreHandlerFault {
            case: "the channel reference bound with no value",
            channel: String::new(),
            events: good(),
            resource: ANY_CHANNEL.to_string(),
            granted: (400, "InvalidChannelARN"),
        },
        PreHandlerFault {
            case: "one event past the batch maximum",
            channel: registered.to_string(),
            events: (0..101).map(|n| ev(format!("evt-{n}"), GOOD_EVENT)).collect(),
            resource: registered.to_string(),
            granted: (400, "ValidationException"),
        },
        PreHandlerFault {
            case: "far past the batch maximum",
            channel: registered.to_string(),
            events: (0..250).map(|n| ev(format!("evt-{n}"), GOOD_EVENT)).collect(),
            resource: registered.to_string(),
            granted: (400, "ValidationException"),
        },
        PreHandlerFault {
            case: "an empty batch, below the batch minimum",
            channel: registered.to_string(),
            events: Vec::new(),
            resource: registered.to_string(),
            granted: (400, "ValidationException"),
        },
        PreHandlerFault {
            case: "an event id outside its modelled pattern",
            channel: registered.to_string(),
            events: vec![ev("evt 1!", GOOD_EVENT)],
            resource: registered.to_string(),
            granted: (400, "ValidationException"),
        },
        PreHandlerFault {
            case: "an event id past its modelled length maximum",
            channel: registered.to_string(),
            events: vec![ev("e".repeat(129), GOOD_EVENT)],
            resource: registered.to_string(),
            granted: (400, "ValidationException"),
        },
        PreHandlerFault {
            case: "a malformed channel reference and a malformed batch together",
            channel: "not-an-arn".to_string(),
            events: vec![ev("evt 1!", GOOD_EVENT)],
            resource: "not-an-arn".to_string(),
            granted: (400, "InvalidChannelARN"),
        },
    ]
}

/// THE RULE: the identity-based decision is taken in FRONT of this service, so it precedes
/// every refusal the service states — a caller no statement allows meets the authorization
/// refusal whatever fault its request also carried, and never a refusal that restates the
/// values it submitted. The same caller, once the action is granted, meets the service's own
/// verdict for that same request.
///
/// This is what makes the answer independent of which SPELLING a fault took: both spellings
/// of "not a channel ARN" — the one the member's modelled `@pattern` rejects at the boundary
/// and the `arn:` one the service resolves — are one error for each caller.
#[tokio::test]
async fn an_unentitled_caller_is_refused_before_any_submitted_value_is_read() {
    let registered = channel_arn("8e7f6a5b-4c3d-42e1-90f8-a7b6c5d4e3f2");

    for fault in pre_handler_faults(&registered) {
        for granted in [false, true] {
            let case = format!(
                "{} / {}",
                fault.case,
                if granted {
                    "the action granted"
                } else {
                    "nothing granted"
                }
            );
            // A fresh engine per row: no row can pass on another's write.
            let harness = Harness::new();
            given_session(harness.engine());
            // Ungranted is the position the recorded client was in: the CloudTrail control
            // plane's whole namespace, which publishes no action of this service.
            let document = if granted {
                allow(json!(ACTION))
            } else {
                allow(json!("cloudtrail:*"))
            };
            given_role_policy(harness.engine(), Some(&document));
            harness.register(Channel::from_arn(&registered, "Custom").expect("a channel ARN"));

            let reply = harness
                .put_as(SESSION_KEY_ID, &fault.channel, None, &fault.events)
                .await;
            if granted {
                assert_eq!(
                    (reply.status, reply.error_code().as_str()),
                    (fault.granted.0, fault.granted.1),
                    "case {case:?}: an entitled caller meets the service's own verdict, got \
                     {} with body {}",
                    reply.status,
                    reply.body
                );
            } else {
                assert_refused(
                    &case,
                    &reply,
                    &session_arn(),
                    &fault.resource,
                    Refusal::DefaultDeny,
                );
                // Nothing of the request may be restated to a caller no statement allows:
                // not an event id, and not the payload the batch carried.
                let stated = message_of(&reply);
                for event in &fault.events {
                    assert!(
                        !stated.contains(event.id()),
                        "case {case:?}: the refusal must not restate the event id {:?}, got \
                         {stated:?}",
                        event.id()
                    );
                }
                assert!(
                    !stated.contains(GOOD_EVENT),
                    "case {case:?}: the refusal must not restate the submitted batch, got \
                     {stated:?}"
                );
            }
            assert!(
                harness.ingest_log(&registered).is_empty() || fault.granted == (200, ""),
                "case {case:?}: a refused call must persist nothing, got {:?}",
                harness.ingest_log(&registered)
            );
        }
    }
}

/// One row of the cross-account table: a channel ARN naming an account that is not the
/// caller's, and everything about the call that varies around it.
struct ForeignChannel {
    case: &'static str,
    /// The account segment of the ARN — the ONE thing that makes the resource unreachable.
    account: &'static str,
    /// The Region segment, so the rule is not read off the caller's own Region.
    region: &'static str,
    /// The channel id, in the canonical form the control plane mints one in.
    channel_id: &'static str,
    /// Whether a channel is registered HERE under that ARN, so the answer cannot be read as
    /// a verdict about what this emulator holds.
    registered: bool,
    /// What the caller's own identity-based policy grants — every row grants this action.
    /// `None` scopes the grant to the row's OWN foreign ARN, which can only be written once
    /// that ARN is built.
    grants: Option<Value>,
    /// The `externalId` the request carries, which a reachable channel's resource policy
    /// would be held against: a denied call never gets that far.
    external_id: Option<&'static str>,
}

/// The table: accounts that are not the caller's, in and outside its Region, registered here
/// and not, under grants ranging from every action on every resource down to one naming that
/// very ARN, with and without an `externalId`.
fn foreign_channels() -> Vec<ForeignChannel> {
    vec![
        ForeignChannel {
            case: "another account, nothing registered, every action on every resource granted",
            account: "111122223333",
            region: REGION,
            channel_id: "11111111-2222-3333-4444-555555555555",
            registered: false,
            grants: Some(allow(json!("*"))),
            external_id: None,
        },
        ForeignChannel {
            case: "another account, a channel registered here under that ARN",
            account: "111122223333",
            region: REGION,
            channel_id: "22222222-3333-4444-5555-666666666666",
            registered: true,
            grants: Some(allow(json!(format!("{ACTION_PREFIX}:*")))),
            external_id: None,
        },
        ForeignChannel {
            case: "another account in another Region, exactly this action granted",
            account: "444455556666",
            region: "ap-southeast-2",
            channel_id: "33333333-4444-5555-6666-777777777777",
            registered: false,
            grants: Some(allow(json!(ACTION))),
            external_id: None,
        },
        ForeignChannel {
            case: "another account, the caller's own policy naming that very ARN",
            account: "123456789012",
            region: REGION,
            channel_id: "44444444-5555-6666-7777-888888888888",
            registered: false,
            // Scoped to the foreign ARN itself: a statement of THIS account still reaches no
            // resource of another one.
            grants: None,
            external_id: None,
        },
        ForeignChannel {
            case: "another account, the request also carrying an externalId",
            account: "000000000001",
            region: REGION,
            channel_id: "55555555-6666-7777-8888-999999999999",
            registered: true,
            grants: Some(allow(json!("*"))),
            external_id: Some("probe-external-id"),
        },
    ]
}

/// THE RULE: a request whose resource ARN names an account other than the caller's is
/// refused by the authorization layer in FRONT of this service — before the channel is
/// resolved — with HTTP 403 `AccessDeniedException` and IAM's sentence naming the principal
/// that signed, `cloudtrail-data:PutAuditEvents` and the ARN the request carried, closed by
/// the RESOURCE-based-policy clause: no identity-based policy of the calling account reaches
/// another account's resource however widely its statements are written, so the only grant
/// that could allow the call is one attached to the resource in the owning account. The
/// denial states no verdict about whether that channel exists or who owns it, and the call
/// stores nothing.
///
/// The control at the end holds everything but the ARN's ACCOUNT segment fixed: the same
/// channel id in the caller's own account passes authorization and reaches the service's own
/// `ChannelNotFound`, and a channel this account owns and holds is served.
#[tokio::test]
async fn a_channel_arn_of_another_account_is_denied_whatever_this_accounts_policies_grant() {
    for row in foreign_channels() {
        let arn = format!(
            "arn:aws:cloudtrail:{}:{}:channel/{}",
            row.region, row.account, row.channel_id
        );
        assert_ne!(
            row.account,
            engine::emulator_account_id(),
            "case {:?}: the row must name an account that is not the caller's",
            row.case
        );
        // A fresh engine per row: no row can pass on another's write.
        let harness = Harness::new();
        given_session(harness.engine());
        let document = row.grants.clone().unwrap_or_else(|| allow_on(&arn));
        given_role_policy(harness.engine(), Some(&document));
        if row.registered {
            harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));
        }

        let reply = harness
            .put_as(
                SESSION_KEY_ID,
                &arn,
                row.external_id,
                &[ev("evt-1", GOOD_EVENT)],
            )
            .await;
        // The whole sentence, the status and the absent per-event members.
        assert_refused(
            row.case,
            &reply,
            &session_arn(),
            &arn,
            Refusal::ResourceWithheld,
        );
        let stated = message_of(&reply);
        for withheld in [
            // The service's own verdicts about a channel it resolved: neither is this
            // caller's to observe.
            channel_not_found(&arn),
            CHANNEL_NOT_OWNED.to_string(),
        ] {
            assert!(
                !stated.contains(&withheld),
                "case {:?}: the denial must not state {withheld:?}, got {stated:?}",
                row.case
            );
        }
        assert!(
            harness.ingest_log(&arn).is_empty(),
            "case {:?}: a denied call must persist nothing, got {:?}",
            row.case,
            harness.ingest_log(&arn)
        );
    }

    // The control: everything but the account segment held fixed. The same channel id in the
    // caller's own account is authorized and meets the service's own verdict.
    let harness = Harness::new();
    given_session(harness.engine());
    given_role_policy(harness.engine(), Some(&allow(json!("*"))));
    let own = channel_arn("11111111-2222-3333-4444-555555555555");
    let reply = harness
        .put_as(SESSION_KEY_ID, &own, None, &[ev("evt-1", GOOD_EVENT)])
        .await;
    let case = "the same channel id in the caller's own account";
    assert_eq!(
        (reply.status, reply.error_code()),
        (400, "ChannelNotFound".to_string()),
        "case {case:?}: an ARN of the caller's own account reaches the service, got {} with \
         body {}",
        reply.status,
        reply.body
    );
    let stated = message_of(&reply);
    assert_eq!(
        stated,
        channel_not_found(&own),
        "case {case:?}: expected the modelled sentence, got {stated:?}"
    );

    // And a channel this account owns and holds is served, so the denial above is the
    // account segment's alone.
    let held = channel_arn("66666666-7777-8888-9999-aaaaaaaaaaaa");
    harness.register(Channel::from_arn(&held, "Custom").expect("a channel ARN"));
    let reply = harness
        .put_as(SESSION_KEY_ID, &held, None, &[ev("evt-1", GOOD_EVENT)])
        .await;
    let case = "a channel the caller's own account owns";
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected the ingest, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        harness.ingest_log(&held).len(),
        1,
        "case {case:?}: the accepted event must be stored, got {:?}",
        harness.ingest_log(&held)
    );
}

/// RULE: one fault is one error, so the two spellings of "not a channel ARN" are answered
/// alike for each caller — the authorization refusal for a caller no statement allows (which
/// differs only in the reference it names), and this service's own `InvalidChannelARN` for an
/// entitled one.
#[tokio::test]
async fn both_spellings_of_a_reference_that_is_no_channel_arn_are_one_error() {
    // The two spellings: outside the member's modelled `@pattern ^arn:.*$`, and inside it
    // but naming no channel of this service.
    let spellings = ["not-an-arn", "arn:aws:s3:::a-bucket-name"];

    for granted in [false, true] {
        let mut answers: Vec<(&str, u16, String, String)> = Vec::new();
        for spelling in spellings {
            let harness = Harness::new();
            given_session(harness.engine());
            let document = if granted {
                allow(json!(ACTION))
            } else {
                allow(json!("cloudtrail:*"))
            };
            given_role_policy(harness.engine(), Some(&document));
            let reply = harness
                .put_as(SESSION_KEY_ID, spelling, None, &[ev("evt-1", GOOD_EVENT)])
                .await;
            answers.push((
                spelling,
                reply.status,
                reply.error_code(),
                // The reference the refusal names is the one the request carried, so it is
                // the one thing the two answers may differ in.
                message_of(&reply).replace(spelling, "<reference>"),
            ));
        }
        let (first_spelling, first_status, first_code, first_message) = &answers[0];
        for (spelling, status, code, message) in &answers[1..] {
            assert_eq!(
                (status, code, message),
                (first_status, first_code, first_message),
                "case \"{spelling} / {}\": the two spellings of one fault must be answered \
                 alike; {first_spelling:?} was answered ({first_status}, {first_code:?}, \
                 {first_message:?}) and this one ({status}, {code:?}, {message:?})",
                if granted {
                    "the action granted"
                } else {
                    "nothing granted"
                }
            );
        }
        let expected = if granted {
            (400, "InvalidChannelARN")
        } else {
            (403, "AccessDeniedException")
        };
        assert_eq!(
            (*first_status, first_code.as_str()),
            expected,
            "case \"{first_spelling} / {}\": expected {expected:?}, got ({first_status}, \
             {first_code:?})",
            if granted {
                "the action granted"
            } else {
                "nothing granted"
            }
        );
    }
}

/// One row of the table about WHICH DOCUMENT a denial names: the credential the call signs
/// with, the resource it addresses, and the clause the refusal must close with.
struct ReasonClause {
    case: &'static str,
    /// The access key id the request is signed with, which names the principal.
    key_id: &'static str,
    /// The account segment of the channel ARN the request carries.
    account: String,
    /// The Region segment, so the clause is not read off the caller's own Region.
    region: &'static str,
    channel_id: &'static str,
    /// Whether a channel is registered here under that ARN, which the clause cannot depend
    /// on: the decision precedes resolving the reference.
    registered: bool,
    /// The `externalId` the request carries, which only a resolved channel's resource policy
    /// would be held against.
    external_id: Option<&'static str>,
    /// The principal the refusal names, or `None` for a call that is served.
    principal: Option<String>,
    /// The clause the refusal closes with, or `None` for a call that is served.
    refusal: Option<Refusal>,
}

/// THE RULE: the clause an access-denied sentence closes with names the kind of document
/// that could still have allowed the call — the caller's own identity-based policies (or the
/// session policies / permissions boundary capping them) while the resource belongs to the
/// caller's account, and the RESOURCE-based policy once the resource belongs to another
/// account, where no document of the caller's account reaches it and only one attached to the
/// resource itself could grant the call.
///
/// The rows span what the rule generalises over: the kind of credential presented (the
/// account's own published key, an assumed-role session, an IAM user's long-term key), the
/// foreign account named (one far from the caller's, one differing by a single digit), the
/// Region, whether a channel is registered here under that ARN, and whether the request also
/// carries an `externalId` — against the same calls in the caller's OWN account, which keep
/// the identity-based clause when nothing grants the action and are served when something
/// does.
#[tokio::test]
async fn the_reason_clause_names_the_document_that_could_have_allowed_the_call() {
    let own_account = engine::emulator_account_id().to_string();
    let ambient = ::service_common::caller_principal::ambient_user_arn();
    let rows: Vec<ReasonClause> = vec![
        // Cross-account: every row grants the action as widely as a document of this account
        // can be written, so nothing but the ARN's account segment decides the clause.
        ReasonClause {
            case: "another account, the account's own published credential",
            key_id: DEFAULT_ACCESS_KEY_ID,
            account: "111122223333".to_string(),
            region: REGION,
            channel_id: "11111111-2222-3333-4444-555555555555",
            registered: false,
            external_id: None,
            principal: Some(ambient.clone()),
            refusal: Some(Refusal::ResourceWithheld),
        },
        ReasonClause {
            case: "another account, an assumed-role session, a channel registered here",
            key_id: SESSION_KEY_ID,
            account: "111122223333".to_string(),
            region: REGION,
            channel_id: "22222222-3333-4444-5555-666666666666",
            registered: true,
            external_id: None,
            principal: Some(session_arn()),
            refusal: Some(Refusal::ResourceWithheld),
        },
        ReasonClause {
            case: "another account in another Region, an IAM user's long-term key",
            key_id: USER_KEY_ID,
            account: "444455556666".to_string(),
            region: "ap-southeast-2",
            channel_id: "33333333-4444-5555-6666-777777777777",
            registered: false,
            external_id: None,
            principal: Some(user_arn()),
            refusal: Some(Refusal::ResourceWithheld),
        },
        ReasonClause {
            case: "an account differing from the caller's by one digit, an external id sent",
            key_id: SESSION_KEY_ID,
            account: "000000000001".to_string(),
            region: REGION,
            channel_id: "44444444-5555-6666-7777-888888888888",
            registered: true,
            external_id: Some("probe-external-id"),
            principal: Some(session_arn()),
            refusal: Some(Refusal::ResourceWithheld),
        },
        // The caller's OWN account: the identity-based half of the decision answers, and its
        // clauses are unchanged.
        ReasonClause {
            case: "the caller's own account, nothing granted to the session",
            key_id: SESSION_KEY_ID,
            account: own_account.clone(),
            region: REGION,
            channel_id: "55555555-6666-7777-8888-999999999999",
            registered: true,
            external_id: None,
            principal: Some(session_arn()),
            refusal: Some(Refusal::DefaultDeny),
        },
        ReasonClause {
            case: "the caller's own account, nothing granted to the user",
            key_id: USER_KEY_ID,
            account: own_account.clone(),
            region: REGION,
            channel_id: "66666666-7777-8888-9999-aaaaaaaaaaaa",
            registered: true,
            external_id: None,
            principal: Some(user_arn()),
            refusal: Some(Refusal::DefaultDeny),
        },
        ReasonClause {
            case: "the caller's own account, the action granted",
            key_id: SESSION_KEY_ID,
            account: own_account.clone(),
            region: REGION,
            channel_id: "77777777-8888-9999-aaaa-bbbbbbbbbbbb",
            registered: true,
            external_id: None,
            principal: None,
            refusal: None,
        },
    ];

    for row in &rows {
        let case = row.case;
        let arn = format!(
            "arn:aws:cloudtrail:{}:{}:channel/{}",
            row.region, row.account, row.channel_id
        );
        // A fresh engine per row: no row can pass on another's write.
        let harness = Harness::new();
        given_session(harness.engine());
        given_user(harness.engine());
        // Everything on every resource is granted exactly where the row expects the
        // identity-based half to withhold the call, so that half decides only there.
        let grant = (row.refusal != Some(Refusal::DefaultDeny)).then(|| allow(json!("*")));
        given_role_policy(harness.engine(), grant.as_ref());
        given_user_policy(harness.engine(), grant.as_ref());
        if row.registered {
            harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));
        }

        let reply = harness
            .put_as(row.key_id, &arn, row.external_id, &[ev("evt-1", GOOD_EVENT)])
            .await;
        match (&row.principal, row.refusal) {
            (Some(principal), Some(refusal)) => {
                assert_refused(case, &reply, principal, &arn, refusal);
                // The clause is the one part of the sentence that says which document to
                // write, so the other kind must not appear in it.
                let stated = message_of(&reply);
                let (wanted, withheld) = match refusal {
                    Refusal::ResourceWithheld => ("resource-based policy", "identity-based policy"),
                    _ => ("identity-based policy", "resource-based policy"),
                };
                assert!(
                    stated.contains(wanted) && !stated.contains(withheld),
                    "case {case:?}: the clause must name the {wanted} and not the {withheld}, \
                     got {stated:?}"
                );
                assert!(
                    harness.ingest_log(&arn).is_empty(),
                    "case {case:?}: a denied call must persist nothing, got {:?}",
                    harness.ingest_log(&arn)
                );
            }
            _ => {
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: the granted call in the caller's own account must be \
                     served, got {} with body {}",
                    reply.status, reply.body
                );
                assert_eq!(
                    harness.ingest_log(&arn).len(),
                    1,
                    "case {case:?}: the served call must be stored once, got {:?}",
                    harness.ingest_log(&arn)
                );
            }
        }
    }
}
