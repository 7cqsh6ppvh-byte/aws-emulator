// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ONE rule about the `NextToken` a paginated read of this
//! service hands back: it is an OPAQUE value the service minted, not an encoding of the
//! resume point it stands for.
//!
//! `NextToken` is documented as "The token to use to retrieve the next set of results",
//! constrained only by `@pattern(^[A-Za-z0-9+\/=_-]+$)`
//! (`smithy_query(query="shape", shape="NextToken")`); the model gives its content no
//! syntax at all, because a client does not read a token — it hands the value back. So the
//! rules pinned here:
//!
//! 1. The token satisfies the modelled pattern, and it DISCLOSES NOTHING: the resume key
//!    the next page continues from — a lens catalog key, a `QuestionId`, a `WorkloadId`, a
//!    `ProfileArn` — appears in it in no readable form, neither as itself nor hex-encoded
//!    nor base64-encoded in either alphabet, so a client that inspects, logs or stores a
//!    token learns nothing about the server's bookkeeping from it.
//! 2. Two mints of the SAME resume point are the SAME token: a continuation token names a
//!    position in an enumeration, so the value is a function of that position — what the
//!    sibling `super::next_token_position_identity` pins over the reads and the cursor
//!    kinds of this service, and what rule 1 holds without here: a resume key sealed is
//!    not a resume key a reader of the token can see.
//! 3. The token still resumes: the page it fetches starts strictly after the item the page
//!    that issued it ended on, and following the tokens enumerates every item exactly once.
//!
//! The rows differ along what the rule generalises over: WHICH paginated read issued the
//! token, and therefore what kind of resume key is inside it — four reads whose cursors are
//! a lens catalog key, a `QuestionId` of a lens review, a `WorkloadId` and a `ProfileArn`,
//! two of them binding the token to the query string and one to the request body.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, boundary constraint validation and the handler all run as they do in
//! production. The HTTP client and the resource builders are the shared
//! `super::workload_harness`.

use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use base64::Engine as _;
use serde_json::{json, Value};

use super::workload_harness::{
    created_id, created_profile, encode_path_segment, minimal_create, Answer, Client,
};

/// The page size every read under test is driven at: one item a page, so a collection
/// holding more than one item hands back a token with items left behind it.
const ONE_PER_PAGE: usize = 1;

/// How many items each collection under test holds at least, so the walk takes more than
/// one page.
const ITEM_COUNT: usize = 3;

/// The framework lens every answer read under test is taken against — the lens a workload
/// reviews by default — and the pillar the read is narrowed to, so that one page of the
/// modelled maximum holds the whole selection (the lens asks more questions than a page
/// can carry).
const FRAMEWORK_LENS: &str = "wellarchitected";
const FRAMEWORK_PILLAR: &str = "costOptimization";

/// One paginated read under test: the operation, and whatever its pages are listed from.
enum Read {
    Lenses,
    Answers(String),
    Workloads,
    Profiles,
}

impl Read {
    /// The list member the read reports its page in.
    fn page_member(&self) -> &'static str {
        match self {
            Read::Lenses => "LensSummaries",
            Read::Answers(_) => "AnswerSummaries",
            Read::Workloads => "WorkloadSummaries",
            Read::Profiles => "ProfileSummaries",
        }
    }

    /// The member that identifies one reported item, which is also what the read orders
    /// and resumes its pages by — the resume key the token must not restate.
    fn id_member(&self) -> &'static str {
        match self {
            Read::Lenses => "LensAlias",
            Read::Answers(_) => "QuestionId",
            Read::Workloads => "WorkloadId",
            Read::Profiles => "ProfileArn",
        }
    }

    /// The read itself, at `page_size` items a page and resuming from `token` when one is
    /// given. Each operation's own wire form: the three `GET` reads bind their paging
    /// members to the query string, `ListWorkloads` carries them in the body.
    async fn list(&self, client: &Client, page_size: usize, token: Option<&str>) -> Answer {
        let query = match token {
            Some(token) => format!("MaxResults={page_size}&NextToken={token}"),
            None => format!("MaxResults={page_size}"),
        };
        match self {
            Read::Lenses => client.send("GET", &format!("/lenses?{query}"), None).await,
            Read::Answers(workload_id) => {
                client
                    .send(
                        "GET",
                        &format!(
                            "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers\
                             ?PillarId={FRAMEWORK_PILLAR}&{query}",
                            encode_path_segment(workload_id)
                        ),
                        None,
                    )
                    .await
            }
            Read::Workloads => {
                let mut body = json!({ "MaxResults": page_size });
                if let Some(token) = token {
                    body["NextToken"] = json!(token);
                }
                client.list(body).await
            }
            Read::Profiles => client.list_profiles(&query).await,
        }
    }
}

