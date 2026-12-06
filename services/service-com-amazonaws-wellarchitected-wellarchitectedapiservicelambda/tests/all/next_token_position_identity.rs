// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for ONE rule about the `NextToken` every paginated read of this
//! service hands out: a token is a FUNCTION of the enumeration position it names.
//!
//! `NextToken` is documented only as "The token to use to retrieve the next set of results"
//! and constrained only by `@pattern(^[A-Za-z0-9+\/=_-]+$)`
//! (`smithy_query(query="shape", shape="NextToken")`), so its bytes are the server's to
//! choose — but a CONTINUATION token names a position in an enumeration, and that is what a
//! client does with it: it caches one to resume a walk later, it compares the token this
//! page carried with the one the last page carried to tell the two apart, and it replays a
//! call it recorded. So the rules pinned here:
//!
//! 1. One position is ONE token: the same read, asked for the same page of the same
//!    selection, hands out a byte-identical `NextToken` however often it is asked, and two
//!    different positions are two different tokens. Every token satisfies the modelled
//!    pattern.
//! 2. A position is the same token in ANOTHER instance of the service, and a token one
//!    instance minted opens in the other: a token is not scoped to the run that minted it,
//!    so a caller that kept one across a restart of the emulator resumes with it instead of
//!    being told it cannot be parsed.
//! 3. The token still resumes: following the tokens enumerates every item of the selection
//!    exactly once, in the order one full page reports them.
//!
//! The rows differ along what the rule generalises over: WHICH paginated read issues the
//! token and therefore what kind of position is inside it — a lens catalog key, a
//! `QuestionId` of a lens review, a `MilestoneNumber` (a NUMBER-valued cursor), a minted
//! `WorkloadId` and a `ProfileArn` — and whether the paging members travel in the query
//! string or in the request body. Rule 2 is pinned over the reads whose positions are the
//! same in any instance (a published catalog, a lens's questions, a milestone's number);
//! for the two reads whose positions are ids one instance minted, two instances enumerate
//! two different sets of positions, so there is no shared position to compare and the row
//! is covered by rules 1 and 3 instead.
//!
//! Requests go through the real `MultiServiceRouter`, so routing, restJson1
//! (de)serialization, boundary constraint validation and the handler all run as they do in
//! production. The HTTP client and the resource builders are the shared
//! `super::workload_harness`; the per-operation `MaxResults` and refusal tables each
//! operation's own suite pins are untouched.

use serde_json::{json, Value};

use service_com_amazonaws_wellarchitected_wellarchitectedapiservicelambda::state;

use super::workload_harness::{
    created_id, created_profile, encode_path_segment, minimal_create, Answer, Client,
};

/// The page size every read under test is driven at: one item a page, so a selection
/// holding more than one item leaves items behind the first page and a token with them.
const ONE_PER_PAGE: usize = 1;

/// How many items each collection a test seeds holds: more than one page's worth at
/// [`ONE_PER_PAGE`], so the walk takes several pages.
const ITEM_COUNT: usize = 3;

/// A page size that holds the whole of every selection under test: the modelled
/// `@range(min: 1, max: 50)` maximum, which is also what a request omitting `MaxResults`
/// asks for.
const WHOLE_PAGE: usize = 50;

/// The AWS-official lens every answer read under test is taken against — the lens a
/// workload reviews by default — and the pillar the read is narrowed to.
const FRAMEWORK_LENS: &str = "wellarchitected";
const FRAMEWORK_PILLAR: &str = "costOptimization";

/// One paginated read under test: which operation, and what kind of position its cursor
/// names.
#[derive(Clone, Copy, Debug)]
enum Read {
    /// `ListLenses`: the cursor is a lens catalog key, over the catalog this emulator
    /// publishes, so every instance enumerates the same positions.
    Lenses,
    /// `ListAnswers`: the cursor is a `QuestionId` of the lens under review, which is the
    /// lens's own content, so every instance enumerates the same positions.
    Answers,
    /// `ListMilestones`: the cursor is a `MilestoneNumber` — a NUMBER-valued cursor —
    /// and a workload's milestones are numbered from one, so every instance enumerates the
    /// same positions.
    Milestones,
    /// `ListWorkloads`: the cursor is a `WorkloadId` the instance minted, and the paging
    /// members travel in the request BODY.
    Workloads,
    /// `ListProfiles`: the cursor is a `ProfileArn` the instance minted.
    Profiles,
}

/// Every read under test, in the order the tests below walk them.
const READS: [Read; 5] = [
    Read::Lenses,
    Read::Answers,
    Read::Milestones,
    Read::Workloads,
    Read::Profiles,
];

