Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 6a3ed61c7dacf6440d87b2be7d4b32e7833e646a

# A resumed page answers 200 with an empty required sourceViews list when the token's unreported entries were disassociated between pages

_Filed: 2026-12-07T04:10:57Z_
_Operation: ListSourceViewsForBillingView | Class: pagination_

> _Note: this issue was identified against the code base at commit `6a3ed61c7dacf6440d87b2be7d4b32e7833e646a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

ListSourceViewsForBillingView carries its cursor as the VALUES the previous pages reported, and splits the view's stored list into "already reported" and "pending" on every resumed call (`split_reported`). When the entries the token had NOT yet reported are disassociated between two pages, `pending` is empty, and the handler falls into its no-further-page branch and serves that empty slice as the response's `sourceViews`.

That answer is HTTP 200 with `"sourceViews": []`. The member is `@required` and targets `BillingViewSourceViewsList`, whose modelled `@length` minimum is 1 — the bound this crate cites as admitting no other reading, and the bound the crate already enforces on the write side (`remove_source_views` refuses a narrowing that would take a stored view below `MIN_SOURCE_VIEWS_PER_VIEW`) and on the managed-view read path (`listed_source_views`, so "no page of this walk is empty for such a view"). The resumed-page path is the one place left where the read hands a client a list the model says cannot exist.

The stored view is never below the minimum here — it still holds the entries the first page reported — so nothing about the state is wrong; only the page projected out of it is.

## Evidence

Smithy (smithy_query shape=ListSourceViewsForBillingViewResponse): `"sourceViews": {"target": "BillingViewSourceViewsList", "required": true, "length": {"min": 1, "max": 10}, "type": "list"}`; and shape BillingViewSourceViewsList: `"length": {"min": 1, "max": 10}`.

The crate states the rule itself — services/service-com-amazonaws-billing-awsbilling/src/state.rs:686-690:
```
/// The modelled answer leaves no room for the other reading: the read's
/// `sourceViews` output is `@required` and targets
/// `BillingViewSourceViewsList`, whose `@length` minimum is
/// [`MIN_SOURCE_VIEWS_PER_VIEW`], so a managed view is reported as drawing
/// from at least one view.
```
and enforces the same bound on the write side — src/state.rs:2185-2187:
```
    if remaining.len() < held.len() && remaining.len() < MIN_SOURCE_VIEWS_PER_VIEW {
        ...
            "A billing view must draw from at least {MIN_SOURCE_VIEWS_PER_VIEW} source view"
```

The handler serves the empty slice anyway — src/ops/list_source_views_for_billing_view.rs:448-473:
```
        let (page, next_token) = if remaining.len() > limit {
            ...
        } else {
            (&remaining[..], None)
        };

        Ok(ListSourceViewsForBillingViewOutput {
            // Derived on every read from the one stored copy of the view, so a
            // page cannot disagree with the sources `GetBillingView` counts as
            // `sourceViewCount` for the views it reports one for.
            source_views: page.iter().map(|arn| (*arn).to_string()).collect(),
            next_token,
        })
```
and `remaining` is empty exactly when the token's unreported tail is gone — src/ops/list_source_views_for_billing_view.rs:304-314 (`split_reported`'s own doc):
```
/// The entries of `stored` this walk has yet to report, beside the ones the
/// token named that the view still holds.
///
/// The second is what the next token carries forward, so an entry the view no
/// longer holds is forgotten instead of growing the token: it cannot be reported
/// again, because it is not in the list any more.
```

Test coverage: tests/all/source_view_page_cursor.rs is the suite for this exact scenario (a list that shrinks mid-walk), but it pins only the page SIZE and the no-skip/no-repeat property — line 52-55 `assert!(entries.len() <= max_results, "case {case:?}: a page holds at most maxResults entries, ...")` — and its `shrink_rows()` table (lines 91-138) removes the first entry, the boundary entry, the whole first page, a single unreached entry, or entries on both sides; no row removes exactly the entries the token had not yet reported, so the empty page is unpinned and unasserted. tests/all/source_view_minimum.rs pins the write-side minimum only.

## Steps to Reproduce

1. CreateBillingView for the caller's account with three source views, e.g. sourceViews: [A, B, C] (each an existing billing view, as the create resolves them against the store).
2. Call ListSourceViewsForBillingView {"arn": <view>, "maxResults": 2} — it answers [A, B] plus a nextToken, because one entry (C) remains.
3. Call DisassociateSourceViews {"arn": <view>, "sourceViews": [C]} — 200: the view keeps [A, B], still at or above MIN_SOURCE_VIEWS_PER_VIEW, so remove_source_views does not refuse it.
4. Call ListSourceViewsForBillingView {"arn": <view>, "maxResults": 2, "nextToken": <token from step 2>} — split_reported reports already=[A, B], pending=[], so the answer is HTTP 200 with "sourceViews": [] and no nextToken.
5. Compare that body with src/state.rs:686-690 and the modelled @length(min: 1) on the @required sourceViews member: the read served a list the model states cannot have fewer than one entry.
