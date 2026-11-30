// SPDX-License-Identifier: CC0-1.0

//! One wording per half of the per-resource tag quota, over every surface that can reach it.
//!
//! The rule under test, one sentence: **a call refused on the per-resource tag quota is
//! answered with HTTP 400 `TooManyTagsException` carrying a FIXED sentence stating the
//! per-resource tag maximum and nothing of the request, the same sentence whichever surface
//! carried the tags (a create's own `tags` list or a tagging call's merge into what the
//! resource holds) and whichever resource family they were carried for, chosen by the HALF
//! of the quota the call crossed** — what a REQUEST may carry when its own list is longer
//! than a resource may hold, and what a RESOURCE may hold when only the resultant set (the
//! keys the resource already carries together with the ones the call brings) is longer. The
//! error shape states the quota as one rule over both halves ("The request contains more
//! tags than can be associated with a resource (50 tags per resource). The maximum number of
//! tags includes both existing tags and those included in your current request.",
//! `smithy_query(query="shape",shape="TooManyTagsException")`); which half a call broke is
//! what the recorded refusals word differently.
//!
//! The rows differ along what the rule generalises over:
//!
//! * the SURFACE the tags arrive on: `CreateGuardrail` (`POST /guardrails`),
//!   `CreateAutomatedReasoningPolicy` (`POST /automated-reasoning-policies`) and
//!   `TagResource` (`POST /tagResource`), each modelling `TooManyTagsException` at HTTP 400
//!   (`smithy_query(query="operation",operation="CreateGuardrail,CreateAutomatedReasoningPolicy,TagResource")`);
//! * which HALF of the quota the call crosses: a list longer than the bound on its own, and
//!   a list inside the bound whose resultant set is not;
//! * the MARGIN past the bound: one tag, a handful, several times the bound;
//! * how many tags the resource already holds when the refused batch arrives: none, a
//!   handful, the bound itself;
//! * the resource FAMILY: a guardrail and an Automated Reasoning policy, two of the
//!   alternatives `TaggableResourcesArn` spells.
//!
//! The boundary itself is a row of its own suite below: a create carrying exactly the bound
//! is SERVED and its tags round-trip through `ListTagsForResource`, because the refusal is
//! owed only PAST the bound. A refused create mints nothing, and a refused merge applies
//! nothing.
//!
//! `crate::tag_quota_refusal_wording` holds the refusal's remaining wire contract and
//! `crate::tag_quota_names_the_bound_it_broke` the two halves of the quota over the merging
//! surface; this suite is about the surfaces reading the SAME sentence for the same half.
//! All of them drive the
//! shared harness and setup helpers (`crate::support`, `crate::tagging`,
//! `crate::automated_reasoning_policy_tagging`) rather than a second copy of them.

use serde_json::{json, Value};

use crate::automated_reasoning_policy_tagging::{definition, given_policy};
use crate::support::{emulator, Emulator};
use crate::tagging::{
    given_guardrail, list_tags, listed, numbered_tags, owned_tag_list, tag, MAX_TAGS,
};

/// The sentence a call whose own `tags` list is longer than one resource may hold is refused
/// with, and the one a call inside that bound whose resultant set would leave it is refused
/// with. Spelled out here rather than read off the handler, so a re-wording of either fails
/// every row: the only variable part of each is the bound `TooManyTagsException` documents
/// ("50 tags per resource").
fn request_list_sentence() -> String {
    format!("You can assign a maximum of {MAX_TAGS} tags to a resource")
}

/// See [`request_list_sentence`].
fn resultant_set_sentence() -> String {
    format!("The resultant tag set must not have more than {MAX_TAGS} user tags.")
}

/// The sentence a call carrying `submitted` pairs of its own earns: the half of the quota
/// the call broke picks it.
fn quota_sentence(submitted: usize) -> String {
    if submitted > MAX_TAGS {
        request_list_sentence()
    } else {
        resultant_set_sentence()
    }
}

/// How a row reaches the quota.
#[derive(Clone, Copy, Debug)]
enum Surface {
    /// `CreateGuardrail`, evaluated against the `tags` list the request carries.
    CreateGuardrail,
    /// `CreateAutomatedReasoningPolicy`, evaluated against the same.
    CreatePolicy,
    /// `TagResource` against a guardrail already holding `held` tags.
    TagGuardrail { held: usize },
    /// `TagResource` against the draft of an Automated Reasoning policy holding `held` tags.
    TagPolicy { held: usize },
}

