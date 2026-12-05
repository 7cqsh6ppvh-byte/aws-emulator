// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for a Voice Connector's TERMINATION CREDENTIALS — the SIP
//! credential set the three routes under a connector's own `termination/credentials` path
//! write, report and remove entries from.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a signed
//! restJson1 request — so routing (including the two POSTs the model separates by the
//! `operation` query literal), deserialization, the modelled constraints, the handler and the
//! response envelope are all exercised, not just the handler body.
//!
//! The rules pinned here, each over a SET of inputs rather than one recorded request:
//!
//! 1. a write REPLACES the addressed connector's whole credential set with the credentials the
//!    request carries — one credential per user name, in the order given — and the list
//!    reports exactly those user names, so the table below spans the credential count (none,
//!    one, several, many), the order they are given in, the member forms a credential takes (a
//!    user name with and without a password, an entry naming no user name at all), a user name
//!    repeated inside one request, and the US-ASCII user-name forms the member admits;
//! 2. a delete removes only the credentials its `Usernames` identify, leaving every other
//!    credential of the set where it is, and a user name the set holds no credential for
//!    removes nothing;
//! 3. the credentials belong to the connector the path addresses: a connector nothing has
//!    written credentials for reports none, two connectors report their own, and a deleted
//!    connector takes its credentials with it;
//! 4. a well-formed connector id that names no stored connector is refused — on the write, the
//!    list and the delete alike — with the class the model declares for a lookup failure, and
//!    nothing is written for it;
//! 5. a request outside a constraint the MODEL declares is refused by the input-validation
//!    layer and stores nothing;
//! 6. a write stores the PASSWORD half of each credential, which no operation of this model
//!    reports, so no answer carries it.
//!
//! The harness is the sibling suite's (`crate::voice_connector_lifecycle`): one shared engine,
//! the service, and the router dispatching signed restJson1 requests to it.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::voice_connector_lifecycle::{call, emulator, Reply, MODELLED_RULE_CLASS};

/// The error class a lookup failure is answered under: the shape the model declares for it
/// (`smithy_query(query="operation", operation="PutVoiceConnectorTerminationCredentials")`
/// lists `NotFoundException`, `@httpError 404`).
const NOT_FOUND_CLASS: &str = "NotFoundException";

/// One credential as a request names it: the `Username` and the `Password` members, each left
/// out when `None`. Both are optional in the model
/// (`smithy_query(query="shape", shape="Credential")`).
type RequestedCredential = (Option<&'static str>, Option<&'static str>);

/// The path the three credential routes share:
/// `/voice-connectors/{VoiceConnectorId}/termination/credentials`
/// (`smithy_query(query="operation",
/// operation="ListVoiceConnectorTerminationCredentials")`, `http.uri`).
fn credentials_path(id: &str) -> String {
    format!("/voice-connectors/{id}/termination/credentials")
}

/// The write's own route: the shared path plus the `operation=put` literal the model binds it
/// at (`http.uri` of `PutVoiceConnectorTerminationCredentials`).
fn put_path(id: &str) -> String {
    format!("{}?operation=put", credentials_path(id))
}

/// The delete's own route: the shared path plus the `operation=delete` literal the model binds
/// it at (`http.uri` of `DeleteVoiceConnectorTerminationCredentials`).
fn delete_path(id: &str) -> String {
    format!("{}?operation=delete", credentials_path(id))
}

/// The body a write carries: only the members each credential names, and no `Credentials`
/// member at all when the request names none.
fn put_body(credentials: Option<&[RequestedCredential]>) -> Value {
    let Some(credentials) = credentials else {
        return json!({});
    };
    let listed: Vec<Value> = credentials
        .iter()
        .map(|(username, password)| {
            let mut credential = json!({});
            if let Some(username) = username {
                credential["Username"] = json!(username);
            }
            if let Some(password) = password {
                credential["Password"] = json!(password);
            }
            credential
        })
        .collect();
    json!({ "Credentials": listed })
}

/// Create one Voice Connector and hand back its minted id.
async fn create_connector(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let created = call(
        router,
        "POST",
        "/voice-connectors",
        Some(json!({ "Name": name, "RequireEncryption": true })),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected the connector create to answer HTTP 201, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
    created.json(case)["VoiceConnector"]["VoiceConnectorId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a minted VoiceConnectorId, got {}",
                created.json(case)
            )
        })
        .to_string()
}

