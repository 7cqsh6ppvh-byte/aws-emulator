Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c3d3ab078c289ca2fa547d98cbf585f7fe008708

# A BILLING_GROUP billing view can never be a source view: both writers of sourceViews resolve the entries against the stored map alone and answer 404 for a view the rest of the plane serves

_Filed: 2026-12-02T22:41:49Z_
_Operation: AssociateSourceViews | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c3d3ab078c289ca2fa547d98cbf585f7fe008708`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model's `sourceViews` doc enumerates the five `BillingViewType` values a source view may be, and `BILLING_GROUP` is one of them. In this crate a `BILLING_GROUP` billing view is never in `state.billing_views`: it is PROJECTED on every request off Billing Conductor's billing groups (`crate::state::billing_group_views`), which is why every other ARN-addressed path of this plane resolves an ARN against the stored map OR the projection — `GetBillingView`, `ListBillingViews`, `ListSourceViewsForBillingView`, `ListBillingViewSegments`, the three tagging operations, and `AssociateSourceViews`' own `arn` target all do.

The `sourceViews` ENTRIES are the one place that does not. Both writers of the field go through `ComAmazonawsBillingAwsbillingState::unknown_source_view`, which tests `self.billing_views.contains_key(..)` and nothing else, so a well-formed own-account ARN naming a billing group's view is reported as a billing view that does not exist (HTTP 404 `ResourceNotFoundException`, `"sourceViews: billing view <arn> does not exist"`). Two consequences:

* A custom billing view can never be built over a billing group's pro forma view — `CreateBillingView(sourceViews=[<group view ARN>])` is refused 404 — although the member's own documentation names `BILLING_GROUP` as an admissible source type.
* One service gives contradictory existence answers for one ARN in a single request: `AssociateSourceViews` has the projection in hand (it reads it two dozen lines earlier to resolve `arn`, and would refuse that same ARN as a MANAGED view with 400 if it had arrived in `arn`), yet when the identical ARN arrives in `sourceViews` the handler answers "does not exist" — while `GetBillingView` serves it 200 with `billingViewType: BILLING_GROUP`.

The handler's own comment above the call states the rule as "Every source must name a view this account holds" — and a `BILLING_GROUP` view IS a view this account holds, as the projection module and the tagging decision both state in so many words.

## Evidence

**Kind A — the modelled member doc names BILLING_GROUP as a source type.**
`smithy_query(query="doc", shape="AssociateSourceViewsRequest", member="sourceViews")`:
> "A list of ARNs of the source billing views to associate. Source views can be of the following types: `PRIMARY` - The billing view that contains all cost management data associated with an account. `CUSTOM` - A billing view that a customer creates from one or more source views. **`BILLING_GROUP` - The billing view for an Billing Conductor billing group.** `BILLING_TRANSFER` - ... `BILLING_TRANSFER_SHOWBACK` - ..."

The same list is on the create side — `smithy_query(query="doc", shape="CreateBillingViewRequest", member="sourceViews")`:
> "A list of billing views used as the data source for the custom billing view. Source views can be of the following types: ... **`BILLING_GROUP` - The billing view for an Billing Conductor billing group.** ..."

**The code that makes that impossible** — services/service-com-amazonaws-billing-awsbilling/src/state.rs:1260-1275:
```
    /// The first entry of `sources` that names no billing view this store
    /// holds, or `None` when every one of them resolves.
    ...
    pub fn unknown_source_view<'a>(&self, sources: &'a [String]) -> Option<&'a str> {
        sources
            .iter()
            .find(|source| !self.billing_views.contains_key(*source))
            .map(String::as_str)
    }
```

**Kind B — a `BILLING_GROUP` view is, by this crate's own statement, a view this account holds, and is never to be refused as absent.** src/state/billing_group_views.rs:5-12:
```
//! From the `ListBillingViews` doc: "Every Amazon Web Services account has a
//! unique PRIMARY billing view ... Accounts that use Billing Conductor also have BILLING_GROUP billing
//! views representing pro forma costs associated with each created billing
//! group." So a view of this type is not a resource this API mints ... it is the
//! billing-view FACE of a Billing Conductor billing group: one view per group
//! that service holds, for as long as it holds it.
```
src/state/tagging.rs:100-104:
```
    /// `billing_group_views` are the `BILLING_GROUP` views this account has,
    /// projected off Billing Conductor's store by the caller before this one was
    /// locked ([`super::billing_group_views`]): a view of that type is one of
    /// this account's views, so this plane refuses it as a MANAGED view rather
    /// than as a resource that does not exist.
