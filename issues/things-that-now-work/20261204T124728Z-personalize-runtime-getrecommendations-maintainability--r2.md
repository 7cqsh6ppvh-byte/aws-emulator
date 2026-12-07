Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e98805db1673cda76f4a5c7b33f895b623fc0c08

# The "resolve an ARN to an ACTIVE resource" rule is implemented three times in state.rs, once per resource kind

_Filed: 2026-12-04T12:47:28Z_
_Operation: GetRecommendations | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e98805db1673cda76f4a5c7b33f895b623fc0c08`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states ONE rule for every ARN member of this service: read the value as a reference to a resource of the member's kind, look the ARN up, serve it only once its create is due, and otherwise answer `Denied::unresolvable`. That rule is written out THREE times — once in `campaign()`, once in `recommender()`, once in `filter()` — and the "is the create due?" half is written out three more times as three byte-identical `is_active` methods on `Campaign`, `Recommender` and `Filter`. The three copies differ only in the map that is searched and the `ResourceKind` passed to `require_reference`; nothing else about them is per-kind, and each copy re-reads the clock itself (`SystemTime::now()` inline) even though every handler already computed the instant of the call (`let now = SystemTime::now();`, get_recommendations.rs:247, get_personalized_ranking.rs:223, get_action_recommendations.rs:191) and passes it only to `issue_recommendation_id`.

Because the rule lives in three places, a change to it has to be made in three places, and a copy can silently stay behind. Collapsing them into one helper parameterised by (map, `ResourceKind`, `InvalidArnWording`) — and one `is_active` the three records share — would leave every response byte and every existing test unchanged: the refusal sentence is already produced by the shared `require_reference`/`Denied::unresolvable`, and the activation predicate is already the same expression in all three records.

## Evidence

The rule, stated once in the module docs — services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state.rs:62-71:
```
//! * A campaign, recommender or filter exists **only** after its seam registered it,
//!   and each of the three is served only once the clock has completed its create
//!   ([`Campaign::active_at`], [`Recommender::active_at`], [`Filter::active_at`]): a
//!   resource whose create is still outstanding is refused exactly as one that was
//!   never registered
```

Copy 1 — src/state.rs:715-721:
```
    pub fn campaign(&self, arn: &str, wording: InvalidArnWording) -> Result<&Campaign, Denied> {
        require_reference(arn, ResourceKind::Campaign, wording)?;
        self.campaigns
            .get(arn)
            .filter(|campaign| campaign.is_active(SystemTime::now()))
            .ok_or_else(|| Denied::unresolvable(arn))
    }
```

Copy 2 — src/state.rs:732-742:
```
    pub fn recommender(
        &self,
        arn: &str,
        wording: InvalidArnWording,
    ) -> Result<&Recommender, Denied> {
        require_reference(arn, ResourceKind::Recommender, wording)?;
        self.recommenders
            .get(arn)
            .filter(|recommender| recommender.is_active(SystemTime::now()))
            .ok_or_else(|| Denied::unresolvable(arn))
    }
```

Copy 3 — src/state.rs:755-761:
```
    pub fn filter(&self, arn: &str, wording: InvalidArnWording) -> Result<&Filter, Denied> {
        require_reference(arn, ResourceKind::Filter, wording)?;
        self.filters
            .get(arn)
            .filter(|filter| filter.is_active(SystemTime::now()))
            .ok_or_else(|| Denied::unresolvable(arn))
    }
```

The activation predicate itself, three byte-identical bodies whose own doc comments admit they are the same rule:
- src/state.rs:519-523 `/// Whether the inference plane serves this campaign at `now` ...` + `pub fn is_active(&self, now: SystemTime) -> bool { now >= self.active_at }`
- src/state.rs:587-592 `/// ... exactly as [`Campaign::is_active`] decides it for a campaign.` + `pub fn is_active(&self, now: SystemTime) -> bool { now >= self.active_at }`
- src/state.rs:646-651 `/// ... exactly as [`Campaign::is_active`] decides it for a campaign.` + `pub fn is_active(&self, now: SystemTime) -> bool { now >= self.active_at }`

All three copies are reached from one operation: src/ops/get_recommendations.rs:528 (`state.campaign(arn, INVALID_ARN_WORDING)`), :552 (`state.recommender(arn, INVALID_ARN_WORDING)`) and :337-344 / :633-640 (`state.bind_filter(..)`, which calls `self.filter(arn, wording)?` at src/state.rs:777).

Test coverage that must stay unchanged: tests/all/pending_resource_activation.rs (`a_resource_whose_create_is_not_complete_is_refused_naming_its_own_arn` :402, `the_same_request_is_served_once_the_resources_create_is_due` :429, `the_refusal_is_not_about_the_entry_being_missing` :443, `a_filter_that_is_not_active_yet_is_refused_rather_than_applied` :520), tests/all/unresolved_resource_arns.rs (`an_arn_that_resolves_to_nothing_is_invalid_input_naming_that_arn` :249) and tests/all/registration_seam_resource_type.rs (`the_registry_two_readers_agree_about_an_arn_of_another_kind` :257).

## Steps to Reproduce

1. Open services/service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime/src/state.rs and read lines 715-761: `campaign()`, `recommender()` and `filter()` are the same four statements (require_reference -> map get -> filter by is_active(SystemTime::now()) -> Denied::unresolvable), differing only in the map and the ResourceKind.
2. Read lines 519-523, 587-592 and 646-651: `is_active` is the identical body `now >= self.active_at` on all three records, and the second and third doc comments say they decide it 'exactly as [`Campaign::is_active`]'.
3. Note that each copy re-reads the clock inline, although the calling handler already holds the instant of the call (src/ops/get_recommendations.rs:247 `let now = SystemTime::now();`, used only for `issue_recommendation_id` at :437).
4. Change the rule in one copy (e.g. make the refusal for a not-yet-ACTIVE resource differ from a never-registered one) and observe that the other two copies keep the old behaviour, with nothing in the crate forcing them to agree.
5. Run `cargo test -p service-com-amazonaws-personalizeruntime-amazonpersonalizeruntime` and confirm pending_resource_activation.rs / unresolved_resource_arns.rs pass before and after a collapse into one shared helper.