/// The `Usernames` a list answered with, or a panic naming the case.
fn usernames_of(reply: &Reply, case: &str) -> Vec<String> {
    let body = reply.json(case);
    let listed = body["Usernames"].as_array().unwrap_or_else(|| {
        panic!("case {case:?}: expected a Usernames array, got {body}");
    });
    listed
        .iter()
        .map(|name| {
            name.as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a user-name string, got {name}"))
                .to_string()
        })
        .collect()
}

/// Write a credential set and assert the 204-with-no-body the model declares for the write
/// (`http.code` 204 on `PutVoiceConnectorTerminationCredentials`).
async fn write_credentials(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    credentials: Option<&[RequestedCredential]>,
) {
    let written = call(router, "POST", &put_path(id), Some(put_body(credentials))).await;
    assert_eq!(
        written.status,
        204,
        "case {case:?}: expected the write to answer HTTP 204, got {} with body {:?}",
        written.status,
        String::from_utf8_lossy(&written.body)
    );
    assert!(
        written.body.is_empty(),
        "case {case:?}: expected the 204 write to answer with no body, got {:?}",
        String::from_utf8_lossy(&written.body)
    );
}

/// Remove the named credentials and assert the 204-with-no-body the model declares for the
/// delete (`http.code` 204 on `DeleteVoiceConnectorTerminationCredentials`).
async fn delete_credentials(router: &MultiServiceRouter, case: &str, id: &str, usernames: &[&str]) {
    let removed = call(
        router,
        "POST",
        &delete_path(id),
        Some(json!({ "Usernames": usernames })),
    )
    .await;
    assert_eq!(
        removed.status,
        204,
        "case {case:?}: expected the delete to answer HTTP 204, got {} with body {:?}",
        removed.status,
        String::from_utf8_lossy(&removed.body)
    );
    assert!(
        removed.body.is_empty(),
        "case {case:?}: expected the 204 delete to answer with no body, got {:?}",
        String::from_utf8_lossy(&removed.body)
    );
}

/// The user names a connector's list reports.
async fn listed_usernames(router: &MultiServiceRouter, case: &str, id: &str) -> Vec<String> {
    let listed = call(router, "GET", &credentials_path(id), None).await;
    assert_eq!(
        listed.status,
        200,
        "case {case:?}: expected the list to answer HTTP 200, got {} with body {:?}",
        listed.status,
        String::from_utf8_lossy(&listed.body)
    );
    usernames_of(&listed, case)
}

/// One row of the write/read-back table: the credentials a write names, and the user names the
/// set then holds.
struct CredentialCase {
    label: &'static str,
    /// The `Credentials` member of the request, or `None` to leave it out entirely.
    credentials: Option<Vec<RequestedCredential>>,
    /// The user names the list then reports, in order.
    expected: Vec<&'static str>,
}

