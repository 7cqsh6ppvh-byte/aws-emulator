Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 5c96ad7e5bf1c8d24e8ad17c5f19bbfa911fc3bb

# ListOrganizationalUnits pages its re-derived node sequence by OFFSET, so an OU created or deleted in Organizations between two pages of one walk makes a resumed page report a node twice or skip one — the two sibling listings over a re-derived sequence use the keyed entry point for exactly that reason

_Filed: 2026-11-29T06:47:23Z_
_Operation: ListOrganizationalUnits | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `5c96ad7e5bf1c8d24e8ad17c5f19bbfa911fc3bb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate has two page-walk entry points, and `state.rs` states which sequence each one is for. `resume_page` resumes by a COUNT off the front of the sequence and its own doc restricts it to "a sequence whose order is not a key of its items and that no walk can see shrink from the middle". `resume_keyed_page` resumes at the first item whose key sorts after the last key the previous page reported, and its doc says why: "The sequence is re-derived on every call, so a write that lands in the MIDDLE of it between two pages of one walk — an item inserted under a key the walk has already passed, or one removed from before the cursor — moves every later item to another position, and a count off the front then denotes an item some page already served or skips one no page served."

The two sibling listings of this crate whose sequence is re-derived per call use the keyed entry point: `ListAccounts` keyed on `accountId` and `ListOrganizationEnrollmentConfigurations` keyed on `targetId`. `ListOrganizationalUnits` does not. Its handler enters the walk through `page_entry_offset` + `resume_page`, i.e. by a count off the front — yet its sequence is re-derived on every call from ANOTHER service's store (`OrganizationHierarchy::read(&*self.engine)` reads the Organizations control plane per request, and `nodes_in_order()` re-reads the root plus `organizational_unit_parents.keys()` each time). The Organizations control plane can both lengthen and shorten that sequence anywhere in the middle: an OU created there lands wherever its id sorts, and an OU deleted there vanishes from wherever it sat.

So a walk in flight over this listing is not a window onto one sequence:

* Nodes [r-root, ou-aaa, ou-bbb, ou-ccc], `maxResults: 2` -> page 1 serves [r-root, ou-aaa] and mints a token at offset 2. Delete `ou-aaa` in Organizations (it sits BEFORE the cursor). Page 2 resumes at offset 2 of the now 3-long sequence [r-root, ou-bbb, ou-ccc] and serves [ou-ccc]: `ou-bbb` is reported by NO page of the walk, although it outlived the write.
* Same baseline. After page 1, create an OU whose id sorts before `ou-aaa` (say `ou-0000-00000000`). Page 2 resumes at offset 2 of [r-root, ou-0000…, ou-aaa, ou-bbb, ou-ccc] and serves [ou-aaa, ou-bbb]: `ou-aaa` is served a SECOND time.

The only guard the handler has is the one `resume_page` provides — a sequence that ends BEFORE the offset is refused as a token this listing never minted — which catches nothing when the sequence merely changes shape in the middle.

Two comments in the crate state the property the offset walk does not deliver. `organizational_units_in_order`'s doc calls its result "the one stable sequence `ListOrganizationalUnits` pages over" and says "the OUs follow in id order so that the pages of one walk are windows onto ONE sequence rather than samples of a shifting one" — but id order alone only gives that guarantee to a walk that resumes BY the id, which is precisely the difference between the two entry points. And the handler's own comment claims `resume_page` "answers nothing for a cursor naming a position this sequence does not reach", which is true only of a sequence that got shorter than the offset.

Note this is a different gap from the already-open `ListOrganizationalUnits` pagination issue, which is about the documented default page size of 1,000 vs. the 100 the shared `page_size` serves; that issue says nothing about the cursor.

## Evidence

The two entry points and their stated preconditions — `services/service-com-amazonaws-computeoptimizerautomation-computeoptimizerautomationservice/src/state.rs:4624-4628`:
```
/// This is the entry point for a sequence whose order is not a key of its items
/// and that no walk can see shrink from the middle. A sequence ordered by a key
/// its items carry pages through [`resume_keyed_page`], which names the item the
/// previous page stopped after rather than a count off the front.
pub fn resume_page<T, I>(
```
`src/state.rs:4646-4655`:
```
/// The walk of [`resume_page`], entered the way such a sequence has to be
/// entered. The sequence is re-derived on every call, so a write that lands in
/// the MIDDLE of it between two pages of one walk — an item inserted under a key
/// the walk has already passed, or one removed from before the cursor — moves
/// every later item to another position, and a count off the front then denotes
/// an item some page already served or skips one no page served. The key does
/// not move: a resumed page is the items whose key sorts AFTER the last key the
/// previous page reported, so the pages of one walk stay windows onto one
/// sequence — each item reported once, in order, whatever was written between
/// them …
```

This handler, entering by OFFSET — `src/ops/list_organizational_units.rs:201-211`:
```
        let offset =
            crate::state::page_entry_offset(input.next_token.as_deref(), &query_fingerprint)
```
`src/ops/list_organizational_units.rs:239-247`:
```
        let nodes = guard.organizational_units_in_order(&hierarchy, selected.as_deref());
        // The page walk is the one every paginated listing of this service
        // performs, entered the way a cursor enters it:
        // `crate::state::resume_page` answers nothing for a cursor naming a
        // position this sequence does not reach, which is a token this listing
        // never minted and so the same refusal as one that does not decode at
        // all.
        let served: Option<(Vec<OrganizationalUnitInfo>, Option<String>)> =
            crate::state::resume_page(nodes, offset, page_size, query_fingerprint);
```

The sequence IS re-derived per call, from another service's store — `src/ops/list_organizational_units.rs:220-223`:
```
        // The organization itself, read from the store the Organizations control
        // plane owns — before this service's store is locked, so no call holds
        // two stores at once.
        let hierarchy = crate::state::OrganizationHierarchy::read(&*self.engine);
```
`src/state/organization_enrollment.rs:253-259`:
```
    pub fn nodes_in_order(&self) -> Vec<String> {
        self.root_id
            .iter()
            .cloned()
            .chain(self.organizational_unit_parents.keys().cloned())
            .collect()
    }
```

The comment that claims the stability the offset walk does not give — `src/state/organization_enrollment.rs:247-252`:
```
    /// The organization root and every OU, root first and the OUs in ascending
    /// id order — the one stable sequence `ListOrganizationalUnits` pages over.
    ///
    /// The root leads because it is the parent of everything else, and the OUs
    /// follow in id order so that the pages of one walk are windows onto ONE
    /// sequence rather than samples of a shifting one.
```

The two siblings over a re-derived sequence, which do use the keyed entry point — `src/ops/list_accounts.rs:242-248`:
```
        let served: Option<(Vec<AccountInfo>, Option<String>)> = crate::state::resume_keyed_page(
            accounts,
            cursor.as_ref(),
            page_size,
            query_fingerprint,
            |account| account.account_id.clone(),
        );
```
`src/ops/list_organization_enrollment_configurations.rs:249-256`:
```
        let served: Option<(Vec<OrganizationEnrollmentConfiguration>, Option<String>)> =
            crate::state::resume_keyed_page(
                configurations,
                cursor.as_ref(),
                page_size,
                query_fingerprint,
                |configuration| configuration.target_id.clone(),
            );
```

Test coverage: the suite that exists for exactly this rule excludes this listing. `tests/all/page_walk_across_writes.rs:3-21` — "The pages of ONE walk over a sequence a write lands in the MIDDLE of. … So a write performed between two pages of one walk, wherever in the sequence it lands, leaves the walk reporting each item at most once and skipping no item that outlives the write" — and its rows are only `ListAccounts` (`tests/all/page_walk_across_writes.rs:70-74`) and `ListOrganizationEnrollmentConfigurations` (`tests/all/page_walk_across_writes.rs:78-82`). `ListOrganizationalUnits` appears in NO test of this crate at all (a grep of `tests/all` for the operation name returns nothing), so nothing pins the offset behaviour and nothing covers the resumed walk. The fixed sibling issue `20261127T022021Z-compute-optimizer-automation-listaccounts-pagination--r2` ("A resumed ListAccounts page serves an account twice when an account with a smaller id is associated between pages") is the same defect on the sibling that was moved to the keyed entry point.

## Steps to Reproduce

1. Mount this service beside the Organizations control plane; create an organization whose root holds the OUs ou-aaaa-aaaaaaaa, ou-bbbb-bbbbbbbb and ou-cccc-cccccccc.
2. UpdateEnrollmentConfiguration {"status":"Active"} to open the enrollment gate.
3. ListOrganizationalUnits {"maxResults":2} — the first page reports the organization root and ou-aaaa-aaaaaaaa, and carries a nextToken (a cursor at offset 2).
4. In Organizations, delete ou-aaaa-aaaaaaaa (a node the walk has already served, i.e. before the cursor).
5. ListOrganizationalUnits {"maxResults":2,"nextToken":"<the token from step 3>"} — expected: the remaining nodes ou-bbbb-bbbbbbbb and ou-cccc-cccccccc. Actual: only ou-cccc-cccccccc; ou-bbbb-bbbbbbbb is reported by no page of the walk, because the offset-2 cursor now lands past it.
6. Repeat steps 1-3, then instead CREATE ou-0000-00000000 in Organizations (an id that sorts before ou-aaaa-aaaaaaaa, i.e. inside the prefix the walk already served).
7. ListOrganizationalUnits {"maxResults":2,"nextToken":"<the token from step 3>"} — actual: ou-aaaa-aaaaaaaa comes back a SECOND time (together with ou-bbbb-bbbbbbbb), and the newly created ou-0000-00000000 is never reported.
8. Drive the same two cases against ListAccounts or ListOrganizationEnrollmentConfigurations (associate an account with a smaller id, or put/delete a configuration under a smaller target id, between the two pages) and observe that neither duplicates nor skips an item — those two listings resume at the key the previous page stopped after.
