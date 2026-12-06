// SPDX-License-Identifier: CC0-1.0

//! The decimal-id pagination rule BOTH service-account listings share, driven through
//! each of them.
//!
//! RULE: a listing over records whose ids are decimal counters resumes at the first
//! record whose id orders NUMERICALLY at or after the `nextToken` it was given, cuts the
//! page at the page size it resolved, and issues the id of the first record it did not
//! serve as the next token — none when it served the last. A `nextToken` of any other
//! form is one no call of that listing handed out, so it is refused 400
//! `ValidationException` naming `nextToken`. Both listings compute that one way
//! (`crate::state::decimal_id_resume` resolves the token, `crate::state::decimal_id_page`
//! cuts the page), so this suite drives the shared path through each of them:
//! `ListWorkspaceServiceAccounts` and `ListWorkspaceServiceAccountTokens`.
//!
//! The rows differ along what the rule generalises over: which listing is asked, the page
//! size asked for, how far into the sequence a page resumes (the stored records are
//! enough that their ids cross from one decimal digit to two, where byte order and
//! numeric order disagree), whether the record the token named is still stored, and the
//! form of the token sent.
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

/// How many records each listing holds here: PAST ten, so the ids a page resumes at run
/// from one decimal digit into two — the span where byte order ("10" before "2") and
/// numeric order disagree, which is what the shared rule orders by.
const RECORD_COUNT: usize = 12;

/// How long a service-account token this suite mints lives: far past the run, so no case
/// depends on when it is read. Source:
/// `smithy_query(query="operation", operation="CreateWorkspaceServiceAccountToken")` —
/// `secondsToLive: {range: {min: 1, max: 2592000}}`.
const SECONDS_TO_LIVE: i64 = 2_592_000;

/// The input member every paginated read of this service carries its resume point in, and
/// so the member a refused token is named at. Source: each read's own `paginated` trait
/// (`smithy_query(query="operation", operation="ListWorkspaceServiceAccounts")`) —
/// `inputToken: "nextToken"`.
const NEXT_TOKEN: &str = "nextToken";

