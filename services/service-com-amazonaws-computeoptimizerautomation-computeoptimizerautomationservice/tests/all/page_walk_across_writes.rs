// SPDX-License-Identifier: CC0-1.0

//! The pages of ONE walk over a sequence a write lands in the MIDDLE of.
//!
//! The rule under test: a listing whose sequence is ordered by a key its items
//! carry resumes a walk at the first item whose key sorts AFTER the last key the
//! previous page reported — the `nextToken` names that item, not a count off the
//! front of a sequence the handler re-derives per call. So a write performed
//! between two pages of one walk, wherever in the sequence it lands, leaves the
//! walk reporting each item at most once and skipping no item that outlives the
//! write: an item added under a key the walk has already passed is not served a
//! second time in its place, and an item removed from before the cursor does not
//! pull a later item into the part the walk has already served.
//!
//! The rows span what the rule generalises over: both listings of this service
//! whose order is a key of their items (the account listing, ordered by account
//! id, and the organization enrollment configurations, ordered by target id),
//! the kind of write (one that LENGTHENS the sequence from the middle and one
//! that SHORTENS it), where the write lands relative to the cursor (before it,
//! on the cursor's own item, just after it, and at the end), and the page size
//! the walk is driven at.
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same [`MultiServiceRouter`] the emulator binary mounts — using
//! the harness `automation_rule_lifecycle` owns.

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{
    assert_refused, call, call_ok, emulator_with_engine, is_next_token, member, string_member,
};

/// The baseline every case starts from: member account ids in the modelled
/// `AccountId` form (`^[0-9]{12}$`), spaced so a write can land before the first
/// of them, between any two, and after the last. The account listing holds the
/// calling account as well, which sorts ahead of all of them.
const BASELINE: [&str; 3] = ["222222222222", "444444444444", "666666666666"];

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`).
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// An `OrganizationRuleMode` value
/// (`smithy_query(query="shape",shape="OrganizationRuleMode")`).
const ANY_ALLOWED: &str = "AnyAllowed";

/// A ceiling on the pages of one walk, so a non-advancing token fails a case
/// instead of hanging it.
const MAX_PAGES: usize = 100;

/// A page size above every total these cases leave, inside the smallest
/// `maxResults` range this service models, so one request serves a whole
/// sequence.
const WHOLE_LISTING: i32 = 100;

/// One listing of this service whose sequence is ordered by a key its items
/// carry: the operation, the output member its page lands in, and the member
/// that key is read off.
#[derive(Debug, Clone, Copy)]
struct Listing {
    operation: &'static str,
    items: &'static str,
    key: &'static str,
}

/// `ListAccounts`, ordered by `accountId`; `AssociateAccounts` writes an entry
/// for any account id a request names, so it lengthens this sequence anywhere.
const ACCOUNTS: Listing = Listing {
    operation: "ListAccounts",
    items: "accounts",
    key: "accountId",
};

/// `ListOrganizationEnrollmentConfigurations`, ordered by `targetId`; the put
/// lengthens that sequence anywhere and the delete shortens it anywhere.
const CONFIGURATIONS: Listing = Listing {
    operation: "ListOrganizationEnrollmentConfigurations",
    items: "organizationEnrollmentConfigurations",
    key: "targetId",
};

/// A write a case performs between two pages of one walk: the key of the item
/// it stores into, or removes from, the listing's sequence.
#[derive(Debug, Clone, Copy)]
enum Write {
    /// The call that stores an item under this key, whether or not the sequence
    /// already holds one.
    Store(&'static str),
    /// The call that removes the item the sequence holds under this key.
    Remove(&'static str),
}

impl Write {
    /// The key this write lands at.
    fn key(self) -> &'static str {
        match self {
            Write::Store(key) | Write::Remove(key) => key,
        }
    }
}

/// The `accountId` member of the `OrganizationTarget` union.
fn account_target(account_id: &str) -> Value {
    json!({"accountId": account_id})
}

/// The call that performs `write` on `listing`'s sequence, as `(operation,
/// request)`.
fn write_call(listing: Listing, write: Write) -> (&'static str, Value) {
    match (listing.operation, write) {
        ("ListAccounts", Write::Store(account_id)) => {
            ("AssociateAccounts", json!({"accountIds": [account_id]}))
        }
        ("ListOrganizationEnrollmentConfigurations", Write::Store(target_id)) => (
            "PutOrganizationEnrollmentConfiguration",
            json!({"target": account_target(target_id), "organizationRuleMode": ANY_ALLOWED}),
        ),
        ("ListOrganizationEnrollmentConfigurations", Write::Remove(target_id)) => (
            "DeleteOrganizationEnrollmentConfiguration",
            json!({
                "target": account_target(target_id),
                "configurationTypes": [CONFIGURATION_TYPE],
            }),
        ),
        (operation, write) => {
            panic!("no modelled call of this service performs {write:?} on {operation}'s sequence")
        }
    }
}

/// A router whose `listing` has the baseline in it, each item established by the
/// very operation that writes one.
async fn emulator_with_the_baseline(listing: Listing, case: &str) -> MultiServiceRouter {
    let (router, _engine) = emulator_with_engine();
    for key in BASELINE {
        let (operation, request) = write_call(listing, Write::Store(key));
        call_ok(&router, operation, &request, case).await;
    }
    router
}

/// The keys `listing` reports in `body`, in the order it reported them.
fn keys_of(listing: Listing, body: &Value) -> Vec<String> {
    member(body, listing.items)
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| string_member(item, listing.key))
        .collect()
}

