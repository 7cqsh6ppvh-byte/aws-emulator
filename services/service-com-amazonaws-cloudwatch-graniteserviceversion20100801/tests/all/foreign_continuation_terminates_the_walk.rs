// SPDX-License-Identifier: CC0-1.0

//! What a walk of a paginated listing of this service is served when it resumes with a
//! continuation token this service can read no cursor out of — a value kept from another walk, a
//! token minted by another system, one a proxy rewrote.
//!
//! THE RULE: a `NextToken` names a POSITION a listing's enumeration already REACHED — "The token
//! returned by a previous call to indicate that there is more data available."
//! (`DescribeAlarmsInput$NextToken`), "The token that marks the start of the next batch of returned
//! results." (`DescribeAlarmsOutput$NextToken`), "The token returned from a previous call to
//! indicate where to continue retrieving results." (`ListAlarmMuteRulesInput$NextToken`) — so a
//! continuation is served the REMAINDER of the enumeration from that position on, and a value no
//! position can be read out of names none: a listing that SERVES such a token rather than refusing
//! one answers the request as though the member had not been sent, so the walk resuming with it
//! starts over at the first page and then runs to the end on the cursors this listing mints —
//! "If this field is absent, there are no more results to retrieve."
//! (`ListAlarmMuteRulesOutput$NextToken`). An absent or empty member is no continuation at all and
//! asks for the first page too. The position a READABLE cursor past every item names is the one
//! that terminates a walk: the items member present and EMPTY with no token.
//!
//! What a client gets from it: a caller holding a stale, truncated or rewritten token is served
//! the resources its filters name rather than a successful page saying there are none — and its
//! walk still terminates, because every page after the first follows a cursor this listing minted.
//!
//! The rows span what the rule generalises over: WHICH listing is walked (the three reads of this
//! service that serve such a token — the alarm listing, the alarm mute rule listing and the metric
//! data query definition listing), the FORM the value takes (a word, a hexadecimal value whose
//! bytes are no text, a padded base64 blob of the form a token travels in, an unpadded URL-safe
//! blob, and a long opaque value), and the page size the request asks for (the member left out, one
//! and a size that cuts the selection) — beside the two values that DO name a position: a cursor
//! this listing minted, which resumes where it points, and a cursor past every item, which is the
//! end.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The mute-rule request builder and its reader already exist beside this suite, for the same
// resource: this suite writes and reads a rule through them rather than a second copy.
use crate::alarm_mute_rules::{listed_arns, put_request};
use crate::harness::{build_router, metric_alarm_request, ok};

/// The prefix every item this suite writes is named under, so a listing it walks holds exactly
/// what the row created and the cursor below sorts relative to those names.
const PREFIX: &str = "ended-walk-";

/// How many items each row's listing holds: more than the smallest page size, so a walk of it
/// takes several pages and a cursor it mints names an item in the middle.
const HELD: usize = 3;

/// One of the listings of this service that SERVE a continuation instead of refusing one.
#[derive(Clone, Copy, Debug)]
enum Listing {
    /// `DescribeAlarms`, narrowed by [`PREFIX`].
    Alarms,
    /// `ListAlarmMuteRules`.
    MuteRules,
    /// `ListMetricDataQueryDefinitions`.
    QueryDefinitions,
}

/// Every listing this rule governs.
const LISTINGS: [Listing; 3] = [
    Listing::Alarms,
    Listing::MuteRules,
    Listing::QueryDefinitions,
];

