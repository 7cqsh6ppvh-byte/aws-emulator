// SPDX-License-Identifier: CC0-1.0

//! What a listing of this service that SERVES a `NextToken` does with a value it can locate no
//! position of its enumeration from.
//!
//! THE RULE: a continuation token names a POSITION a listing's enumeration already reached — "The
//! token returned by a previous call to indicate that there is more data available."
//! (`DescribeAlarmsInput$NextToken`), "The token returned from a previous call to indicate where to
//! continue retrieving results." (`ListAlarmMuteRulesInput$NextToken`) — so a value no position of
//! that enumeration can be read out of is a continuation the listing can place nowhere inside its
//! selection, and a listing that serves such a token rather than refusing it places it at the END:
//! the empty final page of that selection, with no token, which terminates the walk carrying it
//! instead of handing it the items it already has. A listing whose model declares the
//! refusal it words itself still REFUSES such a value — the rule is about what a listing that
//! serves a page does with it, not about which value it is.
//!
//! The rows span what the rule generalises over: WHICH listing is read (the three reads of this
//! service that serve such a token — the alarm listing, the alarm mute rule listing and the metric
//! data query definition listing), the FORM the value takes (a word, text in no cursor's form, a
//! cursor of this service's own form with its last character cut off, one with text appended, a
//! hexadecimal value whose bytes are no text, an unpadded base64 blob of the form another service
//! carries a cursor in, an unpadded URL-safe blob, and a long opaque value) and the page size the
//! request asks for (the member left out, one, and a size that cuts the selection) — beside the
//! values that DO name a position inside it: a cursor the listing minted, which resumes where it
//! points, and the empty member, which is no token at all and asks for the beginning.
//!
//! Every form is one each of these listings ACCEPTS: `ListMetricDataQueryDefinitionsInput$NextToken`
//! is the narrowest of the three (`smithy_query(query="operation",
//! operation="ListMetricDataQueryDefinitions")` — target `MetricDataQueryDefinitionNextToken`,
//! length 1..256, pattern `^[A-Za-z0-9_-]+$`), so a row carries only those characters and at most
//! that length; a value outside them is a request-validation refusal rather than a page, and the
//! EMPTY member is offered only to the two listings whose own member declares no constraint at all
//! (the `NextToken` shape of `DescribeAlarms` and `ListAlarmMuteRules`).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The mute-rule request builder and its reader already exist beside this suite, for the same
// resource: this suite writes and reads a rule through them rather than a second copy.
use crate::alarm_mute_rules::{listed_arns, put_request};
use crate::harness::{build_router, call, error_code, metric_alarm_request, ok};

/// The prefix every item this suite writes is named under, so a listing it reads holds exactly
/// what the row created.
const PREFIX: &str = "locates-nothing-";

/// One of the listings that SERVE such a token instead of refusing one.
#[derive(Clone, Copy, Debug)]
enum Listing {
    /// `DescribeAlarms`, narrowed by [`PREFIX`].
    Alarms,
    /// `ListAlarmMuteRules`.
    MuteRules,
    /// `ListMetricDataQueryDefinitions`.
    QueryDefinitions,
}

/// Every listing of this service that serves a page for such a value.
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
                        &put_request(&name, "cron(0 2 * * *)", "PT1H"),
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
}