/// The table: rows differ along the credential count, the order the write gives them in, the
/// members each credential names, a user name repeated inside one request, and the user-name
/// forms the member admits — the dimensions the write rule generalises over.
///
/// The user-name forms come from the member's own documentation: `Credential$Username` is "The
/// RFC2617 compliant user name associated with the SIP credentials, in US-ASCII format"
/// (`smithy_query(query="shape", shape="Credential")`), and the member carries no `@pattern`
/// or `@length`, so the forms below are US-ASCII names of several shapes rather than one.
fn credential_cases() -> Vec<CredentialCase> {
    vec![
        CredentialCase {
            label: "one credential",
            credentials: Some(vec![(Some("sip-user-1"), Some("Sip-Pass-1"))]),
            expected: vec!["sip-user-1"],
        },
        CredentialCase {
            label: "several credentials, reported in the order written",
            credentials: Some(vec![
                (Some("zoe"), Some("Pass-Zoe-1")),
                (Some("adam"), Some("Pass-Adam-2")),
                (Some("mia"), Some("Pass-Mia-3")),
            ]),
            expected: vec!["zoe", "adam", "mia"],
        },
        CredentialCase {
            label: "an empty credential list",
            credentials: Some(vec![]),
            expected: vec![],
        },
        CredentialCase {
            label: "no credential list at all",
            credentials: None,
            expected: vec![],
        },
        CredentialCase {
            label: "a user name with no password",
            credentials: Some(vec![(Some("passwordless-user"), None)]),
            expected: vec!["passwordless-user"],
        },
        CredentialCase {
            label: "an entry naming no user name",
            credentials: Some(vec![(None, Some("Orphan-Pass-9"))]),
            expected: vec![],
        },
        CredentialCase {
            // `Credential$Username` targets `SensitiveString`, which declares no `@length` and
            // no `@pattern` (`smithy_query(query="shape", shape="SensitiveString")`), so the
            // empty user name is a value the member admits and is stored like any other.
            label: "an empty user name",
            credentials: Some(vec![
                (Some(""), Some("Empty-Name-Pass-8")),
                (Some("named-beside-the-empty"), Some("Named-Pass-9")),
            ]),
            expected: vec!["", "named-beside-the-empty"],
        },
        CredentialCase {
            label: "an entry naming no user name beside one that does",
            credentials: Some(vec![
                (Some("named-user"), Some("Named-Pass-4")),
                (None, Some("Orphan-Pass-5")),
            ]),
            expected: vec!["named-user"],
        },
        CredentialCase {
            label: "the same user name twice",
            credentials: Some(vec![
                (Some("repeated-user"), Some("First-Pass-6")),
                (Some("repeated-user"), Some("Second-Pass-7")),
            ]),
            expected: vec!["repeated-user"],
        },
        CredentialCase {
            label: "US-ASCII user names of several forms",
            credentials: Some(vec![
                (Some("a"), Some("Short-Pass-1")),
                (Some("user.name+tag_01"), Some("Punctuated-Pass-2")),
                (Some("UPPER-Case-User"), Some("Mixed-Pass-3")),
                (
                    Some("a-very-long-sip-user-name-for-one-voice-connector-0123456789"),
                    Some("Long-Pass-4"),
                ),
            ]),
            expected: vec![
                "a",
                "user.name+tag_01",
                "UPPER-Case-User",
                "a-very-long-sip-user-name-for-one-voice-connector-0123456789",
            ],
        },
        CredentialCase {
            label: "many credentials",
            credentials: Some(vec![
                (Some("bulk-1"), Some("Bulk-Pass-1")),
                (Some("bulk-2"), Some("Bulk-Pass-2")),
                (Some("bulk-3"), Some("Bulk-Pass-3")),
                (Some("bulk-4"), Some("Bulk-Pass-4")),
                (Some("bulk-5"), Some("Bulk-Pass-5")),
                (Some("bulk-6"), Some("Bulk-Pass-6")),
                (Some("bulk-7"), Some("Bulk-Pass-7")),
                (Some("bulk-8"), Some("Bulk-Pass-8")),
            ]),
            expected: vec![
                "bulk-1", "bulk-2", "bulk-3", "bulk-4", "bulk-5", "bulk-6", "bulk-7", "bulk-8",
            ],
        },
    ]
}

/// RULE 1: a write stores exactly the credentials the request carries — one per user name, in
/// the order given — and the list reports those user names; reading twice reports the same.
#[tokio::test]
async fn a_write_persists_the_credential_set_and_the_list_reports_its_user_names() {
    let router = emulator();

    for case in credential_cases() {
        let label = case.label;
        let id = create_connector(&router, label, "credentialed-connector").await;

        write_credentials(&router, label, &id, case.credentials.as_deref()).await;

        let reported = listed_usernames(&router, label, &id).await;
        assert_eq!(
            reported, case.expected,
            "case {label:?}: expected the list to report {:?}, got {reported:?}",
            case.expected
        );

        // A list reports; listing twice cannot change what the second list sees.
        let reported_again = listed_usernames(&router, label, &id).await;
        assert_eq!(
            reported_again, reported,
            "case {label:?}: expected a second list to report {reported:?}, got {reported_again:?}"
        );
    }
}

/// One row of the re-write table: what the first write names, what the second names, and the
/// user names the set is left holding.
struct RewriteCase {
    label: &'static str,
    first: Option<Vec<RequestedCredential>>,
    second: Option<Vec<RequestedCredential>>,
    expected: Vec<&'static str>,
}

