// SPDX-License-Identifier: CC0-1.0

//! How EVERY paginated listing of this service words its refusal of a `nextToken` it did
//! not issue.
//!
//! RULE: a continuation token is this service's own opaque handle on a position in one
//! collection, so a value it cannot read back as a position of the collection the request
//! names is refused with HTTP 400 `ValidationException` worded by the PLANE the listing
//! belongs to: a control-plane listing (one the model binds to no host prefix of its own)
//! answers its one fixed sentence, which interpolates nothing of the request and nothing of
//! how the token is encoded; a runtime listing (`endpoint.hostPrefix` `runtime-`) answers
//! its pagination diagnostic, which states the operation asked for and the wrapping schema
//! read out of the caller's own token bytes. Neither wording echoes the token's
//! characters, and neither carries a page beside the refusal.
//!
//! The suites are TABLES over the two axes the rule generalises over:
//!
//! * the OPERATION the token is presented to — every paginated operation the model
//!   declares a `nextToken` for (`smithy_query(query="digest")`: `ListDatastores`,
//!   `ListDICOMImportJobs`, `ListImageSetVersions`, `SearchImageSets`), each of which pages
//!   a collection of its own and two of which use a token codec of their own;
//! * the FORM of the value presented — text that is no token encoding at all, a token
//!   shaped like another AWS service's base64 cursor, this emulator's own hex shape
//!   carrying no collection marker, hex over bytes that are not text, a value at the lower
//!   bound of the modelled `@length`, a token this service really issued for one collection
//!   presented to ANOTHER, and a token this service really issued cut short (by one
//!   character, so the encoding itself breaks, and by two, so the encoding survives and the
//!   position under it does not).
//!
//! The control is the same request carrying a token the listing really issued, which must
//! still be honoured: every refusal above is therefore about the token presented and not
//! about the request that carried it.
//!
//! Every case drives real HTTP through the production front door
//! (`crate::datastore_lifecycle`'s harness), so what is asserted is the wire behaviour a
//! `medical-imaging` SDK client sees.

use serde_json::json;

use service_com_amazonaws_medicalimaging_ahigatewayservice::state::INVALID_PAGE_TOKEN_MESSAGE;

use crate::datastore_lifecycle::{Answer, Emulator};
use crate::image_set_copy::seed_image_set;
use crate::image_set_search::search;
use crate::image_set_version_listing::list_versions;
use crate::import_job_listing::list_jobs;
use crate::runtime_pagination_token_diagnostic::runtime_diagnostic;

/// AWS's sentence for a `nextToken` a CONTROL-plane listing did not issue, written out as
/// the literal the wire must carry rather than read off the crate's constant — so a case
/// fails if the constant itself is ever reworded.
const INVALID_TOKEN_SENTENCE: &str =
    "Failed to perform requested operation due to invalid NextToken. Please try again.";

/// A `RoleArn` the import-job submits below use (len 20..2048,
/// `^arn:aws(-[^:]+)?:iam::[0-9]{12}:role/.+$`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/ImportRole";

/// How many records each covered collection holds: two is the smallest number that leaves
/// a record past a one-per-page boundary, so every listing really issues a token.
const RECORDS: u32 = 2;

/// The paginated operations of this service — every operation whose input carries a
/// `nextToken` (`smithy_query(query="digest")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    ListDatastores,
    ListDicomImportJobs,
    ListImageSetVersions,
    SearchImageSets,
}

/// Every listing, so a table spans the operation axis without naming one twice.
const LISTINGS: [Listing; 4] = [
    Listing::ListDatastores,
    Listing::ListDicomImportJobs,
    Listing::ListImageSetVersions,
    Listing::SearchImageSets,
];

impl Listing {
    /// The operation's name as the model spells it — asserted to be ABSENT from the
    /// refusal, never built into a request.
    fn name(self) -> &'static str {
        match self {
            Self::ListDatastores => "ListDatastores",
            Self::ListDicomImportJobs => "ListDICOMImportJobs",
            Self::ListImageSetVersions => "ListImageSetVersions",
            Self::SearchImageSets => "SearchImageSets",
        }
    }

    /// The output member this operation reports its page in, which a refusal must carry
    /// none of.
    fn page_member(self) -> &'static str {
        match self {
            Self::ListDatastores => "datastoreSummaries",
            Self::ListDicomImportJobs => "jobSummaries",
            Self::ListImageSetVersions => "imageSetPropertiesList",
            Self::SearchImageSets => "imageSetsMetadataSummaries",
        }
    }

    /// Whether the model binds this operation to the data plane's own host prefix
    /// (`smithy_query(query="operation")`: `endpoint.hostPrefix` is `runtime-` for the
    /// image-set listings and absent for the control-plane ones) — which is what decides
    /// the words its refusal is stated in.
    fn is_runtime(self) -> bool {
        match self {
            Self::ListDatastores | Self::ListDicomImportJobs => false,
            Self::ListImageSetVersions | Self::SearchImageSets => true,
        }
    }

    /// The refusal this operation must answer `token` with: the control plane's one fixed
    /// sentence, or the runtime plane's diagnostic over the operation asked for and the
    /// schema the token's own bytes spell.
    fn expected_refusal(self, token: &str) -> String {
        if self.is_runtime() {
            return runtime_diagnostic(self.name(), token);
        }
        INVALID_TOKEN_SENTENCE.to_string()
    }
}

