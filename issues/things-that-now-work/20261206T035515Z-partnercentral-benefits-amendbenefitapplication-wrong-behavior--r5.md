Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3ebd9e9a8e2cc9780db2625c70c153013e43ce79

# Amendments that move an attachment's FileURI within one request rewrite the upload facts of a file that stays attached — and can do so without moving Revision

_Filed: 2026-12-06T03:55:15Z_
_Operation: AmendBenefitApplication | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3ebd9e9a8e2cc9780db2625c70c153013e43ce79`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`apply_amendment` merges the attachment list ONCE PER AMENDMENT, against the INTERMEDIATE copy the amendments before it produced, instead of against the record as it stood when the request arrived. `crate::state::merged_file_details` carries `CreatedBy`/`CreatedAt` forward only for a supplied entry whose `FileURI` is present in the list it is handed, so as soon as an earlier amendment in the SAME request has moved a URI off the intermediate list, a later amendment that puts that URI back (or a swap of two attachments' URIs) is treated as a brand-new upload and stamps the calling principal and the current instant onto a file the application carried before the request and still carries after it.

Two symptoms of this one root cause:

1. **Facts lost on a file that stays attached.** Stored `[plan.pdf(alice, t1)]`; one request with amendments `[{FileDetails.0.FileURI -> other.pdf}, {FileDetails.0.FileURI -> plan.pdf}]`. Amendment 1 merges `[{other.pdf}]` against `[plan.pdf]` -> no URI match -> `(amender, now)`. Amendment 2 merges `[{plan.pdf}]` against the intermediate `[other.pdf(amender, now)]` -> no URI match -> `(amender, now)`. `GetBenefitApplication` then reports `plan.pdf` with `CreatedBy` = the amending caller and `CreatedAt` = the amend instant, although `plan.pdf` is the very file the create attached and the net write changed nothing about it. A single amendment expressing the same net write (`FileDetails.0.FileURI -> plan.pdf`) keeps the facts — that case is pinned by a test row — so one logical write gets two different answers depending on how many amendments spell it.

2. **A stored change that does not move the revision.** In that same request, the handler's own change detection compares only the caller-supplied content (`same_file_details` over `FileURI`/`BusinessUseCase`), finds the list identical to the stored one, and therefore does NOT call `revise`. So `Revision` and `UpdatedAt` stay exactly as they were while `*application = amended` persists the rewritten `CreatedBy`/`CreatedAt`: a caller still holding `Revision` 1 is holding a revision the record has drifted away from, which is what the optimistic-concurrency token is for.

The swap form (`[{FileDetails.0.FileURI -> extra.pdf}, {FileDetails.1.FileURI -> plan.pdf}]` on `[plan.pdf, extra.pdf]`) loses the facts of a file that stays attached the same way, there with the revision correctly bumped.

## Evidence

The rule the handler states, directly above the merge — services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/ops/amend_benefit_application.rs:746-773:
```
            // The stored list follows the caller-supplied content of its entries through
            // the ONE merge every write of the list goes through
            // ([`crate::state::merged_file_details`]): ... `CreatedBy`/`CreatedAt` record WHO
            // uploaded a file and WHEN, so they belong to the FILE — an entry naming a
            // `FileURI` the application already carries keeps the principal and instant the
            // call that attached it recorded, and an entry pointed at a file the
            // application does not already carry records this caller and this instant.
            ...
            let merged = crate::state::merged_file_details(
                &application.file_details,
                &supplied,
                created_by,
                now_millis,
            );
            application.file_details = merged;
