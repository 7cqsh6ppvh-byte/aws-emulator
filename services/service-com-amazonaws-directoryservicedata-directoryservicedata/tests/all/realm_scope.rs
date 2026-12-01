// SPDX-License-Identifier: CC0-1.0

//! WHICH DOMAIN a request may ask this data plane about: the realm scope of every operation
//! that takes a realm-valued member, end to end over HTTP.
//!
//! Every case goes through the router — `POST <route>?DirectoryId=<id>` with a JSON body —
//! reusing the validation suite's harness (`crate::validation_envelope::<item>`).
//!
//! The rule under test: a realm-valued member (`Realm`, `MemberRealm`) names the domain the
//! objects a call is about live in, and it reaches outside the directory's own domain only
//! across a TRUST the directory holds — "This parameter is optional, so you can return
//! groups outside of your Managed Microsoft AD domain. When no value is defined, only your
//! Managed Microsoft AD groups are returned. This value is case insensitive and defaults to
//! your Managed Microsoft AD domain."
//! (`smithy_query(query="doc",shape="ListGroupsForMemberRequest",member="Realm")`). So a
//! realm that is neither the directory's own domain nor a domain it trusts names a domain
//! the directory cannot query at all, and the call is refused with the modelled
//! `ValidationException` (HTTP 400) carrying the `Reason` the model declares for it,
//! `INVALID_REALM` (`smithy_query(query="shape",shape="ValidationExceptionReason")`), rather
//! than answered as an empty result or as an object that is not found.
//!
//! The cases span what the rule generalises over: EVERY operation of this API that declares
//! a realm-valued member (ten of them), both members where an operation declares two, the
//! forms an unreachable domain name takes (another label count, a sibling domain, a
//! subdomain of the directory's own, a name at `Realm`'s `@length` maximum), and the
//! spellings of the directory's OWN domain that are served because a realm is case
//! insensitive. No directory here holds a trust — the trusts of a directory belong to the
//! `ds` control plane, which is not mounted in this crate's suites — so every domain but the
//! directory's own is one it cannot reach; the trusted-domain half of the rule is pinned
//! across both planes in `core/router/tests/all/ds_data_realm_trust_and_account_activity.rs`.

use serde_json::{json, Value};

use crate::validation_envelope::{
    call, emulator, Answer, DIRECTORY, VALIDATION_EXCEPTION,
};

/// The `ValidationExceptionReason` the model declares for a realm that cannot be resolved
/// (`smithy_query(query="shape", shape="ValidationExceptionReason")`).
const INVALID_REALM: &str = "INVALID_REALM";

/// `Realm`'s `@length` maximum (`smithy_query(query="shape", shape="Realm")`).
const REALM_CEILING: usize = 255;

/// The user and group every case is about.
const USER: &str = "jdoe";
const GROUP: &str = "engineers";

/// The sentence this API states for a realm the directory cannot answer about: fixed text
/// around the `DirectoryId` the request named, which is its only variable part.
fn invalid_realm(directory: &str) -> String {
    format!("Invalid realm for directory {directory}.")
}

/// One projection: the route, the body it carries besides the realm, and the realm-valued
/// members it declares.
struct Projection {
    route: &'static str,
    body: fn() -> Value,
    members: &'static [&'static str],
}

/// Every operation of this API that declares a realm-valued member, with the members it
/// declares (`smithy_query(query="operation",operation="...")`).
fn projections() -> Vec<Projection> {
    vec![
        Projection {
            route: "/Users/DescribeUser",
            body: || json!({ "SAMAccountName": USER }),
            members: &["Realm"],
        },
        Projection {
            route: "/Users/ListUsers",
            body: || json!({}),
            members: &["Realm"],
        },
        Projection {
            route: "/Users/SearchUsers",
            body: || json!({ "SearchString": USER, "SearchAttributes": ["SAMAccountName"] }),
            members: &["Realm"],
        },
        Projection {
            route: "/Groups/DescribeGroup",
            body: || json!({ "SAMAccountName": GROUP }),
            members: &["Realm"],
        },
        Projection {
            route: "/Groups/ListGroups",
            body: || json!({}),
            members: &["Realm"],
        },
        Projection {
            route: "/Groups/SearchGroups",
            body: || json!({ "SearchString": GROUP, "SearchAttributes": ["SAMAccountName"] }),
            members: &["Realm"],
        },
        Projection {
            route: "/GroupMemberships/ListGroupMembers",
            body: || json!({ "SAMAccountName": GROUP }),
            members: &["Realm", "MemberRealm"],
        },
        Projection {
            route: "/GroupMemberships/ListGroupsForMember",
            body: || json!({ "SAMAccountName": USER }),
            members: &["Realm", "MemberRealm"],
        },
        Projection {
            route: "/GroupMemberships/AddGroupMember",
            body: || json!({ "GroupName": GROUP, "MemberName": USER }),
            members: &["MemberRealm"],
        },
        Projection {
            route: "/GroupMemberships/RemoveGroupMember",
            body: || json!({ "GroupName": GROUP, "MemberName": USER }),
            members: &["MemberRealm"],
        },
    ]
}

/// The domain names a case names that the directory neither owns nor trusts, each inside
/// `Realm`'s `^([a-zA-Z0-9]+[\\.-])+([a-zA-Z0-9])+[.]?$`.
fn unreachable_domains(own: &str) -> Vec<String> {
    let mut domains = vec![
        "elsewhere.example.org".to_string(),
        "two.labels".to_string(),
        // A subdomain of the directory's own domain is still another domain.
        format!("child.{own}"),
        longest_domain(),
    ];
    domains.dedup();
    domains
}

