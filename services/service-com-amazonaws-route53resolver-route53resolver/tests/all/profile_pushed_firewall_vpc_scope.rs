// SPDX-License-Identifier: CC0-1.0

//! WHICH VPCs the DNS Firewall rule group a Route 53 Profile carries decides the queries of.
//!
//! RULE under test: a rule group a Route 53 Profile holds — `AssociateResourceToProfile` of a
//! `FIREWALL_RULE_GROUP`, whose `ResourceProperties` "indicates the priority" it is filtered at —
//! decides the in-VPC queries of exactly the VPCs that Profile is associated with, each from the
//! moment that VPC's own `AssociateProfile` association reports `COMPLETE` until the association
//! is removed: a name a rule's domain list covers is decided the matched rule's `BlockResponse`
//! way, and every other name, and every VPC no Profile of the account reaches, is left undecided.
//! A Profile is associated with ONE VPC per association ("Associates a Route 53 Profiles profile
//! with a VPC"), so each VPC's push stands or falls with its OWN association and never with the
//! Profile's other ones.
//!
//! That scope is the one thing no API reports: nothing answers which VPCs a Profile's push
//! reaches. So it is read where the resolver of a VPC reads it — the register a component of
//! ANOTHER crate that carries an in-VPC query consults
//! (`service_common::vpc_dns_firewall`) — beside the view this crate's own answer path takes
//! (`state::dns_firewall::view_for_vpc`), the way [`super::resolver_rule_precedence_in_vpc_dns`]
//! reads both of its own readings. What a query asked inside such a VPC is then ANSWERED with is
//! the assembled emulator's suite to assert, over a datagram a function in the VPC sends; what is
//! held here is which VPCs the decision reaches at all.
//!
//! The rows differ along what the rule generalises over: the FORM of the domain list entry that
//! covers the name (a plain domain matched whole, the wildcard form), the name's position
//! relative to that entry (the entry's own domain, a label under it, a label under a plain entry
//! that does not cover it), the `BlockResponse` the matched rule answers with (`NXDOMAIN`,
//! `NODATA`), the spelling of the name (as asked, and fully qualified in upper case), a name on no
//! domain list of the group, and WHICH VPC asks — two the Profile is associated with, and one the
//! account holds that no Profile reaches. Every row is read in four phases: before the Profile is
//! associated with any VPC, while it is associated with two, after one of those associations is
//! removed, and after the other is removed as well.
//!
//! Every identifier is the one the service that owns it minted, read back out of that service's
//! own answer, and every write goes over the wire its own service speaks: awsJson1_1 through
//! [`super::harness`] for Route 53 Resolver, restJson1 for Route 53 Profiles.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_route53profiles_route53profiles::state as profiles;
use service_com_amazonaws_route53resolver_route53resolver::state::{
    dns_firewall, FIREWALL_RULE_ACTION_BLOCK, FIREWALL_RULE_STATUS_COMPLETE,
};
use service_common::vpc_dns_firewall::{FirewallDecision, VpcQueryFilters};

use super::harness::{
    emulator_with_profiles_on, ok, settled_rule_group, string_member, Emulator, REGION,
};

/// How long the polls below wait before they look again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// How long they keep looking before they give up: generous, so how fast the host runs never
/// decides the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// The record type every query below asks about, as a rule's `Qtype` spells one — read as the
/// number a query carries by this service's own reading of that member.
const RECORD_TYPE: &str = "A";

/// The entries of the two rules' domain lists, in the two forms an entry may take: a plain
/// domain, which is "matched whole", and the wildcard form, which "can optionally start with `*`
/// (asterisk)" and covers the domain that follows it and every name under it
/// (`UpdateFirewallDomainsRequest$Domains`).
///
/// They are second-level domains RFC 2606 §3 reserves for documentation, which is what every
/// suite of this tree asks about.
const PLAIN_ENTRY: &str = "example.com";
/// See [`PLAIN_ENTRY`].
const WILDCARD_ENTRY: &str = "*.example.org";

/// The priority the Profile's `ResourceProperties` states for the rule group it carries, well
/// inside the band the member admits (`profiles::MIN_FIREWALL_PRIORITY` ..=
/// `profiles::MAX_FIREWALL_PRIORITY`).
const PUSHED_PRIORITY: i64 = 110;