/// The seeded world every case runs against: one data store holding [`RECORDS`] import
/// jobs and [`RECORDS`] image sets, the first of which holds [`RECORDS`] versions, plus a
/// second data store so the data-store listing itself has more than one page.
struct Seeded {
    emulator: Emulator,
    datastore_id: String,
    image_set_id: String,
}

impl Seeded {
    /// Call one listing with the query string `query`.
    async fn call(&self, listing: Listing, query: &str) -> Answer {
        match listing {
            Listing::ListDatastores => self.emulator.list_datastores(query).await,
            Listing::ListDicomImportJobs => {
                list_jobs(&self.emulator, &self.datastore_id, query).await
            }
            Listing::ListImageSetVersions => {
                list_versions(&self.emulator, &self.datastore_id, &self.image_set_id, query).await
            }
            Listing::SearchImageSets => {
                search(&self.emulator, &self.datastore_id, None, query).await
            }
        }
    }

    /// The token `listing` mints after serving its first record — a token this service
    /// really issued for that collection.
    async fn issued_token(&self, listing: Listing) -> String {
        let answer = self.call(listing, "maxResults=1").await;
        assert_eq!(
            answer.status,
            200,
            "case {}: expected HTTP 200 from a first page, got {answer:?}",
            listing.name()
        );
        answer
            .field(&["nextToken"])
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {}: expected a nextToken on a page that leaves records behind, got \
                     {answer:?}",
                    listing.name()
                )
            })
            .to_string()
    }
}

/// Seed the world described on [`Seeded`].
async fn seeded() -> Seeded {
    let emulator = Emulator::new();
    let datastore_id = emulator.active_datastore("token.wording", "token-wording").await;
    // A second data store, so `ListDatastores` pages a collection of more than one record.
    emulator
        .active_datastore("token.wording.two", "token-wording-two")
        .await;

    for index in 0..RECORDS {
        let started = emulator
            .start_import_job(
                &datastore_id,
                json!({
                    "clientToken": format!("token-wording-job-{index}"),
                    "dataAccessRoleArn": ROLE_ARN,
                    "inputS3Uri": "s3://imaging-in/",
                    "outputS3Uri": "s3://imaging-out/",
                }),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "seeding import job {index}: expected HTTP 200, got {started:?}"
        );
    }

    let image_set_id = seed_image_set(&emulator, &datastore_id, RECORDS);
    for _ in 1..RECORDS {
        seed_image_set(&emulator, &datastore_id, 1);
    }

    Seeded {
        emulator,
        datastore_id,
        image_set_id,
    }
}

/// One row of the token-form axis: how the case is named, and the value presented.
#[derive(Debug)]
struct TokenCase {
    case: String,
    token: String,
}

