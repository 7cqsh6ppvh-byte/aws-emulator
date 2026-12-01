// SPDX-License-Identifier: CC0-1.0

//! `ListUserPoolClients.ClientType` over the wire through the router exactly as an
//! SDK drives it (`POST /` with `X-Amz-Target:
//! AWSCognitoIdentityProviderService.<Op>`), joined against the type
//! `DescribeUserPoolClient` reports for each listed app client.
//!
//! The rule under test: a listing of a pool's app clients "returns only app
//! clients of this type" when the request names one, and "if you omit
//! `ClientType`, the response includes app clients of all types"
//! (`smithy_query(query="doc",shape="ListUserPoolClientsRequest",member="ClientType")`).
//! The filter is applied to the PAGE the pagination token indexes into, which is
//! the same sentence: "when you set this filter, a page of results can contain
//! fewer app clients than `MaxResults`, or none, while the response still includes
//! a `NextToken`". And the entries a listing serves carry no type of their own:
//! "the app clients in the response don't include their type. To get the type of
//! an app client, call `DescribeUserPoolClient`".
//!
//! Each case names what it asserts and every assertion reports the value it
//! actually saw.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::log_delivery_configuration::{ok, router};

/// The `ClientType` values the model declares
/// (`smithy_query(query="shape",shape="ClientTypeType")`): the type an app client
/// created through this API carries, and the one only an app client registered at
/// a pool's registration endpoint carries.
const REGULAR: &str = "REGULAR";
const DCR: &str = "DCR";

/// How many app clients each pool of this suite holds — enough for a page to be a
/// strict subset of the set, and small enough to stay fast.
const CLIENTS: usize = 3;

/// A pool holding [`CLIENTS`] app clients, and its minted id.
async fn pool_with_clients(router: &MultiServiceRouter, pool_name: &str) -> String {
    let created = ok(router, "CreateUserPool", &json!({ "PoolName": pool_name })).await;
    let user_pool_id = created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("a created pool carries an Id: {created}"))
        .to_string();
    for index in 0..CLIENTS {
        ok(
            router,
            "CreateUserPoolClient",
            &json!({
                "UserPoolId": user_pool_id,
                "ClientName": format!("{pool_name}-client-{index}"),
            }),
        )
        .await;
    }
    user_pool_id
}

