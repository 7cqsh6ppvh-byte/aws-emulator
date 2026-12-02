// SPDX-License-Identifier: CC0-1.0

//! Where the tags a resource already carries CAME FROM, when the next tagging call is
//! weighed against the per-resource tag quota.
//!
//! The rule under test, one sentence: **the per-resource tag quota is weighed against the
//! RESULTANT tag set — every distinct key the resource already holds, whichever call
//! associated it (the `tags` list its create carried, or an earlier tagging call), together
//! with the keys the request brings — so a `TagResource` whose own list is inside the bound
//! and whose resultant set is past it is refused HTTP 400 `TooManyTagsException` worded for
//! what a RESOURCE may hold, with `resourceName` unset and not one pair applied, while a
//! call landing at or under the bound is served and reads back whole.**
//!
//! The bound is the 50 tags `TooManyTagsException` documents — "The request contains more
//! tags than can be associated with a resource (50 tags per resource). The maximum number of
//! tags includes both existing tags and those included in your current request."
//! (`smithy_query(query="shape",shape="TooManyTagsException")`) — and is the sentence's only
//! variable part: no resource, no submitted count and no tag key appears in it.
//!
//! The rows differ along what the rule generalises over: WHERE the held keys were associated
//! (a create's own list, an earlier tagging call, both), how many are held (none, a handful,
//! one under the bound, the bound itself), how many fresh keys the refused call brings (one,
//! a handful, exactly the bound), whether it also re-values keys the resource already
//! carries — which never grow the resultant set — and the resource FAMILY whose create
//! carried them (a guardrail and an Automated Reasoning policy, two of the alternatives
//! `TaggableResourcesArn` spells).
//!
//! `crate::tag_quota_names_the_bound_it_broke` holds which of the two sentences each half of
//! the quota earns, `crate::tag_quota_one_sentence_across_surfaces` the surfaces that reach
//! the quota and `crate::tag_quota_across_resource_families` the families it holds for; this
//! suite is about the resultant set counting what a CREATE carried, driven through the same
//! shared harness and setup helpers (`crate::support`, `crate::tagging`,
//! `crate::automated_reasoning_policy_tagging`) rather than a second copy of them. The two
//! sentences a tag-quota refusal is worded with are `crate::tagging`'s
//! [`request_list_sentence`] and [`resultant_set_sentence`] — spelled out there rather than
//! read off the handler, so a re-wording of either fails these rows; a refused row here earns
//! the RESULTANT-set one, and asserts it is not the other.

use serde_json::{json, Value};

use crate::automated_reasoning_policy_tagging::{definition, given_policy};
use crate::support::{emulator, Emulator};
use crate::tagging::{
    list_tags, listed, numbered_tags, owned_tag_list, request_list_sentence,
    resultant_set_sentence, tag, MAX_TAGS,
};

/// The family whose CREATE carries a row's first tags.
#[derive(Clone, Copy, Debug)]
enum Family {
    Guardrail,
    Policy,
}

impl Family {
    /// Create one resource of this family carrying `tags` on the create itself, and hand
    /// back the ARN a tagging call addresses it by.
    async fn given(self, emu: &Emulator, index: usize, tags: &[(String, String)]) -> String {
        match self {
            Family::Guardrail => {
                let mut body = json!({
                    "name": format!("tag-quota-create-carried-{index}"),
                    "blockedInputMessaging": "blocked in",
                    "blockedOutputsMessaging": "blocked out",
                });
                if !tags.is_empty() {
                    body["tags"] = owned_tag_list(tags);
                }
                let created = emu.create(body).await;
                assert_eq!(
                    created.status,
                    202,
                    "case setup {index}: a CreateGuardrail carrying {} tags must answer 202, \
                     got {} {:?}",
                    tags.len(),
                    created.status,
                    created.body
                );
                created.text("guardrailArn")
            }
            Family::Policy => {
                let mut body = json!({
                    "name": format!("tag quota create carried {index}"),
                    "policyDefinition": definition(1),
                });
                if !tags.is_empty() {
                    body["tags"] = owned_tag_list(tags);
                }
                let (policy_arn, _) = given_policy(emu, body).await;
                policy_arn
            }
        }
    }
}