/// One rule of the group this suite builds: the entries of its own domain list, the
/// `BlockResponse` it answers a name they cover with, and where it sits inside the group.
struct DeclaredRule {
    /// What the rule and its domain list are called, which is also their `CreatorRequestId`.
    name: &'static str,
    /// The entries of its domain list.
    entries: &'static [&'static str],
    /// `CreateFirewallRule$BlockResponse`.
    block_response: &'static str,
    /// `CreateFirewallRule$Priority`.
    priority: u64,
}

/// The rules the Profile's rule group carries: one per FORM a domain list entry may take, each
/// answering a different `BlockResponse`, so a row reads both the reach of the entry and the arm
/// the matched rule decides by.
const DECLARED_RULES: &[DeclaredRule] = &[
    DeclaredRule {
        name: "profile-scope-plain-entry",
        entries: &[PLAIN_ENTRY],
        // "respond indicating that the domain name that's in the query doesn't exist".
        block_response: "NXDOMAIN",
        priority: 10,
    },
    DeclaredRule {
        name: "profile-scope-wildcard-entry",
        entries: &[WILDCARD_ENTRY],
        // "respond indicating that the query was successful, but no response is available for it".
        block_response: "NODATA",
        priority: 20,
    },
];

/// One queried name, and what the Profile's rule group decides about it in a VPC its push
/// reaches.
struct Row {
    /// What the row is called in an assertion.
    case: &'static str,
    /// The name the query asks about.
    name: &'static str,
    /// What the push decides about it, and `None` for a name no rule of the group covers.
    pushed: Option<FirewallDecision>,
}

/// The rows, one per form the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the domain a plain entry of the NXDOMAIN rule names",
            name: "example.com",
            pushed: Some(FirewallDecision::BlockNxDomain),
        },
        Row {
            // An entry is matched WHOLE, so a plain entry does not cover a label under it.
            case: "a label under that plain entry",
            name: "www.example.com",
            pushed: None,
        },
        Row {
            case: "the domain the wildcard entry of the NODATA rule names",
            name: "example.org",
            pushed: Some(FirewallDecision::BlockNoData),
        },
        Row {
            case: "a label under that wildcard entry",
            name: "www.example.org",
            pushed: Some(FirewallDecision::BlockNoData),
        },
        Row {
            // A name is matched without regard to case or the trailing dot that spells the root.
            case: "the same name fully qualified in upper case",
            name: "WWW.EXAMPLE.ORG.",
            pushed: Some(FirewallDecision::BlockNoData),
        },
        Row {
            case: "a name on no domain list of the group",
            name: "example.net",
            pushed: None,
        },
    ]
}

/// What the Profile's push decides in one VPC at one phase: the rows' own decisions where the
/// push reaches it, and nothing at all where it does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The Profile's rule group filters this VPC's queries.
    Pushed,
    /// Nothing pushes any rule group to this VPC, so no query of it is decided.
    Untouched,
}

/// Create the rule group, its domain lists and its rules through this service's own operations,
/// and answer the `Id` and the `Arn` it minted for the group.
async fn plant_the_rule_group(router: &Emulator) -> (String, String) {
    let created = ok(
        router,
        "CreateFirewallRuleGroup",
        json!({
            "CreatorRequestId": "profile-scope-group",
            "Name": "profile-scope-group",
        }),
    )
    .await;
    let group = created
        .get("FirewallRuleGroup")
        .unwrap_or_else(|| panic!("the create answers a FirewallRuleGroup, got {created}"));
    let group_id = string_member(group, "Id");
    let group_arn = string_member(group, "Arn");
    assert!(
        !group_id.is_empty() && !group_arn.is_empty(),
        "the created rule group must report an Id and an Arn, got {group}"
    );
    for rule in DECLARED_RULES {
        let list = ok(
            router,
            "CreateFirewallDomainList",
            json!({ "CreatorRequestId": rule.name, "Name": rule.name }),
        )
        .await;
        let list_id = string_member(
            list.get("FirewallDomainList")
                .unwrap_or_else(|| panic!("the create answers a FirewallDomainList, got {list}")),
            "Id",
        );
        ok(
            router,
            "UpdateFirewallDomains",
            json!({
                "FirewallDomainListId": list_id,
                "Operation": "ADD",
                "Domains": rule.entries,
            }),
        )
        .await;
        ok(
            router,
            "CreateFirewallRule",
            json!({
                "CreatorRequestId": format!("{}-rule", rule.name),
                "FirewallRuleGroupId": group_id,
                "FirewallDomainListId": list_id,
                "Name": rule.name,
                "Priority": rule.priority,
                "Action": FIREWALL_RULE_ACTION_BLOCK,
                "BlockResponse": rule.block_response,
            }),
        )
        .await;
    }
    settled_rule_group(router, &group_id, "the Profile's rule group").await;
    settled_rules(router, &group_id).await;
    (group_id, group_arn)
}

