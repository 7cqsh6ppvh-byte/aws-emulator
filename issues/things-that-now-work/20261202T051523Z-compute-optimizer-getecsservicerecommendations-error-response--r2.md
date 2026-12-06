Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525

# GetECSServiceRecommendations judges the filter vocabulary before serviceArns, the opposite order of all six sibling identifier-list readers

_Filed: 2026-12-02T05:15:23Z_
_Operation: GetECSServiceRecommendations | Class: error-response_

> _Note: this issue was identified against the code base at commit `44f7ffa109b2305cc9c7f7b6dc3f3e98b6a0a525`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other reader of this crate that takes an identifier list judges that list FIRST and the filter vocabulary SECOND. GetECSServiceRecommendations does the reverse: it resolves and refuses `filters` (line 269) before it looks at `serviceArns` at all (the length bound at 283 and the per-entry ARN form / cross-account checks at 289-306).

So one and the same malformed request — a `serviceArns` entry that is not an Amazon ECS service ARN (or one naming another account) sent together with a `filters` entry carrying a value outside the modelled vocabulary — is refused with the FILTER reason on this operation and with the ARN reason on GetEBSVolumeRecommendations, GetEC2InstanceRecommendations, GetRDSDatabaseRecommendations, GetIdleRecommendations, GetLicenseRecommendations and GetLambdaFunctionRecommendations. The handler's own comment claims it orders its refusals the way the rest of the service does, which is exactly what it does not do for these two members.

The refusal class and status are the same (400 InvalidParameterValueException) in both orders; what differs is which of the two reasons the caller is told, so a client (or a test) that reads the message to find out what to correct is told a different thing by this reader than by its siblings for the same shape of request.

## Evidence

The ECS reader checks the filters before the identifier list — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_ecs_service_recommendations.rs:251-253 and :266-296:
```
        // A malformed request is refused before any store is read, so
        // InvalidParameterValueException takes precedence over the opt-in gate below, as it
        // does in the other operations of this service.
...
        // The filters select "a more specific list of Amazon ECS service recommendations":
        // a name or a value outside the vocabulary the model declares is refused up front
        // ([`ecs_filters`]), and the admitted list is applied entry by entry below.
        let filters = ecs_filters(input.filters.as_deref())?;          // <- line 269
...
        if let Some(reason) = crate::state::too_many_identifiers(      // <- line 283
            "serviceArns",
            input.service_arns.as_deref().unwrap_or_default().len(),
        ) {
            return Err(invalid(reason));
        }
        for arn in input.service_arns.iter().flatten() {               // <- line 289
            let Some(reference) = crate::state::parse_ecs_service_arn(arn) else {
                return Err(invalid(format!(
                    "The value supplied for parameter serviceArns is not valid: {arn} is not the \
                     Amazon Resource Name (ARN) of an Amazon ECS service, ..."
```

Every sibling reader does the opposite — identifier list first, filters second:

* src/ops/get_ebs_volume_recommendations.rs:205-207:
```
        let requested_volumes =
            requested_volume_ids(input.volume_arns.as_deref(), &account_id, &region)?;
        let filters = volume_filters(input.filters.as_deref())?;
```
* src/ops/get_ec2_instance_recommendations.rs:213-218:
```
        let requested_instances = requested_instance_ids(&requested_arns, &account_id, &region)?;
        if let Some(reason) =
            crate::state::resource_filter_rejection(input.filters.as_deref().unwrap_or_default())
```
* src/ops/get_license_recommendations.rs:215-246: `too_many_identifiers("resourceArns", ...)` (215) and the `parse_arn` / `arn_names_other_account` loop (222-236), THEN `license_filter_rejection` (244).
* src/ops/get_rds_database_recommendations.rs:232-266: the same order (`too_many_identifiers` 232, ARN loop 243-257, `rds_filter_rejection` 264).
* src/ops/get_idle_recommendations.rs:216-247: `too_many_identifiers` (216), ARN loop (223-238), `idle_filter_rejection` (245).
* src/ops/get_lambda_function_recommendations.rs:208-213: `requested_functions(...)` then `lambda_filter_rejection`.

Test coverage: no test pins a refusal ORDER for this reader — tests/all/ecs_service_recommendations.rs:882-891 sends a bad `serviceArns` with no filters, and tests/all/cross_account_resource_arns.rs:183 / :520 send a cross-account `serviceArns` with no filters, so neither case reaches the two-violation request this issue is about (a grep for "precedence" across tests/ matches only effective_preferences_resolve_by_scope_precedence).

## Steps to Reproduce

1. Opt the account in: UpdateEnrollmentStatus {"status": "Active", "includeMemberAccounts": false}.
2. Call GetECSServiceRecommendations with BOTH members broken: {"serviceArns": ["arn:aws:ec2:us-east-1:123456789012:instance/i-0123456789abcdef0"], "filters": [{"name": "Finding", "values": ["NotAFinding"]}]}.
3. Observe the 400 InvalidParameterValueException message is about the FILTER value, not about the serviceArns entry.
4. Send the equivalent two-violation request to a sibling reader, e.g. GetEBSVolumeRecommendations {"volumeArns": ["arn:aws:ec2:us-east-1:123456789012:instance/i-0123456789abcdef0"], "filters": [{"name": "Finding", "values": ["NotAFinding"]}]} (or GetLicenseRecommendations with a non-ARN resourceArns plus a bad filter value).
5. Observe that reader answers the ARN refusal instead: the two readers disagree on which of the two reasons one request is refused with.
