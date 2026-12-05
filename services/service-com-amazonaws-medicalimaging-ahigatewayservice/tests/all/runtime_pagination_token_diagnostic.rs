// SPDX-License-Identifier: CC0-1.0

//! How the RUNTIME listings of this service refuse a `nextToken` they cannot read a
//! position out of.
//!
//! RULE: the listings the model binds to the data plane's own host prefix
//! (`smithy_query(query="operation")` reports `endpoint.hostPrefix` `runtime-` for
//! `ListImageSetVersions` and `SearchImageSets`) read a continuation token as a WRAPPED
//! payload, so a value they cannot read back as a position is refused with HTTP 400
//! `ValidationException` whose message states the operation the request was made to and
//! the wrapping schema read out of the caller's own token — the leading 16 bits of the
//! payload its base64 characters spell, read as a SIGNED value, so a payload whose leading
//! bit is set is diagnosed by a negative number. Both variable parts come from the
//! REQUEST: nothing of service state, and none of the token's own characters, appears in
//! the refusal. The listings of the CONTROL plane (`ListDatastores`,
//! `ListDICOMImportJobs`, which the model binds to no host prefix of their own) word the
//! same condition as their own fixed sentence, so the two planes are covered here together
//! and neither sentence is spoken for the other.
//!
//! The suites are TABLES over the axes the rule generalises over:
//!
//! * the SCHEMA the token carries — both bounds of the signed two-byte number
//!   (`-32768` and `32767`), the values either side of zero, and values spanning its
//!   interior on both signs, plus a token whose payload is SHORTER than the schema id and
//!   a token whose payload runs PAST it;
//! * the OPERATION the token is presented to — both runtime listings, each paging a
//!   collection of its own through a token codec of its own, and both control-plane
//!   listings as the contrast.
//!
//! The control is the same request carrying a token the listing really issued, which must
//! still be honoured after the refusal: the refusals are therefore about the token
//! presented and not about the request that carried it.
//!
//! Every case drives real HTTP through the production front door
//! (`crate::datastore_lifecycle`'s harness), so what is asserted is the wire behaviour a
//! `medical-imaging` SDK client sees.

use crate::datastore_lifecycle::{Answer, Emulator};
use crate::image_set_copy::seed_image_set;
use crate::image_set_search::search;
use crate::image_set_version_listing::list_versions;
use crate::import_job_listing::list_jobs;

/// The sentence the CONTROL-plane listings refuse a token they did not issue with, written
/// out as the literal the wire must carry rather than read off the crate's constant — so a
/// case fails if that constant is ever reworded.
const CONTROL_PLANE_SENTENCE: &str =
    "Failed to perform requested operation due to invalid NextToken. Please try again.";

/// How many base64 characters one whole quantum of payload is written in.
const BASE64_QUANTUM: usize = 4;

/// The wrapping schema a token carries, by the rule the runtime refusal states: the leading
/// 16 bits of the payload the token's base64 characters spell, read as a signed value, where
/// a character outside the base64 alphabet carries none of the payload and a payload shorter
/// than the schema id is read with its missing bits unset.
///
/// Written out here over a base64 decoder of its own (`aws_smithy_types::base64`, reading a
/// whole quantum rather than the three characters the schema id spans) instead of calling
/// the crate's own reader, so a case fails if the service's reading of a token ever stops
/// being this one.
pub(crate) fn wrapping_schema(token: &str) -> i16 {
    let mut digits: String = token
        .chars()
        .filter(|character| {
            character.is_ascii_alphanumeric() || *character == '+' || *character == '/'
        })
        .take(BASE64_QUANTUM)
        .collect();
    // `A` is the alphabet's zero sextet, so completing the quantum with it leaves the bits
    // the token does not carry unset.
    while digits.len() < BASE64_QUANTUM {
        digits.push('A');
    }
    let bytes = ::aws_smithy_types::base64::decode(&digits).unwrap_or_else(|error| {
        panic!("case {token:?}: expected base64 digits, got {digits:?} ({error})")
    });
    i16::from_be_bytes([
        bytes.first().copied().unwrap_or_default(),
        bytes.get(1).copied().unwrap_or_default(),
    ])
}