/// One page of `ListUserPoolClients` for `user_pool_id`: the entries it served and
/// the token it answered with.
async fn page(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_type: Option<&str>,
    max_results: Option<i32>,
    next_token: Option<&str>,
) -> (Vec<Value>, Option<String>) {
    let mut body = json!({ "UserPoolId": user_pool_id });
    let target = body.as_object_mut().expect("the request is an object");
    if let Some(client_type) = client_type {
        target.insert("ClientType".to_string(), json!(client_type));
    }
    if let Some(max_results) = max_results {
        target.insert("MaxResults".to_string(), json!(max_results));
    }
    if let Some(next_token) = next_token {
        target.insert("NextToken".to_string(), json!(next_token));
    }
    let payload = ok(router, "ListUserPoolClients", &body).await;
    let entries = payload["UserPoolClients"]
        .as_array()
        .unwrap_or_else(|| panic!("a listing carries UserPoolClients: {payload}"))
        .clone();
    let token = payload
        .get("NextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    (entries, token)
}

/// The `ClientType` `DescribeUserPoolClient` reports for one app client — the
/// stored type the filter is judged against, read over the wire so this suite
/// names no value of its own.
async fn described_type(
    router: &MultiServiceRouter,
    user_pool_id: &str,
    client_id: &str,
) -> Option<String> {
    ok(
        router,
        "DescribeUserPoolClient",
        &json!({ "UserPoolId": user_pool_id, "ClientId": client_id }),
    )
    .await["UserPoolClient"]
        .get("ClientType")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// The `ClientId`s of a listing's entries, in the order served.
fn client_ids(case: &str, entries: &[Value]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| {
            entry["ClientId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a listed client carries a ClientId: {entry}"))
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn a_listing_filtered_by_client_type_serves_the_clients_of_that_type() {
    let router = router();
    let user_pool_id = pool_with_clients(&router, "client-type-filter").await;

    let (unfiltered, _) = page(&router, &user_pool_id, None, None, None).await;
    let all = client_ids("ClientType omitted", &unfiltered);
    assert_eq!(
        all.len(),
        CLIENTS,
        "case \"ClientType omitted\": a listing of all types must serve every app client, got {all:?}"
    );

    // Every app client this service mints carries one type, which is what the
    // filter is judged against. Read, not assumed.
    for client_id in &all {
        let reported = described_type(&router, &user_pool_id, client_id).await;
        assert_eq!(
            reported.as_deref(),
            Some(REGULAR),
            "case \"the stored type\": {client_id} must report ClientType {REGULAR:?}, got {reported:?}"
        );
    }

    // One row per declared type, beside the omitted member: the filter serves the
    // clients whose stored type it names, and none of any other type.
    for (case, filter, expected) in [
        ("ClientType omitted", None, all.clone()),
        ("ClientType REGULAR", Some(REGULAR), all.clone()),
        ("ClientType DCR", Some(DCR), Vec::new()),
    ] {
        let (entries, token) = page(&router, &user_pool_id, filter, None, None).await;
        assert_eq!(
            client_ids(case, &entries),
            expected,
            "case {case:?}: the listing must serve {expected:?}, got {entries:?}"
        );
        assert!(
            token.is_none(),
            "case {case:?}: one page holds the whole set, so no NextToken is owed, got {token:?}"
        );
    }
}

#[tokio::test]
async fn a_filtered_page_can_be_empty_and_still_carry_a_next_token() {
    let router = router();
    let user_pool_id = pool_with_clients(&router, "client-type-paged").await;
    let case = "a page of one filtered to a type no stored client carries";

    // The filter applies to the page the token indexes into, so a page of one app
    // client that the filter rejects is served EMPTY with the token for the next
    // page beside it — and paginating to the end serves nothing at all.
    let mut token = None;
    let mut pages = 0;
    let mut served = Vec::new();
    loop {
        let (entries, next) = page(
            &router,
            &user_pool_id,
            Some(DCR),
            Some(1),
            token.as_deref(),
        )
        .await;
        pages += 1;
        served.extend(client_ids(case, &entries));
        assert!(
            entries.is_empty(),
            "case {case:?}: no stored client carries that type, so every page is empty, got {entries:?}"
        );
        match next {
            Some(next) => {
                assert!(
                    pages < CLIENTS,
                    "case {case:?}: a page of one over {CLIENTS} clients owes at most \
                     {CLIENTS} pages, got {pages} with another token"
                );
                token = Some(next);
            }
            None => break,
        }
    }
    assert_eq!(
        (pages, served.len()),
        (CLIENTS, 0),
        "case {case:?}: the filter must leave the paging over the whole set alone, got \
         {pages} pages serving {served:?}"
    );

    // The same paging with the type every stored client DOES carry serves them
    // all, one per page.
    let mut token = None;
    let mut served = Vec::new();
    loop {
        let (entries, next) = page(
            &router,
            &user_pool_id,
            Some(REGULAR),
            Some(1),
            token.as_deref(),
        )
        .await;
        served.extend(client_ids("ClientType REGULAR, a page of one", &entries));
        match next {
            Some(next) => token = Some(next),
            None => break,
        }
    }
    assert_eq!(
        served.len(),
        CLIENTS,
        "case \"ClientType REGULAR, a page of one\": paging must serve every client, got {served:?}"
    );
}

#[tokio::test]
async fn a_listed_entry_carries_no_client_type_of_its_own() {
    let router = router();
    let user_pool_id = pool_with_clients(&router, "client-type-projection").await;
    let case = "a listing entry";

    let (entries, _) = page(&router, &user_pool_id, Some(REGULAR), None, None).await;
    assert!(
        !entries.is_empty(),
        "case {case:?}: the listing must serve the pool's app clients, got {entries:?}"
    );
    for entry in &entries {
        assert!(
            entry.get("ClientType").is_none(),
            "case {case:?}: a listed app client carries no ClientType, got {entry}"
        );
        assert_eq!(
            entry.get("UserPoolId"),
            Some(&json!(user_pool_id)),
            "case {case:?}: a listed app client names its pool, got {entry}"
        );
    }
}