/// One page of `listing`, as `(the keys it reported, the token it minted)`.
async fn page(
    router: &MultiServiceRouter,
    listing: Listing,
    page_size: usize,
    token: Option<&str>,
    case: &str,
) -> (Vec<String>, Option<String>) {
    let mut request = json!({"maxResults": page_size});
    if let Some(token) = token {
        request["nextToken"] = json!(token);
    }
    let body = call_ok(router, listing.operation, &request, case).await;
    let minted = body
        .get("nextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    if let Some(token) = &minted {
        assert!(
            is_next_token(token),
            "case {case:?}: nextToken must match ^[A-Za-z0-9+/=]+$, got {token:?}"
        );
    }
    (keys_of(listing, &body), minted)
}

/// Every key `listing` reports right now, in one page.
async fn whole_listing(router: &MultiServiceRouter, listing: Listing, case: &str) -> Vec<String> {
    let body = call_ok(
        router,
        listing.operation,
        &json!({"maxResults": WHOLE_LISTING}),
        case,
    )
    .await;
    assert!(
        body.get("nextToken").is_none(),
        "case {case:?}: a page of {WHOLE_LISTING} must serve the whole sequence, got {body}"
    );
    keys_of(listing, &body)
}

/// A write between two pages of one walk leaves the walk a window onto one
/// sequence: the resumed pages are the items whose key sorts after the last key
/// the first page reported, so no item is served twice and none that outlives
/// the write is skipped.
#[tokio::test]
async fn a_walk_interrupted_by_a_write_serves_no_item_twice() {
    // (case, the listing, the write performed between two pages, the page size)
    //
    // The keys span where a write can land relative to the cursor a first page
    // of this size leaves: before the cursor, on the very item it names, just
    // after it, among the items still to come, and past the end.
    let rows: [(&str, Listing, Write, usize); 12] = [
        (
            "accounts-stored-just-after-the-cursor",
            ACCOUNTS,
            Write::Store("111111111111"),
            1,
        ),
        (
            "accounts-stored-before-the-cursor",
            ACCOUNTS,
            Write::Store("111111111111"),
            2,
        ),
        (
            "accounts-stored-on-the-cursor-itself",
            ACCOUNTS,
            Write::Store(BASELINE[0]),
            2,
        ),
        (
            "accounts-stored-between-the-items-the-first-page-served",
            ACCOUNTS,
            Write::Store("333333333333"),
            2,
        ),
        (
            "accounts-stored-among-the-items-still-to-come",
            ACCOUNTS,
            Write::Store("555555555555"),
            1,
        ),
        (
            "accounts-stored-past-the-end",
            ACCOUNTS,
            Write::Store("777777777777"),
            1,
        ),
        (
            "configurations-stored-before-the-cursor",
            CONFIGURATIONS,
            Write::Store("111111111111"),
            1,
        ),
        (
            "configurations-stored-between-the-items-the-first-page-served",
            CONFIGURATIONS,
            Write::Store("333333333333"),
            2,
        ),
        (
            "configurations-stored-past-the-end",
            CONFIGURATIONS,
            Write::Store("777777777777"),
            2,
        ),
        (
            "configurations-removed-before-the-cursor",
            CONFIGURATIONS,
            Write::Remove(BASELINE[0]),
            2,
        ),
        (
            "configurations-removed-on-the-cursor-itself",
            CONFIGURATIONS,
            Write::Remove(BASELINE[1]),
            2,
        ),
        (
            "configurations-removed-after-the-cursor",
            CONFIGURATIONS,
            Write::Remove(BASELINE[2]),
            1,
        ),
    ];

    for (case, listing, write, page_size) in rows {
        let router = emulator_with_the_baseline(listing, case).await;

        // The first page, and the token that resumes the walk after it.
        let (first, token) = page(&router, listing, page_size, None, case).await;
        let token = token.unwrap_or_else(|| {
            panic!(
                "case {case:?}: a page of {page_size} must leave items behind it, got {first:?}"
            )
        });
        let stopped_after = first
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the first page reports items"));

        // The write, between the two pages of this one walk.
        let (operation, request) = write_call(listing, write);
        call_ok(&router, operation, &request, case).await;

        // The rest of the walk, resumed with the token the first page minted.
        let mut served = first.clone();
        let mut next = Some(token);
        let mut pages = 1usize;
        while let Some(token) = next {
            let (keys, minted) = page(&router, listing, page_size, Some(&token), case).await;
            assert!(
                keys.len() <= page_size,
                "case {case:?}: a page holds at most {page_size} items, got {keys:?}"
            );
            served.extend(keys);
            next = minted;
            pages += 1;
            assert!(
                pages <= MAX_PAGES,
                "case {case:?}: the walk must terminate, served {served:?} over {pages} pages"
            );
        }

        // What the walk had to report: the items the first page served, then the
        // items the sequence now holds whose key sorts after the one it stopped
        // after.
        let remaining: Vec<String> = whole_listing(&router, listing, case)
            .await
            .into_iter()
            .filter(|key| key > &stopped_after)
            .collect();
        let expected: Vec<String> = first.iter().cloned().chain(remaining).collect();
        assert_eq!(
            served, expected,
            "case {case:?}: a walk whose sequence was written to at {:?} between its pages must \
             report the items after {stopped_after:?} once each; expected {expected:?}, got \
             {served:?}",
            write.key()
        );

        let mut once = served.clone();
        once.sort();
        once.dedup();
        assert_eq!(
            once.len(),
            served.len(),
            "case {case:?}: no item may be served twice in one walk, got {served:?}"
        );
        assert!(
            served.windows(2).all(|pair| pair[0] < pair[1]),
            "case {case:?}: the walk reports its items in the listing's one ascending order, got \
             {served:?}"
        );
    }
}

