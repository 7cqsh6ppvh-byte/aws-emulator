Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 9d3506453ab308c692f3819f68b72ced4bb8624c

# A request breaking a walk-applied constraint AND a hand-applied @pattern states only the walk's clause, so the refusal under-reports the request's violations

_Filed: 2026-12-04T22:13:15Z_
_Operation: UntagResource | Class: error-response_

> _Note: this issue was identified against the code base at commit `9d3506453ab308c692f3819f68b72ced4bb8624c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate refuses a request on its input constraints in two places that never meet:

1. `validation::ModelledValidation` (the front every modelled operation is served through) collects ONLY the framework walk's violations and, if there is at least one, answers the modelled `ValidationException` immediately — the handler never runs.
2. The three modelled `@pattern`s the walk cannot reproduce (`TagKey`'s `^(?!aws:).{1,128}$` on `UntagResource$tagKeys`, `CreateEmailContact$tags` and `TagResource$tags`; `EmailContactName`'s `[\w-.~]+`; `EmailContactAddress`'s `^(.+)@(.+)$`) are applied inside the HANDLERS.

So a single request that breaks one constraint the walk applies and one the handler applies is answered with the walk's clause alone: the envelope says `1 validation error detected`, the `fieldList` blames one member, and the second broken member is not mentioned at all. The caller fixes the member it was told about, resends, and only then learns about the other one — exactly the "one round trip at a time" the crate says it avoids. For `UntagResource` the two classes are even the same constraint class: the `arn` label's `@pattern` (walk-applied) and the `tagKeys` element `@pattern` (hand-applied) in one request produce one clause for two `@pattern` violations.

The previous round of this family was fixed only for hand-applied x hand-applied (see fixed issue `createemailcontact-error-response--r2`: the handler now judges all three patterns before refusing and states every violation it found). The walk x hand case is the remaining hole, and the crate never reaches the merge the shared tree already provides for exactly it (`service_common::unapplied_patterns::stated_together`, which this crate does not call anywhere — `grep -rn 'stated_together\|unapplied_patterns' services/service-com-amazonaws-notificationscontacts-notificationscontacts` returns nothing).

The same defect reaches `CreateEmailContact` (a `name` of 65 legal-class characters — a walk `@length` violation — together with an `emailAddress` carrying U+2028, which only the handler refuses) and `TagResource` (a tag VALUE past its modelled 256 `@length` together with a reserved `aws:` key); it is filed once because all three are served by the one front.

## Evidence

The rule this crate states for itself — tests/all/hand_applied_pattern_refusals.rs:18-23 (the suite that owns these refusals):
```
//! `N` is the number of violations the REQUEST carries, not the number the answer happens
//! to mention: one request breaking several of these patterns is refused ONCE, with a
//! clause and a blamed field for each — which is what
//! [`a_request_breaking_several_hand_applied_patterns_states_every_one`] below drives, the
//! rows of the table above each carrying exactly ONE offending value so that each
//! transcribes one clause.
```
and the rationale in src/ops/create_email_contact.rs:168-173:
```
        // handler applies all three (see `crate::state::email_contact_name_violations`,
        // ...
        // walk visits the input's members in, and the refusal states every violation they
        // found — the way the walk answers a request that breaks several constraints it can
        // apply itself, collecting them into one envelope instead of making the caller
        // discover them one round trip at a time.
