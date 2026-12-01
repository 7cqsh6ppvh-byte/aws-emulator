// SPDX-License-Identifier: CC0-1.0

//! The INVARIANT a continuation of a paginated listing of this service keeps: no page a walk is
//! served through the cursors this listing MINTED ever delivers an item an earlier page of that
//! walk already delivered.
//!
//! THE RULE: a `NextToken` names a POSITION the enumeration already REACHED — "The token returned
//! by a previous call to indicate that there is more data available."
//! (`DescribeAlarmsInput$NextToken`), "The token returned from a previous call to indicate where
//! to continue retrieving results." (`ListAlarmMuteRulesInput$NextToken`) — so a request carrying
//! one is served the REMAINDER of the listing from that position on, while the ABSENT (or
//! empty) member asks for the beginning. A listing of this service that SERVES such a token rather
//! than refusing the modelled `InvalidNextToken` DISREGARDS a value it can read no cursor out of,
//! because such a value locates no position of the enumeration at all: the request is answered the
//! FIRST page of its selection, exactly as one carrying no token is. A READABLE cursor naming a
//! key past every item is a position this listing can locate, and is answered there: the item list
//! present and EMPTY with no token, "If this field is absent, there are no more results to
//! retrieve." (`ListAlarmMuteRulesOutput$NextToken`).
//!
//! What a client gets from it: an SDK paginator walking with the cursors this listing minted
//! reaches the end delivering each item exactly once, so an inventory diff never sees duplicates;
//! one that resumes with a token this process did not mint (one kept from another run, one a proxy
//! rewrote, a tampered value) reads the listing from its beginning rather than being told it is
//! empty.
//!
//! The rows span what the rule generalises over: WHICH listing is walked (the two reads of this
//! service that serve such a token), how many items it holds, the page size the walk uses, and the
//! FORM a continuation this process did not mint takes (a word, a padded base64 blob, an unpadded
//! URL-safe blob, a blob whose bytes are no text, and a long opaque value) — beside a readable
//! cursor of this service's own form naming a key past every item, which is the end of the
//! enumeration.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The mute-rule request builder and its reader already exist beside this suite, for the same
// resource: this suite writes and reads a rule through them rather than a second copy.
use crate::alarm_mute_rules::{listed_arns, put_request};
use crate::harness::{build_router, metric_alarm_request, ok};

/// The prefix every item this suite writes is named under, so a listing it walks holds exactly
/// what the row created and the cursors below sort relative to those names.
const PREFIX: &str = "resumed-walk-";

/// One of the listings this rule governs.
#[derive(Clone, Copy, Debug)]
enum Listing {
    /// `DescribeAlarms`, narrowed by [`PREFIX`].
    Alarms,
    /// `ListAlarmMuteRules`.
    MuteRules,
}

/// Both listings of this service that serve a continuation instead of refusing one.
const LISTINGS: [Listing; 2] = [Listing::Alarms, Listing::MuteRules];

impl Listing {
    /// The operation a page of this listing is read through.
    fn operation(self) -> &'static str {
        match self {
            Self::Alarms => "DescribeAlarms",
            Self::MuteRules => "ListAlarmMuteRules",
        }
    }

    /// The output member carrying this listing's items.
    fn item_member(self) -> &'static str {
        match self {
            Self::Alarms => "MetricAlarms",
            Self::MuteRules => "AlarmMuteRuleSummaries",
        }
    }

    /// Write `count` items this listing reports, named so they sort in creation order.
    async fn given(self, router: &MultiServiceRouter, count: usize) {
        for index in 0..count {
            let name = format!("{PREFIX}{index:03}");
            match self {
                Self::Alarms => {
                    ok(router, "PutMetricAlarm", &metric_alarm_request(&name)).await;
                }
                Self::MuteRules => {
                    ok(
                        router,
                        "PutAlarmMuteRule",
                        &put_request(&name, "cron(0 2 * * *)", "PT1H"),
                    )
                    .await;
                }
            }
        }
    }

    /// One page of this listing, as the request asks for it.
    fn request(self, page_size: Option<i64>, token: Option<&str>) -> Value {
        let mut request = match self {
            Self::Alarms => json!({"AlarmNamePrefix": PREFIX}),
            Self::MuteRules => json!({}),
        };
        if let Some(page_size) = page_size {
            request["MaxRecords"] = json!(page_size);
        }
        if let Some(token) = token {
            request["NextToken"] = json!(token);
        }
        request
    }

    /// The identities an answer of this listing delivers, in the order it delivered them.
    fn delivered(self, answered: &Value) -> Vec<String> {
        match self {
            Self::Alarms => answered
                .get("MetricAlarms")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|alarm| alarm.get("AlarmName").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect(),
            Self::MuteRules => listed_arns(answered),
        }
    }
}