impl Read {
    /// The operation this read sends, for the case label of a failing assertion.
    fn operation(self) -> &'static str {
        match self {
            Read::Lenses => "ListLenses",
            Read::Answers => "ListAnswers",
            Read::Milestones => "ListMilestones",
            Read::Workloads => "ListWorkloads",
            Read::Profiles => "ListProfiles",
        }
    }

    /// The list member the read reports its page in.
    fn page_member(self) -> &'static str {
        match self {
            Read::Lenses => "LensSummaries",
            Read::Answers => "AnswerSummaries",
            Read::Milestones => "MilestoneSummaries",
            Read::Workloads => "WorkloadSummaries",
            Read::Profiles => "ProfileSummaries",
        }
    }

    /// The member that identifies one reported item, which is also what the read orders
    /// and resumes its pages by.
    fn id_member(self) -> &'static str {
        match self {
            Read::Lenses => "LensAlias",
            Read::Answers => "QuestionId",
            Read::Milestones => "MilestoneNumber",
            Read::Workloads => "WorkloadId",
            Read::Profiles => "ProfileArn",
        }
    }

    /// Whether two instances of this service enumerate the SAME positions for this read:
    /// true where the positions are published content (a lens catalog, a lens's questions)
    /// or are numbered by the service (a milestone), false where each position is an id one
    /// instance minted.
    fn positions_are_instance_independent(self) -> bool {
        match self {
            Read::Lenses | Read::Answers | Read::Milestones => true,
            Read::Workloads | Read::Profiles => false,
        }
    }

    /// A fresh instance of the service holding what this read enumerates: one engine, one
    /// mounted service, seeded over HTTP.
    async fn open(self) -> (Client, Scope) {
        let client = Client::new();
        let scope = match self {
            Read::Lenses => Scope::None,
            Read::Answers => Scope::Workload(host_workload(&client).await),
            Read::Milestones => {
                let workload_id = host_workload(&client).await;
                for number in 1..=ITEM_COUNT {
                    let answer = client
                        .send(
                            "POST",
                            &format!("/workloads/{workload_id}/milestones"),
                            Some(json!({
                                "MilestoneName": format!("position-identity-{number}"),
                                "ClientRequestToken": format!("tok-milestone-{number}"),
                            })),
                        )
                        .await;
                    assert_eq!(
                        answer.status, 200,
                        "case \"ListMilestones/seed-{number}\": expected CreateMilestone 200, \
                         got {answer:?}"
                    );
                }
                Scope::Workload(workload_id)
            }
            Read::Workloads => {
                for index in 0..ITEM_COUNT {
                    let answer = client
                        .create(minimal_create(
                            &format!("position-identity-{index}"),
                            &format!("tok-position-identity-{index}"),
                        ))
                        .await;
                    created_id(&answer, &format!("workload-{index}"));
                }
                Scope::None
            }
            Read::Profiles => {
                for index in 0..ITEM_COUNT {
                    created_profile(&client, &format!("position-identity-{index}")).await;
                }
                Scope::None
            }
        };
        (client, scope)
    }

    /// The read itself, at `page_size` items a page and resuming from `token` when one is
    /// given. Each operation's own wire form: the three `GET` reads bind their paging
    /// members to the query string, the two `POST` reads carry them in the body.
    async fn list(
        self,
        client: &Client,
        scope: &Scope,
        page_size: usize,
        token: Option<&str>,
    ) -> Answer {
        let query = match token {
            Some(token) => format!(
                "MaxResults={page_size}&NextToken={}",
                encode_path_segment(token)
            ),
            None => format!("MaxResults={page_size}"),
        };
        let mut body = json!({ "MaxResults": page_size });
        if let Some(token) = token {
            body["NextToken"] = json!(token);
        }
        match self {
            Read::Lenses => client.send("GET", &format!("/lenses?{query}"), None).await,
            Read::Answers => {
                client
                    .send(
                        "GET",
                        &format!(
                            "/workloads/{}/lensReviews/{FRAMEWORK_LENS}/answers\
                             ?PillarId={FRAMEWORK_PILLAR}&{query}",
                            encode_path_segment(scope.workload_id())
                        ),
                        None,
                    )
                    .await
            }
            Read::Milestones => {
                client
                    .send(
                        "POST",
                        &format!(
                            "/workloads/{}/milestonesSummaries",
                            encode_path_segment(scope.workload_id())
                        ),
                        Some(body),
                    )
                    .await
            }
            Read::Workloads => client.list(body).await,
            Read::Profiles => client.list_profiles(&query).await,
        }
    }
}

/// What a read is taken against, where it is taken against anything: the workload whose
/// lens review or milestones the read pages over.
enum Scope {
    None,
    Workload(String),
}

