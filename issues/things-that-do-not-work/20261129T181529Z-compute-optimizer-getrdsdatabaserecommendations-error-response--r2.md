Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 651135b49fea19905577d11cbca330c9c55975b3

# A resourceArns entry whose ARN account field is EMPTY is refused as cross-account, against the rule the crate's idle reader states for the same ARN shape

_Filed: 2026-11-29T18:15:29Z_
_Operation: GetRDSDatabaseRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `651135b49fea19905577d11cbca330c9c55975b3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetRDSDatabaseRecommendations validates each `resourceArns` entry with the crate's generic `crate::state::parse_arn`, which accepts an ARN whose account field is empty (the ARNs of services that do not scope resources to an account, e.g. `arn:aws:s3:::my-bucket`). It then compares that empty account field against the account the request is about and refuses the whole request 400 `InvalidParameterValueException` with `crate::state::CROSS_ACCOUNT_MESSAGE` ("Invalid permission to access another account...").

The only other reader of this crate that takes a generic ARN list, `GetIdleRecommendations`, guards exactly this case with an explicit `!parsed.account_id.is_empty() &&` clause and states the reason in a comment: an empty account field names no OTHER account, so the ARN is just a resource the service holds no recommendation for. This handler skips that clause, so the same input is answered 200-with-no-rows by one reader and refused with a permission sentence here — for a request that named no second account.

This also breaks the handler's own stated rule two lines above the check: "a well-formed ARN this service holds no database recommendation for selects nothing, and is not refused".

## Evidence

The rule and its reason, in the sibling reader — `services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_idle_recommendations.rs:230-235`:
```
            // The account field of an ARN is empty for the resources of a service that does
            // not scope them to an account, so such an ARN names no OTHER account: it is
            // just a resource this service holds no idle recommendation for.
            if !parsed.account_id.is_empty() && parsed.account_id != account_id {
                return Err(foreign_account());
            }
```

The check in this handler, without that clause — `.../src/ops/get_rds_database_recommendations.rs:243-253`:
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

This handler's own stated rule — `.../src/ops/get_rds_database_recommendations.rs:218-225`:
```
        // `resourceArns`: "The ARN that identifies the Amazon Aurora or RDS database" — so
        // each value is an ARN, and one whose ACCOUNT field names an account other than the
        // one this request is about asks about a database this service cannot report on,
        // ... WHICH resource an ARN of the requested account
        // names is not checked here: a well-formed ARN this service holds no database
        // recommendation for selects nothing, and is not refused.
```

The splitter that admits an empty account field — `.../src/state.rs:916-923` (`region` and `account_id` are not required to be non-empty, only `partition`, `service` and `resource` are).

The sentence the refusal carries — `.../src/state.rs:945-947`: `"Invalid permission to access another account. If this is an organization account, request the management account to enable service access."`

The same gap exists on the single-ARN sibling `GetRDSDatabaseRecommendationProjectedMetrics`, which routes an empty account field through `is_foreign_account` (`crate::state::is_foreign_account("")` is `true` because `.../src/state.rs:1008-1010` is `account_id != ::engine::emulator_account_id()`) — `.../src/ops/get_rds_database_recommendation_projected_metrics.rs:228-232` — although its own comment at lines 214-220 says "a well-formed ARN this service holds no database analysis for is reported as a missing resource below, not refused".

Test coverage: `tests/all/cross_account_resource_arns.rs` and `tests/all/rds_database_recommendations.rs` cover this reader's ARN handling; neither pins the empty-account-field case.

## Steps to Reproduce

1. UpdateEnrollmentStatus(status=Active) and wait for the analysis to become due.
2. Call GetIdleRecommendations with resourceArns=["arn:aws:s3:::my-bucket"] — 200, empty list.
3. Call GetRDSDatabaseRecommendations with resourceArns=["arn:aws:s3:::my-bucket"] — 400 InvalidParameterValueException "Invalid permission to access another account...", although no other account was named.
4. Call GetRDSDatabaseRecommendationProjectedMetrics with resourceArn="arn:aws:s3:::my-bucket", stat=Average, period=3600 and any forward window — also 400 with the same cross-account sentence, although the handler's comment says such an ARN is "reported as a missing resource below, not refused".