/// Look at the rules of `group_id` again until each reports it is "provisioned and enforcing
/// matches", so a row reads a group whose rules are all in force.
///
/// A rule states its lifecycle only where it has one: "for rules that do not require asynchronous
/// provisioning, this field may be absent" (`FirewallRule$Status`), so a rule reporting none is
/// enforcing.
async fn settled_rules(router: &Emulator, group_id: &str) {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let listed = ok(
            router,
            "ListFirewallRules",
            json!({ "FirewallRuleGroupId": group_id }),
        )
        .await;
        let rules = listed
            .get("FirewallRules")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let settled = rules.len() == DECLARED_RULES.len()
            && rules.iter().all(|rule| {
                rule.get("Status")
                    .and_then(Value::as_str)
                    .is_none_or(|status| status == FIREWALL_RULE_STATUS_COMPLETE)
            });
        if settled {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "every rule of the group must be enforcing, they still report {listed}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One Route 53 Profiles request over the wire that service speaks (restJson1), as its status and
/// its parsed body.
async fn profiles_call(
    router: &Emulator,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .as_ref()
        .map(|body| serde_json::to_vec(body).expect("the request body serializes"))
        .unwrap_or_default();
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://route53profiles.{REGION}.amazonaws.com{path}"))
        // The SigV4 credential scope is what routes the request to that service.
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20261021/{REGION}/route53profiles/\
                 aws4_request, SignedHeaders=host;x-amz-date, Signature=not-verified-in-this-test"
            ),
        );
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same request, which must succeed.
async fn profiles_ok(router: &Emulator, method: &str, path: &str, body: Option<Value>) -> Value {
    let (status, parsed) = profiles_call(router, method, path, body).await;
    assert_eq!(
        status, 200,
        "{method} {path} must succeed, got {status}: {parsed}"
    );
    parsed
}

/// The member `member` of the object `document` reports under `wrapper`.
fn member_of(document: &Value, wrapper: &str, member: &str) -> String {
    let held = document
        .get(wrapper)
        .unwrap_or_else(|| panic!("the answer must carry a {wrapper}, got {document}"));
    let read = string_member(held, member);
    assert!(
        !read.is_empty(),
        "the {wrapper} must report {member}, got {held}"
    );
    read
}

/// Create an empty Profile through Route 53 Profiles' own operation, and answer its `Id`.
async fn create_profile(router: &Emulator) -> String {
    let created = profiles_ok(
        router,
        "POST",
        "/profile",
        Some(json!({
            "ClientToken": "profile-scope-profile",
            "Name": "profile-scope-profile",
        })),
    )
    .await;
    member_of(&created, "Profile", "Id")
}

/// Associate the rule group `group_arn` to the Profile `profile_id`, wait until that resource
/// association reports it is in place, and answer its `Id`.
async fn push_the_rule_group(router: &Emulator, profile_id: &str, group_arn: &str) -> String {
    let created = profiles_ok(
        router,
        "POST",
        "/profileresourceassociation",
        Some(json!({
            "ProfileId": profile_id,
            "Name": "profile-scope-resource",
            "ResourceArn": group_arn,
            // "If you are adding a DNS Firewall rule group, include also a priority".
            "ResourceProperties": json!({ "priority": PUSHED_PRIORITY }).to_string(),
        })),
    )
    .await;
    let association_id = member_of(&created, "ProfileResourceAssociation", "Id");
    let read = settled_profile_resource_association(router, &association_id).await;
    assert_eq!(
        string_member(
            read.get("ProfileResourceAssociation").unwrap_or(&Value::Null),
            "ResourceType"
        ),
        profiles::FIREWALL_RULE_GROUP_RESOURCE_TYPE,
        "the resource association must report the kind of resource it carries, got {read}"
    );
    association_id
}

/// Look at the resource association `association_id` again until it reports the status the
/// service holds a settled one in, and answer that reading.
async fn settled_profile_resource_association(router: &Emulator, association_id: &str) -> Value {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = profiles_ok(
            router,
            "GET",
            &format!("/profileresourceassociation/{association_id}"),
            None,
        )
        .await;
        let status = string_member(
            read.get("ProfileResourceAssociation").unwrap_or(&Value::Null),
            "Status",
        );
        if status == profiles::STATUS_COMPLETE {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "the Profile's resource association must settle, it still reports {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Associate the Profile `profile_id` with the VPC `vpc_id`, wait until that association reports
/// it is in place, and answer its `Id`.
async fn associate_with_vpc(router: &Emulator, profile_id: &str, vpc_id: &str) -> String {
    let created = profiles_ok(
        router,
        "POST",
        "/profileassociation",
        Some(json!({
            "ProfileId": profile_id,
            "Name": format!("profile-scope-{vpc_id}"),
            "ResourceId": vpc_id,
        })),
    )
    .await;
    assert_eq!(
        string_member(
            created.get("ProfileAssociation").unwrap_or(&Value::Null),
            "ResourceId"
        ),
        vpc_id,
        "the association must name the VPC it was made for, got {created}"
    );
    let association_id = member_of(&created, "ProfileAssociation", "Id");
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = profiles_ok(
            router,
            "GET",
            &format!("/profileassociation/{association_id}"),
            None,
        )
        .await;
        let status = string_member(
            read.get("ProfileAssociation").unwrap_or(&Value::Null),
            "Status",
        );
        if status == profiles::STATUS_COMPLETE {
            return association_id;
        }
        assert!(
            Instant::now() < deadline,
            "the Profile's association with {vpc_id} must settle, it still reports {status:?}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Remove the association between the Profile `profile_id` and the VPC `vpc_id`, and look again
/// until nothing of that Profile decides a query of that VPC any more.
async fn disassociate_from_vpc(
    router: &Emulator,
    engine: &Arc<engine::InMemoryEngine>,
    profile_id: &str,
    vpc_id: &str,
) {
    profiles_ok(
        router,
        "DELETE",
        &format!("/profileassociation/Profileid/{profile_id}/resourceid/{vpc_id}"),
        None,
    )
    .await;
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        if dns_firewall::view_for_vpc(&**engine, vpc_id).is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the push must stop reaching {vpc_id} once its association is removed"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Hold every row's decision in `vpc_id` to what `reach` says, read BOTH ways: through the
/// register another crate's carrier of an in-VPC query consults, and through the view this
/// crate's own answer path takes.
///
/// The register is asked ONE message carrying every row's query, which is how a resolver asks it,
/// so the answer is also held to carrying one decision per query in the order they were asked.
fn assert_reach(
    filters: &VpcQueryFilters,
    engine: &Arc<engine::InMemoryEngine>,
    phase: &str,
    vpc_id: &str,
    group_id: &str,
    rows: &[Row],
    reach: Reach,
) {
    let qtype = dns_firewall::qtype_number(RECORD_TYPE);
    assert!(
        qtype.is_some(),
        "{RECORD_TYPE} is a type this service numbers, got {qtype:?}"
    );
    let asked: Vec<(String, Option<u16>)> = rows
        .iter()
        .map(|row| (row.name.to_string(), qtype))
        .collect();
    let registered = filters.decisions(vpc_id, &asked);
    assert_eq!(
        registered.len(),
        rows.len(),
        "phase {phase:?} in {vpc_id}: the register must answer one decision per query, got \
         {registered:?}"
    );
    let view = dns_firewall::view_for_vpc(&**engine, vpc_id);
    for (row, through_register) in rows.iter().zip(registered) {
        let expected = match reach {
            Reach::Pushed => row.pushed.clone(),
            Reach::Untouched => None,
        };
        let case = row.case;
        let name = row.name;
        assert_eq!(
            through_register, expected,
            "phase {phase:?} in {vpc_id}, case {case:?}: the register must decide {name} \
             {expected:?}, got {through_register:?}"
        );
        let through_view = view.decision(name, qtype);
        assert_eq!(
            through_view, expected,
            "phase {phase:?} in {vpc_id}, case {case:?}: this service's own view must decide \
             {name} {expected:?}, got {through_view:?}"
        );
        // What a record of the query would name as the rule that decided it: the rule group the
        // Profile carries, and the BLOCK action it decided by — so a decision is never attributed
        // to a rule group that did not make it, and a query nothing decided names no rule at all.
        let matched = view.matched(name, qtype);
        match &expected {
            Some(_decided) => {
                let matched = matched.unwrap_or_else(|| {
                    panic!(
                        "phase {phase:?} in {vpc_id}, case {case:?}: a decided query must name \
                         the rule that decided it"
                    )
                });
                assert_eq!(
                    (matched.rule_group_id.as_str(), matched.action.as_str()),
                    (group_id, FIREWALL_RULE_ACTION_BLOCK),
                    "phase {phase:?} in {vpc_id}, case {case:?}: expected the Profile's rule \
                     group and its BLOCK action, got {matched:?}"
                );
            }
            None => assert_eq!(
                matched, None,
                "phase {phase:?} in {vpc_id}, case {case:?}: an undecided query names no rule, \
                 got {matched:?}"
            ),
        }
    }
}

/// A DNS Firewall rule group a Route 53 Profile carries decides the queries of the VPCs that
/// Profile is associated with and of no other VPC, and each VPC's push lasts exactly as long as
/// its own association does.
#[tokio::test]
async fn a_profiles_rule_group_decides_only_the_vpcs_its_associations_name() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = emulator_with_profiles_on(Arc::clone(&engine));
    let filters =
        VpcQueryFilters::of(&*engine).expect("the engine carries the in-VPC firewall register");

    // Three VPCs of the account, each minted by the service that owns them: two the Profile is
    // associated with, and one it is not.
    let first = router.hold_vpc();
    let second = router.hold_vpc();
    let untouched = router.hold_vpc();

    let (group_id, group_arn) = plant_the_rule_group(&router).await;
    let profile_id = create_profile(&router).await;
    push_the_rule_group(&router, &profile_id, &group_arn).await;
    let rows = rows();

    // The rule group reaches the Profile, and nothing else: a Profile associated with no VPC
    // pushes its rule group nowhere, so no query of any VPC of the account is decided.
    for vpc_id in [&first, &second, &untouched] {
        assert_reach(
            &filters,
            &engine,
            "the Profile is associated with no VPC",
            vpc_id,
            &group_id,
            &rows,
            Reach::Untouched,
        );
    }

    // The same rule group, carried by the same Profile, to TWO VPCs.
    associate_with_vpc(&router, &profile_id, &first).await;
    associate_with_vpc(&router, &profile_id, &second).await;
    // No association of the rule group's OWN reaches either VPC: the push under test is the
    // Profile's, and nothing else can account for a decision below.
    for vpc_id in [&first, &second, &untouched] {
        let listed = ok(
            &router,
            "ListFirewallRuleGroupAssociations",
            json!({ "VpcId": vpc_id }),
        )
        .await;
        assert_eq!(
            listed
                .get("FirewallRuleGroupAssociations")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(0),
            "no rule group of this account is associated with {vpc_id} by an association of its \
             own, got {listed}"
        );
    }
    for (vpc_id, reach) in [
        (&first, Reach::Pushed),
        (&second, Reach::Pushed),
        (&untouched, Reach::Untouched),
    ] {
        assert_reach(
            &filters,
            &engine,
            "the Profile is associated with two of the three VPCs",
            vpc_id,
            &group_id,
            &rows,
            reach,
        );
    }

    // One VPC's association is removed: that VPC's queries are decided by nothing again, while
    // the other VPC's association — which nothing touched — keeps the very same push in force.
    disassociate_from_vpc(&router, &engine, &profile_id, &first).await;
    for (vpc_id, reach) in [
        (&first, Reach::Untouched),
        (&second, Reach::Pushed),
        (&untouched, Reach::Untouched),
    ] {
        assert_reach(
            &filters,
            &engine,
            "the first VPC's association removed",
            vpc_id,
            &group_id,
            &rows,
            reach,
        );
    }

    // The last association is removed as well, and the Profile and its rule group outlive both:
    // nothing of the account's VPCs is decided any more.
    disassociate_from_vpc(&router, &engine, &profile_id, &second).await;
    for vpc_id in [&first, &second, &untouched] {
        assert_reach(
            &filters,
            &engine,
            "both associations removed",
            vpc_id,
            &group_id,
            &rows,
            Reach::Untouched,
        );
    }
    // The Profile still holds the rule group it was pushing, so what stopped was the association
    // and not the resource the Profile carries.
    let held = profiles_ok(
        &router,
        "GET",
        &format!("/profileresourceassociations/profileid/{profile_id}"),
        None,
    )
    .await;
    let carried: Vec<String> = held
        .get("ProfileResourceAssociations")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|association| string_member(association, "ResourceArn"))
        .collect();
    assert_eq!(
        carried,
        vec![group_arn.clone()],
        "the Profile must still carry the rule group it was pushing, got {held}"
    );
}
