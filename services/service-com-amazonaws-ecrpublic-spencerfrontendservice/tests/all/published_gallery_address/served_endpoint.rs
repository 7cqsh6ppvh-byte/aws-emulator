// SPDX-License-Identifier: CC0-1.0

//! Two rules about what a READER of this registry is handed, driven end to end over the wire.
//!
//! The ADDRESS rule, the parent suite's rule taken to what a request CLAIMS: the authority
//! `Registry$registryUri` and `Repository$repositoryUri` carry is the universal prefix AWS
//! leads a public-registry authority with, written over the zone and the port THIS emulator is
//! served at — the address the core bound — and is composed from nothing the
//! request states. A `Host` field, an absolute-form target and the `X-Forwarded-*` fields a
//! front end writes are all the caller's own claim about where it dialled: a port named there
//! is a port this process need never have bound, and taking it would publish an address nothing
//! answers on, and a different one to every reader of the same repository. So the rows below
//! span those claims — ports and hosts this emulator is NOT served on, the gallery host AWS
//! serves, and the universal prefix written over this emulator's own zone with another port —
//! and every one of them is answered the one authority composed over the address this process
//! answers on.
//!
//! The ORDER rule: `DescribeRepositories` reports "a list of repository objects" in the order
//! the repositories were CREATED, oldest first, filtered or paged alike — `RepositoryList`
//! carries no ordering of its own in the model, so the catalogue a client reads back is the one
//! it built, element by element. The rows below create repositories in an order that is NOT
//! their name order, so a listing that walked its store's key order instead would fail here,
//! and they take the rule to a `maxResults` walk, to a named subset asked for in reverse, and
//! to a repository deleted and created again — which is a NEW repository, at the end of the
//! order.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_ecrpublic_spencerfrontendservice::state::API_REGION;
use service_com_amazonaws_ecrpublic_spencerfrontendservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::repository_image_lifecycle::registry_alias;

/// The `X-Amz-Target` prefix from the crate's `OPERATIONS.md` wire-protocol section.
const TARGET_PREFIX: &str = "SpencerFrontendService";

/// The base this suite's emulator is served at: the data port's own published URL, which is
/// what `OperationContext::endpoint` reports to a handler.
const SERVED_BASE: &str = "https://127.0.0.1:41125";

/// The `host[:port]` half of [`SERVED_BASE`] — the socket every call below is answered at, and
/// the `Host` a caller that dialled it states.
const SERVED_AUTHORITY: &str = "127.0.0.1:41125";

/// The authority every URI published to every call below has to carry: the universal prefix over
/// the zone [`SERVED_AUTHORITY`]'s host is announced in — an IP literal names no zone of its
/// own, so the name stands over the zone RFC 6761 reserves for the loopback interface the core
/// binds on — carrying the port this emulator is served on. Spelled out rather than derived, so
/// what is asserted is the address.
const PUBLISHED_AUTHORITY: &str = "public.ecr.localhost:41125";

/// One emulator carrying only this service, served at [`SERVED_BASE`].
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature itself is not what these cases are about; the credential scope below still
    // routes the request to `ecr-public`.
    router.set_request_authentication(false);
    router.set_url_base(
        smithy_server_runtime::EndpointUrl::parse(SERVED_BASE).expect("the base URL must parse"),
    );
    router.register_service(EmulatedService::new(engine));
    router
}

/// One `awsJson1_1` call that must answer 200, carrying the request fields `stated` names —
/// `Host`, the `X-Forwarded-*` fields, or nothing — and the request target `target`.
async fn call_stating(
    router: &MultiServiceRouter,
    case: &str,
    stated: &[(&str, &str)],
    target: &str,
    operation: &str,
    body: Value,
) -> Value {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(target)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{TARGET_PREFIX}.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDECRPUBLIC/20260101/{API_REGION}\
                 /ecr-public/aws4_request, SignedHeaders=host;x-amz-target, Signature=00"
            ),
        );
    for (field, value) in stated {
        request = request.header(*field, *value);
    }
    let request = request
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let answered: Value = serde_json::from_slice(&payload).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: {operation} answered a body that is not JSON ({error}): {:?}",
            String::from_utf8_lossy(&payload)
        )
    });
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {operation}, got {status} with {answered}"
    );
    answered
}

/// The string at `path` of `body` — an object member by name, a list element by index — or a
/// panic naming the case.
fn string_at(case: &str, body: &Value, path: &[&str]) -> String {
    let mut value = body;
    for step in path {
        value = match step.parse::<usize>() {
            Ok(index) => &value[index],
            Err(_) => &value[*step],
        };
    }
    value
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {path:?}, got {body}"))
        .to_string()
}

/// One claim a request can make about the endpoint its caller reached, and where it makes it.
struct Stated {
    case: &'static str,
    /// The fields the request carries beside its target.
    fields: &'static [(&'static str, &'static str)],
    /// The request target: `/` for an origin-form request, or an absolute-form URL whose
    /// authority states an endpoint.
    target: &'static str,
}

