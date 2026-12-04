Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: a7cf861ccf28f613e64e2b43b28c5e8fd4200451

# A request that omits certificateHashes together with another required member falls back to the framework's "Value null at 'certificateHashes'" clause this crate exists to avoid for that member

_Filed: 2026-11-29T22:49:37Z_
_Operation: GetRevocationStatus | Class: error-response_

> _Note: this issue was identified against the code base at commit `a7cf861ccf28f613e64e2b43b28c5e8fd4200451`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service.rs` states one rule about the query-bound LIST member `certificateHashes`: the framework's schema-fact clause ("Value null at '<member>' failed to satisfy constraint: Member must not be null") must never be stated for it, because "a query-bound list that is absent and a query-bound EMPTY list are the same request, so 'null' names a constraint the request may not have violated". The rewording code under that comment only honours the rule when EVERY violation in the refusal is a missing LIST member: `missing_member_refusal` returns `None` as soon as it meets a violation that is not one (service.rs:329-331), and `absent_member_refusal` returns `None` for any refusal carrying more than one violation (service.rs:350-352). So whenever `certificateHashes` is omitted ALONGSIDE another required query parameter, the refusal falls through to exactly the clause the file says the wire cannot support for that member.

The path is reachable through this same file: all five input members are `@required` + `@httpQuery`, so a request missing two of them matches no route and reaches `override_routing_error`, which builds ONE violation per missing parameter (service.rs:241-250) and then asks `override_refusal` to word them (service.rs:257). With `certificateHashes` and, say, `jobArn` absent, the answer is `2 validation errors detected: Value null at 'jobArn' failed to satisfy constraint: Member must not be null; Value null at 'certificateHashes' failed to satisfy constraint: Member must not be null` — asserting a null `certificateHashes` value, the assertion the crate's own comment calls unsupportable for a query-bound list.

The second half of the same comment block claims the opposite: "a request that left several members out — keeps the framework's own wording, which is accurate for those" (service.rs:214-216). It cannot be accurate for the list member, by the statement eleven lines above it. The single-omission case is already correct and pinned by a test; only the mixed case drifts.

## Evidence

The rule, in the handler-serving crate's own file — services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:199-210:
  "// Two classes are reworded, both of them a member the request supplied
   // nothing for, because this service's own validator refuses an absent
   // member in a voice of its own rather than in the framework's schema-fact
   // clause (\"Value null at '<member>' failed to satisfy constraint: Member
   // must not be null\"):
   //
   // - a LIST member, for which that clause asserts something the wire
   //   cannot support — a query-bound list that is absent and a query-bound
   //   EMPTY list are the same request, so \"null\" names a constraint the
   //   request may not have violated."

The contradicting claim, same comment block — src/service.rs:214-216:
  "// Every other refusal — a value present but outside a bound, a request
   // that left several members out — keeps the framework's own wording,
   // which is accurate for those."

The code that breaks the rule for a mixed refusal — src/service.rs:327-334 (`missing_member_refusal`):
  "for violation in violations {
       if violation.kind != ViolationKind::MissingRequiredMember || !is_list_member(&violation.path)
       {
           return None;
       }
       clauses.push(missing_list_member_constraint(&violation.path));
   }"
and src/service.rs:349-355 (`absent_member_refusal`):
  "let [violation] = violations else {
       return None;
   };"
so a refusal carrying the list member PLUS any other violation yields `None` from both and keeps the framework wording.

The reachable producer of such a multi-violation refusal, in the same file — src/service.rs:241-250:
  "let missing = missing_required_query_parameters(req)?;
   let violations: Vec<Violation> = missing
       .into_iter()
       .map(|member| Violation { path: member.to_string(), kind: ViolationKind::MissingRequiredMember, value: None, sensitive: false })
       .collect();"

The clause that is then rendered — vendor/smithy-schema-server/src/constraints.rs:138:
  "ViolationKind::MissingRequiredMember => \"Member must not be null\".to_string(),"
wrapped by the envelope at vendor/smithy-schema-server/src/constraints.rs:1399-1405 ("`1 validation error detected: <clause>` / `N validation errors detected: …`").

Test coverage: the SINGLE-omission cases are pinned and correct — tests/all/refusal_clause_wording.rs:109-118 asserts `format!("{list_member} must not be null or empty")` when only `certificateHashes` is omitted. The multi-omission rows pin only combinations of SINGLE-VALUE members — tests/all/refusal_clause_wording.rs:122-125:
  "for omitted in [
       vec![\"signatureTimestamp\", \"jobArn\"],
       single_value.to_vec(),
   ] {"
with `single_value` = `["signatureTimestamp", "platformId", "profileVersionArn", "jobArn"]` (lines 76-81) — so no test covers (or justifies) a refusal in which `certificateHashes` is one of several omitted members, which is the only case this issue is about.

## Steps to Reproduce

1. Read services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:199-210: for the query-bound LIST member, the framework's "Value null at '<member>' … Member must not be null" clause "asserts something the wire cannot support".
2. Read src/service.rs:327-334 and 349-355: `missing_member_refusal` bails out (`return None`) on the first violation that is not a missing LIST member, and `absent_member_refusal` bails out unless there is exactly one violation — so a refusal mixing the list member with any other violation is reworded by neither.
3. Read src/service.rs:241-250 and 257: a request that omits more than one required query parameter reaches `override_routing_error`, which builds one `MissingRequiredMember` violation per omitted parameter and offers them all to `override_refusal` at once.
4. Send `GET /revocations?signatureTimestamp=<an instant at or before now>&platformId=Notation-OCI-SHA384-ECDSA&profileVersionArn=<a 20..2048-char ARN>` (omitting both `jobArn` and `certificateHashes`) to the `data-signer` route key, as tests/all/revocation_status.rs dispatches its requests.
5. Observe the 400 body carries `2 validation errors detected: … Value null at 'certificateHashes' failed to satisfy constraint: Member must not be null` — the exact clause the file at lines 205-210 says must never be stated for that member — while omitting `certificateHashes` alone correctly answers `certificateHashes must not be null or empty` (tests/all/refusal_clause_wording.rs:109-118).