/// Every value this suite presents to `listing` as a `nextToken` it did not issue.
///
/// The forms that do not depend on a real token are spelled out; the rest are built by
/// editing, or by borrowing, a token the service really ISSUED — a marker names the
/// collection a position belongs to, so a literal copy of one rots the moment the
/// collection's scope, order or filter changes.
async fn unissued_tokens(seeded: &Seeded, listing: Listing) -> Vec<TokenCase> {
    let mut rows: Vec<TokenCase> = vec![
        TokenCase {
            case: "text that is no token encoding at all".to_string(),
            token: "not-a-real-token".to_string(),
        },
        TokenCase {
            // Base64 of "sim2real-never-issued": the shape another AWS service's cursor
            // takes, which a client may well have saved.
            case: "a base64 cursor of another service".to_string(),
            token: "c2ltMnJlYWwtbmV2ZXItaXNzdWVk".to_string(),
        },
        TokenCase {
            // Hex over "aaaaaaaa": this emulator's own encoding, carrying no marker.
            case: "this emulator's hex shape with no collection marker".to_string(),
            token: "6161616161616161".to_string(),
        },
        TokenCase {
            // Hex over 512 `0xff` bytes, which are no text at all.
            case: "hex over bytes that are not text".to_string(),
            token: "ff".repeat(512),
        },
        TokenCase {
            // `NextToken` is `@length` min 1 (`smithy_query(query="shape",
            // shape="NextToken")`), so one character is the shortest value the model
            // admits at all.
            case: "a single character, the modelled minimum length".to_string(),
            token: "a".to_string(),
        },
    ];

    // A token this service really issued for ANOTHER collection: every other listing's,
    // so the row stands whichever codec that listing's token came out of.
    for other in LISTINGS {
        if other != listing {
            rows.push(TokenCase {
                case: format!("a token {} issued", other.name()),
                token: seeded.issued_token(other).await,
            });
        }
    }

    // This listing's OWN token, cut short: by one character, so the hex encoding itself no
    // longer reads, and by two, so it reads and the position under it does not.
    let issued = seeded.issued_token(listing).await;
    for dropped in [1usize, 2] {
        rows.push(TokenCase {
            case: format!("this listing's own token with {dropped} character(s) dropped"),
            token: issued[..issued.len().saturating_sub(dropped)].to_string(),
        });
    }

    rows
}

/// RULE: a `nextToken` this service cannot read back as a position in the collection the
/// request names is refused with HTTP 400 `ValidationException` worded by the PLANE the
/// listing belongs to — the control plane's one fixed sentence, which echoes nothing of the
/// request, or the runtime plane's diagnostic over the operation asked for and the wrapping
/// schema the token's own bytes spell — and carries no page beside the refusal. Neither
/// wording echoes the token's characters.
///
/// The rows span both axes the rule generalises over: every paginated operation of the
/// service, and every form an unissued value takes (see [`unissued_tokens`]).
#[tokio::test]
async fn an_unissued_next_token_is_refused_in_the_wording_of_its_plane() {
    let seeded = seeded().await;

    for listing in LISTINGS {
        for row in unissued_tokens(&seeded, listing).await {
            let case = format!("{} with {}", listing.name(), row.case);
            let refused = seeded
                .call(listing, &format!("maxResults=1&nextToken={}", row.token))
                .await;

            assert_eq!(
                refused.status, 400,
                "case {case:?}: expected HTTP 400, got {refused:?}"
            );
            assert_eq!(
                refused.error_code, "ValidationException",
                "case {case:?}: expected ValidationException, got {refused:?}"
            );
            let message = refused.string(&["message"]);
            let expected = listing.expected_refusal(&row.token);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
            if listing.is_runtime() {
                // The runtime plane states the operation asked for and no other.
                assert!(
                    message.contains(listing.name()),
                    "case {case:?}: expected the runtime diagnostic to name the operation, got \
                     {message:?}"
                );
            } else {
                assert_eq!(
                    message, INVALID_PAGE_TOKEN_MESSAGE,
                    "case {case:?}: expected the service's own constant to be what the wire \
                     carries, got {message:?}"
                );
                assert!(
                    !message.contains(listing.name()),
                    "case {case:?}: the control plane's refusal must not name the operation, got \
                     {message:?}"
                );
            }
            // A value short enough to be a fragment of any English sentence says nothing
            // about echoing, so this half of the rule is asserted on the distinctive
            // values — the equality above is what pins the short ones.
            if row.token.len() >= 8 {
                assert!(
                    !message.contains(row.token.as_str()),
                    "case {case:?}: the refusal must not echo the token, got {message:?}"
                );
            }
            assert!(
                refused.field(&[listing.page_member()]).is_null(),
                "case {case:?}: expected no page beside the refusal, got {refused:?}"
            );
        }
    }
}

/// RULE (the control for the table above): a `nextToken` the listing itself issued IS a
/// position in that collection, so the same request carrying it is served rather than
/// refused — which is what makes each refusal above about the token presented and not
/// about the request that carried it.
#[tokio::test]
async fn a_token_the_listing_issued_is_still_honoured() {
    let seeded = seeded().await;

    for listing in LISTINGS {
        let token = seeded.issued_token(listing).await;
        let resumed = seeded
            .call(listing, &format!("maxResults=1&nextToken={token}"))
            .await;
        assert_eq!(
            resumed.status,
            200,
            "case {}: expected the listing's own token to be honoured, got {resumed:?}",
            listing.name()
        );
        let page = resumed.field(&[listing.page_member()]);
        assert_eq!(
            page.as_array().map(Vec::len),
            Some(1),
            "case {}: expected the resumed page to serve the record after the boundary, got \
             {resumed:?}",
            listing.name()
        );
    }
}