/// The refusal a runtime listing of `operation` must answer `token` with, spelled as the
/// literal the wire must carry.
pub(crate) fn runtime_diagnostic(operation: &str, token: &str) -> String {
    format!(
        "Pagination token exception in operation '{operation}': invalid payload wrapping \
         schema {}",
        wrapping_schema(token)
    )
}

/// A token whose base64 payload carries `bytes` — the form a caller presents a wrapped
/// continuation token in.
fn token_carrying(bytes: &[u8]) -> String {
    ::aws_smithy_types::base64::encode(bytes)
}

/// A token whose payload opens with the two bytes that spell `schema` big-endian, followed
/// by one more byte so the quantum needs no padding.
fn token_of_schema(schema: i16) -> String {
    let [high, low] = schema.to_be_bytes();
    token_carrying(&[high, low, 0x00])
}

/// The schema values one table spans: both bounds of the signed two-byte number the refusal
/// states, the values either side of zero, and values through its interior on both signs
/// — including the one the recorded foreign cursor carries (`29545`) and the one a payload
/// of `0x9E8B` states (`-24949`). A value outside `i16::MIN..=i16::MAX` is not expressible
/// in the 16 bits a schema id spans at all, which is what the payload-runs-past row below
/// covers instead.
const SCHEMAS: [i16; 9] = [i16::MIN, -24_949, -2, -1, 0, 1, 255, 29_545, i16::MAX];

/// The two listings the model binds to the data plane's own host prefix.
#[derive(Debug, Clone, Copy)]
enum RuntimeListing {
    ListImageSetVersions,
    SearchImageSets,
}

/// Both of them, so a table spans the operation axis without naming one twice.
const RUNTIME_LISTINGS: [RuntimeListing; 2] = [
    RuntimeListing::ListImageSetVersions,
    RuntimeListing::SearchImageSets,
];

impl RuntimeListing {
    /// The operation's name as the model spells it — which the refusal must state.
    fn name(self) -> &'static str {
        match self {
            Self::ListImageSetVersions => "ListImageSetVersions",
            Self::SearchImageSets => "SearchImageSets",
        }
    }

    /// The output member this operation reports its page in, which a refusal carries none
    /// of.
    fn page_member(self) -> &'static str {
        match self {
            Self::ListImageSetVersions => "imageSetPropertiesList",
            Self::SearchImageSets => "imageSetsMetadataSummaries",
        }
    }
}

/// The seeded world every case runs against: one `ACTIVE` data store holding two image
/// sets, the first of which holds two versions — the smallest world in which each runtime
/// listing really issues a continuation token.
struct Seeded {
    emulator: Emulator,
    datastore_id: String,
    image_set_id: String,
}

impl Seeded {
    /// Call one runtime listing with the query string `query`.
    async fn call(&self, listing: RuntimeListing, query: &str) -> Answer {
        match listing {
            RuntimeListing::ListImageSetVersions => {
                list_versions(&self.emulator, &self.datastore_id, &self.image_set_id, query).await
            }
            RuntimeListing::SearchImageSets => {
                search(&self.emulator, &self.datastore_id, None, query).await
            }
        }
    }

