// SPDX-License-Identifier: CC0-1.0

//! The page-size rule EVERY listing of this service shares, driven through each of them.
//!
//! RULE: one page of a listing holds at most as many records as the request's
//! `maxResults` asked for; a request naming no `maxResults` gets the largest page that
//! operation's model allows, and a `maxResults` outside the published `1..=100` range is
//! refused at the boundary rather than quietly repaired. Every list operation of this
//! service resolves its page size that one way, so the rule has ONE home
//! (`crate::state::page_size`) and this suite drives it through all five listings:
//! `ListWorkspaces`, `ListVersions`, `ListPermissions`,
//! `ListWorkspaceServiceAccounts` and `ListWorkspaceServiceAccountTokens`.
//!
//! The rows differ along what the rule generalises over: which listing is asked, how many
//! records it serves, and the page size asked for (the published floor, sizes below, at
//! and above the record count, the published ceiling, and no page size at all).
//!
//! Every assertion goes through the router, so each case exercises routing,
//! deserialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! It is a CHILD module of this suite rather than a suite of its own because this crate
//! still declares each suite by hand in `tests/all.rs`, which a fix may not edit; a module
//! declared from a declared suite needs no entry there, and keeps the same place once the
//! crate adopts the `automod` layout.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_grafana_awsgrafanacontrolplane::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The endpoint host every request here names; its first label is the route key this
/// service claims.
const HOST: &str = "grafana.eu-west-1.amazonaws.com";

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/grafana/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The published bounds of `maxResults` — the SAME pair on all five listings. Source:
/// `smithy_query(query="operation", operation="ListWorkspaces")` and the other four
/// operations: each carries `maxResults: {range: {min: 1, max: 100}}`. Spelled out here
/// rather than imported from `src/state.rs`, so a wrong ceiling in the implementation
/// fails instead of agreeing with itself.
const MAX_RESULTS_FLOOR: i32 = 1;
const MAX_RESULTS_CEILING: i32 = 100;

/// How long a service-account token this suite mints lives: far past the run, so no case
/// depends on when it is read. Source:
/// `smithy_query(query="operation", operation="CreateWorkspaceServiceAccountToken")` —
/// `secondsToLive: {range: {min: 1, max: 2592000}}`.
const SECONDS_TO_LIVE: i64 = 2_592_000;

/// How long a case waits for a status the clock owes a workspace before giving up, and how
/// often it looks again. Nothing asserts on how long it actually took.
const CLOCK_DEADLINE: Duration = Duration::from_secs(60);
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

async fn call(router: &MultiServiceRouter, method: &str, path: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", HOST)
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {path} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A workspace to list, or to hang a listing's records off. Answers its id.
async fn create_workspace(router: &MultiServiceRouter, permission_type: &str) -> String {
    let created = call(
        router,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": permission_type,
            "authenticationProviders": ["AWS_SSO"],
        })),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "the workspace this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    let id = created.body["workspace"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateWorkspace must answer an id, got {:?}", created.body))
        .to_string();
    // The create is ACCEPTED, so the workspace is still in flight and a change to it — the
    // records a listing is hung off are changes to it — is refused as a conflict until the
    // clock settles it.
    await_active(router, &id).await;
    id
}

