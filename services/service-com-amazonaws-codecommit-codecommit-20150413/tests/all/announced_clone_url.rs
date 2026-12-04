// SPDX-License-Identifier: CC0-1.0

//! WHAT `RepositoryMetadata.cloneUrlHttp` announces, and what a git client handed
//! that value can do with it.
//!
//! The rule under test: a clone URL this service publishes names the scheme its git
//! transport AUTHENTICATES a git client over — the member is "The URL to use for
//! cloning the repository over HTTPS"
//! (`smithy_query(query="shape",shape="RepositoryMetadata")`), the transport
//! challenges every request for credentials, and the credential tooling documented
//! for this transport answers a credential query only when that query's protocol is
//! the encrypted one — on the address this emulator serves git at, with the
//! repository on the `/v1/repos/` path. A clear-scheme announcement is an address a
//! git client reaches and can then present NO credential for, which is not a clone
//! URL at all.
//!
//! So this suite asserts the announcement in two directions:
//!
//! 1. every face that reports a `RepositoryMetadata` announces the same encrypted
//!    origin, over a table of repository names spanning the model's own
//!    `RepositoryName` bounds, before and after a rename;
//! 2. the announced origin, DIALLED as it stands, is the address the git transport
//!    answers on, and it CHECKS the credential a client presents there: the pair the
//!    account issued and keeps the verifier of is served, that user name with a
//!    password it never minted and a user name it holds no credential for are refused,
//!    and a request presenting none is challenged.
//!
//! The dialling is the one definition this target has for it
//! (`crate::git_transport::dialled`), so the address is dialled here exactly as a
//! client dials it there.

use serde_json::json;

use crate::git_transport::{dialled, DialledRequest};
use crate::repository_lifecycle::{emulator, ok, string_at};

/// The two git services a client asks the announced address for: a fetch or clone,
/// and a push.
const GIT_SERVICES: [&str; 2] = ["git-upload-pack", "git-receive-pack"];

/// The challenge a `401` of this transport carries, which is what makes a git client
/// ask its credential helper for credentials and send the request again.
const BASIC_CHALLENGE: &str = "Basic realm=\"\"";

/// The scheme the announcement names: the one `cloneUrlHttp` documents and the one
/// the documented credential tooling answers a credential query under.
const ANNOUNCED_SCHEME: &str = "https";

/// The announced clone URL of `repository`, read for its parts: `(origin, authority)`,
/// with the scheme, the host, the port and the path all asserted.
fn announced_parts(label: &str, announced: &str, repository: &str) -> (String, String) {
    let (origin, path) = announced.split_once("/v1/repos/").unwrap_or_else(|| {
        panic!(
            "case {label:?}: cloneUrlHttp carries the repository under /v1/repos/, got \
             {announced:?}"
        )
    });
    assert_eq!(
        path, repository,
        "case {label:?}: expected the repository on the path, got {announced:?}"
    );
    let authority = origin
        .strip_prefix(&format!("{ANNOUNCED_SCHEME}://"))
        .unwrap_or_else(|| {
            panic!(
                "case {label:?}: expected cloneUrlHttp under the scheme this transport \
                 authenticates a git client over ({ANNOUNCED_SCHEME}), got {announced:?}"
            )
        });
    let (host, port) = authority.rsplit_once(':').unwrap_or_else(|| {
        panic!("case {label:?}: expected an authority with a port, got {announced:?}")
    });
    assert_eq!(
        host, "127.0.0.1",
        "case {label:?}: expected this emulator's own address, got {announced:?}"
    );
    assert!(
        port.parse::<u16>().is_ok_and(|port| port > 0),
        "case {label:?}: expected the port the git listener bound, got {announced:?}"
    );
    (origin.to_string(), authority.to_string())
}