/// A domain name exactly [`REALM_CEILING`] characters long: the published bound, which is
/// still a domain the directory does not trust.
fn longest_domain() -> String {
    let label = "abcdefghijklmno";
    let mut domain = String::new();
    while domain.len() + label.len() < REALM_CEILING {
        domain.push_str(label);
        domain.push('.');
    }
    domain.push_str(&"z".repeat(REALM_CEILING - domain.len()));
    assert_eq!(
        domain.len(),
        REALM_CEILING,
        "the longest domain must sit on Realm's @length maximum, got {} characters",
        domain.len()
    );
    domain
}

/// Assert a call was served.
fn served(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the call to be served, got {} with {:?}",
        answer.status, answer.body
    );
}

/// Assert one call was refused as an unreachable realm: HTTP 400, the modelled
/// `ValidationException` in the body and in the header, the modelled `INVALID_REALM` reason,
/// and the sentence this API states, naming the directory and nothing of the realm.
fn assert_invalid_realm(case: &str, answer: &Answer, directory: &str, realm: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.error_type, VALIDATION_EXCEPTION,
        "case {case:?}: expected x-amzn-errortype {VALIDATION_EXCEPTION}, got {:?}",
        answer.error_type
    );
    assert_eq!(
        answer.body.get("Reason").and_then(Value::as_str),
        Some(INVALID_REALM),
        "case {case:?}: expected Reason {INVALID_REALM}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.message(),
        Some(invalid_realm(directory).as_str()),
        "case {case:?}: expected the sentence this API states for an invalid realm, got {:?}",
        answer.body
    );
    assert!(
        !answer.message().unwrap_or_default().contains(realm),
        "case {case:?}: the realm the request sent is the caller's own and must not be \
         quoted, got {:?}",
        answer.body
    );
}

/// The objects every case reads, and the domain the directory answers in, read from the
/// service itself so no case restates it.
async fn directory_with_objects(
    router: &smithy_server_runtime::MultiServiceRouter,
) -> String {
    for (route, body) in [
        ("/Users/CreateUser", json!({ "SAMAccountName": USER })),
        ("/Groups/CreateGroup", json!({ "SAMAccountName": GROUP })),
    ] {
        served("the objects the cases read", &call(router, route, DIRECTORY, &body).await);
    }
    let described = call(
        router,
        "/Users/DescribeUser",
        DIRECTORY,
        &json!({ "SAMAccountName": USER }),
    )
    .await;
    served("the directory's own domain", &described);
    described.body["Realm"]
        .as_str()
        .unwrap_or_else(|| panic!("DescribeUser must report the directory's realm, got {:?}", described.body))
        .to_string()
}

/// RULE: every operation that takes a realm-valued member refuses a domain the directory
/// neither owns nor trusts, in the one class, reason and sentence this API states for it —
/// whichever of its realm-valued members carries the domain.
#[tokio::test]
async fn a_domain_the_directory_cannot_reach_is_refused_as_an_invalid_realm() {
    let router = emulator();
    let own = directory_with_objects(&router).await;

    for projection in projections() {
        for member in projection.members {
            for domain in unreachable_domains(&own) {
                let case = format!("POST {} with {member}={domain:?}", projection.route);
                let mut body = (projection.body)();
                body[*member] = json!(domain);
                let refused = call(&router, projection.route, DIRECTORY, &body).await;
                assert_invalid_realm(&case, &refused, DIRECTORY, &domain);
            }
        }
    }
}

/// RULE: the directory's OWN domain is what every one of those operations answers about, in
/// any spelling — a realm is case insensitive — and naming no realm at all is naming it.
#[tokio::test]
async fn the_directorys_own_domain_is_served_in_any_spelling() {
    let router = emulator();
    let own = directory_with_objects(&router).await;

    let spellings = [
        ("as reported", own.clone()),
        ("upper-cased", own.to_uppercase()),
        ("lower-cased", own.to_lowercase()),
        (
            "with every other character upper-cased",
            own.char_indices()
                .map(|(index, character)| {
                    if index % 2 == 0 {
                        character.to_ascii_uppercase()
                    } else {
                        character
                    }
                })
                .collect(),
        ),
    ];

    for projection in projections() {
        // The membership writes are left out of this half: `AddGroupMember` serves the first
        // call and refuses the second as the duplicate it is, and `RemoveGroupMember` the
        // other way round, so what they answer for a SERVED realm is their own rule's and is
        // pinned by their own suites.
        if projection.route.ends_with("AddGroupMember")
            || projection.route.ends_with("RemoveGroupMember")
        {
            continue;
        }
        for (what, spelling) in &spellings {
            for member in projection.members {
                let case = format!("POST {} with {member} {what}", projection.route);
                let mut body = (projection.body)();
                body[*member] = json!(spelling);
                let answer = call(&router, projection.route, DIRECTORY, &body).await;
                served(&case, &answer);
            }
        }
        // And the same call naming no realm at all is served too.
        let case = format!("POST {} naming no realm", projection.route);
        let answer = call(&router, projection.route, DIRECTORY, &(projection.body)()).await;
        served(&case, &answer);
    }
}