/// One refused call: a surface, and how many tags it carries.
struct Row {
    case: &'static str,
    surface: Surface,
    /// How many keys the refused request carries that the resource does not already hold.
    carried: usize,
}

const ROWS: &[Row] = &[
    Row {
        case: "a guardrail create one tag past the bound",
        surface: Surface::CreateGuardrail,
        carried: MAX_TAGS + 1,
    },
    Row {
        case: "a guardrail create far past the bound",
        surface: Surface::CreateGuardrail,
        carried: MAX_TAGS * 3,
    },
    Row {
        case: "a policy create a handful past the bound",
        surface: Surface::CreatePolicy,
        carried: MAX_TAGS + 7,
    },
    Row {
        case: "a guardrail merge whose own list is past the bound, nothing held",
        surface: Surface::TagGuardrail { held: 0 },
        carried: MAX_TAGS + 10,
    },
    Row {
        case: "a guardrail merge inside the bound whose resultant set is past it",
        surface: Surface::TagGuardrail { held: MAX_TAGS - 2 },
        carried: 3,
    },
    Row {
        case: "a guardrail merge onto a resource already at the bound",
        surface: Surface::TagGuardrail { held: MAX_TAGS },
        carried: 1,
    },
    Row {
        case: "a policy merge whose own list is past the bound",
        surface: Surface::TagPolicy { held: 5 },
        carried: MAX_TAGS + 1,
    },
    Row {
        case: "a policy merge inside the bound whose resultant set is past it",
        surface: Surface::TagPolicy { held: 1 },
        carried: MAX_TAGS,
    },
];

#[tokio::test]
async fn every_surface_refused_on_the_tag_quota_reads_one_sentence() {
    let emu = emulator();

    for (index, row) in ROWS.iter().enumerate() {
        let case = format!("{} / {:?}", row.case, row.surface);
        // WHICH sentence this row earns: every surface states the bound, and the half of the
        // quota the call broke — its own list, or only the set it would leave behind — picks
        // the wording.
        let expected = quota_sentence(row.carried);
        let refused = match row.surface {
            Surface::CreateGuardrail => {
                let name = format!("tag-quota-surface-{index}");
                let refused = emu
                    .create(json!({
                        "name": name,
                        "blockedInputMessaging": "blocked in",
                        "blockedOutputsMessaging": "blocked out",
                        "tags": owned_tag_list(&numbered_tags(0, row.carried)),
                    }))
                    .await;
                // A refused create mints nothing, so the name is still free.
                let minted = guardrail_names(&emu).await;
                assert!(
                    !minted.contains(&name),
                    "case {case:?}: a refused create must mint no guardrail, got {minted:?}"
                );
                refused
            }
            Surface::CreatePolicy => {
                let name = format!("tag quota surface {index}");
                let refused = emu
                    .call(
                        "POST",
                        "/automated-reasoning-policies",
                        Some(json!({
                            "name": name,
                            "policyDefinition": definition(1),
                            "tags": owned_tag_list(&numbered_tags(0, row.carried)),
                        })),
                    )
                    .await;
                let minted = policy_names(&emu).await;
                assert!(
                    !minted.contains(&name),
                    "case {case:?}: a refused create must mint no policy, got {minted:?}"
                );
                refused
            }
            Surface::TagGuardrail { held } | Surface::TagPolicy { held } => {
                let arn = match row.surface {
                    Surface::TagPolicy { .. } => {
                        let (policy_arn, _) = given_policy(
                            &emu,
                            json!({
                                "name": format!("tag quota surface policy {index}"),
                                "policyDefinition": definition(1),
                            }),
                        )
                        .await;
                        policy_arn
                    }
                    _ => given_guardrail(&emu, &format!("tag-quota-merge-{index}")).await,
                };
                if held > 0 {
                    let applied = tag(&emu, &arn, owned_tag_list(&numbered_tags(0, held))).await;
                    assert_eq!(
                        applied.status, 200,
                        "case {case:?}: a within-quota batch of {held} tags must answer 200, \
                         got {} {:?}",
                        applied.status, applied.body
                    );
                }
                let before = listed(&case, &list_tags(&emu, &arn).await);
                let refused =
                    tag(&emu, &arn, owned_tag_list(&numbered_tags(held, row.carried))).await;
                // A refused merge applies nothing: the resource still carries what the call
                // found.
                let after = listed(&case, &list_tags(&emu, &arn).await);
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused merge must leave the tags it found, got {after:?}"
                );
                refused
            }
        };

        assert_eq!(
            refused.status, 400,
            "case {case:?}: a call past the bound of {MAX_TAGS} must be refused 400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error.as_deref(),
            Some("TooManyTagsException"),
            "case {case:?}: the refusal is the modelled TooManyTagsException, got {:?}",
            refused.error
        );
        assert_eq!(
            refused.get("message").as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the message {expected:?}, got {:?}",
            refused.body
        );
        // The sentence carries no part of the request, so the optional member stays unset.
        assert_eq!(
            refused.get("resourceName"),
            Value::Null,
            "case {case:?}: resourceName must be unset, got {:?}",
            refused.body
        );
    }
}

