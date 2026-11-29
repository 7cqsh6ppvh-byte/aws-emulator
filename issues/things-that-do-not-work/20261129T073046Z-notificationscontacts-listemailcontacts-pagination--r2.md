Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: 31cc403884d562231f7617afd77513f189a63ec8

# The state module states ListEmailContacts' nextToken names "the next page's first ARN", while the handler puts the current page's LAST ARN in it and resumes strictly after it

_Filed: 2026-11-29T07:30:46Z_
_Operation: ListEmailContacts | Class: pagination_

> _Note: this issue was identified against the code base at commit `31cc403884d562231f7617afd77513f189a63ec8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/state.rs` states, in two places, what this service's page token NAMES: the module header says the ordered map "lets `ListEmailContacts` walk a stable total order and name the next page's first ARN in its opaque `nextToken`", and the `contacts` field doc repeats it as "a page token can name the next ARN". The handler under that store does the opposite: it encodes the LAST ARN the page just reported (`email_contacts.last()`) and resumes the following page with `Bound::Excluded` on that ARN, i.e. strictly AFTER the position the token names.

The two statements are not two spellings of one rule — they name two different ARNs, and they require opposite bounds. A token that named "the next page's first ARN" would have to be resumed with `Bound::Included`; resuming it `Excluded`, as the handler does, drops that first contact from the next page. So a maintainer who trusts `src/state.rs` and "corrects" either side in isolation silently loses one contact per page boundary from the listing.

The RESPONSES are correct and must not change: the handler's own comments state the real rule twice, and this crate's test suite pins it (a token resumes "strictly after the page that cut it"). What is defective is the prose in `src/state.rs`, which contradicts the code it documents and is the side that must be corrected to say that the token names the last ARN the issuing page reported.

## Evidence

Doc side — services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/state.rs:7-10:
```
//! every other operation takes as its `@httpLabel` — so each operation reads and
//! writes the one record. The map is ordered, which is what lets
//! `ListEmailContacts` walk a stable total order and name the next page's first ARN
//! in its opaque `nextToken`.
```
and the same claim on the field itself, src/state.rs:526-527:
```
    /// Every email contact, keyed by its ARN. A `BTreeMap` so `ListEmailContacts`
    /// walks a stable, total order and a page token can name the next ARN.
```

Code side — src/ops/list_email_contacts.rs:246-254 resumes STRICTLY AFTER the position the token names:
```
        // "the response includes only results beyond the token": the token names the
        // last ARN the previous page reported, so this page starts strictly after it.
        let mut remaining = match &after {
            Some(arn) => store.contacts.range((
                ::std::ops::Bound::Excluded(arn.clone()),
                ::std::ops::Bound::Unbounded,
            )),
```
and src/ops/list_email_contacts.rs:261-266 puts the CURRENT page's last reported ARN into the token:
```
        // A `nextToken` is emitted only when a contact is actually left beyond this
        // page, so the last page carries none.
        let next_token = remaining
            .next()
            .and(email_contacts.last())
            .map(|last| encode_page_token(&last.arn));
```
The encoder's own doc agrees with the handler and not with `state.rs` — src/ops/list_email_contacts.rs:110-111:
```
/// The opaque `nextToken` for a page that stopped after `arn`: the position's integrity
/// tag followed by the position, hex-encoded.
```

Test coverage pins the CODE side, so only the prose may move — tests/all/list_email_contacts_page_token.rs:231-242:
```
    // The issued token still resumes, and resumes exactly where its page stopped:
    ...
        "the issued token must resume strictly after the page that cut it, got {resumed:?}"
```
(the same file's `a_token_this_listing_issued_resumes_even_after_its_contact_is_deleted`, lines 290-320, asserts the same resumption "beyond its position").

## Steps to Reproduce

1. Read services/service-com-amazonaws-notificationscontacts-notificationscontacts/src/state.rs:7-10 — the nextToken is said to name "the next page's first ARN"; read src/state.rs:526-527 for the same claim ("a page token can name the next ARN").
2. Read src/ops/list_email_contacts.rs:261-266 — the token is cut from `email_contacts.last()`, the LAST ARN the page just reported, not the first ARN of the next page.
3. Read src/ops/list_email_contacts.rs:246-254 — the next page resumes with `Bound::Excluded(arn)`, i.e. strictly after the ARN the token carries, which is only correct for "the last ARN reported" and would skip a contact if the token named the next page's first ARN.
4. Confirm which side is authoritative: tests/all/list_email_contacts_page_token.rs:231-242 asserts the issued token "must resume strictly after the page that cut it", so the handler is pinned and the two `src/state.rs` sentences are the stale side needing correction.
