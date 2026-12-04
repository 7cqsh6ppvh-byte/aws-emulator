// SPDX-License-Identifier: CC0-1.0

//! The two clone-URL members of `RepositoryMetadata`, read as ONE announcement.
//!
//! The rule under test: a repository's `cloneUrlHttp` and `cloneUrlSsh` name the one
//! address this emulator serves that repository's git transport at — the same
//! authority, including its port, and the same `/v1/repos/<repositoryName>` path —
//! and differ ONLY in the scheme each member documents ("The URL to use for cloning
//! the repository over HTTPS" and "The URL to use for cloning the repository over
//! SSH", `smithy_query(query="shape",shape="RepositoryMetadata")`). Each value is an
//! address a client hands straight to git, which dials it as it stands, so an
//! authority with its port dropped names a DIFFERENT address — one this emulator
//! answers nothing on.
//!
//! The rows span what the announcement varies with: the repository name (both
//! published bounds of `RepositoryName` and every character class its pattern
//! admits), the face that reports the metadata, a rename, and — where this emulator
//! opened no git address of its own — the endpoint the asking request arrived at (an
//! AWS-style host with no port, a loopback address with one, an IPv6 literal with
//! one, a container endpoint, and no `Host` at all).
//!
//! [`crate::announced_clone_url`] asserts what the HTTPS member's origin SERVES; this
//! suite asserts that the two members are one announcement of that same address.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::git_transport::{dialled, DialledRequest};
use crate::repository_lifecycle::{
    emulator, emulator_with_engine, ok, string_at, ENDPOINT_AUTHORITY,
};

/// The authority of one announced clone URL, with its scheme and its path asserted.
fn authority_of(
    label: &str,
    member: &str,
    announced: &str,
    scheme: &str,
    repository: &str,
) -> String {
    let (origin, path) = announced.split_once("/v1/repos/").unwrap_or_else(|| {
        panic!(
            "case {label:?}: {member} carries the repository under /v1/repos/, got \
             {announced:?}"
        )
    });
    assert_eq!(
        path, repository,
        "case {label:?}: {member} must carry this repository on its path, got {announced:?}"
    );
    origin
        .strip_prefix(&format!("{scheme}://"))
        .unwrap_or_else(|| {
            panic!(
                "case {label:?}: {member} is the URL for cloning over {scheme}, so it names \
                 that scheme, got {announced:?}"
            )
        })
        .to_string()
}

/// The ONE authority both members of a `RepositoryMetadata` announce, read off the
/// pair: each member's own scheme and the repository's path are asserted, and the
/// authorities are asserted to be the same address.
fn announced_authority(
    label: &str,
    metadata: &Value,
    http: &str,
    ssh: &str,
    repository: &str,
) -> String {
    let announced_http = string_at(metadata, http);
    let announced_ssh = string_at(metadata, ssh);
    let http_authority = authority_of(label, "cloneUrlHttp", &announced_http, "https", repository);
    let ssh_authority = authority_of(label, "cloneUrlSsh", &announced_ssh, "ssh", repository);
    assert_eq!(
        ssh_authority, http_authority,
        "case {label:?}: both clone URLs name the one address this emulator serves the \
         repository's git transport at, got {announced_http:?} and {announced_ssh:?}"
    );
    http_authority
}

/// The repository names the rows span: the model's own `RepositoryName` constraint is
/// `[\w\.-]{1,100}` (`smithy_query(query="shape",shape="RepositoryName")`), so the
/// rows carry both published bounds and every character class the pattern admits.
fn name_rows() -> Vec<(&'static str, String)> {
    vec![
        ("a one-character name", "c".to_string()),
        ("a plain name", "clone-url-members".to_string()),
        (
            "every punctuation the name pattern admits",
            "Clone_url.members-v2".to_string(),
        ),
        ("a name at the 100-character maximum", "m".repeat(100)),
    ]
}

#[tokio::test]
async fn both_clone_url_members_announce_the_one_address_the_git_transport_answers_on() {
    let router = emulator();

    let mut authorities: Vec<(String, String)> = Vec::new();
    for (label, name) in name_rows() {
        let created = ok(
            &router,
            "CreateRepository",
            &json!({ "repositoryName": name }),
        )
        .await;
        let read = ok(&router, "GetRepository", &json!({ "repositoryName": name })).await;
        let batch = ok(
            &router,
            "BatchGetRepositories",
            &json!({ "repositoryNames": [name] }),
        )
        .await;

        // Every face that reports a RepositoryMetadata announces the same pair: the
        // values are derived from the address the transport is served at, not stored
        // per face.
        for (face, payload, http, ssh) in [
            (
                "CreateRepository",
                &created,
                "/repositoryMetadata/cloneUrlHttp",
                "/repositoryMetadata/cloneUrlSsh",
            ),
            (
                "GetRepository",
                &read,
                "/repositoryMetadata/cloneUrlHttp",
                "/repositoryMetadata/cloneUrlSsh",
            ),
            (
                "BatchGetRepositories",
                &batch,
                "/repositories/0/cloneUrlHttp",
                "/repositories/0/cloneUrlSsh",
            ),
        ] {
            let case = format!("{label} through {face}");
            let authority = announced_authority(&case, payload, http, ssh, &name);
            authorities.push((case, authority));
        }
    }

    // ONE listener serves every repository, because the repository is named by the
    // path: every row and every face names that one authority.
    let (first_label, first) = authorities
        .first()
        .cloned()
        .expect("the table holds at least one row");
    for (label, authority) in &authorities {
        assert_eq!(
            authority, &first,
            "case {label:?}: expected the authority case {first_label:?} announced \
             ({first:?}), got {authority:?}"
        );
    }

    // That authority is an address this emulator holds open and the git transport
    // answers on, dialled as the announcement names it: the pair is not a label.
    let repository = "clone-url-members";
    let answer = dialled(
        "the announced authority",
        &first,
        true,
        DialledRequest::advertisement(
            repository,
            "git-upload-pack",
            Some(crate::wire::git_basic_credentials(
                &crate::wire::git_service_user_name(),
                crate::wire::GIT_SERVICE_PASSWORD,
            )),
        ),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"the announced authority\": expected the git transport to answer at {first:?}, \
         got {} with {:?}",
        answer.status,
        String::from_utf8_lossy(&answer.body)
    );

    // A rename moves the PATH of both members and leaves the address alone: the pair
    // is derived on every read.
    let renamed = "clone-url-members-renamed";
    ok(
        &router,
        "UpdateRepositoryName",
        &json!({ "oldName": repository, "newName": renamed }),
    )
    .await;
    let after = ok(
        &router,
        "GetRepository",
        &json!({ "repositoryName": renamed }),
    )
    .await;
    let authority = announced_authority(
        "a renamed repository",
        &after,
        "/repositoryMetadata/cloneUrlHttp",
        "/repositoryMetadata/cloneUrlSsh",
        renamed,
    );
    assert_eq!(
        authority, first,
        "case \"a renamed repository\": expected the announced authority {first:?}, got \
         {authority:?}"
    );
}

