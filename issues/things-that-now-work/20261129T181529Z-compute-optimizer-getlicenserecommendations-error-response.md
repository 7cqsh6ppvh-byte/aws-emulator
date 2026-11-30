Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 651135b49fea19905577d11cbca330c9c55975b3

# A resourceArns entry whose ARN account field is EMPTY is refused as cross-account, the one case the crate's idle reader states must not be

_Filed: 2026-11-29T18:15:29Z_
_Operation: GetLicenseRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `651135b49fea19905577d11cbca330c9c55975b3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetLicenseRecommendations validates each `resourceArns` entry with the crate's generic ARN splitter `crate::state::parse_arn`, which deliberately accepts an ARN whose account field is empty (`arn:aws:s3:::my-bucket` splits into partition `aws`, service `s3`, region ``, account ``, resource `my-bucket`). The handler then compares that empty account field with the account the request is about and refuses the request 400 `InvalidParameterValueException` carrying `crate::state::CROSS_ACCOUNT_MESSAGE` — "Invalid permission to access another account...".

That contradicts two things in this same crate:

1. The sibling reader that takes the same kind of generic ARN list, `GetIdleRecommendations`, applies an explicit extra clause for exactly this case and states why: an empty account field names NO other account, so such an ARN is just a resource the service holds no recommendation for.
2. This handler's own doc comment, which says a well-formed ARN of the requested account that the service holds no license recommendation for "selects nothing, and is not refused".

So one and the same `resourceArns` value is answered 200 with no rows by `GetIdleRecommendations` and refused 400 with a permission-denied sentence here, and the refusal claims a cross-account permission problem for a request that named no second account at all.

## Evidence

The rule, stated with its reason in the sibling reader — `services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_idle_recommendations.rs:230-235`:
```
            // The account field of an ARN is empty for the resources of a service that does
            // not scope them to an account, so such an ARN names no OTHER account: it is
            // just a resource this service holds no idle recommendation for.
            if !parsed.account_id.is_empty() && parsed.account_id != account_id {
                return Err(foreign_account());
            }
```

The same check in this handler, without that clause — `.../src/ops/get_license_recommendations.rs:222-232`:
```
        for value in &resource_arns {
            let Some(parsed) = crate::state::parse_arn(value) else {
                return Err(invalid_parameter(format!(
                    "The value supplied for parameter resourceArns is not valid: {value} is not \
                     an Amazon Resource Name (ARN)."
                )));
            };
            if parsed.account_id != account_id {
                return Err(foreign_account());
            }
        }
```

This handler's own stated rule, which the line above breaks — `.../src/ops/get_license_recommendations.rs:204-208`:
```
        // `resourceArns`: "The ARN that identifies the Amazon EC2 instance" — so each value
        // is an ARN, and one that names another account's instance asks about an account this
        // service cannot report on. WHICH resource an ARN of the requested account names is
        // not checked here: a well-formed ARN this service holds no license recommendation
        // for selects nothing, and is not refused.
```

The splitter that admits the empty account field — `.../src/state.rs:916-931`:
```
pub fn parse_arn(arn: &str) -> Option<ParsedArn<'_>> {
    let fields: Vec<&str> = arn.splitn(6, ':').collect();
    let [prefix, partition, service, region, account_id, resource] = fields.as_slice() else {
        return None;
    };
    if *prefix != "arn" || partition.is_empty() || service.is_empty() || resource.is_empty() {
        return None;
    }
```
(note: `region` and `account_id` are NOT required to be non-empty.)

The sentence the refusal carries — `.../src/state.rs:945-947`:
```
pub const CROSS_ACCOUNT_MESSAGE: &str = "Invalid permission to access another account. If \
     this is an organization account, request the management account to enable service \
     access.";
```

Test coverage: `tests/all/cross_account_resource_arns.rs` and `tests/all/license_recommendations.rs` exercise this reader's ARN handling; neither pins the empty-account-field case.

## Steps to Reproduce

1. UpdateEnrollmentStatus(status=Active) and wait for the analysis to become due.
2. Call GetIdleRecommendations with resourceArns=["arn:aws:s3:::my-bucket"] — answered 200 with an empty idleRecommendations list (the ARN names no other account, so it simply selects nothing).
3. Call GetLicenseRecommendations with resourceArns=["arn:aws:s3:::my-bucket"] — refused 400 InvalidParameterValueException "Invalid permission to access another account. If this is an organization account, request the management account to enable service access."
4. Compare with the handler's own doc at get_license_recommendations.rs:204-208, which says such an ARN "selects nothing, and is not refused".