/// Look again at the workspace `id` until it reports `ACTIVE`, or the deadline passes: the
/// wait for the status the clock owes a new workspace, with nothing asserted about how long
/// it took.
async fn await_active(router: &MultiServiceRouter, id: &str) {
    let deadline = std::time::Instant::now() + CLOCK_DEADLINE;
    loop {
        let described = call(router, "GET", &format!("/workspaces/{id}"), None).await;
        if described.body["workspace"]["status"].as_str() == Some("ACTIVE") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "workspace {id} never reached ACTIVE, last read {} with {:?}",
            described.status,
            described.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// A service account on `workspace_id`. Answers its id.
async fn create_service_account(
    router: &MultiServiceRouter,
    workspace_id: &str,
    name: &str,
) -> String {
    let created = call(
        router,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts"),
        Some(json!({"name": name, "grafanaRole": "ADMIN"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the service account {name:?} this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    created.body["id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "CreateWorkspaceServiceAccount must answer an id, got {:?}",
                created.body
            )
        })
        .to_string()
}

/// How a case reads the identity of one record out of a page: the member that record is
/// ordered and paged by, so a walked page can be compared with the unpaged listing.
type KeyOf = fn(&Value) -> String;

/// A record carrying its own `id`: a workspace summary, a service account, a token.
fn by_id(item: &Value) -> String {
    item["id"]
        .as_str()
        .unwrap_or_else(|| panic!("a listed record must carry an id, got {item:?}"))
        .to_string()
}

/// A `GrafanaVersionList` entry: the version string itself.
fn by_version(item: &Value) -> String {
    item.as_str()
        .unwrap_or_else(|| panic!("a listed version must be a string, got {item:?}"))
        .to_string()
}

/// A `PermissionEntry`: the identity whose role it reports.
fn by_identity(item: &Value) -> String {
    let member = |name: &str| {
        item["user"][name]
            .as_str()
            .unwrap_or_else(|| panic!("a permission entry must carry user.{name}, got {item:?}"))
            .to_string()
    };
    format!("{}/{}", member("type"), member("id"))
}

/// One listing under test: where it is served, which output member carries its page, how
/// a record in that page is identified, and how many records it serves.
struct Listing {
    case: &'static str,
    path: String,
    items: &'static str,
    key: KeyOf,
    count: usize,
}

impl Listing {
    /// One page of this listing, as `(status, the keys it reported, its nextToken)`.
    async fn page(
        &self,
        router: &MultiServiceRouter,
        max_results: Option<i32>,
        next_token: Option<&str>,
    ) -> (u16, Vec<String>, Option<String>) {
        let mut query: Vec<String> = Vec::new();
        if let Some(max_results) = max_results {
            query.push(format!("maxResults={max_results}"));
        }
        if let Some(token) = next_token {
            query.push(format!("nextToken={token}"));
        }
        let suffix = if query.is_empty() {
            String::new()
        } else {
            format!("?{}", query.join("&"))
        };
        let answer = call(router, "GET", &format!("{}{suffix}", self.path), None).await;
        let keys = answer.body[self.items]
            .as_array()
            .map(|items| items.iter().map(self.key).collect())
            .unwrap_or_default();
        let token = answer.body["nextToken"].as_str().map(str::to_string);
        (answer.status, keys, token)
    }
}

/// The five listings, each on its own emulator with the records it serves already stored.
///
/// A fresh emulator per listing keeps one listing's fixture out of another's count —
/// `ListWorkspaces` reports every workspace the store holds, including the ones another
/// listing's records hang off.
async fn listings() -> Vec<(MultiServiceRouter, Listing)> {
    let mut out: Vec<(MultiServiceRouter, Listing)> = Vec::new();

    // ListWorkspaces: five workspaces in the store.
    {
        let router = emulator();
        for _ in 0..5 {
            create_workspace(&router, "CUSTOMER_MANAGED").await;
        }
        out.push((
            router,
            Listing {
                case: "ListWorkspaces",
                path: "/workspaces".to_string(),
                items: "workspaces",
                key: by_id,
                count: 5,
            },
        ));
    }

    // ListVersions: the catalogue the service publishes, whatever it holds.
    {
        let router = emulator();
        let catalog = call(&router, "GET", "/versions", None).await;
        assert_eq!(
            catalog.status, 200,
            "ListVersions must answer the catalogue this case pages over, got {} with {:?}",
            catalog.status, catalog.body
        );
        let count = catalog.body["grafanaVersions"]
            .as_array()
            .map(Vec::len)
            .unwrap_or_default();
        assert!(
            count > 1,
            "the published catalogue must hold more than one version to page over, got {:?}",
            catalog.body
        );
        out.push((
            router,
            Listing {
                case: "ListVersions",
                path: "/versions".to_string(),
                items: "grafanaVersions",
                key: by_version,
                count,
            },
        ));
    }

    // ListWorkspaceServiceAccounts: five accounts on one workspace.
    {
        let router = emulator();
        let workspace_id = create_workspace(&router, "CUSTOMER_MANAGED").await;
        for index in 0..5 {
            create_service_account(&router, &workspace_id, &format!("sa-{index}")).await;
        }
        out.push((
            router,
            Listing {
                case: "ListWorkspaceServiceAccounts",
                path: format!("/workspaces/{workspace_id}/serviceaccounts"),
                items: "serviceAccounts",
                key: by_id,
                count: 5,
            },
        ));
    }

    // ListWorkspaceServiceAccountTokens: four tokens on one service account.
    {
        let router = emulator();
        let workspace_id = create_workspace(&router, "CUSTOMER_MANAGED").await;
        let account_id = create_service_account(&router, &workspace_id, "automation").await;
        for index in 0..4 {
            let created = call(
                &router,
                "POST",
                &format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
                Some(json!({"name": format!("token-{index}"), "secondsToLive": SECONDS_TO_LIVE})),
            )
            .await;
            assert_eq!(
                created.status, 200,
                "the token this case needs must be created, got {} with {:?}",
                created.status, created.body
            );
        }
        out.push((
            router,
            Listing {
                case: "ListWorkspaceServiceAccountTokens",
                path: format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
                items: "serviceAccountTokens",
                key: by_id,
                count: 4,
            },
        ));
    }

    // ListPermissions: three identities holding a role in one workspace.
    {
        let router = emulator();
        let workspace_id = create_workspace(&router, "SERVICE_MANAGED").await;
        let identities = [
            ("SSO_USER", "11111111-1111-1111-1111-111111111111"),
            ("SSO_USER", "22222222-2222-2222-2222-222222222222"),
            ("SSO_GROUP", "33333333-3333-3333-3333-333333333333"),
        ];
        let batch: Vec<Value> = identities
            .iter()
            .map(|(user_type, id)| {
                json!({
                    "action": "ADD",
                    "role": "ADMIN",
                    "users": [{"id": id, "type": user_type}],
                })
            })
            .collect();
        let updated = call(
            &router,
            "PATCH",
            &format!("/workspaces/{workspace_id}/permissions"),
            Some(json!({"updateInstructionBatch": batch})),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "the permissions this case needs must be written, got {} with {:?}",
            updated.status, updated.body
        );
        out.push((
            router,
            Listing {
                case: "ListPermissions",
                path: format!("/workspaces/{workspace_id}/permissions"),
                items: "permissions",
                key: by_identity,
                count: identities.len(),
            },
        ));
    }

    out
}

/// Every listing bounds its page by `maxResults`, serves everything it holds when the
/// request names none, and walking the pages it issues enumerates its records exactly
/// once in one order — whatever page size was asked for.
#[tokio::test]
async fn every_listing_resolves_its_page_size_by_the_one_shared_rule() {
    for (router, listing) in listings().await {
        let case = listing.case;
        let count = listing.count;

        // A request naming no `maxResults` gets the largest page the model allows, and
        // every record this listing holds is inside it.
        let (status, unpaged, token) = listing.page(&router, None, None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: an unpaged listing must answer HTTP 200, got {status}"
        );
        assert_eq!(
            unpaged.len(),
            count,
            "case {case:?}: an unpaged listing must report all {count} records, got {unpaged:?}"
        );
        assert_eq!(
            token, None,
            "case {case:?}: a page holding everything carries no nextToken, got {token:?}"
        );
        assert!(
            unpaged.iter().all(|key| !key.is_empty()),
            "case {case:?}: every reported record must be identifiable, got {unpaged:?}"
        );

        // The published floor, a size below the count, one either side of it, and the
        // published ceiling.
        let mut sizes = vec![
            MAX_RESULTS_FLOOR,
            2,
            i32::try_from(count).unwrap_or(MAX_RESULTS_CEILING) - 1,
            i32::try_from(count).unwrap_or(MAX_RESULTS_CEILING),
            i32::try_from(count).unwrap_or(MAX_RESULTS_CEILING) + 1,
            MAX_RESULTS_CEILING,
        ];
        sizes.retain(|size| (MAX_RESULTS_FLOOR..=MAX_RESULTS_CEILING).contains(size));
        sizes.sort_unstable();
        sizes.dedup();

        for size in sizes {
            let expected_first = count.min(usize::try_from(size).expect("a positive page size"));
            let (status, first, first_token) = listing.page(&router, Some(size), None).await;
            assert_eq!(
                status, 200,
                "case {case:?} maxResults={size}: expected HTTP 200, got {status}"
            );
            assert_eq!(
                first.len(),
                expected_first,
                "case {case:?} maxResults={size}: the first page must hold \
                 {expected_first} records, got {first:?}"
            );
            assert_eq!(
                first_token.is_some(),
                count > expected_first,
                "case {case:?} maxResults={size}: a nextToken is owed only when records \
                 remain, got {first_token:?}"
            );

            // Following the tokens enumerates the same records, in the same order, once.
            let mut walked = first;
            let mut token = first_token;
            let mut pages = 1usize;
            while let Some(cursor) = token {
                let (status, page, next) = listing.page(&router, Some(size), Some(&cursor)).await;
                assert_eq!(
                    status, 200,
                    "case {case:?} maxResults={size}: page {pages} expected HTTP 200, \
                     got {status}"
                );
                assert!(
                    page.len() <= usize::try_from(size).expect("a positive page size"),
                    "case {case:?} maxResults={size}: page {pages} holds {} records: {page:?}",
                    page.len()
                );
                walked.extend(page);
                pages += 1;
                assert!(
                    pages <= count + 1,
                    "case {case:?} maxResults={size}: paging did not terminate after \
                     {pages} pages, walked {walked:?}"
                );
                token = next;
            }
            assert_eq!(
                walked, unpaged,
                "case {case:?} maxResults={size}: walking every page must enumerate the \
                 listing's records once, in the order it serves them"
            );
        }

        // One past each published bound never reaches the handler: it is refused at the
        // boundary rather than clamped into a page.
        for bad in [MAX_RESULTS_FLOOR - 1, MAX_RESULTS_CEILING + 1] {
            let (status, records, _) = listing.page(&router, Some(bad), None).await;
            assert_eq!(
                status, 400,
                "case {case:?} maxResults={bad}: a value outside the published range must \
                 be refused, got {status} with {records:?}"
            );
        }
    }
}

/// A request naming no `maxResults` is served the LARGEST page the model allows, not
/// everything the store holds: with one record more than the published ceiling, the
/// unpaged page is exactly the ceiling and owes a token for the rest.
///
/// `ListWorkspaces` is the one listing of this service whose store bound is above that
/// ceiling, so it is the one that can show where the default page stops.
#[tokio::test]
async fn an_absent_max_results_serves_the_largest_page_the_model_allows() {
    let router = emulator();
    let count = usize::try_from(MAX_RESULTS_CEILING).expect("a positive ceiling") + 1;
    for _ in 0..count {
        create_workspace(&router, "CUSTOMER_MANAGED").await;
    }
    let listing = Listing {
        case: "ListWorkspaces",
        path: "/workspaces".to_string(),
        items: "workspaces",
        key: by_id,
        count,
    };

    let ceiling = usize::try_from(MAX_RESULTS_CEILING).expect("a positive ceiling");
    let (status, unpaged, token) = listing.page(&router, None, None).await;
    assert_eq!(
        status, 200,
        "an unpaged listing must answer HTTP 200, got {status}"
    );
    assert_eq!(
        unpaged.len(),
        ceiling,
        "a request naming no maxResults must be served {ceiling} records, got {}",
        unpaged.len()
    );
    let Some(cursor) = token else {
        panic!("a page that stopped at the ceiling must owe a nextToken for the rest");
    };

    // Asking for the ceiling explicitly answers the same page: the absent value resolves
    // to exactly that size.
    let (_, at_ceiling, token_at_ceiling) = listing
        .page(&router, Some(MAX_RESULTS_CEILING), None)
        .await;
    assert_eq!(
        at_ceiling, unpaged,
        "maxResults at the ceiling must answer the same page as naming none"
    );
    assert_eq!(
        token_at_ceiling.as_deref(),
        Some(cursor.as_str()),
        "maxResults at the ceiling must owe the same nextToken as naming none, got \
         {token_at_ceiling:?}"
    );

    // The rest of the store is on the following page, and the two pages together hold
    // every workspace exactly once.
    let (status, rest, rest_token) = listing.page(&router, None, Some(&cursor)).await;
    assert_eq!(
        status, 200,
        "the page after the cursor must answer HTTP 200, got {status}"
    );
    assert_eq!(
        rest.len(),
        count - ceiling,
        "the page after the cursor must hold the remaining {} records, got {rest:?}",
        count - ceiling
    );
    assert_eq!(
        rest_token, None,
        "the last page carries no nextToken, got {rest_token:?}"
    );

    let mut walked = unpaged;
    walked.extend(rest);
    let mut unique = walked.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        count,
        "walking the pages must enumerate all {count} workspaces exactly once, got {} \
         distinct ids out of {} reported",
        unique.len(),
        walked.len()
    );
}