```

**The same handler already holds the projection and uses it for `arn`** — src/ops/associate_source_views.rs:229-248:
```
        // The `BILLING_GROUP` views this account has are Billing Conductor's
        // billing groups seen from this plane, read off that service's store
        // before this one is locked: an ARN naming one resolves to the view
        // every read of this plane reports, and is then refused by the managed
        // gate below rather than as a view that does not exist.
        let billing_group_views = crate::state::billing_group_views(&*self.engine);
        ...
        let Some(target) = state
            .billing_views
            .get(&input.arn)
            .or_else(|| billing_group_views.get(&input.arn))
        else {
            return Err(not_found(&input.arn));
        };
```
...and then drops it for the entries of the very field it is writing — src/ops/associate_source_views.rs:293-298:
```
        // Every source must name a view this account holds, or the association
        // would point at nothing: the rule every writer of this field shares,
        // `ComAmazonawsBillingAwsbillingState::unknown_source_view`.
        if let Some(missing) = state.unknown_source_view(&input.source_views) {
            return Err(source_view_not_found(missing));
        }
```
where that branch is the 404 for an ARN naming nothing — src/ops/associate_source_views.rs:170-178:
```
/// The modeled `ResourceNotFoundException` (HTTP 404) for a `sourceViews` entry
/// no billing view is stored under — the member-named wording every writer of a
/// view's source list shares ([`crate::state::billing_view_not_found`]).
```

The create side is identical and never reads the projection at all (`grep -n billing_group_views src/` lists associate_source_views.rs, get_billing_view.rs, tag_resource.rs, untag_resource.rs, list_tags_for_resource.rs, list_billing_views.rs, list_source_views_for_billing_view.rs, list_billing_view_segments.rs — not create_billing_view.rs) — src/ops/create_billing_view.rs:305-316:
```
        // The view is minted OVER the source views the request names, so every
        // one of them must be a billing view this service holds: a source
        // nothing is stored under would leave the new record drawing from
        // nothing ...
        if let Some(missing) = state.unknown_source_view(&input.source_views) {
            return Err(source_view_not_found(missing));
        }
```

**The read that contradicts the 404 for the same ARN** — src/ops/get_billing_view.rs:189 and 197-200:
```
        let billing_group_views = crate::state::billing_group_views(&*self.engine);
        ...
        let view = state
            .billing_views
            .get(&input.arn)
            .or_else(|| billing_group_views.get(&input.arn))
```

**Test coverage: nothing pins this input.** tests/all/source_view_existence.rs:21-26 enumerates the forms of unresolvable `sourceViews` entry the suite covers — "the FORM of the ARN that resolves to nothing (one never created, one deleted since, a nested resource id, one in another account)" — none of which is a projected `BILLING_GROUP` view. tests/all/billing_group_billing_views.rs:418-457 (`a_group_view_is_no_resource_this_surface_writes`) exercises the group view only as the TARGET `arn` of `AssociateSourceViews` (`json!({ "arn": arn, "sourceViews": [PRIMARY_ARN] })`, expecting 400 "Managed billing views cannot be modified"); no test puts a group view ARN into `sourceViews`, and no comment or constant in the crate states a reason for excluding that type from the field.

## Steps to Reproduce

1. Boot the emulator with Billing Conductor mounted and record one billing group for the caller account, exactly as tests/all/billing_group_billing_views.rs:107-112 (`record_group` writing `state.billing_groups`) does.
2. Call GetBillingView(arn="arn:aws:billing::<account>:billingview/billing-group-<group id>") and observe HTTP 200 with billingViewType=BILLING_GROUP — this plane holds that view (get_billing_view.rs:189, 197-200).
3. Call CreateBillingView(name="over-a-group", sourceViews=["arn:aws:billing::<account>:billingview/billing-group-<group id>"]).
4. Observe HTTP 404 ResourceNotFoundException "sourceViews: billing view arn:aws:billing::<account>:billingview/billing-group-<group id> does not exist" (create_billing_view.rs:314-316 -> state.rs:1270-1275), although the modelled CreateBillingViewRequest$sourceViews doc names BILLING_GROUP as one of the types a source view can be.
5. Create a custom view over the PRIMARY view, then call AssociateSourceViews(arn=<that custom view>, sourceViews=["arn:aws:billing::<account>:billingview/billing-group-<group id>"]).
6. Observe the same 404 for the group view ARN, in a handler that resolved the projection two dozen lines earlier (associate_source_views.rs:234, 242-248) and that answers 400 "Managed billing views cannot be modified" for that identical ARN when it arrives in `arn` instead.
