// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHEN a `DescribeReservedInstanceOfferings` answer carries a
//! continuation token, and for what that token reads.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The harness and the two readers come from
//! [`super::domain_lifecycle`] and [`super::reserved_instance_offerings`]; this suite
//! adds no second copy of them.
//!
//! The rule under test:
//!
//! > The operation is `@paginated{inputToken: NextToken, outputToken: NextToken,
//! > pageSize: MaxResults}`
//! > (`smithy_query(query="operation",operation="DescribeReservedInstanceOfferings")`),
//! > so an answer carries `NextToken` exactly when the page it reported leaves an
//! > offering of the selected listing unreported, and passing that token back as
//! > `nextToken` reads the listing on from the first offering the page did not report.
//! > Only a page that exhausts the listing omits the member.
//!
//! The rows differ along what the rule generalises over: how many offerings are left at
//! the position the page starts from (one, a few, and more than a whole page), how the
//! page size compares with that remainder (under it, exactly it, past it, and no page
//! size named at all), and — in the walk — a page size that CHANGES from answer to
//! answer, which is still one listing partitioned once.
//!
//! The boundary rows are the ones the member's absence hides from a client: a page that
//! stops one offering short of the end must still say so, and a page that ends exactly on
//! the last offering must not.

use std::collections::BTreeSet;

use serde_json::Value;

use super::domain_lifecycle::Emulator;
use super::reserved_instance_offerings::{describe, offerings, whole_catalog};

/// The largest page this operation answers with, and the page a request that names no
/// size is answered in: `MaxResults` is `@range(max: 100)`.
const MAX_PAGE: usize = 100;

/// How many offerings are left to report at the position a row resumes from: the last
/// one, a couple, a handful, and more than a whole page.
const REMAINING_AT_RESUME: [usize; 4] = [1, 2, 5, MAX_PAGE + 3];

/// The page sizes a varying walk cycles through, so the page size changes from answer to
/// answer: the smallest, one that divides no page boundary, and the largest the member
/// admits.
const VARYING_PAGE_SIZES: [usize; 3] = [1, 3, MAX_PAGE];

/// A generous ceiling on how many answers a walk of the catalog may take, so a service
/// that kept handing out tokens fails the case instead of looping forever.
const WALK_ANSWER_CEILING: usize = 10_000;

/// The id of one reported offering, with the case named on failure.
fn offering_id(offering: &Value, case: &str) -> String {
    offering["ReservedInstanceOfferingId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected an offering id, got {offering:?}"))
        .to_owned()
}

/// The `NextToken` of one answer, as a client reads it.
fn next_token(answer: &super::domain_lifecycle::Answer) -> Option<String> {
    answer.body["NextToken"].as_str().map(str::to_owned)
}

/// The token an ANSWER hands out for position `index` of the unfiltered listing.
///
/// Read off the answers — paged up to that offering, then the token the page that stopped
/// there carried — so no case constructs a token of its own: what is under test is the
/// token the service issues.
async fn token_at(emulator: &Emulator, index: usize, case: &str) -> String {
    assert!(
        index > 0,
        "case {case}: the start of a listing is read with no token at all"
    );
    let mut reached = 0_usize;
    let mut token = String::new();
    while reached < index {
        let step = (index - reached).min(MAX_PAGE);
        let query = if token.is_empty() {
            format!("maxResults={step}")
        } else {
            format!("maxResults={step}&nextToken={token}")
        };
        let answer = describe(emulator, &query).await;
        let page = offerings(&answer, case);
        assert_eq!(
            page.len(),
            step,
            "case {case}: expected a page of {step} offerings on the way to position \
             {index}, got {}",
            page.len()
        );
        reached += page.len();
        token = next_token(&answer).unwrap_or_else(|| {
            panic!(
                "case {case}: offerings remain past position {reached}, so the answer \
                 carries a token, got {:?}",
                answer.body["NextToken"]
            )
        });
        assert!(
            !token.is_empty(),
            "case {case}: a continuation token is a value a caller can send back, got an \
             empty one at position {reached}"
        );
    }
    token
}