```
(`application` here is the `amended` CLONE, i.e. the intermediate list.)

The merge is therefore re-run per amendment over the intermediate list — amend_benefit_application.rs:1006-1015:
```
        // Every amendment is applied to a copy, in request order, so two amendments of
        // one path leave the last one's value and a request carrying one that cannot be
        // applied changes nothing at all.
        let mut amended = application.clone();
        for (position, amendment) in input.amendments.iter().enumerate() {
            if let Err(refusal) = apply_amendment(&mut amended, position, amendment, &principal, now)
```

What the merge does with an unmatched URI — services/service-com-amazonaws-partnercentralbenefits-partnercentralbenefitsservice/src/state.rs:3065-3087:
```
    let mut already_attached: HashMap<&str, VecDeque<&FileDetail>> = HashMap::new();
    for file in stored { already_attached.entry(file.file_uri.as_str()).or_default().push_back(file); }
    supplied.iter().map(|input| {
            let attached = already_attached.get_mut(input.file_uri.as_str()).and_then(VecDeque::pop_front);
            let detail = file_detail(input, created_by, now_millis);
            match attached { Some(attached) => FileDetail { created_by: attached.created_by.clone(), created_at: attached.created_at, ..detail }, None => detail }
```

The change detection that then declines to move the revision — amend_benefit_application.rs:1048-1068:
```
        // The revision and `UpdatedAt` move only when the record actually changed, so an
        // amendment naming the value a field already holds reports the revision the
        // application already had ... a stored attachment through its
        // caller-supplied content ([`crate::state::same_file_details`]), which is all an
        // amendment can change because the rest of the record follows it.
        if amended.name != application.name
            ...
            || !crate::state::same_file_details(
                &application.file_details,
                &amended.file_details.iter().map(file_input).collect::<Vec<_>>(),
            )
        {
            amended.revise(now);
        }
```
and the invariant that breaks — state.rs:1317-1332:
```
    /// The revision is the application's optimistic-concurrency token — the `Revision` a
    /// write has to carry to be accepted — so EVERY call that changes the stored record
    /// moves it
```

Test coverage states the rule this input breaks and covers only the single-amendment forms:
- tests/all/amend_caller_supplied_members.rs:958-964 pins the net-identical single-amendment write as KEEPING the facts: `("the attachment pointed at the file it already carries", vec![PLAN], "FileDetails.0.FileURI", PLAN.0, vec![(PLAN.0, Some(PLAN.0))])` — the `Some(..)` column means "was already attached", i.e. the create's principal and instant must still be reported.
- tests/all/amend_caller_supplied_members.rs:1083-1086: "A chain of amendments, each by a different caller, never rewrites the upload facts of a file that stays attached" — and every row of that chain sends exactly ONE amendment per request (line 1122: `json!([amendment("FileDetails.1.FileURI", uri)])`), so no test sends two amendments touching the attachment list in one request.

## Steps to Reproduce

1. Boot the emulator and grant the caller's account the partner entitlement (state::grant_partner_entitlement), as tests/all/benefit_application_lifecycle.rs does
2. Signing as AKIDCREATOR, CreateBenefitApplication in catalog `AWS` for an ACTIVE benefit with FileDetails=[{"FileURI":"s3://partner-bucket/proposals/plan.pdf","BusinessUseCase":"funding request"}]; note Id and Revision
3. GetBenefitApplication and record FileDetails[0].CreatedBy (the creator's principal) and FileDetails[0].CreatedAt, plus Revision and UpdatedAt
4. Wait a few milliseconds, then signing as AKIDAMENDER call AmendBenefitApplication with Catalog=AWS, Identifier=<id>, Revision=<revision>, ClientToken="tok-roundtrip", AmendmentReason="fix the link", Amendments=[{"FieldPath":"FileDetails.0.FileURI","NewValue":"s3://partner-bucket/proposals/other.pdf"},{"FieldPath":"FileDetails.0.FileURI","NewValue":"s3://partner-bucket/proposals/plan.pdf"}]
5. GetBenefitApplication again: FileDetails[0].FileURI and BusinessUseCase are unchanged, but CreatedBy is now the amender's principal and CreatedAt the amend instant — the upload facts the create recorded are gone
6. Observe in the same response that Revision and UpdatedAt are unchanged, so the stored record changed without the optimistic-concurrency token moving
7. Repeat on an application created with two attachments and Amendments=[{"FieldPath":"FileDetails.0.FileURI","NewValue":"<extra.pdf>"},{"FieldPath":"FileDetails.1.FileURI","NewValue":"<plan.pdf>"}] and observe the surviving plan.pdf entry reporting the amender and the amend instant, although both files stay attached