/// RULE 1, the re-write half: a second write REPLACES the whole credential set rather than
/// adding to it, so a user name the first write named and the second did not is gone.
#[tokio::test]
async fn a_second_write_replaces_the_whole_credential_set() {
    let router = emulator();
    let rows = vec![
        RewriteCase {
            label: "a set replaced by a disjoint one",
            first: Some(vec![
                (Some("first-a"), Some("Pass-First-A")),
                (Some("first-b"), Some("Pass-First-B")),
            ]),
            second: Some(vec![(Some("second-a"), Some("Pass-Second-A"))]),
            expected: vec!["second-a"],
        },
        RewriteCase {
            label: "a set replaced by one that keeps a user name and re-passwords it",
            first: Some(vec![
                (Some("kept-user"), Some("Pass-Before-1")),
                (Some("dropped-user"), Some("Pass-Before-2")),
            ]),
            second: Some(vec![(Some("kept-user"), Some("Pass-After-3"))]),
            expected: vec!["kept-user"],
        },
        RewriteCase {
            label: "a set replaced by an empty list",
            first: Some(vec![(Some("cleared-user"), Some("Pass-Cleared-4"))]),
            second: Some(vec![]),
            expected: vec![],
        },
        RewriteCase {
            label: "a set replaced by a write naming no credential list",
            first: Some(vec![
                (Some("cleared-a"), Some("Pass-Cleared-5")),
                (Some("cleared-b"), Some("Pass-Cleared-6")),
            ]),
            second: None,
            expected: vec![],
        },
        RewriteCase {
            label: "an empty set replaced by a populated one",
            first: Some(vec![]),
            second: Some(vec![
                (Some("late-a"), Some("Pass-Late-A")),
                (Some("late-b"), Some("Pass-Late-B")),
            ]),
            expected: vec!["late-a", "late-b"],
        },
    ];

    for row in rows {
        let case = row.label;
        let id = create_connector(&router, case, "rewritten-credentials").await;
        write_credentials(&router, case, &id, row.first.as_deref()).await;
        write_credentials(&router, case, &id, row.second.as_deref()).await;

        let reported = listed_usernames(&router, case, &id).await;
        assert_eq!(
            reported, row.expected,
            "case {case:?}: expected only the second write's {:?}, got {reported:?}",
            row.expected
        );
    }
}

/// One row of the delete table: the credentials written, the user names the delete names, and
/// the user names left afterwards.
struct DeleteCase {
    label: &'static str,
    written: Vec<RequestedCredential>,
    deleted: Vec<&'static str>,
    expected: Vec<&'static str>,
}

/// RULE 2: a delete removes only the credentials its `Usernames` identify; every other
/// credential stays stored, and a user name the set holds no credential for removes nothing.
#[tokio::test]
async fn a_delete_removes_only_the_named_credentials() {
    let router = emulator();
    let rows = vec![
        DeleteCase {
            label: "one of three removed",
            written: vec![
                (Some("keep-1"), Some("Pass-Keep-1")),
                (Some("drop-2"), Some("Pass-Drop-2")),
                (Some("keep-3"), Some("Pass-Keep-3")),
            ],
            deleted: vec!["drop-2"],
            expected: vec!["keep-1", "keep-3"],
        },
        DeleteCase {
            label: "several of four removed",
            written: vec![
                (Some("drop-a"), Some("Pass-Drop-A")),
                (Some("keep-b"), Some("Pass-Keep-B")),
                (Some("drop-c"), Some("Pass-Drop-C")),
                (Some("keep-d"), Some("Pass-Keep-D")),
            ],
            deleted: vec!["drop-a", "drop-c"],
            expected: vec!["keep-b", "keep-d"],
        },
        DeleteCase {
            label: "every credential removed",
            written: vec![
                (Some("all-1"), Some("Pass-All-1")),
                (Some("all-2"), Some("Pass-All-2")),
            ],
            deleted: vec!["all-1", "all-2"],
            expected: vec![],
        },
        DeleteCase {
            label: "a user name the set holds no credential for",
            written: vec![(Some("present-user"), Some("Pass-Present"))],
            deleted: vec!["absent-user"],
            expected: vec!["present-user"],
        },
        DeleteCase {
            label: "a held user name beside one the set does not hold",
            written: vec![
                (Some("present-a"), Some("Pass-Present-A")),
                (Some("present-b"), Some("Pass-Present-B")),
            ],
            deleted: vec!["present-a", "never-written"],
            expected: vec!["present-b"],
        },
        DeleteCase {
            label: "a delete naming no user name at all",
            written: vec![(Some("untouched-user"), Some("Pass-Untouched"))],
            deleted: vec![],
            expected: vec!["untouched-user"],
        },
        DeleteCase {
            label: "a delete against a connector holding no credentials",
            written: vec![],
            deleted: vec!["nothing-here"],
            expected: vec![],
        },
        DeleteCase {
            // The empty user name is a value the member admits (see `credential_cases`), so the
            // delete identifies its credential by it like any other.
            label: "the empty user name removed",
            written: vec![
                (Some(""), Some("Pass-Empty-Name")),
                (Some("kept-beside-the-empty"), Some("Pass-Kept")),
            ],
            deleted: vec![""],
            expected: vec!["kept-beside-the-empty"],
        },
    ];

    for row in rows {
        let case = row.label;
        let id = create_connector(&router, case, "trimmed-credentials").await;
        write_credentials(&router, case, &id, Some(&row.written)).await;
        delete_credentials(&router, case, &id, &row.deleted).await;

        let reported = listed_usernames(&router, case, &id).await;
        assert_eq!(
            reported, row.expected,
            "case {case:?}: expected {:?} left after the delete, got {reported:?}",
            row.expected
        );

        // The delete is idempotent in the credentials it names: running it again removes
        // nothing more.
        delete_credentials(&router, case, &id, &row.deleted).await;
        let reported_again = listed_usernames(&router, case, &id).await;
        assert_eq!(
            reported_again, row.expected,
            "case {case:?}: expected a repeated delete to leave {:?}, got {reported_again:?}",
            row.expected
        );
    }
}