#[tokio::test]
async fn a_token_is_carried_exactly_when_the_page_leaves_offerings_unreported() {
    let emulator = Emulator::new();
    let catalog = whole_catalog(&emulator, "the published catalog").await;
    let total = catalog.len();
    assert!(
        total > MAX_PAGE + REMAINING_AT_RESUME.iter().copied().max().unwrap_or(0),
        "the published catalog must be deep enough to resume inside for these rows to \
         mean anything, got {total} offerings"
    );

    for remaining in REMAINING_AT_RESUME {
        let start = total - remaining;
        let resume_case = format!("{remaining} of {total} offerings left");
        let token = token_at(&emulator, start, &resume_case).await;

        // One row per way the page size compares with what is left to report: no size
        // named (the modelled default, answered in the service's own page), the smallest,
        // one short of the remainder, exactly the remainder, one past it, and the largest
        // the member admits. Only the sizes the modelled range admits are rows.
        let mut page_sizes: Vec<Option<usize>> = vec![None, Some(1), Some(MAX_PAGE)];
        if (2..=MAX_PAGE + 1).contains(&remaining) {
            page_sizes.push(Some(remaining - 1));
        }
        if remaining <= MAX_PAGE {
            page_sizes.push(Some(remaining));
        }
        if remaining < MAX_PAGE {
            page_sizes.push(Some(remaining + 1));
        }
        page_sizes.sort_unstable();
        page_sizes.dedup();

        for page_size in page_sizes {
            let case = match page_size {
                None => format!("{resume_case}, no page size named"),
                Some(size) => format!("{resume_case}, maxResults={size}"),
            };
            let query = match page_size {
                None => format!("nextToken={token}"),
                Some(size) => format!("maxResults={size}&nextToken={token}"),
            };
            let answer = describe(&emulator, &query).await;
            let page = offerings(&answer, &case);

            // A page holds at most the size the request names, and never more than the
            // service's own page, so this is how many of the remaining offerings it
            // reports — and whether any are left after it.
            let reported = page_size.unwrap_or(MAX_PAGE).min(MAX_PAGE).min(remaining);
            assert_eq!(
                page,
                catalog[start..start + reported].to_vec(),
                "case {case}: expected the {reported} offerings from position {start} of \
                 the listing, got {}",
                page.len()
            );

            if reported < remaining {
                let carried = next_token(&answer).unwrap_or_else(|| {
                    panic!(
                        "case {case}: {} offerings are left unreported, so the answer \
                         carries a token, got {:?}",
                        remaining - reported,
                        answer.body["NextToken"]
                    )
                });
                assert!(
                    !carried.is_empty(),
                    "case {case}: a continuation token is a value a caller can send back, \
                     got an empty one"
                );
                // The token is what makes the rest readable: sent back, it reads the
                // listing on from the first offering this page did not report — in the
                // service's own page, since this resumed request names no bound of its
                // own, and so with a token again only while offerings are still left.
                let resumed = describe(&emulator, &format!("nextToken={carried}")).await;
                let rest = offerings(&resumed, &case);
                let resumed_from = start + reported;
                let resumed_len = (remaining - reported).min(MAX_PAGE);
                let expected_first = offering_id(&catalog[resumed_from], &case);
                assert_eq!(
                    rest.first().map(|offering| offering_id(offering, &case)),
                    Some(expected_first.clone()),
                    "case {case}: the token must read on from {expected_first}, got {:?}",
                    rest.first()
                );
                assert_eq!(
                    rest,
                    catalog[resumed_from..resumed_from + resumed_len].to_vec(),
                    "case {case}: expected the {resumed_len} offerings after position \
                     {resumed_from}, got {}",
                    rest.len()
                );
                assert_eq!(
                    next_token(&resumed).is_some(),
                    reported + resumed_len < remaining,
                    "case {case}: {} offerings are left after the resumed answer, so its \
                     token is {}, got {:?}",
                    remaining - reported - resumed_len,
                    if reported + resumed_len < remaining {
                        "present"
                    } else {
                        "absent"
                    },
                    resumed.body["NextToken"]
                );
            } else {
                assert!(
                    next_token(&answer).is_none(),
                    "case {case}: the page exhausted the listing, so it carries no token, \
                     got {:?}",
                    answer.body["NextToken"]
                );
            }
        }
    }
}

#[tokio::test]
async fn a_pagination_loop_whose_page_size_varies_reaches_every_offering_once() {
    let emulator = Emulator::new();
    let catalog = whole_catalog(&emulator, "the published catalog").await;
    let case = "a walk whose page size changes from answer to answer";

    // The standard `while NextToken` loop, with the page size changing on every request:
    // a client may ask for a different page each time, and the answers are still one
    // partition of one listing.
    let mut walked: Vec<Value> = Vec::new();
    let mut token: Option<String> = None;
    let mut answers = 0_usize;
    loop {
        let page_size = VARYING_PAGE_SIZES[answers % VARYING_PAGE_SIZES.len()];
        let query = match &token {
            None => format!("maxResults={page_size}"),
            Some(token) => format!("maxResults={page_size}&nextToken={token}"),
        };
        let answer = describe(&emulator, &query).await;
        let page = offerings(&answer, case);
        assert!(
            !page.is_empty() && page.len() <= page_size,
            "case {case}: answer {answers} must report between one and {page_size} \
             offerings, got {}",
            page.len()
        );
        walked.extend(page);
        answers += 1;
        assert!(
            answers < WALK_ANSWER_CEILING,
            "case {case}: the walk kept being handed tokens after {} offerings of a \
             catalog of {}",
            walked.len(),
            catalog.len()
        );
        match next_token(&answer) {
            Some(next) => {
                assert!(
                    walked.len() < catalog.len(),
                    "case {case}: answer {answers} reported through offering {} of {} and \
                     still carried a token",
                    walked.len(),
                    catalog.len()
                );
                token = Some(next);
            }
            None => break,
        }
    }

    assert!(
        answers > 1,
        "case {case}: a catalog of {} offerings read in pages of at most {MAX_PAGE} takes \
         more than one answer, got {answers}",
        catalog.len()
    );
    assert_eq!(
        walked,
        catalog,
        "case {case}: expected the pages to concatenate back to the whole listing in \
         order, got {} offerings over {answers} answers",
        walked.len()
    );
    let distinct: BTreeSet<String> = walked
        .iter()
        .map(|offering| offering_id(offering, case))
        .collect();
    assert_eq!(
        distinct.len(),
        catalog.len(),
        "case {case}: every offering is reported once over the walk, got {} distinct ids \
         in {} reported offerings",
        distinct.len(),
        walked.len()
    );
}
