// SPDX-License-Identifier: CC0-1.0

//! What a CONTINUATION of a paginated listing of this service is served, over every listing that
//! serves a `NextToken` rather than refusing one.
//!
//! THE RULE: a `NextToken` names a POSITION the enumeration already REACHED — "The token returned
//! by a previous call to indicate that there is more data available."
//! (`DescribeAlarmsInput$NextToken`), "The token returned from a previous call to indicate where
//! to continue retrieving results." (`ListAlarmMuteRulesInput$NextToken`) — so a request carrying
//! one is served the REMAINDER of the listing from that position on, and an absent (or empty)
//! member asks for the beginning. Two consequences are asserted here: no page of a walk driven by
//! the cursors this listing minted ever delivers an item an earlier page delivered, and a value
//! whose position the listing cannot read at all names no position, so such a listing answers it
//! as though the member had not been sent — the FIRST page — while a READABLE cursor naming a key
//! past every item names the END of the listing, carrying no item and no token ("If this field is
//! absent, there are no more results to retrieve.", `ListAlarmMuteRulesOutput$NextToken`).
//!
//! The rows span what the rule generalises over: WHICH listing is walked (the alarm listing
//! narrowed by a name prefix, the alarm mute rule listing and the metric data query definition
//! listing — the three reads of this service that share one page-cutting rule), how many items the
//! listing holds, the page size the request asks for (sizes that do and do not divide the
//! selection, and the member left out), and the FORM of a value no position can be read out of (a
//! word, a hexadecimal cursor whose bytes are no text, a padded base64 blob of the form another
//! service carries a token in, and a cursor this listing minted with text appended) — beside the
//! readable cursor naming a key past every item.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The mute-rule request builder and readers already exist beside this suite, for the same
// resource: it writes and reads a rule through those rather than a second copy.
use crate::alarm_mute_rules::{listed_arns, put_request, rule_arn};
use crate::harness::{build_router, metric_alarm_request, ok};

/// The Region the harness signs its requests for, and so the one a rule it writes lives in.
const REGION: &str = "us-east-1";

/// The prefix every alarm this suite writes shares, so the alarm listing narrowed by it holds
/// exactly the alarms a row created.
const ALARM_PREFIX: &str = "remainder-alarm-";

/// One of the listings this rule governs.
#[derive(Clone, Copy, Debug)]
enum Listing {
    /// `DescribeAlarms`, narrowed by [`ALARM_PREFIX`].
    Alarms,
    /// `ListAlarmMuteRules`.
    MuteRules,
    /// `ListMetricDataQueryDefinitions`.
    QueryDefinitions,
}

/// Every listing a row may walk.
const LISTINGS: [Listing; 3] = [Listing::Alarms, Listing::MuteRules, Listing::QueryDefinitions];