    /// The token `listing` mints after serving its first record — a token this service
    /// really issued for that collection.
    async fn issued_token(&self, listing: RuntimeListing) -> String {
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
    let datastore_id = emulator
        .active_datastore("runtime.pagination", "runtime-pagination")
        .await;
    let image_set_id = seed_image_set(&emulator, &datastore_id, 2);
    seed_image_set(&emulator, &datastore_id, 1);
    Seeded {
        emulator,
        datastore_id,
        image_set_id,
    }
}

/// One row of the token axis: how the case is named, the value presented, and the schema
/// that value carries BY CONSTRUCTION — so the row's expectation does not depend on any
/// reading of the token.
struct TokenCase {
    case: String,
    token: String,
    schema: i16,
}

/// Every value this suite presents as a `nextToken` no listing issued, with the schema its
/// payload carries.
fn token_cases() -> Vec<TokenCase> {
    let mut rows: Vec<TokenCase> = SCHEMAS
        .iter()
        .map(|schema| TokenCase {
            case: format!("a payload wrapped in schema {schema}"),
            token: token_of_schema(*schema),
            schema: *schema,
        })
        .collect();

    // The schema id's two bytes alone, so the quantum is PADDED: the padding carries no
    // payload and the schema is the same as the unpadded row's.
    rows.push(TokenCase {
        case: "a payload of exactly the two schema bytes, padded".to_string(),
        token: token_carrying(&[0x73, 0x69]),
        schema: 29_545,
    });
    // A payload that runs PAST the schema id: the bytes behind it change nothing the
    // refusal states.
    rows.push(TokenCase {
        case: "a payload running past the two schema bytes".to_string(),
        token: token_carrying(&[0x73, 0x69, 0xff, 0x01, 0x02, 0x03]),
        schema: 29_545,
    });
    // A payload SHORTER than the schema id: the bits it does not carry are unset. One row
    // per sign, since an unset low byte leaves the sign to the high one: `0x7300` is
    // 29440 and `0x9E00` is -25088.
    rows.push(TokenCase {
        case: "a positive payload of one byte, short of the schema id".to_string(),
        token: token_carrying(&[0x73]),
        schema: 29_440,
    });
    rows.push(TokenCase {
        case: "a negative payload of one byte, short of the schema id".to_string(),
        token: token_carrying(&[0x9e]),
        schema: -25_088,
    });
    // `NextToken` is `@length` min 1 (`smithy_query(query="shape",shape="NextToken")`), so
    // one character is the shortest value the model admits: `a` is the alphabet's index 26
    // (`011010`), which spells `0b0110_1000` with the rest of the payload unset — 26624.
    rows.push(TokenCase {
        case: "a single character, the modelled minimum length".to_string(),
        token: "a".to_string(),
        schema: 26_624,
    });
    // The cursor shape another service's paginator hands out, which a client may well have
    // saved: base64 of "sim2real-never-issued", whose payload opens `s` `i` — 29545.
    rows.push(TokenCase {
        case: "a base64 cursor of another service".to_string(),
        token: "c2ltMnJlYWwtbmV2ZXItaXNzdWVk".to_string(),
        schema: 29_545,
    });
    // Text that is no token encoding at all. `n`, `o` and `t` are the alphabet's indices
    // 39, 40 and 45, so the payload under them opens `0b1001_1110 0b1000_1011` — leading
    // bit set, so -24949; the `-` carries no payload bits.
    rows.push(TokenCase {
        case: "text that is no token encoding at all".to_string(),
        token: "not-a-real-token".to_string(),
        schema: -24_949,
    });

    rows
}

/// RULE: a runtime listing refuses a `nextToken` it cannot read a position out of with
/// HTTP 400 `ValidationException` stating the operation the request was made to and the
/// wrapping schema the caller's own token carries — the leading 16 bits of its base64
/// payload, read as a signed value — and carries no page beside the refusal.
///
/// The rows span the schema axis (both bounds of the signed number, the values either side
/// of zero, its interior on both signs, a payload shorter than the schema id and one
/// running past it) and the operation axis (both runtime listings).
#[tokio::test]
async fn a_runtime_listing_states_the_operation_and_the_schema_the_token_carries() {
    let seeded = seeded().await;

    for listing in RUNTIME_LISTINGS {
        for row in token_cases() {
            let case = format!("{} with {}", listing.name(), row.case);
            assert_eq!(
                wrapping_schema(&row.token),
                row.schema,
                "case {case:?}: expected the token {:?} to carry schema {}, read {}",
                row.token,
                row.schema,
                wrapping_schema(&row.token)
            );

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
            let expected = format!(
                "Pagination token exception in operation '{}': invalid payload wrapping schema {}",
                listing.name(),
                row.schema
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
            assert_eq!(
                message,
                runtime_diagnostic(listing.name(), &row.token),
                "case {case:?}: expected the diagnostic the rule states of this token, got \
                 {message:?}"
            );
            assert!(
                refused.field(&[listing.page_member()]).is_null(),
                "case {case:?}: expected no page beside the refusal, got {refused:?}"
            );
        }
    }
}

/// RULE: the schema a runtime refusal states is read from the token the caller supplied and
/// from nothing else, so a token one runtime listing really ISSUED is refused by the OTHER
/// with the schema its own bytes spell — and the listing that issued it still honours it,
/// which is what makes the refusal about the token presented rather than about the request
/// that carried it.
#[tokio::test]
async fn an_issued_token_is_refused_elsewhere_and_still_honoured_where_it_was_minted() {
    let seeded = seeded().await;

    for listing in RUNTIME_LISTINGS {
        let token = seeded.issued_token(listing).await;

        for other in RUNTIME_LISTINGS {
            let case = format!("{} with a token {} issued", other.name(), listing.name());
            let answer = seeded
                .call(other, &format!("maxResults=1&nextToken={token}"))
                .await;

            if other.name() == listing.name() {
                // The control: the listing that minted the token resumes its walk.
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected the listing's own token to be honoured, got \
                     {answer:?}"
                );
                assert_eq!(
                    answer.field(&[other.page_member()]).as_array().map(Vec::len),
                    Some(1),
                    "case {case:?}: expected the record after the boundary, got {answer:?}"
                );
                continue;
            }

            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {answer:?}"
            );
            assert_eq!(
                answer.error_code, "ValidationException",
                "case {case:?}: expected ValidationException, got {answer:?}"
            );
            let message = answer.string(&["message"]);
            assert_eq!(
                message,
                runtime_diagnostic(other.name(), &token),
                "case {case:?}: expected the diagnostic to name the operation asked for and \
                 the schema this token carries, got {message:?}"
            );
            assert!(
                !message.contains(token.as_str()),
                "case {case:?}: the refusal must not echo the token, got {message:?}"
            );
            assert!(
                !message.contains(listing.name()),
                "case {case:?}: the refusal must name the operation asked for and no other, \
                 got {message:?}"
            );
        }
    }
}