/// Whether the row's tagging call is owed a refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// The resultant set is past the bound, so the call is refused in full.
    Refused,
    /// The resultant set lands at or under the bound, so the call is served.
    Served,
}

/// One resource, the tags it already holds and where they came from, and one tagging call.
struct Row {
    case: &'static str,
    family: Family,
    /// How many of the held tags the CREATE carried.
    created_with: usize,
    /// How many further tags an earlier `TagResource` associated.
    merged_before: usize,
    /// How many keys the resource does NOT carry the call under test brings.
    fresh: usize,
    /// How many keys the resource ALREADY carries the same call re-values, which never grow
    /// the resultant set.
    revalued: usize,
    outcome: Outcome,
}

const ROWS: &[Row] = &[
    Row {
        case: "a create at the bound, one fresh key after it",
        family: Family::Guardrail,
        created_with: MAX_TAGS,
        merged_before: 0,
        fresh: 1,
        revalued: 0,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a create at the bound, a handful of fresh keys after it",
        family: Family::Policy,
        created_with: MAX_TAGS,
        merged_before: 0,
        fresh: 7,
        revalued: 0,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a create one under the bound, a batch of exactly the bound after it",
        family: Family::Guardrail,
        created_with: MAX_TAGS - 1,
        merged_before: 0,
        fresh: MAX_TAGS,
        revalued: 0,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a create's tags beside later merged ones, two fresh keys past the bound",
        family: Family::Policy,
        created_with: 20,
        merged_before: MAX_TAGS - 21,
        fresh: 2,
        revalued: 0,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a create carrying none, the bound reached by merging, one fresh key",
        family: Family::Guardrail,
        created_with: 0,
        merged_before: MAX_TAGS,
        fresh: 1,
        revalued: 0,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a create at the bound, one fresh key beside re-valued create-carried keys",
        family: Family::Guardrail,
        created_with: MAX_TAGS,
        merged_before: 0,
        fresh: 1,
        revalued: 3,
        outcome: Outcome::Refused,
    },
    Row {
        case: "a create under the bound, a batch landing exactly on it",
        family: Family::Guardrail,
        created_with: 10,
        merged_before: 5,
        fresh: MAX_TAGS - 15,
        revalued: 0,
        outcome: Outcome::Served,
    },
    Row {
        case: "a create at the bound, a batch that only re-values its keys",
        family: Family::Policy,
        created_with: MAX_TAGS,
        merged_before: 0,
        fresh: 0,
        revalued: 5,
        outcome: Outcome::Served,
    },
];