/// One page: the ids it reported, in order, and the `NextToken` it answered with.
async fn page_of(
    client: &Client,
    read: &Read,
    page_size: usize,
    token: Option<&str>,
    case: &str,
) -> (Vec<String>, Option<String>) {
    let answer = read.list(client, page_size, token).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected HTTP 200, got {answer:?}"
    );
    let page = answer
        .body
        .get(read.page_member())
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the read must report {}, got {answer:?}",
                read.page_member()
            )
        });
    let ids = page
        .iter()
        .map(|item| {
            item.get(read.id_member())
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let next_token = answer
        .body
        .get("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string);
    (ids, next_token)
}

/// Every readable form of `key` a token must NOT carry: the key itself, and the encodings
/// a server that wrote its cursor in the clear would have handed out — hex, and base64 over
/// each of the two alphabets, of both the bare key and a one-member cursor document naming
/// it. Answers (what a failing assertion calls the form, the text the token must not hold).
fn readable_forms_of(key: &str) -> Vec<(&'static str, String)> {
    // A cursor document the way a cleartext cursor would spell it: the resume key under a
    // short member name, which is what the readable form of such a token decodes to.
    let document = format!("{{\"k\":\"{key}\"}}");
    vec![
        ("the key itself", key.to_string()),
        ("the key hex-encoded", hex::encode(key)),
        ("the key base64-encoded", URL_SAFE.encode(key)),
        (
            "the key base64-encoded in the standard alphabet",
            STANDARD.encode(key),
        ),
        ("a cursor document hex-encoded", hex::encode(&document)),
        (
            "a cursor document base64-encoded",
            URL_SAFE.encode(&document),
        ),
    ]
}

/// The reads under test, each over a collection holding more than one page's worth.
async fn reads() -> Vec<(&'static str, Client, Read)> {
    let lens_client = Client::new();

    let answer_client = Client::new();
    let workload_id = created_id(
        &answer_client
            .create(minimal_create("opaque-cursor-host", "tok-opaque-host"))
            .await,
        "answer-host",
    );

    let workload_client = Client::new();
    for index in 0..ITEM_COUNT {
        let answer = workload_client
            .create(minimal_create(
                &format!("opaque-cursor-{index}"),
                &format!("tok-opaque-cursor-{index}"),
            ))
            .await;
        created_id(&answer, &format!("workload-{index}"));
    }

    let profile_client = Client::new();
    for index in 0..ITEM_COUNT {
        created_profile(&profile_client, &format!("opaque-cursor-{index}")).await;
    }

    vec![
        ("ListLenses", lens_client, Read::Lenses),
        ("ListAnswers", answer_client, Read::Answers(workload_id)),
        ("ListWorkloads", workload_client, Read::Workloads),
        ("ListProfiles", profile_client, Read::Profiles),
    ]
}

/// Rules 1, 2 and 3, over every read under test.
#[tokio::test]
async fn a_paging_token_is_opaque_and_still_resumes_the_page() {
    for (operation, client, read) in reads().await {
        // What one full page reports, which is what the walk below has to enumerate.
        let whole = format!("{operation}/whole-collection");
        let (expected, whole_token) = page_of(&client, &read, 50, None, &whole).await;
        assert!(
            expected.len() >= ITEM_COUNT,
            "case {whole:?}: expected at least {ITEM_COUNT} item(s) to page over, got {expected:?}"
        );
        assert_eq!(
            whole_token, None,
            "case {whole:?}: a page holding every item carries no NextToken, got {whole_token:?}"
        );

        let first = format!("{operation}/first-page");
        let (mut walked, token) = page_of(&client, &read, ONE_PER_PAGE, None, &first).await;
        let issued = token.unwrap_or_else(|| {
            panic!("case {first:?}: a page with items left behind must carry a NextToken")
        });
        let resume_key = walked
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("case {first:?}: the first page must report an item"));

        // Rule 1: the token is of the modelled form, and the resume key is in it in no
        // readable form.
        assert!(
            !issued.is_empty()
                && issued
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-')),
            "case {first:?}: a NextToken must satisfy ^[A-Za-z0-9+/=_-]+$, got {issued:?}"
        );
        for (form, readable) in readable_forms_of(&resume_key) {
            let case = format!("{operation}/{form}");
            assert!(
                !issued.contains(&readable),
                "case {case:?}: the token must not restate the resume key {resume_key:?}, \
                 got {issued:?} holding {readable:?}"
            );
        }

        // Rule 2: the same resume point minted again is the same token.
        let again = format!("{operation}/minted-again");
        let (ids, token_again) = page_of(&client, &read, ONE_PER_PAGE, None, &again).await;
        assert_eq!(
            ids, walked,
            "case {again:?}: the same read must report the same page, got {ids:?}"
        );
        let issued_again = token_again.unwrap_or_else(|| {
            panic!("case {again:?}: a page with items left behind must carry a NextToken")
        });
        assert_eq!(
            issued_again, issued,
            "case {again:?}: two mints of one resume point must be the same token"
        );

        // Rule 3: either token resumes the enumeration, and following them reports every
        // item exactly once.
        let walk = format!("{operation}/walk");
        let mut next_token = Some(issued_again);
        let mut pages = 1usize;
        while let Some(token) = next_token {
            pages += 1;
            assert!(
                pages <= expected.len() + 1,
                "case {walk:?}: paging must terminate, walked {walked:?}"
            );
            let (ids, following) =
                page_of(&client, &read, ONE_PER_PAGE, Some(&token), &walk).await;
            assert_eq!(
                ids.len(),
                ONE_PER_PAGE.min(expected.len() - walked.len()),
                "case {walk:?}: page {pages} must hold one item while items remain, got {ids:?}"
            );
            assert!(
                ids.iter().all(|id| !walked.contains(id)),
                "case {walk:?}: a resumed page must start past what was served, got {ids:?} \
                 after {walked:?}"
            );
            walked.extend(ids);
            next_token = following;
        }
        assert_eq!(
            walked, expected,
            "case {walk:?}: following the issued tokens must enumerate the whole page, in order"
        );
    }
}