/// The cursor such a listing mints names the item its page stopped after, and
/// only the spelling the encoder writes for it is a token the listing accepts.
#[tokio::test]
async fn a_minted_cursor_names_the_item_the_page_stopped_after() {
    // (the listing, the page size the walk is driven at)
    let rows: [(Listing, usize); 4] = [
        (ACCOUNTS, 1),
        (ACCOUNTS, 2),
        (CONFIGURATIONS, 1),
        (CONFIGURATIONS, 2),
    ];

    for (listing, page_size) in rows {
        let case = format!("{} at maxResults={page_size}", listing.operation);
        let case = case.as_str();
        let router = emulator_with_the_baseline(listing, case).await;

        let (first, token) = page(&router, listing, page_size, None, case).await;
        let token = token
            .unwrap_or_else(|| panic!("case {case:?}: a cut page mints a token, got {first:?}"));
        let cursor = state::decode_page_token(&token)
            .unwrap_or_else(|| panic!("case {case:?}: a minted token decodes, got {token:?}"));
        assert_eq!(
            cursor.resume_after.as_deref(),
            first.last().map(String::as_str),
            "case {case:?}: the cursor must name the item the page stopped after, got {cursor:?}"
        );
        assert_eq!(
            cursor.offset,
            first.len(),
            "case {case:?}: the cursor reports how many items the walk has served, got {cursor:?}"
        );
        assert_eq!(
            state::encode_page_token(&cursor),
            token,
            "case {case:?}: the cursor must re-encode to the token it was decoded from"
        );

        // (why the token is none of this listing's, the token presented) — the
        // same cursor in spellings `state::encode_page_token` cannot write: the
        // hex in the uppercase digits it never emits, a cursor naming an item
        // with no key at all, and one whose position no page of this sequence
        // ever stopped at.
        let refused: Vec<(String, String)> = vec![
            ("the same bytes in uppercase hex".to_string(), token.to_uppercase()),
            (
                "a cursor naming an empty key".to_string(),
                hex::encode(format!("{}:{}:", cursor.offset, cursor.filter_fingerprint)),
            ),
            (
                "a position past the end of the sequence".to_string(),
                state::encode_page_token(&state::PageCursor {
                    offset: BASELINE.len() + 2,
                    filter_fingerprint: cursor.filter_fingerprint.clone(),
                    resume_after: None,
                }),
            ),
        ];
        for (why, presented) in refused {
            let row = format!("{case}: {why}");
            assert!(
                is_next_token(&presented),
                "case {row:?}: the case must satisfy the modelled NextToken pattern, got \
                 {presented:?}"
            );
            let answer = call(
                &router,
                listing.operation,
                &json!({"maxResults": page_size, "nextToken": presented}),
            )
            .await;
            assert_refused(answer, 400, "InvalidParameterValueException", &row);
        }

        // The control: the token as the listing spelled it resumes the walk.
        let (resumed, _) = page(&router, listing, page_size, Some(&token), case).await;
        assert!(
            resumed.iter().all(|key| !first.contains(key)),
            "case {case:?}: the token resumes after the items the first page served; got \
             {resumed:?} after {first:?}"
        );
    }
}