/// The token an answer owes the page after it, if any.
fn next_token(answered: &Value) -> Option<String> {
    answered
        .get("NextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Each FORM a continuation this process did not mint takes — what a replayed or proxied walk
/// carries back in: none of them is a cursor of this service's own form, so no position of the
/// enumeration can be read out of any of them.
fn continuations_this_process_did_not_mint() -> Vec<(&'static str, String)> {
    vec![
        ("a word", "not-a-cursor".to_string()),
        ("a padded base64 blob", "eyJuZXh0IjoiYWxhcm0ifQ==".to_string()),
        ("an unpadded URL-safe blob", "YWxhcm0tcGFnZS10b2tlbg".to_string()),
        ("a blob whose bytes are no text", "fffe".to_string()),
        ("a long opaque value", "z".repeat(256)),
    ]
}

/// A cursor of this service's own form (hexadecimal, `crate::state::encode_page_token`) naming a
/// key that sorts PAST every item this suite writes: `~` is the last printable ASCII character.
fn past_every_item() -> String {
    ::hex::encode(format!("{PREFIX}~").as_bytes())
}

#[tokio::test]
async fn a_continuation_never_hands_a_walk_an_item_it_already_delivered() {
    for listing in LISTINGS {
        for total in [1_usize, 3] {
            let router = build_router();
            listing.given(&router, total).await;

            // The whole selection, in the listing's own order, read without a token: what a walk
            // of it must deliver, each item exactly once.
            let whole = listing.delivered(
                &ok(
                    &router,
                    listing.operation(),
                    &listing.request(Some(100), None),
                )
                .await,
            );
            assert_eq!(
                whole.len(),
                total,
                "case {listing:?} holding {total}: the items must be stored before they are \
                 paged, got {whole:?}"
            );

            for page_size in [1_i64, 2] {
                let case = format!("{listing:?}: {total} items in pages of {page_size}");
                let mut delivered: Vec<String> = vec![];
                let mut token: Option<String> = None;
                // A walk of a selection of `total` items served at least one item a page needs at
                // most that many pages, plus the terminal one.
                for _ in 0..=total {
                    let answered = ok(
                        &router,
                        listing.operation(),
                        &listing.request(Some(page_size), token.as_deref()),
                    )
                    .await;
                    let page = listing.delivered(&answered);
                    let repeated: Vec<&String> = page
                        .iter()
                        .filter(|item| delivered.contains(item))
                        .collect();
                    assert!(
                        repeated.is_empty(),
                        "case {case:?}: a page re-delivered {repeated:?}, already delivered in \
                         {delivered:?}"
                    );
                    delivered.extend(page);
                    token = next_token(&answered);
                    if token.is_none() {
                        break;
                    }
                }
                assert_eq!(
                    delivered, whole,
                    "case {case:?}: expected the walk to deliver {whole:?} exactly once, got \
                     {delivered:?}"
                );
                assert_eq!(
                    token, None,
                    "case {case:?}: expected the walk to end with no token, got {token:?}"
                );
            }

            // A continuation this process did not mint names no position of this enumeration, so
            // it is disregarded and the whole selection is answered — the first page, since no
            // page size is asked for and the listing holds fewer items than one page.
            for (form, token) in continuations_this_process_did_not_mint() {
                let case = format!("{listing:?}: {total} items continued with {form} ({token:?})");
                let answered = ok(
                    &router,
                    listing.operation(),
                    &listing.request(None, Some(&token)),
                )
                .await;
                assert_eq!(
                    listing.delivered(&answered),
                    whole,
                    "case {case:?}: expected the first page {whole:?}, got {answered}"
                );
                assert_eq!(
                    next_token(&answered),
                    None,
                    "case {case:?}: a page holding the whole selection owes no token, got \
                     {answered}"
                );
            }

            // A READABLE cursor naming a key past every item names a position this listing can
            // locate: the end of the enumeration, which re-delivers nothing.
            let case = format!("{listing:?}: {total} items continued past every item");
            let answered = ok(
                &router,
                listing.operation(),
                &listing.request(None, Some(&past_every_item())),
            )
            .await;
            assert_eq!(
                answered.get(listing.item_member()).and_then(Value::as_array),
                Some(&Vec::new()),
                "case {case:?}: expected {} present and empty, got {answered}",
                listing.item_member()
            );
            assert_eq!(
                next_token(&answered),
                None,
                "case {case:?}: the page that terminates a walk owes no token, got {answered}"
            );

            // Those readings reported positions; they consumed nothing, so the whole selection is
            // still what a request carrying no token is answered.
            let after = listing.delivered(
                &ok(
                    &router,
                    listing.operation(),
                    &listing.request(Some(100), None),
                )
                .await,
            );
            assert_eq!(
                after, whole,
                "case {listing:?} holding {total}: expected every item to survive the readings, \
                 got {after:?}"
            );
        }
    }
}