impl Listing {
    /// The operation one page of this listing is read through.
    fn operation(self) -> &'static str {
        match self {
            Self::Alarms => "DescribeAlarms",
            Self::MuteRules => "ListAlarmMuteRules",
            Self::QueryDefinitions => "ListMetricDataQueryDefinitions",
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
                        // A window that opens every minute and stays open an hour, so what the
                        // clock makes of the rule cannot change while the suite runs.
                        &put_request(&name, "cron(* * * * *)", "PT1H"),
                    )
                    .await;
                }
                Self::QueryDefinitions => {
                    // "To create a definition, omit Id." (`PutMetricDataQueryDefinition`).
                    ok(
                        router,
                        "PutMetricDataQueryDefinition",
                        &json!({"Path": name, "Expression": "m1", "Type": "SQL"}),
                    )
                    .await;
                }
            }
        }
    }

    /// One page of this listing, as a request asks for it. The page-size member is this
    /// operation's own (`MaxRecords` on the alarm and mute rule listings, `MaxResults` on the
    /// definition listing).
    fn request(self, page_size: Option<i64>, token: Option<&str>) -> Value {
        let mut request = match self {
            Self::Alarms => json!({"AlarmNamePrefix": PREFIX}),
            Self::MuteRules | Self::QueryDefinitions => json!({}),
        };
        if let Some(page_size) = page_size {
            let member = match self {
                Self::Alarms | Self::MuteRules => "MaxRecords",
                Self::QueryDefinitions => "MaxResults",
            };
            request[member] = json!(page_size);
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
            Self::QueryDefinitions => answered
                .get("Items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|item| item.get("Path").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect(),
        }
    }

    /// Whether an EMPTY `NextToken` is a value this listing's own member admits at all: the alarm
    /// and mute rule listings carry the unconstrained `NextToken` shape, while the definition
    /// listing's declares `length 1..256`, so an empty value there is a request-validation
    /// refusal rather than a page.
    fn admits_an_empty_token(self) -> bool {
        match self {
            Self::Alarms | Self::MuteRules => true,
            Self::QueryDefinitions => false,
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

/// Each FORM a continuation no position of an enumeration can be read out of takes.
///
/// Every cursor this service mints is hexadecimal text (`crate::state::encode_page_token`), so none
/// of these carries one: a word is no hexadecimal value at all, `fffe` is hexadecimal whose bytes
/// are no text, and the blobs are the forms a token travels in between systems.
fn continuations_naming_no_position() -> [(&'static str, String); 5] {
    [
        ("a word", "not-a-cursor".to_string()),
        (
            "a hexadecimal value whose bytes are no text",
            "fffe".to_string(),
        ),
        (
            "a padded base64 blob of the form a token travels in",
            "eyJuZXh0IjoiaXRlbSJ9".to_string(),
        ),
        (
            "an unpadded URL-safe blob",
            "YWxhcm0tcGFnZS10b2tlbg".to_string(),
        ),
        ("a long opaque value", "z".repeat(256)),
    ]
}

/// A cursor of this service's own form naming a key PAST every item this suite writes: `~` is the
/// last printable ASCII character, so no name it writes sorts at or after it. The readable way to
/// name the end of one of these enumerations.
fn past_every_item() -> String {
    ::hex::encode(format!("{PREFIX}~").as_bytes())
}

#[tokio::test]
async fn a_walk_resumed_with_a_continuation_naming_no_position_starts_over_and_still_ends() {
    // The page sizes: the member left out, one, and a size that cuts the selection in two.
    let page_sizes: [Option<i64>; 3] = [None, Some(1), Some(2)];

    for listing in LISTINGS {
        let router = build_router();
        listing.given(&router, HELD).await;

        // The whole selection, read with no token at all: what a walk of it must be able to
        // deliver, so an empty page below is a POSITION rather than an empty store.
        let whole = listing.delivered(&ok(&router, listing.operation(), &listing.request(None, None)).await);
        assert_eq!(
            whole.len(),
            HELD,
            "case {listing:?}: the items must be stored before they are paged, got {whole:?}"
        );

        // A cursor this listing really minted, taken from a page of one, so the resuming row
        // below reads a position this enumeration does hold.
        let minted = next_token(
            &ok(
                &router,
                listing.operation(),
                &listing.request(Some(1), None),
            )
            .await,
        )
        .unwrap_or_else(|| panic!("case {listing:?}: a page of one of {HELD} items owes a token"));

        for page_size in page_sizes {
            // The terminal page, named the READABLE way: a cursor of this service's own form past
            // every item. That position, and no unreadable value, is what ends a walk.
            let end = ok(
                &router,
                listing.operation(),
                &listing.request(page_size, Some(&past_every_item())),
            )
            .await;
            let terminal = (listing.delivered(&end), next_token(&end));
            assert_eq!(
                terminal,
                (Vec::new(), None),
                "case {listing:?} in pages of {page_size:?}: a cursor past every item names the \
                 end of the enumeration, got {terminal:?} in {end}"
            );

            for (form, token) in continuations_naming_no_position() {
                let case = format!("{listing:?} in pages of {page_size:?} resumed with {form}");
                // A client's walk: it loops while it is handed a token. Resumed with this value,
                // it is served the whole selection from the beginning and then stops.
                let mut collected: Vec<String> = Vec::new();
                let mut carried = Some(token.clone());
                let mut pages = 0_usize;
                while let Some(resume) = carried {
                    let answered = ok(
                        &router,
                        listing.operation(),
                        &listing.request(page_size, Some(&resume)),
                    )
                    .await;
                    pages += 1;
                    assert!(
                        pages <= HELD + 1,
                        "case {case:?}: the walk must end rather than loop, it was served \
                         {pages} pages holding {collected:?}"
                    );
                    collected.extend(listing.delivered(&answered));
                    carried = next_token(&answered);
                }
                assert_eq!(
                    collected, whole,
                    "case {case:?}: expected the walk to deliver the whole selection {whole:?} \
                     over {pages} pages, got {collected:?}"
                );
            }

            // The EMPTY member is no continuation at all and asks for the FIRST page, wherever
            // the listing's own member admits an empty value — which is what makes the pages
            // above an answer to a CONTINUATION and not to every request.
            if listing.admits_an_empty_token() {
                let empty = ok(
                    &router,
                    listing.operation(),
                    &listing.request(page_size, Some("")),
                )
                .await;
                let first = listing.delivered(&ok(
                    &router,
                    listing.operation(),
                    &listing.request(page_size, None),
                )
                .await);
                assert_eq!(
                    listing.delivered(&empty),
                    first,
                    "case {listing:?} in pages of {page_size:?} with an empty NextToken: expected \
                     the first page {first:?}, got {empty}"
                );
            }
        }

        // The other half of the rule: a cursor this listing MINTED names a position inside the
        // enumeration, so it is answered the remainder from there rather than the first page.
        let resumed = ok(
            &router,
            listing.operation(),
            &listing.request(None, Some(&minted)),
        )
        .await;
        assert_eq!(
            listing.delivered(&resumed),
            whole.get(1..).unwrap_or_default(),
            "case {listing:?}: a minted cursor must deliver the items after the page that minted \
             it, got {resumed}"
        );

        // None of those readings consumed anything: the selection is still what a request
        // carrying no continuation is answered.
        let after = listing.delivered(&ok(&router, listing.operation(), &listing.request(None, None)).await);
        assert_eq!(
            after, whole,
            "case {listing:?}: expected every item to survive the readings, got {after:?}"
        );
    }
}
