Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: aa2091dda4cbd2ff69401ecdce8268fdf5b203f5

# The idempotency fingerprint flattens Targets and Tags into one ambiguous "k=v" field list, so two genuinely different requests collide and a changed-parameter replay is answered 200 with the first rule

_Filed: 2026-11-29T21:23:15Z_
_Operation: CreateNotificationRule | Class: error-response_

> _Note: this issue was identified against the code base at commit `aa2091dda4cbd2ff69401ecdce8268fdf5b203f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateNotificationRule` decides whether a `ClientRequestToken` may be replayed by comparing a SHA-256 fingerprint of the request's parameters. Every collection member is rendered into that fingerprint as a single `format!("{k}={v}")` / `format!("{type}={address}")` string, and all three collections are appended into ONE flat `Vec<String>` that is then joined on `\u{1f}`. Neither the inner `=` separator nor the section boundary is unambiguous for `Tags`:

* `TagKey` and `TagValue` both allow `=` (their pattern is `^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$`), so the tag map `{"a=b": "c"}` and the tag map `{"a": "b=c"}` render to the identical field `a=b=c`;
* a tag renders exactly like a target, so `Targets=[{TargetType:"SNS", TargetAddress:"arn:aws:sns:us-east-1:123456789012:a"}]` with no tags and `Targets=[]` with `Tags={"SNS": "arn:aws:sns:us-east-1:123456789012:a"}` produce the same single field (that ARN is a legal `TagValue`: its characters are all letters, digits, `:`, `-` and `.`).

In both cases the second request — a DIFFERENT request, in the second case one that asks for no targets at all — fingerprints equal to the first. Sent under the same token it takes the replay branch and is answered HTTP 200 with the FIRST rule's ARN; nothing of the second request is stored, and the `ValidationException` the handler itself reserves for "already used with different parameters" is never produced. The handler's own module doc quotes the model sentence that this check exists to honour.

This is a different defect from the already-FIXED CreateNotificationRule/error-response issue (order-sensitivity, fixed by routing all three collections through `canonical_collection`): that one refused an identical request, this one accepts a different one. It is also distinct from the open CreateNotificationRule/wrong-behavior issue (the ledger key not carrying the region), which is about WHICH record a token resolves to, not about which requests are considered equal.

## Evidence

The model sentence the check implements — `smithy_query(query="operation",operation="CreateNotificationRule")`, member `ClientRequestToken`, quoted verbatim in the handler's own module doc at `src/ops/create_notification_rule.rs:39-45`:
> "A unique, client-generated idempotency token that, when provided in a request, ensures the request cannot be repeated with a changed parameter. If a request with the same parameters is received and a token is included, the request returns information about the initial request that used that token."

The ambiguous encoding — `src/ops/create_notification_rule.rs:240-257`:
```
        let mut fields = vec![
            input.name.clone(),
            input.resource.clone(),
            input.detail_type.clone(),
            status.clone(),
        ];
        fields.extend(st::canonical_collection(
            input.event_type_ids.iter().cloned(),
        ));
        fields.extend(st::canonical_collection(
            targets
                .iter()
                .map(|t| format!("{}={}", t.target_type, t.target_address)),
        ));
        fields.extend(st::canonical_collection(
            tags.iter().map(|(k, v)| format!("{k}={v}")),
        ));
        let fingerprint = st::fingerprint(&fields);
```
The helper's own collision claim, which only covers the OUTER separator — `src/state.rs:723-727`:
```
pub fn fingerprint(fields: &[String]) -> String {
    // `\u{1f}` (unit separator) cannot appear in any of the modelled patterns these
    // fields come from, so joining on it cannot make two different requests collide.
    sha256_hex(&fields.join("\u{1f}"))
}
```
The model values that break it — `smithy_query(query="shape",shape="TagKey,TagValue")`:
```
"TagKey": {"type": "string", "length": {"min": 1, "max": 128}, "pattern": "^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$"},
"TagValue": {"type": "string", "length": {"min": 0, "max": 256}, "pattern": "^([\\p{L}\\p{Z}\\p{N}_.:/=+\\-@]*)$"}
```
(`=` is inside the character class, so `a=b` is a legal key and `b=c` a legal value; `Target$TargetType`'s `^[A-Za-z]+$` means the collision cannot arise within the targets section, only between the sections and inside tags.)

The replay branch that is then taken — `src/ops/create_notification_rule.rs:269-280`:
```
        if let Some(token) = input.client_request_token.as_deref() {
            if let Some(previous) = store.idempotent_request(Self::NAME, token) {
                if previous.fingerprint != fingerprint {
                    return Err(invalid(format!(
                        "ClientRequestToken {token} was already used with different parameters"
                    )));
                }
                // Same token, same parameters: report the rule that token created.
                return Ok(CreateNotificationRuleOutput {
                    arn: Some(previous.arn.clone()),
                });
```
Test coverage: the idempotency suites pin only byte-identical replays and reordered collections — `an_idempotency_token_replays_the_first_rule` (`tests/all/notification_rule_lifecycle.rs:665-717`, whose changed-parameter row varies only `Name`, line 704-705) and `an_idempotent_replay_ignores_the_order_a_collection_was_listed_in` (`tests/all/notification_rule_lifecycle.rs:747-809`, whose tag map is `"Tags": { "Team": "dev", "env": "prod" }`, line 776). No test anywhere in `tests/` uses a tag key or value containing `=` (grep for `"Tags": {` over `tests/` returns only simple alphabetic keys).

## Steps to Reproduce

1. POST /createNotificationRule with {"Name":"collide","Resource":"arn:aws:codecommit:us-east-1:123456789012:MyRepo","DetailType":"BASIC","EventTypeIds":["codecommit-repository-pull-request-created"],"Targets":[],"Tags":{"a=b":"c"},"ClientRequestToken":"collide-token"} -> 200 with Arn R1.
2. POST the same request again, changing ONLY the tag map to {"a":"b=c"} (a different key and a different value), same token -> 200 with Arn R1 instead of the 400 ValidationException "ClientRequestToken collide-token was already used with different parameters" the handler answers for a changed parameter.
3. POST /describeNotificationRule {"Arn":"R1"} -> Tags still {"a=b":"c"}: the second request's tag map was never stored and no second rule exists (confirm with POST /listNotificationRules {}).
4. Second collision, across the section boundary: POST /createNotificationRule with {"Name":"cross","Resource":"arn:aws:codecommit:us-east-1:123456789012:MyRepo","DetailType":"BASIC","EventTypeIds":["codecommit-repository-pull-request-created"],"Targets":[{"TargetType":"SNS","TargetAddress":"arn:aws:sns:us-east-1:123456789012:a"}],"ClientRequestToken":"cross-token"} -> 200 with Arn R2.
5. POST /createNotificationRule with the same scalars but {"Targets":[],"Tags":{"SNS":"arn:aws:sns:us-east-1:123456789012:a"}} and the same token -> 200 with Arn R2, i.e. a request that asks for NO targets is served the rule that has one.
