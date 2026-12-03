// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS the refusal of a `PageSize` outside the range a listing
//! publishes, over HTTP.
//!
//! THE RULE: a `PageSize` outside the range the listing's own documentation publishes is
//! refused with HTTP 400 `BadRequestException` whose message states the REQUIREMENT the
//! caller broke — the two bounds that listing publishes — and nothing of the request: the
//! rejected page size is never echoed back and the sentence carries no trailing period, so
//! every out-of-range page size on one listing is refused in exactly the same words.
//!
//! The table spans what the rule generalises over:
//!
//! * the LISTING — one reached by `@httpQuery` on a `GET` and one carrying `PageSize` in a
//!   `POST` body, and listings publishing three different ranges, so the sentence is read
//!   against the bounds of the operation that answered rather than against one constant;
//! * the VALUE — one below the floor, a negative count, the smallest `i32`, one above the
//!   ceiling, a round number far above it and the largest `i32`;
//! * the bounds themselves — each published bound of every listing is a positive control
//!   here, served rather than refused, so a listing that refused everything could not
//!   pass.
//!
//! The ranges are each listing's own documented bounds, from
//! `smithy_query(query="doc",shape="List…Request",member="PageSize")`:
//! `ListCustomVerificationEmailTemplates` "at least 1, and can be no more than 50",
//! `ListEmailTemplates` and `ListRecommendations` "at least 1, and can be no more than
//! 100", `ListEmailIdentities` "at least 0, and can be no more than 1000". The model binds
//! no `@range` on `MaxItems`, so each listing enforces its documented bounds itself.
//!
//! Every row is answered over the real wire path (`MultiServiceRouter::dispatch` with this
//! service registered, through the crate's shared JSON wire harness [`crate::json_wire`]).

use serde_json::json;

use crate::json_wire::{query_component, Ses};

/// Where a listing carries its `PageSize`: the two wire forms this service's listings
/// take.
#[derive(Debug, Clone, Copy)]
enum Carrier {
    /// `PageSize` is bound to `@httpQuery` on a `GET`.
    Query,
    /// `PageSize` is a member of the `POST` body.
    Body,
}

/// One listing under test: how it is addressed, where its page size goes, and the two
/// bounds its own documentation publishes.
struct Listing {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    carrier: Carrier,
    minimum: i32,
    maximum: i32,
}

impl Listing {
    /// The sentence AWS refuses an out-of-range page size on this listing with: the
    /// requirement, stated in this listing's own published bounds.
    fn sentence(&self) -> String {
        format!(
            "The page size must be between {} and {}",
            self.minimum, self.maximum
        )
    }
}

/// The listings that enforce a documented page-size range, each with the bounds its own
/// `PageSize` documentation publishes.
fn listings() -> Vec<Listing> {
    vec![
        Listing {
            case: "ListCustomVerificationEmailTemplates",
            method: "GET",
            path: "/v2/email/custom-verification-email-templates",
            carrier: Carrier::Query,
            minimum: 1,
            maximum: 50,
        },
        Listing {
            case: "ListEmailTemplates",
            method: "GET",
            path: "/v2/email/templates",
            carrier: Carrier::Query,
            minimum: 1,
            maximum: 100,
        },
        Listing {
            case: "ListEmailIdentities",
            method: "POST",
            path: "/v2/email/list-identities",
            carrier: Carrier::Body,
            minimum: 0,
            maximum: 1000,
        },
        Listing {
            case: "ListRecommendations",
            method: "POST",
            path: "/v2/email/vdm/recommendations",
            carrier: Carrier::Body,
            minimum: 1,
            maximum: 100,
        },
    ]
}

/// The page sizes outside `listing`'s range the table drives: one below the floor, a
/// negative count, the smallest `i32`, one above the ceiling, a round number far above it
/// and the largest `i32`.
fn out_of_range(listing: &Listing) -> Vec<i32> {
    let mut sizes = vec![
        listing.minimum - 1,
        -1,
        i32::MIN,
        listing.maximum + 1,
        listing.maximum.saturating_mul(1_000),
        i32::MAX,
    ];
    sizes.sort_unstable();
    sizes.dedup();
    sizes
}

