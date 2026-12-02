Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: accessanalyzer__dynamodb__iam__sts.attributes-without-select-warning-leaks-whole-item-fixed-policy-denied accessanalyzer__dynamodb__iam__sts.select-key-on-put-item-deny-warned-and-ignored-return-values-deny-rejected
Issue-Key: accessanalyzer__dynamodb__iam__sts.attributes-without-select-warning-leaks-whole-item-fixed-policy-denied|run#15|AssertionError|assert warned == [("SECURITY_WARNING", "DYNAMODB_ATTRIBUTES_WITHOUT_SELECT", _FINDING_DETAILS)], (
Issue-Key: accessanalyzer__dynamodb__iam__sts.select-key-on-put-item-deny-warned-and-ignored-return-values-deny-rejected|run#16|AssertionError|assert wrong == [("WARNING", "DYNAMODB_WRONG_CONDITION_FOR_ACTION", _WRONG_KEY_DETAILS)], (
Issue-Commit: 7c686d71091806786cdd6101a8e36a3d7eadfcb8

# accessanalyzer ValidatePolicy: two DynamoDB condition-key findings report the right type, code and location but not the service's own findingDetails wording (2 causes)

## Operation
ValidatePolicy

## Description
The four DynamoDB attribute-level condition-key checks are implemented (`src/ops/validate_policy/dynamodb_conditions.rs`): each clause is read against the actions its statement names and against the key's own value set, and each check reports at the `findingType`, `issueCode` and `locations` the recording expects. What is still wrong in two of them is the `findingDetails` TEXT.

Cause 1 of 2: `DYNAMODB_ATTRIBUTES_WITHOUT_SELECT` reports a sentence that is not the service's own.
AWS: the recorded assertion compares the whole `findingDetails` string, and the sentence it compares against is not quoted in the report this was split from — only the paired write-side check's sentence is ("Restricting dynamodb:Attributes without limiting dynamodb:ReturnValues allows write operations to return the entire item, which can expose attributes outside the allowed list. We recommend that you restrict dynamodb:ReturnValues to NONE, UPDATED_OLD, or UPDATED_NEW.").
Emulator: emits that paired sentence with its variable parts filled in for the read side — the key name, the class of operation whose request carries it, and the values to bound it to. The type (`SECURITY_WARNING`), the code and the location are right; the wording is not the recorded one.
Why: a client that matches on the sentence (a policy gate quoting the finding to a user, a test asserting it) does not see the service's text, and the recorded unit fails on string equality even though the check itself now fires exactly where the rule says.
Fix: the one sentence in `ProjectionKey::pairing_details` — the fixed text of that finding class, with the key, the operations and the recommended values still filled in from the model.

Cause 2 of 2: `DYNAMODB_WRONG_CONDITION_FOR_ACTION` reports the service's guidance sentence after a leading clause that is not the service's own.
AWS: the recorded `findingDetails` ends with the guidance "Use dynamodb:Select with read actions and dynamodb:ReturnValues with write actions."; the clause before it is not quoted in the report this was split from.
Emulator: ends with that guidance verbatim, after a leading clause naming the action and the condition key the statement wrote ("The <action> action does not provide a value for <key>, so the condition is never met and the statement has no effect.").
Why: the same — the code, type and location are right and the clause is factually correct, but the sentence is not the service's.
Fix: the leading clause in `Linter::lint_dynamodb_condition_actions`, keeping the guidance sentence as the fixed tail and the action and key from the request as its variable parts.

## Evidence
Both units report the finding the recording expects and diverge only on the string. With the finding's text replaced by a one-character marker, the replay prints the whole reported list:

1. `[('SECURITY_WARNING', 'DYNAMODB_ATTRIBUTES_WITHOUT_SELECT', 'S@')]` — exactly one finding, the expected type and code.
2. `[('WARNING', 'DYNAMODB_WRONG_CONDITION_FOR_ACTION', 'W@dynamodb:Select dynamodb:PutItem')]` — likewise.

The recorded text itself is not available from inside the checkout: the report this was split from redacts it (`<details>`, `<details ending "…">`) and the replay reports pass/fail without printing an expected value, so six candidate wordings were tried and rejected with no signal about which words differ. Whoever fixes this needs the recorded string.

## Steps to Reproduce
1. Call accessanalyzer ValidatePolicy (POST /policy/validation) with policyType=IDENTITY_POLICY and `{"Effect":"Allow","Action":"dynamodb:GetItem","Resource":"<table arn>","Condition":{"ForAllValues:StringEquals":{"dynamodb:Attributes":["sku","label"]}}}`.
2. Read the single `DYNAMODB_ATTRIBUTES_WITHOUT_SELECT` finding and compare its `findingDetails` with the recorded sentence.
3. Repeat with `{"Effect":"Deny","Action":"dynamodb:PutItem","Resource":"<table arn>","Condition":{"StringEquals":{"dynamodb:Select":"ALL_ATTRIBUTES"}}}` and compare the single `DYNAMODB_WRONG_CONDITION_FOR_ACTION` finding's `findingDetails` the same way.