#[tokio::test]
async fn every_face_announces_the_clone_url_under_the_scheme_the_transport_authenticates_over() {
    let router = emulator();

    // The rows span what the announced value varies with: the repository name's
    // length and the characters `RepositoryName` admits — `[\w\.-]{1,100}`, read from
    // the model's own constraint (`smithy_query(query="shape",shape="RepositoryName")`)
    // — including both of its published bounds.
    let names: [(&str, String); 4] = [
        ("a one-character name", "r".to_string()),
        ("a plain name", "announced-scheme-repo".to_string()),
        (
            "every punctuation the name pattern admits",
            "Announced_scheme.repo-v2".to_string(),
        ),
        ("a name at the 100-character maximum", "n".repeat(100)),
    ];

    let mut origins: Vec<(String, String)> = Vec::new();
    for (label, name) in &names {
        let created = ok(
            &router,
            "CreateRepository",
            &json!({ "repositoryName": name }),
        )
        .await;
        let announced = string_at(&created, "/repositoryMetadata/cloneUrlHttp");
        let (origin, _authority) = announced_parts(label, &announced, name);

        // Every face that reports a RepositoryMetadata reports the one announcement:
        // the value is derived from the address the transport is served at, not stored
        // per face.
        let read = ok(&router, "GetRepository", &json!({ "repositoryName": name })).await;
        let batch = ok(
            &router,
            "BatchGetRepositories",
            &json!({ "repositoryNames": [name] }),
        )
        .await;
        for (face, reported) in [
            (
                "GetRepository",
                string_at(&read, "/repositoryMetadata/cloneUrlHttp"),
            ),
            (
                "BatchGetRepositories",
                string_at(&batch, "/repositories/0/cloneUrlHttp"),
            ),
        ] {
            assert_eq!(
                reported, announced,
                "case {label:?}: expected {face} to announce {announced:?}, got {reported:?}"
            );
        }
        origins.push((label.to_string(), origin));
    }

    // ONE listener serves every repository, because the repository is named by the
    // path: every row names the same origin.
    let (first_label, first) = origins
        .first()
        .cloned()
        .expect("the table holds at least one row");
    for (label, origin) in &origins {
        assert_eq!(
            origin, &first,
            "case {label:?}: expected the origin case {first_label:?} announced \
             ({first:?}), got {origin:?}"
        );
    }

    // A rename is announced the same way, under the new name: the URL is derived on
    // every read.
    let renamed = "announced-scheme-repo-renamed";
    ok(
        &router,
        "UpdateRepositoryName",
        &json!({ "oldName": "announced-scheme-repo", "newName": renamed }),
    )
    .await;
    let read = ok(
        &router,
        "GetRepository",
        &json!({ "repositoryName": renamed }),
    )
    .await;
    let announced = string_at(&read, "/repositoryMetadata/cloneUrlHttp");
    let (origin, _authority) = announced_parts("a renamed repository", &announced, renamed);
    assert_eq!(
        origin, first,
        "case \"a renamed repository\": expected the announced origin {first:?}, got \
         {origin:?}"
    );
}

#[tokio::test]
async fn the_announced_origin_serves_the_transport_and_checks_the_credential_presented() {
    let router = emulator();
    let repository = "announced-scheme-dialled";
    let created = ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let announced = string_at(&created, "/repositoryMetadata/cloneUrlHttp");
    let (_origin, authority) = announced_parts("the announced origin", &announced, repository);

    // The rows span what the answer to a request on the announced origin varies with:
    // the git credentials the account ISSUED and whose password it keeps the verifier
    // of, the same user name with a password it never minted, a user name it holds no
    // credential for, and no credential at all. The announced value is an address only
    // if it both serves the transport and decides these apart, which is what a client
    // handed it and nothing else needs of it.
    let issued_pair = crate::wire::git_basic_credentials(
        &crate::wire::git_service_user_name(),
        crate::wire::GIT_SERVICE_PASSWORD,
    );
    let wrong_password = crate::wire::git_basic_credentials(
        &crate::wire::git_service_user_name(),
        &format!("{}x", crate::wire::GIT_SERVICE_PASSWORD),
    );
    let never_issued = crate::wire::git_basic_credentials(
        &format!("Nobody-at-{}", engine::emulator_account_id()),
        crate::wire::GIT_SERVICE_PASSWORD,
    );

    let rows: [(&str, Option<String>, u16); 4] = [
        ("the pair the account issued", Some(issued_pair), 200),
        (
            "that user name with a password the account never minted",
            Some(wrong_password),
            403,
        ),
        (
            "a user name the account holds no credential for",
            Some(never_issued),
            403,
        ),
        ("no credential at all", None, 401),
    ];

    for (case, authorization, expected) in rows {
        for service in GIT_SERVICES {
            let label = format!("{case} asking for {service}");
            // Dialled AS ANNOUNCED: the authority the announcement named, under the
            // scheme it named, with nothing in between to rewrite either.
            let answer = dialled(
                &label,
                &authority,
                true,
                DialledRequest::advertisement(repository, service, authorization.clone()),
            )
            .await;
            assert_eq!(
                answer.status, expected,
                "case {label:?}: expected HTTP {expected} from the announced origin, got {} \
                 with {:?}",
                answer.status,
                String::from_utf8_lossy(&answer.body)
            );
            let served = String::from_utf8_lossy(&answer.body).to_string();
            if expected == 200 {
                assert!(
                    served.contains(&format!("# service={service}")),
                    "case {label:?}: expected the {service} advertisement, got {served:?}"
                );
            } else {
                assert!(
                    !served.contains("# service="),
                    "case {label:?}: expected nothing of the advertisement, got {served:?}"
                );
            }
            // Only the request that presented NOTHING is asked for credentials: a
            // credential the account never issued is not something a client would
            // present differently.
            let challenge = (expected == 401).then_some(BASIC_CHALLENGE);
            assert_eq!(
                answer.header("www-authenticate"),
                challenge,
                "case {label:?}: expected the challenge {challenge:?}, got {:?}",
                answer.header("www-authenticate")
            );
        }
    }
}