/// One call to `listing` with `page_size`, carried where that listing's model binds it.
async fn list(ses: &Ses, listing: &Listing, page_size: i32) -> crate::json_wire::Reply {
    match listing.carrier {
        Carrier::Query => {
            let path = format!(
                "{}?PageSize={}",
                listing.path,
                query_component(&page_size.to_string())
            );
            ses.call(listing.method, &path, None).await
        }
        Carrier::Body => {
            ses.call(listing.method, listing.path, Some(json!({"PageSize": page_size})))
                .await
        }
    }
}

#[tokio::test]
async fn a_page_size_outside_a_listings_published_range_is_refused_with_aws_sentence() {
    let ses = Ses::new();
    for listing in listings() {
        let expected = listing.sentence();
        for page_size in out_of_range(&listing) {
            let case = format!("{} with PageSize={page_size}", listing.case);
            let refused = list(&ses, &listing, page_size).await;
            assert_eq!(
                (refused.status, refused.error_code().as_str()),
                (400, "BadRequestException"),
                "case {case:?}: expected 400 BadRequestException, got {} {} {:?}",
                refused.status,
                refused.error_code(),
                refused.body
            );
            assert_eq!(
                refused.message(),
                expected,
                "case {case:?}: expected the refusal to read {expected:?}, got {:?}",
                refused.message()
            );
            assert!(
                !refused.message().ends_with('.'),
                "case {case:?}: the refusal carries no trailing period, got {:?}",
                refused.message()
            );
        }
    }
}

#[tokio::test]
async fn every_out_of_range_page_size_is_refused_in_the_same_words() {
    let ses = Ses::new();
    for listing in listings() {
        // Whatever each listing answers, it must answer the SAME thing for every value
        // outside its range: a client matching the class matches one string, not one call.
        let mut sentences: Vec<(i32, String)> = Vec::new();
        for page_size in out_of_range(&listing) {
            let refused = list(&ses, &listing, page_size).await;
            sentences.push((page_size, refused.message()));
        }
        let (first_size, first) = sentences
            .first()
            .cloned()
            .expect("every listing has a value outside its range");
        for (page_size, sentence) in &sentences {
            assert_eq!(
                *sentence, first,
                "case {:?} with PageSize={page_size}: expected the same sentence as \
                 PageSize={first_size} ({first:?}), got {sentence:?}",
                listing.case
            );
        }
    }
}

#[tokio::test]
async fn the_refused_bounds_are_the_answering_listings_own() {
    let ses = Ses::new();
    // Driven with ONE value outside every listing's range, so whatever a row answers can
    // only be a property of the operation that answered it: the listings publishing
    // different ceilings must name different ones, and the two publishing the same range
    // must read alike.
    let mut sentences: Vec<(&'static str, String)> = Vec::new();
    for listing in listings() {
        let refused = list(&ses, &listing, i32::MAX).await;
        assert_eq!(
            refused.message(),
            listing.sentence(),
            "case {:?} with PageSize={}: expected {:?}, got {:?}",
            listing.case,
            i32::MAX,
            listing.sentence(),
            refused.message()
        );
        sentences.push((listing.case, refused.message()));
    }

    let of = |case: &str| -> String {
        sentences
            .iter()
            .find(|(name, _)| *name == case)
            .map(|(_, sentence)| sentence.clone())
            .unwrap_or_else(|| panic!("case {case:?} is driven by the table"))
    };
    assert_ne!(
        of("ListCustomVerificationEmailTemplates"),
        of("ListEmailTemplates"),
        "case differing ceilings: expected each listing to name its own bounds, got {:?}",
        sentences
    );
    assert_ne!(
        of("ListEmailIdentities"),
        of("ListEmailTemplates"),
        "case differing floors: expected each listing to name its own bounds, got {:?}",
        sentences
    );
    assert_eq!(
        of("ListRecommendations"),
        of("ListEmailTemplates"),
        "case the same published range: expected one wording, got {sentences:?}"
    );
}

#[tokio::test]
async fn each_published_bound_is_served_rather_than_refused() {
    let ses = Ses::new();
    for listing in listings() {
        for page_size in [
            listing.minimum,
            listing.minimum + 1,
            listing.maximum - 1,
            listing.maximum,
        ] {
            let case = format!("{} with PageSize={page_size}", listing.case);
            let served = list(&ses, &listing, page_size).await;
            assert_eq!(
                served.status,
                200,
                "case {case:?}: expected the listing to be served, got {} {:?}",
                served.status,
                served.body
            );
        }
    }
}