/// RULE 3: the credentials belong to the connector the path addresses — a connector nothing has
/// written credentials for reports none, two connectors report their own, and a deleted
/// connector takes its credentials with it.
#[tokio::test]
async fn the_credential_set_belongs_to_the_connector_the_path_addresses() {
    let router = emulator();
    let case = "credentials are per connector";

    let untouched = create_connector(&router, case, "untouched-connector").await;
    let first = create_connector(&router, case, "first-connector").await;
    let second = create_connector(&router, case, "second-connector").await;

    let untouched_usernames = listed_usernames(&router, case, &untouched).await;
    assert!(
        untouched_usernames.is_empty(),
        "case {case:?}: expected no user names for a connector nothing wrote credentials for, \
         got {untouched_usernames:?}"
    );

    let first_credentials: Vec<RequestedCredential> = vec![
        (Some("first-user-1"), Some("Pass-First-1")),
        (Some("first-user-2"), Some("Pass-First-2")),
    ];
    let second_credentials: Vec<RequestedCredential> = vec![(Some("second-user-1"), Some("Pass-Second-1"))];
    write_credentials(&router, case, &first, Some(&first_credentials)).await;
    write_credentials(&router, case, &second, Some(&second_credentials)).await;

    let first_reported = listed_usernames(&router, case, &first).await;
    assert_eq!(
        first_reported,
        vec!["first-user-1", "first-user-2"],
        "case {case:?}: expected the first connector's own user names, got {first_reported:?}"
    );
    let second_reported = listed_usernames(&router, case, &second).await;
    assert_eq!(
        second_reported,
        vec!["second-user-1"],
        "case {case:?}: expected the second connector's own user names, got {second_reported:?}"
    );

    // A delete against one connector reaches only its own set.
    delete_credentials(&router, case, &first, &["first-user-1"]).await;
    let second_after = listed_usernames(&router, case, &second).await;
    assert_eq!(
        second_after,
        vec!["second-user-1"],
        "case {case:?}: expected the second connector's set untouched, got {second_after:?}"
    );
    let untouched_after = listed_usernames(&router, case, &untouched).await;
    assert!(
        untouched_after.is_empty(),
        "case {case:?}: expected the untouched connector to still hold no credentials, got \
         {untouched_after:?}"
    );

    // A deleted connector takes its credentials with it: the list is the lookup failure, not a
    // report of the credentials that connector held.
    let deleted = call(&router, "DELETE", &format!("/voice-connectors/{first}"), None).await;
    assert_eq!(
        deleted.status,
        204,
        "case {case:?}: expected the connector delete to answer HTTP 204, got {} with body {:?}",
        deleted.status,
        String::from_utf8_lossy(&deleted.body)
    );
    let after_delete = call(&router, "GET", &credentials_path(&first), None).await;
    assert_eq!(
        after_delete.status, 404,
        "case {case:?}: expected HTTP 404 after the connector was deleted, got {}",
        after_delete.status
    );
}