#[tokio::test]
async fn the_resultant_tag_set_counts_the_tags_a_create_carried() {
    let emu = emulator();
    for (index, row) in ROWS.iter().enumerate() {
        let case = format!("{} / {:?}", row.case, row.family);

        // The within-quota set the resource starts from, part of it carried by the create
        // and the rest associated by an earlier tagging call.
        let held = numbered_tags(0, row.created_with + row.merged_before);
        let (carried_at_create, merged_after) = held.split_at(row.created_with);
        let arn = row.family.given(&emu, index, carried_at_create).await;
        if !merged_after.is_empty() {
            let applied = tag(&emu, &arn, owned_tag_list(merged_after)).await;
            assert_eq!(
                applied.status,
                200,
                "case {case:?}: a within-quota batch of {} tags must answer 200, got {} {:?}",
                merged_after.len(),
                applied.status,
                applied.body
            );
        }
        // Whichever call associated them, they are ONE list on the resource.
        let before = listed(&case, &list_tags(&emu, &arn).await);
        assert_eq!(
            before, held,
            "case {case:?}: the resource must hold the {} tags its create carried together \
             with the {} a tagging call added, got {before:?}",
            carried_at_create.len(),
            merged_after.len()
        );

        // The call under test: keys the resource does not carry, and — where the row asks
        // for it — keys it does, which take a new value without growing the resultant set.
        let fresh = numbered_tags(held.len(), row.fresh);
        assert!(
            held.len() >= row.revalued,
            "case {case:?}: a row re-valuing {} held keys must hold that many, got {}",
            row.revalued,
            held.len()
        );
        let mut batch = fresh.clone();
        for (key, _) in held.iter().take(row.revalued) {
            batch.push((key.clone(), "re-valued".to_string()));
        }
        // The row's own arithmetic: every row submits a list INSIDE the bound, so the only
        // half of the quota a refusal here can report is the resultant set.
        let resultant = held.len() + row.fresh;
        assert!(
            !batch.is_empty() && batch.len() <= MAX_TAGS,
            "case {case:?}: the row must submit a non-empty list of at most {MAX_TAGS} tags, \
             got {}",
            batch.len()
        );
        match row.outcome {
            Outcome::Refused => assert!(
                resultant > MAX_TAGS,
                "case {case:?}: a refused row must leave more than {MAX_TAGS} tags, got a \
                 resultant set of {resultant}"
            ),
            Outcome::Served => assert!(
                resultant <= MAX_TAGS,
                "case {case:?}: a served row must stay inside {MAX_TAGS}, got a resultant set \
                 of {resultant}"
            ),
        }

        let reply = tag(&emu, &arn, owned_tag_list(&batch)).await;

        if row.outcome == Outcome::Served {
            assert_eq!(
                reply.status,
                200,
                "case {case:?}: a call leaving {resultant} tags must answer 200, got {} {:?}",
                reply.status,
                reply.body
            );
            // A held key takes the new value in place and a fresh one is appended, so the
            // listing reports one value per key in the order the keys were first associated.
            let mut want = held.clone();
            for pair in want.iter_mut().take(row.revalued) {
                pair.1 = "re-valued".to_string();
            }
            want.extend(fresh.iter().cloned());
            assert_eq!(
                listed(&case, &list_tags(&emu, &arn).await),
                want,
                "case {case:?}: the resource must carry its whole resultant set"
            );
            continue;
        }

        assert_eq!(
            reply.status,
            400,
            "case {case:?}: a call that would leave {resultant} tags, past the bound of \
             {MAX_TAGS}, must be refused 400, got {} {:?}",
            reply.status,
            reply.body
        );
        assert_eq!(
            reply.error.as_deref(),
            Some("TooManyTagsException"),
            "case {case:?}: the refusal is the modelled TooManyTagsException, got {:?}",
            reply.error
        );
        let expected = resultant_set_sentence();
        assert_eq!(
            reply.get("message").as_str(),
            Some(expected.as_str()),
            "case {case:?}: a request inside the bound whose resultant set is past it must be \
             worded {expected:?}, not {:?}",
            reply.get("message")
        );
        assert_ne!(
            reply.get("message").as_str(),
            Some(request_list_sentence().as_str()),
            "case {case:?}: the request's own list of {} tags is inside the bound, so the \
             refusal must not report what a request may carry",
            batch.len()
        );
        // The bound is the sentence's only variable part, and nothing of the request is in
        // it: the optional member naming the resource stays unset.
        assert!(
            reply
                .get("message")
                .as_str()
                .is_some_and(|message| message.contains(&MAX_TAGS.to_string())),
            "case {case:?}: the refusal must state the bound {MAX_TAGS}, got {:?}",
            reply.body
        );
        assert_eq!(
            reply.get("resourceName"),
            Value::Null,
            "case {case:?}: resourceName must be unset, got {:?}",
            reply.body
        );
        // The refusal was decided before anything was applied, the re-valued keys included.
        let after = listed(&case, &list_tags(&emu, &arn).await);
        assert_eq!(
            after, before,
            "case {case:?}: a refused call must leave the tags it found, got {after:?}"
        );
    }
}