/// The token an answer owes the page after it, if any.
fn next_token(answered: &Value) -> Option<String> {
    answered
        .get("NextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Each FORM a value no position of an enumeration can be read out of takes, `minted` being a
/// cursor the listing really issued so the two damaged forms are that cursor broken rather than
/// values written out by hand.
///
/// Every cursor this service mints is hexadecimal (`crate::state::encode_page_token`), so none of
/// these carries one: a word and punctuated text are no hexadecimal value at all, an odd number of
/// hexadecimal digits is no whole byte, `fffe` is bytes that are no text, and the blobs are the
/// forms another service's cursor travels in.
fn locating_nothing(minted: &str) -> Vec<(String, String)> {
    let mut rows = vec![
        ("a word".to_string(), "not-a-cursor".to_string()),
        (
            "text in no cursor's form".to_string(),
            "sim2real_behav_token".to_string(),
        ),
        (
            "a hexadecimal value whose bytes are no text".to_string(),
            "fffe".to_string(),
        ),
        (
            "an unpadded base64 blob of another service's form".to_string(),
            "eyJuZXh0IjoiaXRlbSJ9".to_string(),
        ),
        (
            "an unpadded URL-safe blob".to_string(),
            "YWxhcm0tcGFnZS10b2tlbg".to_string(),
        ),
        ("a long opaque value".to_string(), "z".repeat(256)),
    ];
    if !minted.is_empty() {
        rows.push((
            "a minted cursor with its last character cut off".to_string(),
            minted
                .get(..minted.len().saturating_sub(1))
                .unwrap_or_default()
                .to_string(),
        ));
        rows.push((
            "a minted cursor with text appended".to_string(),
            format!("{minted}zz"),
        ));
    }
    rows
}

#[tokio::test]
async fn a_next_token_locating_nothing_ends_the_walk_of_every_listing_that_serves_one() {
    // The page sizes: the member left out, one, and a size that cuts the three items in two.
    let page_sizes: [Option<i64>; 3] = [None, Some(1), Some(2)];

    for listing in LISTINGS {
        let router = build_router();
        listing.given(&router, 3).await;

        // A cursor this listing really minted, taken from a page of one, so the damaged forms
        // below are that cursor broken.
        let minted = next_token(
            &ok(
                &router,
                listing.operation(),
                &listing.request(Some(1), None),
            )
            .await,
        )
        .unwrap_or_else(|| panic!("{listing:?}: a page of one of three items owes a token"));

        for page_size in page_sizes {
            // What the request is answered carrying NO token: the first page of the selection,
            // which is what the EMPTY member is answered too — and which a value that locates no
            // position is NOT answered, since it names the end instead.
            let baseline = ok(
                &router,
                listing.operation(),
                &listing.request(page_size, None),
            )
            .await;
            let first_page = (listing.delivered(&baseline), next_token(&baseline));

            for (form, token) in locating_nothing(&minted) {
                let case = format!("{listing:?} in pages of {page_size:?} with {form} ({token:?})");
                let answered = ok(
                    &router,
                    listing.operation(),
                    &listing.request(page_size, Some(&token)),
                )
                .await;
                let served = (listing.delivered(&answered), next_token(&answered));
                assert_eq!(
                    served,
                    (Vec::new(), None),
                    "case {case:?}: expected the empty final page, got {served:?} in {answered}"
                );
                // Reading a position consumes nothing: the same request answers the same page.
                let again = ok(
                    &router,
                    listing.operation(),
                    &listing.request(page_size, Some(&token)),
                )
                .await;
                let served = (listing.delivered(&again), next_token(&again));
                assert_eq!(
                    served,
                    (Vec::new(), None),
                    "case {case:?}: expected the same empty page twice, got {served:?} in {again}"
                );
            }

            // The EMPTY member is no token at all and asks for the FIRST page, wherever the
            // member admits an empty value.
            if listing.admits_an_empty_token() {
                let empty = ok(
                    &router,
                    listing.operation(),
                    &listing.request(page_size, Some("")),
                )
                .await;
                let served = (listing.delivered(&empty), next_token(&empty));
                assert_eq!(
                    served, first_page,
                    "case {listing:?} in pages of {page_size:?} with an empty NextToken: expected \
                     the first page {first_page:?}, got {served:?} in {empty}"
                );
            }
        }

        // The other half of the rule: a cursor the listing MINTED names a position INSIDE the
        // enumeration, so it is answered the remainder from there rather than its end — which is
        // what makes the pages above an answer to a value that locates nothing and not to every
        // token.
        let whole = listing.delivered(
            &ok(&router, listing.operation(), &listing.request(None, None)).await,
        );
        let resumed = ok(
            &router,
            listing.operation(),
            &listing.request(None, Some(&minted)),
        )
        .await;
        assert_eq!(
            listing.delivered(&resumed),
            whole.get(1..).unwrap_or_default(),
            "case {listing:?}: a minted cursor must resume after the page that minted it, got \
             {resumed}"
        );
    }
}

#[tokio::test]
async fn a_listing_that_refuses_such_a_value_still_refuses_it() {
    // The boundary of the rule: it decides what a listing that SERVES a page does with a value
    // that locates nothing, and changes nothing for the reads whose own model declares the
    // refusal. Rows differ along the listing and the form the value takes.
    let router = build_router();
    ok(
        &router,
        "PutMetricAlarm",
        &metric_alarm_request(&format!("{PREFIX}refused")),
    )
    .await;

    for (case, token) in locating_nothing("") {
        for (operation, request) in [
            (
                "DescribeAlarmHistory",
                json!({"NextToken": token.clone()}),
            ),
            ("ListMetricStreams", json!({"NextToken": token.clone()})),
            (
                "DescribeAnomalyDetectors",
                json!({"NextToken": token.clone()}),
            ),
        ] {
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "InvalidNextToken"),
                "case {case:?} on {operation}: expected HTTP 400 InvalidNextToken, got {status} \
                 with {body}"
            );
        }
    }
}