/// RULE 4: a well-formed connector id that names no stored connector is refused — on the write,
/// the list and the delete alike — with the class the model declares for a lookup failure, and
/// a sentence naming the id the request gave.
#[tokio::test]
async fn an_id_naming_no_connector_is_a_lookup_failure() {
    let router = emulator();
    // Both id forms the modelled pattern admits: 21 and 22 characters of `[a-z0-9]`, and the
    // UUID form. Source: `smithy_query(query="operation",
    // operation="PutVoiceConnectorTerminationCredentials")`, member `VoiceConnectorId`.
    let absent_ids = [
        ("a 21-character id", "abcdefghijklmnopqrstu"),
        ("a 22-character id", "abcdefghijklmnopqrstuv"),
        ("a uuid-form id", "0f1e2d3c-4b5a-6978-8765-43210fedcba9"),
    ];
    let written: Vec<RequestedCredential> = vec![(Some("absent-connector-user"), Some("Pass-Absent"))];

    for (label, id) in absent_ids {
        // The SENTENCE is worded for the lookup each request made: the LIST read states the
        // sentence this service words for the credentials path, while the write and the delete
        // state the connector they could not resolve.
        // `voice_connector_termination_not_found.rs` is the suite that pins the list read's
        // sentence across the whole id catalog.
        let calls: Vec<(&str, String, Option<Value>, String)> = vec![
            (
                "the write",
                put_path(id),
                Some(put_body(Some(&written))),
                format!("Could not find VoiceConnector with Id '{id}'"),
            ),
            (
                "the list",
                credentials_path(id),
                None,
                format!("Could not find VoiceConnector for {id}"),
            ),
            (
                "the delete",
                delete_path(id),
                Some(json!({ "Usernames": ["absent-connector-user"] })),
                format!("Could not find VoiceConnector with Id '{id}'"),
            ),
        ];
        for (which, path, body, expected) in calls {
            let method = if body.is_some() { "POST" } else { "GET" };
            let case = format!("{label} on {which}");
            let reply = call(&router, method, &path, body).await;
            assert_eq!(
                reply.status,
                404,
                "case {case:?}: expected HTTP 404, got {} with body {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            let class = reply.error_code(&case);
            assert_eq!(
                class, NOT_FOUND_CLASS,
                "case {case:?}: expected the {NOT_FOUND_CLASS} class, got {class:?}"
            );
            let message = reply.json(&case)["Message"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected a Message member, got {}",
                        reply.json(&case)
                    )
                })
                .to_string();
            assert_eq!(
                message, expected,
                "case {case:?}: expected the refusal worded for this path, {expected:?}, got \
                 {message:?}"
            );
        }
    }
}