/// How many tags a served create carries, each row at or under the bound: the refusal is owed
/// only PAST it, so these are served and their tags round-trip.
const SERVED_COUNTS: &[usize] = &[0, 1, MAX_TAGS - 1, MAX_TAGS];

#[tokio::test]
async fn a_create_at_or_under_the_bound_is_served_and_its_tags_round_trip() {
    let emu = emulator();
    for (index, carried) in SERVED_COUNTS.iter().copied().enumerate() {
        let case = format!("a guardrail create carrying {carried} tags");
        let created = emu
            .create(json!({
                "name": format!("tag-quota-served-{index}"),
                "blockedInputMessaging": "blocked in",
                "blockedOutputsMessaging": "blocked out",
                "tags": owned_tag_list(&numbered_tags(0, carried)),
            }))
            .await;
        assert_eq!(
            created.status, 202,
            "case {case:?}: a create inside the bound must answer 202, got {} {:?}",
            created.status, created.body
        );
        let arn = created.text("guardrailArn");
        assert_eq!(
            listed(&case, &list_tags(&emu, &arn).await),
            numbered_tags(0, carried),
            "case {case:?}: the created resource must carry exactly the tags the create \
             submitted"
        );
    }
}

#[tokio::test]
async fn a_name_a_refused_create_carried_is_still_free() {
    let emu = emulator();
    // A create refused on the quota leaves no record at all, so the very same name is minted
    // by the next request that stays inside the bound.
    let name = "tag-quota-retaken";
    let refused = emu
        .create(json!({
            "name": name,
            "blockedInputMessaging": "blocked in",
            "blockedOutputsMessaging": "blocked out",
            "tags": owned_tag_list(&numbered_tags(0, MAX_TAGS + 1)),
        }))
        .await;
    assert_eq!(
        refused.status, 400,
        "a create of {} tags must be refused 400, got {} {:?}",
        MAX_TAGS + 1,
        refused.status,
        refused.body
    );
    let served = emu
        .create(json!({
            "name": name,
            "blockedInputMessaging": "blocked in",
            "blockedOutputsMessaging": "blocked out",
            "tags": owned_tag_list(&numbered_tags(0, MAX_TAGS)),
        }))
        .await;
    assert_eq!(
        served.status, 202,
        "the same name carrying {MAX_TAGS} tags must be served, got {} {:?}",
        served.status, served.body
    );
    let arn = served.text("guardrailArn");
    assert_eq!(
        listed("the retaken name", &list_tags(&emu, &arn).await),
        numbered_tags(0, MAX_TAGS),
        "the guardrail the second create minted must carry its whole tag list"
    );
}

/// The `name` of every guardrail `ListGuardrails` reports.
async fn guardrail_names(emu: &Emulator) -> Vec<String> {
    let listed = emu.list("").await;
    names_of(&listed.get("guardrails"), "guardrails")
}

/// The `name` of every Automated Reasoning policy the listing reports.
async fn policy_names(emu: &Emulator) -> Vec<String> {
    let listed = emu.call("GET", "/automated-reasoning-policies", None).await;
    names_of(
        &listed.get("automatedReasoningPolicySummaries"),
        "automatedReasoningPolicySummaries",
    )
}

/// The `name` member of every summary in `summaries`.
fn names_of(summaries: &Value, member: &str) -> Vec<String> {
    summaries
        .as_array()
        .unwrap_or_else(|| panic!("{member} must be a list of summaries, got {summaries:?}"))
        .iter()
        .map(|summary| {
            summary
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every summary in {member} carries a name: {summary:?}"))
                .to_string()
        })
        .collect()
}