/// The claims the table drives, spanning where a request states an endpoint and what it names.
///
/// Every row is published [`PUBLISHED_AUTHORITY`]: that is the rule — none of these claims is
/// evidence of what this process bound, and the forwarded rows and the public-registry row name
/// ports and hosts nothing here is listening on at all.
fn stated_endpoints() -> Vec<Stated> {
    vec![
        Stated {
            case: "no endpoint stated at all",
            fields: &[],
            target: "/",
        },
        Stated {
            case: "a Host on the socket this emulator is served on",
            fields: &[("host", SERVED_AUTHORITY)],
            target: "/",
        },
        Stated {
            case: "a Host naming a port nothing here bound",
            fields: &[("host", "localhost:42899")],
            target: "/",
        },
        Stated {
            case: "an endpoint carried only on the request target",
            fields: &[],
            target: "https://127.0.0.1:35205/",
        },
        Stated {
            case: "a front end stating the host it was dialled at",
            fields: &[("x-forwarded-host", "gallery.example.test:41815")],
            target: "/",
        },
        Stated {
            case: "a front end stating the host and the port separately",
            fields: &[
                ("x-forwarded-host", "proxy.example.test"),
                ("x-forwarded-port", "35205"),
                ("host", SERVED_AUTHORITY),
            ],
            target: "/",
        },
        Stated {
            case: "the gallery host AWS serves",
            fields: &[("host", "public.ecr.aws")],
            target: "/",
        },
        Stated {
            case: "the universal prefix over this emulator's own zone",
            fields: &[("host", "public.ecr.localhost:41815")],
            target: "/",
        },
        Stated {
            case: "a host whose first label the front door reads as a service",
            fields: &[("host", "dynamodb.localhost:9999")],
            target: "/",
        },
    ]
}

/// The repository names the tables create, in the order they are created — deliberately NOT
/// their name order, so a listing that walked a name-keyed store would answer them in another
/// order. The forms span what the modelled `RepositoryName`
/// `^[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(\/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*$` (length 2..205)
/// admits: a flat name, a namespaced one, a name carrying each separator, and the shortest the
/// bound allows. Source: the model, via `smithy_query(query="shape", shape="Repository")`.
const CREATED_IN_ORDER: [&str; 5] = [
    "frontend-repo",
    "backend-repo",
    "team/app_v1",
    "ab",
    "org/team/app.2",
];

