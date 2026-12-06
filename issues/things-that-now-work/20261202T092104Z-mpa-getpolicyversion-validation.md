Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: c32cf2450c685c106d91316b5fb000a72e4073c0

# The policy-ARN grammar refuses a partition the member's own @pattern admits, where the sibling grammar in the same module takes care to accept one

_Filed: 2026-12-02T09:21:04Z_
_Operation: GetPolicyVersion | Class: validation_

> _Note: this issue was identified against the code base at commit `c32cf2450c685c106d91316b5fb000a72e4073c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetPolicyVersion$PolicyVersionArn` and `ListPolicyVersions$PolicyArn` are taken off the framework's constraint boundary (`skip_validation`) and judged by `crate::state::addressed_arn` instead, whose module header promises that each grammar "reproduces its member's own modelled `@pattern` and `@length`". The policy grammar does not: `QualifiedPolicyArn` / `UnqualifiedPolicyArn` place `.{1,63}` in the partition position — `.` matches a colon, so `arn:a:b:mpa:::aws:policy/Category/Name/1` is a value the member's pattern admits — but `crate::state::is_policy_arn` reads the ARN with `splitn(6, ':')` and requires the THIRD colon-separated field to be `mpa`, so any partition carrying a colon fails the service-namespace test and the value is refused as malformed.

The same module proves this is not the rule the crate intends: `is_idc_instance_arn`, whose member's pattern has `.+` in the same position, deliberately locates the resource from the LAST occurrence of the instance infix precisely because that pattern admits colons. The two sibling grammars therefore read an "any character" partition two different ways, and the policy one's own inline comment names the `.{1,63}` it does not implement.

Wire effect: on `GetPolicyVersion` and `ListPolicyVersions` such an ARN earns 400 `ValidationException` "Invalid Resource Arn" from the handler's grammar screen instead of reaching the catalog resolution that answers 404 `ResourceNotFoundException` for a policy reference the catalog does not hold; on `CreateApprovalTeam$Policies` it earns the malformed-ARN sentence instead of the attach gate's "names a policy version that does not exist" refusal.

## Evidence

The rule the module states — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state/addressed_arn.rs:28-30:
```
//! Each grammar below reproduces its member's own modelled `@pattern` and `@length`, named
//! on the function, so what this service accepts cannot drift from what the model
//! declares.
```

The member's modelled pattern (smithy_query shape="PolicyVersion"), quoted in the crate at state.rs:2693:
```
/// (`^arn:.{1,63}:mpa:::aws:policy/[a-zA-Z0-9_\.-]{1,1023}/[a-zA-Z0-9_\.-]{1,1023}/(?:[\d]+|\$DEFAULT)$`).
```

The code that is stricter than it — state.rs:2786-2802 (the comment names `.{1,63}`, the reader is colon-delimited):
```
    // `arn:<partition>:<service>:<region>:<account>:<resource>`, the resource being
    // `aws:policy/<Category>/<Name>` — which carries a colon of its own, so the ARN
    // splits into SIX fields and no more.
    let mut fields = arn.splitn(6, ':');
    if fields.next() != Some("arn") {
        return false;
    }
    // `.{1,63}` in the pattern's partition position.
    if !fields
        .next()
        .is_some_and(|partition| !partition.is_empty() && partition.len() <= 63)
    {
        return false;
    }
    if fields.next() != Some(SERVICE_ACTION_PREFIX) {
        return false;
    }
```

The sibling grammar in the same module that DOES admit a colon-bearing partition for the same reason — addressed_arn.rs:198-212:
```
/// The partition field is `.+` — any non-empty text, colons included — so the resource is
/// located from the LAST occurrence of the `sso` instance infix, which is what that greedy
/// expression matches.
...
    let Some((partition, id)) = rest.rsplit_once(IDC_INSTANCE_INFIX) else {
        return false;
    };
```

The refusal the policy grammar raises instead of a catalog lookup — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/get_policy_version.rs:191-195:
```
        if let Some(refusal) =
            crate::state::addressed_arn::malformed_policy_version_arn(&input.policy_version_arn)
        {
            return Err(GetPolicyVersionErrorModeled::ValidationException(refusal).into());
        }
```
and the boundary that no longer judges the member — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/types/get_policy_version_types.rs:14,20:
```
// `skip_validation = ["PolicyVersionArn"]`: the member targets `QualifiedPolicyArn`, whose
    skip_validation = ["PolicyVersionArn"]
```

Test coverage: the grammar rows in tests/all/policy_version_detail.rs and tests/all/policy_versions.rs exercise only `aws`-partition ARNs, so no test pins the colon-bearing partition either way.

## Steps to Reproduce

1. GET /policy-versions/arn%3Aa%3Ab%3Ampa%3A%3A%3Aaws%3Apolicy%2FIAMAuditPolicy%2FMPAApprovalTeamAuditPolicy%2F1 — a value the member's `@pattern` `^arn:.{1,63}:mpa:::aws:policy/.../.../(?:[\d]+|\$DEFAULT)$` admits (partition `a:b`).
2. Observe 400 ValidationException with Message "Invalid Resource Arn" — the malformed-ARN class.
3. Compare with GET /policy-versions/arn%3Aaws%3Ampa%3A%3A%3Aaws%3Apolicy%2FIAMAuditPolicy%2FNoSuchPolicy%2F1, a reference in the same grammar the catalog does not hold: 404 ResourceNotFoundException "The requested resource does not exist."
4. Repeat with POST /policies/{PolicyArn}/?List (ListPolicyVersions) using a colon-bearing partition: 400 instead of 404.