impl Listing {
    /// The operation a page of this listing is read through.
    fn operation(self) -> &'static str {
        match self {
            Self::Alarms => "DescribeAlarms",
            Self::MuteRules => "ListAlarmMuteRules",
            Self::QueryDefinitions => "ListMetricDataQueryDefinitions",
        }
    }

    /// The input member this listing's page size is asked for through: `MaxRecords` on the two
    /// alarm reads, `MaxResults` on the definition listing
    /// (`smithy_query(query="operation",operation="DescribeAlarms,ListAlarmMuteRules,ListMetricDataQueryDefinitions")`).
    fn page_size_member(self) -> &'static str {
        match self {
            Self::Alarms | Self::MuteRules => "MaxRecords",
            Self::QueryDefinitions => "MaxResults",
        }
    }

    /// The request that reads this listing with no page size and no token.
    fn request(self) -> Value {
        match self {
            Self::Alarms => json!({"AlarmNamePrefix": ALARM_PREFIX}),
            Self::MuteRules | Self::QueryDefinitions => json!({}),
        }
    }

    /// The identities `body` delivered, in the order it delivered them.
    fn delivered(self, body: &Value) -> Vec<String> {
        match self {
            Self::Alarms => body["MetricAlarms"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|alarm| alarm.get("AlarmName").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect(),
            Self::MuteRules => listed_arns(body),
            Self::QueryDefinitions => body["Items"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|item| item.get("Path").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect(),
        }
    }
}

/// Write `count` items into `listing`, named so they sort in the order they were created, and
/// answer the identities its pages report them by.
async fn given(router: &MultiServiceRouter, listing: Listing, count: usize) -> Vec<String> {
    let mut identities: Vec<String> = Vec::new();
    for index in 0..count {
        match listing {
            Listing::Alarms => {
                let name = format!("{ALARM_PREFIX}{index:03}");
                ok(router, "PutMetricAlarm", &metric_alarm_request(&name)).await;
                identities.push(name);
            }
            Listing::MuteRules => {
                let name = format!("remainder-rule-{index:03}");
                // A window that opens every minute and stays open an hour, so the status the
                // clock makes of the rule cannot change while the suite runs.
                ok(
                    router,
                    "PutAlarmMuteRule",
                    &put_request(&name, "cron(* * * * *)", "PT1H"),
                )
                .await;
                identities.push(rule_arn(REGION, &name));
            }
            Listing::QueryDefinitions => {
                let path = format!("remainder/def-{index:03}");
                // "To create a definition, omit Id." (`PutMetricDataQueryDefinition`)
                ok(
                    router,
                    "PutMetricDataQueryDefinition",
                    &json!({"Path": &path, "Expression": "m1", "Type": "METRIC_MATH"}),
                )
                .await;
                identities.push(path);
            }
        }
    }
    identities
}

/// Read one page of `listing`: the identities it delivered and the token it owes after it.
async fn page(
    router: &MultiServiceRouter,
    listing: Listing,
    page_size: Option<i64>,
    token: Option<&str>,
) -> (Vec<String>, Option<String>) {
    let mut request = listing.request();
    if let Some(page_size) = page_size {
        request[listing.page_size_member()] = json!(page_size);
    }
    if let Some(token) = token {
        request["NextToken"] = json!(token);
    }
    let body = ok(router, listing.operation(), &request).await;
    let owed = body
        .get("NextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    (listing.delivered(&body), owed)
}

#[tokio::test]
async fn a_continuation_delivers_the_remainder_after_the_position_its_token_names() {
    // (how many items the listing holds, the page size the walk asks for) — sizes that divide the
    // selection and sizes that do not, plus the member left out, which asks for the service's own
    // default page.
    let rows: [(usize, Option<i64>); 7] = [
        (1, Some(1)),
        (2, Some(1)),
        (3, Some(1)),
        (3, Some(2)),
        (4, Some(2)),
        (3, Some(100)),
        (3, None),
    ];

    for listing in LISTINGS {
        for (total, page_size) in rows {
            let case = format!("{listing:?}: {total} items in pages of {page_size:?}");
            let router = build_router();
            let identities = given(&router, listing, total).await;

            let mut delivered: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            // Every walk ends within one page per item plus one; the budget is generous, and the
            // panic below is what reports a walk that does not terminate.
            let budget = total + 2;
            for index in 0..budget {
                let reached = delivered.len();
                let (items, owed) = page(&router, listing, page_size, token.as_deref()).await;
                if let Some(page_size) = page_size {
                    assert!(
                        i64::try_from(items.len()).unwrap_or(i64::MAX) <= page_size,
                        "case {case:?}: page {index} may hold at most {page_size} items, got \
                         {items:?}"
                    );
                }
                // The page starts where the walk stopped: it delivers the items after the ones
                // already delivered, so no item is handed out twice.
                let expected: Vec<String> = identities
                    .get(reached..reached + items.len())
                    .unwrap_or_default()
                    .to_vec();
                assert_eq!(
                    items, expected,
                    "case {case:?}: page {index} must deliver the items after the {reached} \
                     already delivered, got {items:?}"
                );
                // The WHOLE remainder is what that same position asks for with no page size (the
                // listings' default pages are wider than any row's selection), so the token names
                // a position rather than a page of one particular size.
                if let Some(token) = token.as_deref() {
                    let (remainder, _) = page(&router, listing, None, Some(token)).await;
                    let expected: Vec<String> =
                        identities.get(reached..).unwrap_or_default().to_vec();
                    assert_eq!(
                        remainder, expected,
                        "case {case:?}: the position reached after {reached} items must answer \
                         the whole remainder, got {remainder:?}"
                    );
                }
                delivered.extend(items);
                match owed {
                    None => break,
                    Some(owed) => token = Some(owed),
                }
            }
            assert_eq!(
                delivered, identities,
                "case {case:?}: expected the walk to deliver each item exactly once in order, \
                 got {delivered:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_token_no_position_can_be_read_out_of_is_answered_as_no_token_at_all() {
    for listing in LISTINGS {
        for total in [1_usize, 3] {
            let case = format!("{listing:?}: {total} items");
            let router = build_router();
            let identities = given(&router, listing, total).await;

            // A cursor this listing really minted, taken from a page of one, so the damaged forms
            // below are that cursor broken rather than values written out by hand.
            let (_, minted) = page(&router, listing, Some(1), None).await;
            let minted = minted.unwrap_or_default();

            let mut tokens: Vec<(String, String)> = vec![
                ("a word no token could be".to_string(), "garbage-token".to_string()),
                (
                    "a hexadecimal cursor whose bytes are no text".to_string(),
                    "fffe".to_string(),
                ),
                (
                    "a padded base64 blob of another service's form".to_string(),
                    "eyJuZXh0IjoicCJ9".to_string(),
                ),
            ];
            if !minted.is_empty() {
                tokens.push((
                    "a minted cursor with text appended".to_string(),
                    format!("{minted}zz"),
                ));
            }

            for (form, token) in tokens {
                let case = format!("{case} continued with {form} ({token:?})");
                let (items, owed) = page(&router, listing, None, Some(&token)).await;
                assert_eq!(
                    items, identities,
                    "case {case:?}: expected the first page {identities:?}, got {items:?}"
                );
                assert_eq!(
                    owed, None,
                    "case {case:?}: a page holding the whole selection owes no token, got \
                     {owed:?}"
                );
                // Asked for again with a page size, the same value still names no position: the
                // first page of that size is served, and a read of a position consumes nothing.
                let (again, _) = page(&router, listing, Some(1), Some(&token)).await;
                assert_eq!(
                    again,
                    identities.get(..1).unwrap_or_default(),
                    "case {case:?}: expected the first page of one, got {again:?}"
                );
            }

            // `~` is the last printable ASCII character, so no identity this suite writes sorts at
            // or after it: a cursor of this service's own form (hexadecimal) naming that key is a
            // READABLE position past every item, which is the listing's end.
            let past_every_item = ::hex::encode("~");
            let case = format!("{case} continued past every item ({past_every_item:?})");
            let (items, owed) = page(&router, listing, None, Some(&past_every_item)).await;
            assert_eq!(
                items,
                Vec::<String>::new(),
                "case {case:?}: expected the end of the listing to deliver nothing, got {items:?}"
            );
            assert_eq!(
                owed, None,
                "case {case:?}: a page at the end of the listing owes no token, got {owed:?}"
            );

            // None of those readings removed an item: the listing itself still reports every one
            // of them to a request carrying no token at all.
            let (whole, _) = page(&router, listing, None, None).await;
            assert_eq!(
                whole, identities,
                "case {case:?}: expected the listing to survive the readings, got {whole:?}"
            );
        }
    }
}
