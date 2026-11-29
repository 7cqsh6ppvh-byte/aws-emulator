Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: config.config-rule-custom-policy-details-validated
Issue-Shape-Id: com.amazonaws.configservice#StarlingDoveService
Issue-Key: config.config-rule-custom-policy-details-validated|_error#17|AssertionError|raise AssertionError(f"expected a ClientError, but the call SUCCEEDED and returned {result!r}")

# config: PutConfigRule accepts a CUSTOM_POLICY rule whose PolicyText is not a Guard document

## Operation
PutConfigRule

## Description
This is the one leg left open from
`20261030T093351Z-config-6-net-new-behavioral-root-causes-putconfigrule.md` (now under
`issues/things-that-now-work/`, where its other five causes are closed): the two sibling legs
of the same check — `CustomPolicyDetails` absent, and a `PolicyRuntime` outside the one
expression the model publishes — are refused correctly and are pinned by
`services/service-com-amazonaws-configservice-starlingdoveservice/tests/all/custom_policy_rule_admission.rs`.

AWS: a rule whose `ConfigRule.Source.Owner` is `CUSTOM_POLICY` is evaluated by RUNNING the
Guard document in `Source.CustomPolicyDetails.PolicyText` under the runtime
`Source.CustomPolicyDetails.PolicyRuntime` names, so a document that runtime cannot read is a
rule that could never evaluate anything and is refused 400 `InvalidParameterValueException`
(Smithy: `PutConfigRule.errors` carries it, httpError 400). The recorded message is the Guard
reader's own diagnostic inside Config's sentence: `The PolicyText provided is invalid.
Runtime: ` + the runtime the request named + `, Reason: Parsing error handling rule, Error = `
+ the diagnostic, a blank line, `Error occurred ` + the diagnostic, then `\n.` — where the
diagnostic reads `Parser Error when parsing Parsing Error Error parsing file at line <line> at
column <column>, when handling <context>, fragment <the fragment of the submitted document the
reader stopped at>`. The rule does not come into existence: `DescribeConfigRules` then answers
`NoSuchConfigRuleException` and so does `GetCustomRulePolicy`.

Emulator: `src/ops/put_config_rule.rs` does not read the document at all, so such a request
answers HTTP 200 with an empty body and the rule — with a policy document that can never
evaluate — is stored.

## Why it is still open
Deciding whether a document is a Guard policy needs the Guard language's implementation, and
the only maintained one is AWS's own `cfn-guard` crate. It was implemented against that crate
(its reader, its own diagnostic, no hand-written grammar) and the merge gate rejected the
dependency on grounds no released version or feature set clears:

* `dependency_license` BLOCKER: `colored` is MPL-2.0, which the policy does not allow and which
  cannot be changed from this repository. Every published cfn-guard release depends on
  `colored` unconditionally (checked 2.0.4, 2.1.4, 3.1.2 and 3.2.1); the crate declares no
  features, so `default-features = false` removes nothing.
* `cargo_audit` BLOCKERs: the 2.x line resolves `nom 5.1.3` -> `lexical-core 0.7.6`
  (RUSTSEC-2023-0086 / GHSA-2326-pfpj-vx3h). The 3.x line avoids that one and keeps `colored`,
  so no release clears both.

No other crate in the registry implements the Guard DSL (`guard-lang` is not published), and a
hand-written parser for an expression language is what the review rules forbid — it would also
refuse documents real Config stores. Closing this leg needs either a licensable Guard
implementation or a policy that admits the one that exists.

A further unknown, for whoever picks this up: with the cfn-guard reader in place the refusal's
message matched the recorded one byte-for-byte over the whole 223-character opening the replay
discloses (the fixed text, the runtime, and the diagnostic down to the submitted fragment), and
the check still reported a mismatch — so the recorded tail differs from
`<diagnostic>\n\nError occurred <diagnostic>\n.` in some way the replay does not disclose.

## Evidence
Replay of simparity-behavioral-aws-v1: `config.config-rule-custom-policy-details-validated`
fails on this leg with `expected a ClientError, but the call SUCCEEDED and returned
{'ResponseMetadata': {'HTTPStatusCode': 200, ...}}`; the three other checks of the parent issue
pass.

## Steps to Reproduce
1. Build and boot the emulator; create a configuration recorder and a delivery channel.
2. `PutConfigRule` with `ConfigRule.Source.Owner='CUSTOM_POLICY'` and
   `CustomPolicyDetails={PolicyRuntime:'guard-2.x.x', PolicyText:'this is not guard syntax {{{ <<< '}`.
3. Observe HTTP 200 and an empty body instead of 400 `InvalidParameterValueException`, and the
   rule resolving afterwards in `DescribeConfigRules` and `GetCustomRulePolicy`.