/// RULE 5: a request outside a constraint the MODEL declares is refused by the
/// input-validation layer and stores nothing — walked over the delete's absent required
/// member and the member's declared type.
#[tokio::test]
async fn a_request_outside_a_modelled_constraint_is_refused_and_stores_nothing() {
    let router = emulator();
    let case = "modelled constraints";
    let id = create_connector(&router, case, "constrained-credentials").await;
    let written: Vec<RequestedCredential> = vec![(Some("surviving-user"), Some("Pass-Surviving"))];
    write_credentials(&router, case, &id, Some(&written)).await;

    // `Usernames` is `@required` on the delete and `Credentials` is not on the write
    // (`smithy_query(query="operation",
    // operation="DeleteVoiceConnectorTerminationCredentials,PutVoiceConnectorTerminationCredentials")`),
    // so a delete that names none is refused while a write that names none is served.
    // (case, the path, the body)
    let refused: Vec<(&str, String, Value)> = vec![
        (
            "a delete naming no Usernames member",
            delete_path(&id),
            json!({}),
        ),
        (
            "a delete whose Usernames is not a list",
            delete_path(&id),
            json!({ "Usernames": "surviving-user" }),
        ),
        (
            "a write whose Credentials is not a list",
            put_path(&id),
            json!({ "Credentials": "surviving-user" }),
        ),
    ];

    for (label, path, body) in refused {
        let reply = call(&router, "POST", &path, Some(body)).await;
        assert_eq!(
            reply.status,
            400,
            "case {label:?}: expected HTTP 400, got {} with body {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        let class = reply.error_code(label);
        assert_eq!(
            class, MODELLED_RULE_CLASS,
            "case {label:?}: expected the {MODELLED_RULE_CLASS} class, got {class:?}"
        );
    }

    // Nothing the refused requests carried reached the store: the connector still holds the
    // credential the admitted write stored.
    let reported = listed_usernames(&router, case, &id).await;
    assert_eq!(
        reported,
        vec!["surviving-user"],
        "case {case:?}: expected the admitted write's credential to survive, got {reported:?}"
    );
}

/// The emulator, plus a handle on the shared engine this service's state lives in.
///
/// The sibling suites' `emulator()` keeps the engine to itself, which is all an HTTP-only case
/// needs. The case below ALSO reads the store, because what it pins — that a write stores the
/// PASSWORD half of each credential — is deliberately reported by no operation of this model:
/// both members of `Credential` are `@sensitive` and only the user names are ever answered.
fn emulator_with_store() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_chimesdkvoice_chimesdktelephonyservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// The password the store holds for one connector's user name.
fn stored_password(
    engine: &engine::InMemoryEngine,
    case: &str,
    id: &str,
    username: &str,
) -> Option<String> {
    let state = service_com_amazonaws_chimesdkvoice_chimesdktelephonyservice::state::service_state(
        engine,
    )
    .unwrap_or_else(|| panic!("case {case:?}: expected this service's store to be reachable"));
    let store = state.lock();
    let connector = store
        .voice_connectors
        .get(id)
        .unwrap_or_else(|| panic!("case {case:?}: expected the connector {id} to be stored"));
    connector
        .termination_credentials
        .password_of(username)
        .map(str::to_string)
}

/// RULE 6: a write stores the PASSWORD half of each credential, and no answer reports it.
#[tokio::test]
async fn a_write_stores_the_password_and_no_answer_reports_it() {
    let (router, engine) = emulator_with_store();
    let case = "stored passwords";
    let id = create_connector(&router, case, "password-connector").await;

    // (the user name, the password the write names, the password the store should hold)
    let rows: Vec<(&str, Option<&str>, Option<&str>)> = vec![
        ("pw-user-1", Some("Pass-Number-One"), Some("Pass-Number-One")),
        ("pw-user-2", Some("Pass-Number-Two"), Some("Pass-Number-Two")),
        ("pw-user-3", None, None),
    ];
    let credentials: Vec<RequestedCredential> = vec![
        (Some("pw-user-1"), Some("Pass-Number-One")),
        (Some("pw-user-2"), Some("Pass-Number-Two")),
        (Some("pw-user-3"), None),
    ];
    write_credentials(&router, case, &id, Some(&credentials)).await;

    for (username, named, expected) in &rows {
        let held = stored_password(&engine, case, &id, username);
        assert_eq!(
            held.as_deref(),
            *expected,
            "case {case:?}: expected the store to hold {expected:?} for {username:?} after a \
             write naming {named:?}, got {held:?}"
        );
    }

    // A re-write of the same user name replaces its password.
    let rewritten: Vec<RequestedCredential> = vec![(Some("pw-user-1"), Some("Pass-Replaced"))];
    write_credentials(&router, case, &id, Some(&rewritten)).await;
    let held = stored_password(&engine, case, &id, "pw-user-1");
    assert_eq!(
        held.as_deref(),
        Some("Pass-Replaced"),
        "case {case:?}: expected the re-write to replace the stored password, got {held:?}"
    );

    // No answer carries a password: the list reports user names only.
    let listed = call(&router, "GET", &credentials_path(&id), None).await;
    let body = String::from_utf8_lossy(&listed.body).to_string();
    for password in ["Pass-Number-One", "Pass-Number-Two", "Pass-Replaced"] {
        assert!(
            !body.contains(password),
            "case {case:?}: expected no answer to report the password {password:?}, got {body:?}"
        );
    }
    let reported = usernames_of(&listed, case);
    assert_eq!(
        reported,
        vec!["pw-user-1"],
        "case {case:?}: expected the last write's user name, got {reported:?}"
    );
}