impl Scope {
    /// The workload the read is scoped to.
    fn workload_id(&self) -> &str {
        match self {
            Scope::None => "",
            Scope::Workload(workload_id) => workload_id,
        }
    }
}

/// A workload reviewing the AWS-official framework lens, for the reads taken against one.
async fn host_workload(client: &Client) -> String {
    created_id(
        &client
            .create(minimal_create(
                "position-identity-host",
                "tok-position-identity-host",
            ))
            .await,
        "position-identity-host",
    )
}

/// One page: the ids it reported, in order, and the `NextToken` it answered with.
async fn page_of(
    client: &Client,
    read: Read,
    scope: &Scope,
    page_size: usize,
    token: Option<&str>,
    case: &str,
) -> (Vec<String>, Option<String>) {
    let answer = read.list(client, scope, page_size, token).await;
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
                .unwrap_or(&Value::Null)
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

/// Whether `token` satisfies the modelled `NextToken` pattern `^[A-Za-z0-9+/=_-]+$`.
fn is_modelled_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
}

/// Rules 1 and 3, over every read under test.
#[tokio::test]
async fn one_position_is_one_token_and_it_still_resumes() {
    for read in READS {
        let operation = read.operation();
        let (client, scope) = read.open().await;

        // What one full page reports, which is what the walk below has to enumerate.
        let whole = format!("{operation}/whole-collection");
        let (expected, whole_token) =
            page_of(&client, read, &scope, WHOLE_PAGE, None, &whole).await;
        assert!(
            expected.len() >= ITEM_COUNT,
            "case {whole:?}: expected at least {ITEM_COUNT} item(s) to page over, got {expected:?}"
        );
        assert_eq!(
            whole_token, None,
            "case {whole:?}: a page holding every item carries no NextToken, got {whole_token:?}"
        );

        // Rule 1: the same request, twice, is the same page and the same token.
        let first = format!("{operation}/first-page");
        let (mut walked, token) =
            page_of(&client, read, &scope, ONE_PER_PAGE, None, &first).await;
        let issued = token.unwrap_or_else(|| {
            panic!("case {first:?}: a page with items left behind must carry a NextToken")
        });
        assert!(
            is_modelled_token(&issued),
            "case {first:?}: a NextToken must satisfy ^[A-Za-z0-9+/=_-]+$, got {issued:?}"
        );
        let again = format!("{operation}/same-position-again");
        let (ids_again, token_again) =
            page_of(&client, read, &scope, ONE_PER_PAGE, None, &again).await;
        assert_eq!(
            ids_again, walked,
            "case {again:?}: the same read must report the same page, got {ids_again:?}"
        );
        assert_eq!(
            token_again.as_deref(),
            Some(issued.as_str()),
            "case {again:?}: one position must be one token, got {token_again:?} \
             where {issued:?} was handed out"
        );

        // Rules 1 and 3: every later page carries a token of its own — a different
        // position is a different token — and following them enumerates the selection
        // exactly once.
        let walk = format!("{operation}/walk");
        let mut tokens = vec![issued.clone()];
        let mut next_token = Some(issued);
        let mut pages = 1usize;
        while let Some(token) = next_token {
            pages += 1;
            assert!(
                pages <= expected.len() + 1,
                "case {walk:?}: paging must terminate, walked {walked:?}"
            );
            let (ids, following) =
                page_of(&client, read, &scope, ONE_PER_PAGE, Some(&token), &walk).await;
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
            if let Some(following) = &following {
                assert!(
                    is_modelled_token(following),
                    "case {walk:?}: a NextToken must satisfy ^[A-Za-z0-9+/=_-]+$, \
                     got {following:?}"
                );
                assert!(
                    !tokens.contains(following),
                    "case {walk:?}: page {pages} names another position, so its token must \
                     differ from the earlier {tokens:?}, got {following:?}"
                );
                tokens.push(following.clone());
            }
            next_token = following;
        }
        assert_eq!(
            walked, expected,
            "case {walk:?}: following the issued tokens must enumerate the whole page, in order"
        );
    }
}