/// RULE (the contrast): the CONTROL-plane listings word the same condition as their own
/// fixed sentence, which states neither the operation asked for nor any reading of the
/// token — so the plane a listing belongs to decides the wording, and a token refused by
/// both planes is refused in two different texts.
#[tokio::test]
async fn a_control_plane_listing_refuses_the_same_token_in_its_own_sentence() {
    let seeded = seeded().await;

    for row in token_cases() {
        for (operation, answer) in [
            (
                "ListDatastores",
                seeded
                    .emulator
                    .list_datastores(&format!("maxResults=1&nextToken={}", row.token))
                    .await,
            ),
            (
                "ListDICOMImportJobs",
                list_jobs(
                    &seeded.emulator,
                    &seeded.datastore_id,
                    &format!("maxResults=1&nextToken={}", row.token),
                )
                .await,
            ),
        ] {
            let case = format!("{operation} with {}", row.case);
            assert_eq!(
                answer.status, 400,
                "case {case:?}: expected HTTP 400, got {answer:?}"
            );
            assert_eq!(
                answer.error_code, "ValidationException",
                "case {case:?}: expected ValidationException, got {answer:?}"
            );
            let message = answer.string(&["message"]);
            assert_eq!(
                message, CONTROL_PLANE_SENTENCE,
                "case {case:?}: expected the control plane's fixed sentence, got {message:?}"
            );
            assert!(
                !message.contains(operation),
                "case {case:?}: the control plane's sentence must not name the operation, got \
                 {message:?}"
            );
            assert!(
                !message.contains(&row.schema.to_string()),
                "case {case:?}: the control plane's sentence must state no wrapping schema, \
                 got {message:?}"
            );
        }
    }
}