/// Read a repository's metadata through one face, as a request that arrived at
/// `host` — `None` for an in-process caller that sends no `Host` at all.
async fn metadata_arriving_at(
    router: &MultiServiceRouter,
    host: Option<&str>,
    operation: &str,
    body: &Value,
) -> Value {
    let mut request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("CodeCommit_20150413.{operation}"))
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDTESTKEY/20260101/us-west-2/codecommit/aws4_request, \
             SignedHeaders=host;x-amz-target, Signature=0000",
        );
    if let Some(host) = host {
        request = request.header("host", host);
    }
    let response = router
        .dispatch(
            request
                .body(bytes::Bytes::from(
                    serde_json::to_vec(body).expect("the request body serializes"),
                ))
                .expect("a well-formed request"),
        )
        .await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "operation {operation} arriving at {host:?}: {:?}",
        String::from_utf8_lossy(response.body())
    );
    serde_json::from_slice(response.body()).expect("a JSON response")
}

#[tokio::test]
async fn both_members_announce_the_whole_endpoint_a_read_arrived_at_with_no_git_address_open() {
    let (router, engine) = emulator_with_engine();
    // This store was never written through `CreateRepository`, so this emulator opened
    // no git address of its own (`crate::state::git_endpoint`): both members fall back
    // to the endpoint the ASKING request arrived at — the address this emulator is
    // reached on is still the only one it answers git at — and they fall back to the
    // SAME one.
    let repository = "fallback-endpoint";
    let seeded_key = crate::harness::seeded_encryption_key(&engine, "us-west-2");
    engine
        .state::<service_com_amazonaws_codecommit_codecommit_20150413::ComAmazonawsCodecommitCodecommit20150413State>()
        .lock()
        .repositories
        .insert(
            repository.to_string(),
            service_com_amazonaws_codecommit_codecommit_20150413::state::Repository::new(
                repository,
                None,
                seeded_key,
                BTreeMap::new(),
                "us-west-2",
                std::time::SystemTime::now(),
            ),
        );

    // The rows span the forms an endpoint's authority takes: a host with no port, a
    // host with one, a loopback address with one, an IPv6 literal with one (whose
    // brackets hold colons of their own), and no endpoint at all.
    let endpoints: [(&str, Option<&str>, &str); 5] = [
        (
            "the endpoint the harness addresses",
            Some(ENDPOINT_AUTHORITY),
            ENDPOINT_AUTHORITY,
        ),
        (
            "a container endpoint with a port",
            Some("emulator.internal:8080"),
            "emulator.internal:8080",
        ),
        (
            "a loopback endpoint with a port",
            Some("127.0.0.1:9297"),
            "127.0.0.1:9297",
        ),
        (
            "an IPv6 endpoint with a port",
            Some("[::1]:9297"),
            "[::1]:9297",
        ),
        // Only an in-process caller sends no Host; the fallback is the address the
        // emulator binds by default, never a host it does not serve.
        ("no endpoint at all", None, "127.0.0.1"),
    ];

    for (label, host, expected) in endpoints {
        let read = metadata_arriving_at(
            &router,
            host,
            "GetRepository",
            &json!({ "repositoryName": repository }),
        )
        .await;
        let batch = metadata_arriving_at(
            &router,
            host,
            "BatchGetRepositories",
            &json!({ "repositoryNames": [repository] }),
        )
        .await;
        for (face, payload, http, ssh) in [
            (
                "GetRepository",
                &read,
                "/repositoryMetadata/cloneUrlHttp",
                "/repositoryMetadata/cloneUrlSsh",
            ),
            (
                "BatchGetRepositories",
                &batch,
                "/repositories/0/cloneUrlHttp",
                "/repositories/0/cloneUrlSsh",
            ),
        ] {
            let case = format!("{label} through {face}");
            let authority = announced_authority(&case, payload, http, ssh, repository);
            assert_eq!(
                authority, expected,
                "case {case:?}: both members name the whole authority of the endpoint the \
                 request arrived at, got {authority:?}"
            );
        }
    }
}