```

The code that breaks it — src/service/validation.rs:203-205 (the front refuses on the walk's violations alone, before the handler):
```
                let violations =
                    service_common::validation::refusing_violations::<Op>(protocol, req);
                match boundary_exception(&violations) {
```
and its own doc, src/service/validation.rs:43-47: "The violations come from the tree's shared collector ([`service_common::validation::refusing_violations`], which drives the protocol's own deserializer and the framework's `constraints::validate` over the built input), so this front cannot refuse a different set of requests than the walk behind it — only state them in the modelled shape."

That collector carries the walk's violations and nothing else — services/common/src/validation.rs:234-239:
```
/// This is the collecting half every service that words its own pre-handler refusal needs:
/// both classes come from the framework's own machinery (the protocol's deserializer and
/// `constraints::validate` over the built input), so a caller cannot find a different set
/// of violations from the walk that follows it
```

The hand-applied half lives after it — src/ops/untag_resource.rs:169-174 and 182-183:
```
        // `arn`'s pattern is modelled in a form the centralized walk applies, so a
        // malformed ARN is already a 400 before this body runs. `tagKeys`' ELEMENT
        // pattern is not — the walk cannot compile its leading look-ahead and treats it
        // as matching every value — so this handler applies it (see
        // `crate::state::satisfies_tag_key_pattern`) before anything else: an input the
        // shape refuses is a 400 whatever resource the request names.
...
        crate::state::check_tag_key_list("tagKeys", input.tag_keys.iter().map(String::as_str))
            .map_err(UntagResourceErrorModeled::ValidationException)?;
```
The walk refusing the `arn` before either handler is pinned by tests/all/resource_tag_writes.rs:463-488 ("// `arn`'s own modelled pattern is refused at the boundary, before either handler." ... `"case {case:?}/{operation}: a malformed arn must be refused, got {status} / {body:?}"`) — every row there sends a LEGAL tag key (`untag(&em, &arn, &keys(&["team"])).await`), so no test pins the mixed answer.

The merge the tree already owns for this exact case, which this crate never calls — services/common/src/unapplied_patterns.rs:59-65:
```
//! The violations are handed back STRUCTURALLY, for the caller to state in its own service's
//! envelope and under its own error code, counted together with the ones the walk did find:
//! a request breaking an expression the boundary applies AND one it skips is still ONE
//! counted refusal. [`stated_together`] is that merge
```
(`pub fn stated_together(` at services/common/src/unapplied_patterns.rs:598).

Test coverage: tests/all/hand_applied_pattern_refusals.rs:760-830 (`aggregated_table`) spans hand-applied x hand-applied only — e.g. "all three members of one create outside their patterns" — and the suite notes at lines 299-300 that "Every row sits inside the member's own 6..254 `@length`, so only the pattern can refuse it", i.e. no row mixes a walk-applied bound with a hand-applied pattern. tests/all/refusal_wording.rs:805 pins "two offending members of one request, by the walk" (two walk violations, both stated).

## Steps to Reproduce

1. Read src/service/validation.rs:203-205: the front answers `boundary_exception(&violations)` from `refusing_violations` alone, so a request with any walk violation never reaches the handler.
2. Read src/ops/untag_resource.rs:182-183: the hand-applied `tagKeys` element pattern is checked in the handler, i.e. only for requests the front let through.
3. Send `DELETE /tags/arn:aws:notifications-contacts::000000000000:emailcontact%2Fabc?tagKeys=aws:owner` (an `arn` outside the modelled ARN pattern AND an element outside the modelled `TagKey` pattern). The answer is `400` stating `1 validation error detected: Value at 'arn' failed to satisfy constraint: Member must satisfy regular expression pattern: arn:aws:notifications-contacts::[0-9]{12}:emailcontact/[a-z0-9]{27}`, with a one-entry `fieldList` naming only `arn`; `tagKeys.1.member` is never mentioned.
4. Resend with a well-formed (but unknown) ARN and the same `tagKeys=aws:owner`: now the refusal states the `tagKeys.1.member` pattern clause — the second violation of the original request, discovered one round trip later.
5. Same shape on CreateEmailContact: POST /2022-09-19/emailcontacts with `{"name":"<65 characters of [\\w-.~]>","emailAddress":"on\u2028call@example.com"}` is answered with only the `name` length clause; the `emailAddress` pattern violation (which only the handler can see, per src/ops/create_email_contact.rs:160-166) is not stated.
6. Compare with tests/all/hand_applied_pattern_refusals.rs:18-23, which states that N is the number of violations the request carries rather than the number the answer happens to mention.