/// Rule 2, over every read whose positions are the same in any instance of this service.
#[tokio::test]
async fn a_position_is_the_same_token_in_another_instance() {
    for read in READS {
        if !read.positions_are_instance_independent() {
            continue;
        }
        let operation = read.operation();
        let (minting, minting_scope) = read.open().await;
        let (resuming, resuming_scope) = read.open().await;

        let minted = format!("{operation}/minted-here");
        let (served, token) =
            page_of(&minting, read, &minting_scope, ONE_PER_PAGE, None, &minted).await;
        let issued = token.unwrap_or_else(|| {
            panic!("case {minted:?}: a page with items left behind must carry a NextToken")
        });

        // The other instance's own first page names the same position, so it is the same
        // token: a token is a function of the position, not of the run that minted it.
        let elsewhere = format!("{operation}/minted-in-another-instance");
        let (served_elsewhere, token_elsewhere) = page_of(
            &resuming,
            read,
            &resuming_scope,
            ONE_PER_PAGE,
            None,
            &elsewhere,
        )
        .await;
        assert_eq!(
            served_elsewhere, served,
            "case {elsewhere:?}: another instance must enumerate the same positions, \
             got {served_elsewhere:?} where {served:?} was served"
        );
        assert_eq!(
            token_elsewhere.as_deref(),
            Some(issued.as_str()),
            "case {elsewhere:?}: one position must be one token in every instance, \
             got {token_elsewhere:?} where {issued:?} was handed out"
        );

        // And the token one instance handed out resumes the enumeration in the other —
        // what a caller holding a token across a restart of the emulator does with it.
        let resumed = format!("{operation}/resumed-in-another-instance");
        let (here, _) = page_of(
            &minting,
            read,
            &minting_scope,
            ONE_PER_PAGE,
            Some(&issued),
            &resumed,
        )
        .await;
        let (there, _) = page_of(
            &resuming,
            read,
            &resuming_scope,
            ONE_PER_PAGE,
            Some(&issued),
            &resumed,
        )
        .await;
        assert_eq!(
            there, here,
            "case {resumed:?}: a token must resume the same position in another instance, \
             got {there:?} where {here:?} was served"
        );
    }
}

/// Rule 1 at the service's own shared encoders, over a table of the cursor kinds this
/// service pages by: a token is a function of the position, so encoding one position twice
/// is one value and two positions are two values.
///
/// Rows are the cursor kinds the paginated reads of this service carry — a 32-hex
/// `WorkloadId`, a `ShareId`, a `QuestionId`, a lens catalog key
/// (`state::lens_catalog_key`), a `ProfileArn` and a `MilestoneNumber`, the one
/// number-valued cursor — so the rule is pinned over string, ARN and numeric positions
/// rather than over the one read that filed it.
#[test]
fn the_shared_cursor_encoders_are_functions_of_their_position() {
    let rows: Vec<(&str, String, String, String)> = vec![
        (
            "ListWorkloads/WorkloadId",
            state::encode_next_token("0123456789abcdef0123456789abcdef"),
            state::encode_next_token("0123456789abcdef0123456789abcdef"),
            state::encode_next_token("fedcba9876543210fedcba9876543210"),
        ),
        (
            "ListWorkloadShares/ShareId",
            state::encode_share_next_token("0123456789abcdef0123456789abcdef"),
            state::encode_share_next_token("0123456789abcdef0123456789abcdef"),
            state::encode_share_next_token("fedcba9876543210fedcba9876543210"),
        ),
        (
            "ListAnswers/QuestionId",
            state::encode_question_token("cloud-financial-management"),
            state::encode_question_token("cloud-financial-management"),
            state::encode_question_token("expenditure-and-usage-awareness"),
        ),
        (
            "ListLenses/catalog key",
            state::encode_lens_next_token(&state::lens_catalog_key(
                state::LENS_TYPE_AWS_OFFICIAL,
                FRAMEWORK_LENS,
            )),
            state::encode_lens_next_token(&state::lens_catalog_key(
                state::LENS_TYPE_AWS_OFFICIAL,
                FRAMEWORK_LENS,
            )),
            state::encode_lens_next_token(&state::lens_catalog_key(
                state::LENS_TYPE_AWS_OFFICIAL,
                "serverless",
            )),
        ),
        (
            "ListProfiles/ProfileArn",
            state::encode_profile_next_token(
                "arn:aws:wellarchitected:us-west-2:000000000000:profile/one",
            ),
            state::encode_profile_next_token(
                "arn:aws:wellarchitected:us-west-2:000000000000:profile/one",
            ),
            state::encode_profile_next_token(
                "arn:aws:wellarchitected:us-west-2:000000000000:profile/two",
            ),
        ),
        (
            "ListMilestones/MilestoneNumber",
            state::encode_milestone_next_token(1),
            state::encode_milestone_next_token(1),
            state::encode_milestone_next_token(2),
        ),
    ];

    for (case, minted, minted_again, other_position) in rows {
        assert!(
            is_modelled_token(&minted),
            "case {case:?}: a NextToken must satisfy ^[A-Za-z0-9+/=_-]+$, got {minted:?}"
        );
        assert_eq!(
            minted_again, minted,
            "case {case:?}: one position must be one token, got {minted_again:?} and {minted:?}"
        );
        assert_ne!(
            other_position, minted,
            "case {case:?}: two positions must be two tokens, got {other_position:?} twice"
        );
    }
}