/// Every `repositoryName` one `DescribeRepositories` answer carries, in the order it carries
/// them.
fn listed_names(case: &str, answered: &Value) -> Vec<String> {
    answered["repositories"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected a page of repositories, got {answered}"))
        .iter()
        .map(|repository| string_at(case, repository, &["repositoryName"]))
        .collect()
}

#[tokio::test]
async fn no_endpoint_a_request_states_reaches_a_published_uri() {
    // RULE: every URI this registry publishes carries the universal prefix over the address this
    // emulator is SERVED at, whatever endpoint the request states and wherever it states it.
    for stated in stated_endpoints() {
        let router = emulator();
        let case = stated.case;
        let registry_uri = format!("{PUBLISHED_AUTHORITY}/{}", registry_alias());

        let registries = call_stating(
            &router,
            case,
            stated.fields,
            stated.target,
            "DescribeRegistries",
            json!({}),
        )
        .await;
        let published = string_at(case, &registries, &["registries", "0", "registryUri"]);
        assert_eq!(
            published, registry_uri,
            "case {case:?}: expected the registry URI on the authority this emulator publishes, \
             got {published:?}"
        );

        for name in CREATED_IN_ORDER {
            let case = format!("{case}, repository {name}");
            let expected = format!("{registry_uri}/{name}");
            let created = call_stating(
                &router,
                &case,
                stated.fields,
                stated.target,
                "CreateRepository",
                json!({"repositoryName": name}),
            )
            .await;
            let listed = call_stating(
                &router,
                &case,
                stated.fields,
                stated.target,
                "DescribeRepositories",
                json!({"repositoryNames": [name]}),
            )
            .await;
            let deleted = call_stating(
                &router,
                &case,
                stated.fields,
                stated.target,
                "DeleteRepository",
                json!({"repositoryName": name}),
            )
            .await;
            for (operation, published) in [
                (
                    "CreateRepository",
                    string_at(&case, &created, &["repository", "repositoryUri"]),
                ),
                (
                    "DescribeRepositories",
                    string_at(&case, &listed, &["repositories", "0", "repositoryUri"]),
                ),
                (
                    "DeleteRepository",
                    string_at(&case, &deleted, &["repository", "repositoryUri"]),
                ),
            ] {
                assert_eq!(
                    published, expected,
                    "case {case:?}: expected {operation} to publish {expected:?}, got \
                     {published:?}"
                );
                let (authority, _path) = published
                    .split_once('/')
                    .unwrap_or_else(|| panic!("case {case:?}: {published:?} names no path"));
                assert_eq!(
                    authority, PUBLISHED_AUTHORITY,
                    "case {case:?}: expected {operation} to publish the authority this emulator \
                     publishes, got {authority:?}"
                );
                // Nothing the request claimed survives into the address: not the port it
                // named, not the host either, and not the socket it dialled, since what is
                // published is composed over the serving address rather than copied from it.
                for (field, value) in stated.fields {
                    assert!(
                        !published.contains(value),
                        "case {case:?}: expected {operation} to publish nothing the request's \
                         {field:?} field stated, got {published:?}"
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn a_repository_listing_walks_the_order_the_repositories_were_created() {
    // RULE: `DescribeRepositories` reports the repositories in the order they were created,
    // oldest first — the whole page, every page of a `maxResults` walk, and a named subset
    // alike.
    let router = emulator();
    for name in CREATED_IN_ORDER {
        call_stating(
            &router,
            "creating the catalogue",
            &[],
            "/",
            "CreateRepository",
            json!({"repositoryName": name}),
        )
        .await;
    }
    let expected: Vec<String> = CREATED_IN_ORDER
        .iter()
        .map(|name| (*name).to_string())
        .collect();

    let whole = call_stating(
        &router,
        "the whole page",
        &[],
        "/",
        "DescribeRepositories",
        json!({}),
    )
    .await;
    let listed = listed_names("the whole page", &whole);
    assert_eq!(
        listed, expected,
        "case \"the whole page\": expected the creation order, got {listed:?}"
    );

    // Paged, at page sizes the modelled `maxResults` range 1..1000 admits around the number
    // held: the walk hands back the same sequence, split at different points.
    for page_size in [1_usize, 2, 4, CREATED_IN_ORDER.len(), 1000] {
        let case = format!("maxResults {page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut next_token: Option<String> = None;
        // One request per repository at the smallest page size, plus the request that finds
        // the walk already finished — so a token that fails to advance ends the loop and the
        // comparison below reports it, rather than spinning here.
        for _ in 0..=CREATED_IN_ORDER.len() {
            let mut request = json!({"maxResults": page_size});
            if let Some(token) = next_token.as_deref() {
                request["nextToken"] = json!(token);
            }
            let answered =
                call_stating(&router, &case, &[], "/", "DescribeRepositories", request).await;
            let page = listed_names(&case, &answered);
            assert!(
                page.len() <= page_size,
                "case {case:?}: expected at most {page_size} elements on a page, got {page:?}"
            );
            walked.extend(page);
            next_token = answered["nextToken"].as_str().map(str::to_string);
            if next_token.is_none() {
                break;
            }
        }
        assert!(
            next_token.is_none(),
            "case {case:?}: expected the walk to end, got the token {next_token:?} after \
             {walked:?}"
        );
        assert_eq!(
            walked, expected,
            "case {case:?}: expected the paginated walk to answer the creation order exactly \
             once, got {walked:?}"
        );
    }

    // A named subset asked for in the reverse of the creation order is answered in the
    // creation order, for the repositories named and no others.
    let requested: Vec<&str> = CREATED_IN_ORDER.iter().rev().copied().take(3).collect();
    let subset = call_stating(
        &router,
        "a named subset",
        &[],
        "/",
        "DescribeRepositories",
        json!({"repositoryNames": requested}),
    )
    .await;
    let listed = listed_names("a named subset", &subset);
    let wanted: Vec<String> = CREATED_IN_ORDER
        .iter()
        .filter(|name| requested.contains(name))
        .map(|name| (*name).to_string())
        .collect();
    assert_eq!(
        listed, wanted,
        "case \"a named subset\": expected the named repositories in creation order, got \
         {listed:?}"
    );

    // A repository deleted and created again is a NEW repository: the sequence it had is not
    // reused, so it is answered at the END of the order while the rest keep theirs.
    let moved = CREATED_IN_ORDER[0];
    for operation in ["DeleteRepository", "CreateRepository"] {
        call_stating(
            &router,
            "re-creating the first repository",
            &[],
            "/",
            operation,
            json!({"repositoryName": moved}),
        )
        .await;
    }
    let after = call_stating(
        &router,
        "after re-creating the first repository",
        &[],
        "/",
        "DescribeRepositories",
        json!({}),
    )
    .await;
    let listed = listed_names("after re-creating the first repository", &after);
    let mut expected_after: Vec<String> = CREATED_IN_ORDER
        .iter()
        .filter(|name| **name != moved)
        .map(|name| (*name).to_string())
        .collect();
    expected_after.push(moved.to_string());
    assert_eq!(
        listed, expected_after,
        "case \"after re-creating the first repository\": expected the re-created repository \
         last, got {listed:?}"
    );
}