/// The `ValidationExceptionReason` this service states for a member value it could not
/// honour. Source: `smithy_query(query="shape", shape="ValidationExceptionReason")` —
/// `values: ["UNKNOWN_OPERATION", "CANNOT_PARSE", "FIELD_VALIDATION_FAILED", "OTHER"]`.
const FIELD_VALIDATION_FAILED: &str = "FIELD_VALIDATION_FAILED";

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

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        self.body["__type"].as_str().unwrap_or_default()
    }

    fn message(&self) -> String {
        self.body["message"].as_str().unwrap_or_default().to_string()
    }

    /// The `fieldList` entries, as `(name, message)` rows.
    fn field_list(&self) -> Vec<(String, String)> {
        self.body["fieldList"]
            .as_array()
            .map(|fields| {
                fields
                    .iter()
                    .map(|field| {
                        let at =
                            |member: &str| field[member].as_str().unwrap_or_default().to_string();
                        (at("name"), at("message"))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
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

/// A workspace to hang the listings' records off. Answers its id.
async fn create_workspace(router: &MultiServiceRouter) -> String {
    let created = call(
        router,
        "POST",
        "/workspaces",
        Some(json!({
            "accountAccessType": "CURRENT_ACCOUNT",
            "permissionType": "CUSTOMER_MANAGED",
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
    // The create is ACCEPTED, so the workspace is still in flight and a change to it —
    // the records these listings serve are changes to it — is refused as a conflict until
    // the clock settles it.
    await_active(router, &id).await;
    id
}

/// Look again at the workspace `id` until it reports `ACTIVE`, or the deadline passes: the
/// wait for the status the clock owes a new workspace, with nothing asserted about how
/// long it took.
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

/// A token of `account_id`. Answers its id.
async fn create_token(
    router: &MultiServiceRouter,
    workspace_id: &str,
    account_id: &str,
    name: &str,
) -> String {
    let created = call(
        router,
        "POST",
        &format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
        Some(json!({"name": name, "secondsToLive": SECONDS_TO_LIVE})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the token {name:?} this case needs must be created, got {} with {:?}",
        created.status, created.body
    );
    created.body["serviceAccountToken"]["id"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "CreateWorkspaceServiceAccountToken must answer the token's id, got {:?}",
                created.body
            )
        })
        .to_string()
}

/// One listing under test: the operation asked, where it is served, and which output
/// member carries its page.
struct Listing {
    case: &'static str,
    path: String,
    items: &'static str,
}

impl Listing {
    /// One page of this listing, as `(the answer, the ids it reported, its nextToken)`.
    async fn page(
        &self,
        router: &MultiServiceRouter,
        max_results: Option<i32>,
        next_token: Option<&str>,
    ) -> (Answer, Vec<String>, Option<String>) {
        let mut query: Vec<String> = Vec::new();
        if let Some(max_results) = max_results {
            query.push(format!("maxResults={max_results}"));
        }
        if let Some(token) = next_token {
            query.push(format!("{NEXT_TOKEN}={token}"));
        }
        let suffix = if query.is_empty() {
            String::new()
        } else {
            format!("?{}", query.join("&"))
        };
        let answer = call(router, "GET", &format!("{}{suffix}", self.path), None).await;
        let ids = answer.body[self.items]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        item["id"]
                            .as_str()
                            .unwrap_or_else(|| {
                                panic!("a listed record must carry an id, got {item:?}")
                            })
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default();
        let token = answer.body["nextToken"].as_str().map(str::to_string);
        (answer, ids, token)
    }

    /// Where ONE record of this listing is addressed, for the delete that takes it out of
    /// the sequence a token names a position in.
    fn record_path(&self, id: &str) -> String {
        format!("{}/{id}", self.path)
    }
}

/// Both listings, each on its own emulator with `RECORD_COUNT` records already stored.
///
/// A fresh emulator per listing keeps one listing's fixture out of the other's sequence,
/// so the ids each pages over start at the same counter value.
async fn listings() -> Vec<(MultiServiceRouter, Listing)> {
    let mut out: Vec<(MultiServiceRouter, Listing)> = Vec::new();

    // ListWorkspaceServiceAccounts: RECORD_COUNT accounts on one workspace.
    {
        let router = emulator();
        let workspace_id = create_workspace(&router).await;
        for index in 0..RECORD_COUNT {
            create_service_account(&router, &workspace_id, &format!("account-{index}")).await;
        }
        out.push((
            router,
            Listing {
                case: "ListWorkspaceServiceAccounts",
                path: format!("/workspaces/{workspace_id}/serviceaccounts"),
                items: "serviceAccounts",
            },
        ));
    }

    // ListWorkspaceServiceAccountTokens: RECORD_COUNT tokens on one service account.
    {
        let router = emulator();
        let workspace_id = create_workspace(&router).await;
        let account_id = create_service_account(&router, &workspace_id, "automation").await;
        for index in 0..RECORD_COUNT {
            create_token(&router, &workspace_id, &account_id, &format!("token-{index}")).await;
        }
        out.push((
            router,
            Listing {
                case: "ListWorkspaceServiceAccountTokens",
                path: format!("/workspaces/{workspace_id}/serviceaccounts/{account_id}/tokens"),
                items: "serviceAccountTokens",
            },
        ));
    }

    out
}

/// Both listings lay their records out in the numeric order of their decimal ids, cut
/// every page at the size asked for, and issue the id of the first record they did not
/// serve as the next token — so walking the tokens enumerates the sequence once at any
/// page size.
#[tokio::test]
async fn both_listings_page_over_their_decimal_ids_by_the_one_shared_rule() {
    for (router, listing) in listings().await {
        let case = listing.case;

        let (answer, unpaged, token) = listing.page(&router, None, None).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an unpaged listing must answer HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            unpaged.len(),
            RECORD_COUNT,
            "case {case:?}: expected all {RECORD_COUNT} records, got {unpaged:?}"
        );
        assert_eq!(
            token, None,
            "case {case:?}: a page holding everything owes no nextToken, got {token:?}"
        );

        // Every id is a decimal counter value, and the sequence runs in their NUMERIC
        // order — the order the shared rule resumes a page by.
        let orders: Vec<u64> = unpaged
            .iter()
            .map(|id| {
                id.parse().unwrap_or_else(|error| {
                    panic!("case {case:?}: id {id:?} must be a decimal number ({error})")
                })
            })
            .collect();
        assert!(
            orders.windows(2).all(|pair| pair[0] < pair[1]),
            "case {case:?}: expected ids in increasing numeric order, got {unpaged:?}"
        );
        assert!(
            unpaged.iter().any(|id| id.len() > 1),
            "case {case:?}: expected the sequence to run past one digit, got {unpaged:?}"
        );

        // Page sizes either side of the one-to-two digit crossing, the smallest page, and
        // sizes at and past the record count.
        for size in [1usize, 2, 9, 10, 11, RECORD_COUNT, RECORD_COUNT + 1] {
            let asked = i32::try_from(size).expect("a page size this small fits in i32");
            let mut walked: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0usize;
            loop {
                let (answer, page, next) =
                    listing.page(&router, Some(asked), token.as_deref()).await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?} maxResults={size} page {pages}: expected HTTP 200, got {} \
                     with {:?}",
                    answer.status, answer.body
                );
                assert!(
                    page.len() <= size,
                    "case {case:?} maxResults={size} page {pages}: a page holds at most \
                     {size} records, got {page:?}"
                );
                walked.extend(page);
                pages += 1;
                assert!(
                    pages <= RECORD_COUNT + 1,
                    "case {case:?} maxResults={size}: paging did not terminate after {pages} \
                     pages, walked {walked:?}"
                );
                // The token owed is the id of the first record not yet served, and it is
                // owed exactly while records remain.
                let remaining = unpaged.get(walked.len()).cloned();
                assert_eq!(
                    next, remaining,
                    "case {case:?} maxResults={size} page {pages}: expected the id of the \
                     first unserved record as the next token, got {next:?}"
                );
                match next {
                    None => break,
                    Some(cursor) => token = Some(cursor),
                }
            }
            assert_eq!(
                walked, unpaged,
                "case {case:?} maxResults={size}: walking every page must enumerate the \
                 sequence once, in the order it is served"
            );
        }

        // A token resumes at the record it names, whatever its position: the page served
        // from it is exactly the tail of the sequence from there.
        for start in 0..unpaged.len() {
            let cursor = &unpaged[start];
            let (answer, tail, token) = listing.page(&router, None, Some(cursor)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} nextToken={cursor:?}: expected HTTP 200, got {} with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                tail.as_slice(),
                &unpaged[start..],
                "case {case:?} nextToken={cursor:?}: a page must resume at the record the \
                 token names, got {tail:?}"
            );
            assert_eq!(
                token, None,
                "case {case:?} nextToken={cursor:?}: the last page owes no nextToken, got \
                 {token:?}"
            );
        }
    }
}

/// A token whose own record left the sequence meanwhile still serves a page: both
/// listings resume at the first record at or AFTER the position the token named, so a
/// delete between two pages does not cut a listing short.
#[tokio::test]
async fn a_token_whose_record_is_gone_resumes_at_the_next_record() {
    for (router, listing) in listings().await {
        let case = listing.case;
        let (_, stored, _) = listing.page(&router, None, None).await;
        assert_eq!(
            stored.len(),
            RECORD_COUNT,
            "case {case:?}: expected all {RECORD_COUNT} records, got {stored:?}"
        );

        // A position early in the sequence, one in the middle and the last one: the
        // record the token named is deleted in each.
        let mut gone: Vec<String> = Vec::new();
        for at in [0usize, RECORD_COUNT / 2, RECORD_COUNT - 1] {
            let cursor = stored[at].clone();
            let deleted = call(&router, "DELETE", &listing.record_path(&cursor), None).await;
            assert_eq!(
                deleted.status, 200,
                "case {case:?}: the record {cursor:?} this case removes must be deleted, got \
                 {} with {:?}",
                deleted.status, deleted.body
            );
            gone.push(cursor.clone());

            let expected: Vec<String> = stored
                .iter()
                .skip(at + 1)
                .filter(|id| !gone.contains(id))
                .cloned()
                .collect();
            let (answer, tail, token) = listing.page(&router, None, Some(&cursor)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?} nextToken={cursor:?} (record deleted): expected HTTP 200, got \
                 {} with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                tail, expected,
                "case {case:?} nextToken={cursor:?} (record deleted): a page must resume at \
                 the first record after the position the token named, got {tail:?}"
            );
            assert_eq!(
                token, None,
                "case {case:?} nextToken={cursor:?} (record deleted): the last page owes no \
                 nextToken, got {token:?}"
            );
        }
    }
}

/// A `nextToken` that is not one of the decimal ids a listing hands out is refused the
/// same way by both: 400 `ValidationException`, naming the operation, the token and the
/// member at fault.
#[tokio::test]
async fn a_next_token_neither_listing_could_have_issued_is_refused() {
    // The forms a token can take that no decimal counter renders: a word, a dotted
    // number, a signed number, a workspace id (the form ANOTHER paginated read of this
    // service issues), a number with a trailing space and one too large for the counter.
    let refused = [
        "not-a-token",
        "1.0",
        "-1",
        "g-0123456789",
        "1%20",
        "99999999999999999999999999",
    ];

    for (router, listing) in listings().await {
        let case = listing.case;
        let (_, stored, _) = listing.page(&router, None, None).await;

        for token in refused {
            let (answer, records, _) = listing.page(&router, None, Some(token)).await;
            assert_eq!(
                answer.status, 400,
                "case {case:?} nextToken={token:?}: expected HTTP 400, got {} with {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code(),
                "ValidationException",
                "case {case:?} nextToken={token:?}: expected ValidationException, got {:?}",
                answer.body
            );
            assert!(
                records.is_empty(),
                "case {case:?} nextToken={token:?}: a refusal serves no records, got \
                 {records:?}"
            );
            let message = answer.message();
            assert!(
                message.contains(case),
                "case {case:?} nextToken={token:?}: the message must state which read was \
                 called, got {message:?}"
            );
            let reason = answer.body["reason"].as_str().unwrap_or_default();
            assert_eq!(
                reason, FIELD_VALIDATION_FAILED,
                "case {case:?} nextToken={token:?}: a member value that could not be \
                 honoured is {FIELD_VALIDATION_FAILED}, got {:?}",
                answer.body
            );
            let fields = answer.field_list();
            assert!(
                fields
                    .iter()
                    .any(|(name, detail)| name == NEXT_TOKEN && !detail.is_empty()),
                "case {case:?} nextToken={token:?}: the refusal must name {NEXT_TOKEN} in \
                 its fieldList with a message, got {fields:?}"
            );
        }

        // A refused token changes nothing: the listing still serves what it held.
        let (_, after, _) = listing.page(&router, None, None).await;
        assert_eq!(
            after, stored,
            "case {case:?}: a refused token must leave the sequence as it was, got {after:?}"
        );
    }
}
