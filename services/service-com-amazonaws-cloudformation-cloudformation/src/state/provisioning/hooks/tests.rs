// SPDX-License-Identifier: CC0-1.0

//! Which Hook a declaration activates, and which resource action of which stack it is
//! invoked for.

use super::*;

/// One Hook resource as a stack records it: the declaration under test, under the registry
/// ARN such a resource is known by.
fn hook_resource(properties: Value) -> StoredResource {
    StoredResource {
        logical_id: "Hook".to_string(),
        resource_type: LAMBDA_HOOK.to_string(),
        physical_resource_id:
            "arn:aws:cloudformation:us-east-1:000000000000:type/hook/Private-Sqs-Lh".to_string(),
        attributes: ::std::collections::BTreeMap::new(),
        metadata: None,
        properties,
        materialised: false,
        deletion_policy: None,
        update_replace_policy: None,
    }
}

/// One targeted resource: the type and logical id a Hook is asked about.
fn target(resource_type: &str) -> StoredResource {
    StoredResource {
        logical_id: "Queue".to_string(),
        resource_type: resource_type.to_string(),
        physical_resource_id: "allow-q".to_string(),
        attributes: ::std::collections::BTreeMap::new(),
        metadata: None,
        properties: ::serde_json::json!({ "QueueName": "allow-q" }),
        materialised: false,
        deletion_policy: None,
        update_replace_policy: None,
    }
}

/// The declaration the suites below vary: an enabled Lambda Hook targeting the CREATE of one
/// resource type at `PRE_PROVISION`, for one stack.
fn declaration() -> Value {
    ::serde_json::json!({
        "Alias": "Private::Sqs::Lh",
        "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
        "ExecutionRole": "arn:aws:iam::000000000000:role/hook",
        "FailureMode": "FAIL",
        "HookStatus": "ENABLED",
        "TargetOperations": ["RESOURCE"],
        "TargetFilters": {
            "Actions": ["CREATE"],
            "InvocationPoints": ["PRE_PROVISION"],
            "TargetNames": ["AWS::SQS::Queue"],
        },
        "StackFilters": {
            "FilteringCriteria": "ALL",
            "StackNames": { "Include": ["allow-stack"] },
        },
    })
}

/// A declaration activates a Hook exactly when it states one that can be invoked: the type is
/// one of the two Hook types a template activates, its `HookStatus` is `ENABLED`, and it names
/// the handler whose answer is the verdict — the function of a Lambda Hook, the rule set of a
/// Guard Hook.
///
/// The rows differ along what the rule generalises over: the resource type declared, the
/// status stated, and whether a handler is named at all.
#[test]
fn only_an_enabled_hook_naming_a_function_is_activated() {
    let rows: Vec<(&str, StoredResource, bool)> = vec![
        ("an enabled Lambda Hook", hook_resource(declaration()), true),
        (
            "a DISABLED Lambda Hook",
            hook_resource(::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
                "HookStatus": "DISABLED",
                "TargetOperations": ["RESOURCE"],
            })),
            false,
        ),
        (
            "a Lambda Hook stating no status at all",
            hook_resource(::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
            })),
            false,
        ),
        (
            "an enabled Lambda Hook naming no function",
            hook_resource(::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "HookStatus": "ENABLED",
            })),
            false,
        ),
        (
            "a GUARD Hook naming no rule set",
            StoredResource {
                resource_type: "AWS::CloudFormation::GuardHook".to_string(),
                ..hook_resource(declaration())
            },
            false,
        ),
        (
            "an enabled GUARD Hook naming its rule set",
            StoredResource {
                resource_type: "AWS::CloudFormation::GuardHook".to_string(),
                properties: ::serde_json::json!({
                    "Alias": "Private::Sqs::Gh",
                    "RuleLocation": { "Uri": "s3://rules/encryption.guard" },
                    "HookStatus": "ENABLED",
                    "TargetOperations": ["STACK"],
                }),
                ..hook_resource(declaration())
            },
            true,
        ),
        ("the targeted resource itself", target("AWS::SQS::Queue"), false),
    ];
    for (case, resource, activates) in rows {
        let read = ActivatedHook::read(&resource);
        assert_eq!(
            read.is_some(),
            activates,
            "case {case:?}: expected activation to be {activates}, got {read:?}"
        );
    }
}

/// The Hook's own TYPE NAME is the `Alias` its declaration states; a declaration stating none
/// leaves it on the name CloudFormation generated for the resource, which is the last segment
/// of the registry ARN it is known by read back as a type name.
#[test]
fn the_hooks_type_name_is_its_alias() {
    let aliased = ActivatedHook::read(&hook_resource(declaration()))
        .expect("an enabled Hook naming a function is activated");
    assert_eq!(
        aliased.type_name, "Private::Sqs::Lh",
        "case \"a declaration stating an alias\": expected the alias, got {aliased:?}"
    );
    let unaliased = ActivatedHook::read(&hook_resource(::serde_json::json!({
        "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
        "HookStatus": "ENABLED",
    })))
    .expect("an enabled Hook naming a function is activated");
    assert_eq!(
        unaliased.type_name, "Private::Sqs::Lh",
        "case \"a declaration stating no alias\": expected the generated name, got {unaliased:?}"
    );
    // ...and the mode a declaration states nothing for is the one that refuses: "FAIL stops
    // provisioning resources".
    assert_eq!(
        unaliased.failure_mode, "FAIL",
        "case \"a declaration stating no failure mode\": expected FAIL, got {unaliased:?}"
    );
}

/// A Hook is invoked for the stacks its `StackFilters` admit: an `Include` list admits the
/// stacks it names and no others, an `Exclude` list keeps the stacks it names out,
/// `FilteringCriteria` decides how two stated filters combine, and a declaration stating no
/// filter at all admits every stack.
#[test]
fn the_stack_filters_decide_which_stacks_a_hook_runs_for() {
    let rows: Vec<(&str, Value, &str, bool)> = vec![
        (
            "an included stack",
            ::serde_json::json!({ "StackNames": { "Include": ["allow-stack", "deny-stack"] } }),
            "deny-stack",
            true,
        ),
        (
            "a stack no Include names",
            ::serde_json::json!({ "StackNames": { "Include": ["allow-stack"] } }),
            "other-stack",
            false,
        ),
        (
            "an excluded stack",
            ::serde_json::json!({ "StackNames": { "Exclude": ["other-stack"] } }),
            "other-stack",
            false,
        ),
        (
            "a stack no Exclude names",
            ::serde_json::json!({ "StackNames": { "Exclude": ["other-stack"] } }),
            "allow-stack",
            true,
        ),
        (
            "both filters under ALL, where only one matches",
            ::serde_json::json!({
                "FilteringCriteria": "ALL",
                "StackNames": { "Include": ["allow-stack"], "Exclude": ["allow-stack"] },
            }),
            "allow-stack",
            false,
        ),
        (
            "both filters under ANY, where only one matches",
            ::serde_json::json!({
                "FilteringCriteria": "ANY",
                "StackNames": { "Include": ["allow-stack"], "Exclude": ["allow-stack"] },
            }),
            "allow-stack",
            true,
        ),
        ("no stack filter at all", Value::Null, "any-stack", true),
    ];
    for (case, stack_filters, stack_name, targeted) in rows {
        let mut properties = declaration();
        match stack_filters {
            Value::Null => {
                properties
                    .as_object_mut()
                    .expect("the declaration is an object")
                    .remove("StackFilters");
            }
            stated => {
                properties
                    .as_object_mut()
                    .expect("the declaration is an object")
                    .insert("StackFilters".to_string(), stated);
            }
        }
        let hook = ActivatedHook::read(&hook_resource(properties))
            .expect("an enabled Hook naming a function is activated");
        assert_eq!(
            hook.targets_stack(stack_name),
            targeted,
            "case {case:?}: expected stack {stack_name:?} to be targeted={targeted}, got \
             {hook:?}"
        );
    }
}

/// A Hook is invoked against a resource for the action, point and type its `TargetOperations`
/// and `TargetFilters` select — with an empty list stating no filter on its dimension, and an
/// explicit `Targets` entry selecting exactly one combination.
#[test]
fn the_target_filters_decide_which_resource_actions_a_hook_runs_for() {
    struct Row {
        case: &'static str,
        properties: Value,
        action: &'static str,
        point: &'static str,
        target_name: &'static str,
        targeted: bool,
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "the action, point and type the filters state",
            properties: declaration(),
            action: "CREATE",
            point: "PRE_PROVISION",
            target_name: "AWS::SQS::Queue",
            targeted: true,
        },
        Row {
            case: "an action the filters do not state",
            properties: declaration(),
            action: "DELETE",
            point: "PRE_PROVISION",
            target_name: "AWS::SQS::Queue",
            targeted: false,
        },
        Row {
            case: "a type the filters do not state",
            properties: declaration(),
            action: "CREATE",
            point: "PRE_PROVISION",
            target_name: "AWS::S3::Bucket",
            targeted: false,
        },
        Row {
            case: "a Hook stating only the target names",
            properties: ::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
                "HookStatus": "ENABLED",
                "TargetOperations": ["RESOURCE"],
                "TargetFilters": { "TargetNames": ["AWS::S3::Bucket"] },
            }),
            action: "UPDATE",
            point: "PRE_PROVISION",
            target_name: "AWS::S3::Bucket",
            targeted: true,
        },
        Row {
            case: "a Hook that targets the STACK rather than its resources",
            properties: ::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
                "HookStatus": "ENABLED",
                "TargetOperations": ["STACK"],
                "TargetFilters": { "TargetNames": ["AWS::SQS::Queue"] },
            }),
            action: "CREATE",
            point: "PRE_PROVISION",
            target_name: "AWS::SQS::Queue",
            targeted: false,
        },
        Row {
            case: "an explicit Targets triple the action matches",
            properties: ::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
                "HookStatus": "ENABLED",
                "TargetOperations": ["RESOURCE"],
                "TargetFilters": {
                    "Targets": [{
                        "Action": "CREATE",
                        "InvocationPoint": "PRE_PROVISION",
                        "TargetName": "AWS::SQS::Queue",
                    }],
                },
            }),
            action: "CREATE",
            point: "PRE_PROVISION",
            target_name: "AWS::SQS::Queue",
            targeted: true,
        },
        Row {
            case: "an explicit Targets triple the action does not match",
            properties: ::serde_json::json!({
                "Alias": "Private::Sqs::Lh",
                "LambdaFunction": "arn:aws:lambda:us-east-1:000000000000:function:hook",
                "HookStatus": "ENABLED",
                "TargetOperations": ["RESOURCE"],
                "TargetFilters": {
                    "Targets": [{
                        "Action": "UPDATE",
                        "InvocationPoint": "PRE_PROVISION",
                        "TargetName": "AWS::SQS::Queue",
                    }],
                },
            }),
            action: "CREATE",
            point: "PRE_PROVISION",
            target_name: "AWS::SQS::Queue",
            targeted: false,
        },
    ];
    for row in rows {
        let Row {
            case,
            properties,
            action,
            point,
            target_name,
            targeted,
        } = row;
        let hook = ActivatedHook::read(&hook_resource(properties))
            .expect("an enabled Hook naming a function is activated");
        assert_eq!(
            hook.targets_resource(action, point, target_name),
            targeted,
            "case {case:?}: expected {action}/{point}/{target_name} to be targeted={targeted}, \
             got {hook:?}"
        );
    }
}

/// A Hook is invoked against the stack OPERATION exactly when its `TargetOperations` names the
/// stack, and then for the actions and points its `TargetFilters` admit — the two dimensions a
/// stack operation has. A declaration stating explicit `Targets` names resource types, so it
/// states no stack target at all.
#[test]
fn the_target_operations_decide_which_stack_operations_a_hook_runs_for() {
    struct Row {
        case: &'static str,
        properties: Value,
        action: &'static str,
        point: &'static str,
        targeted: bool,
    }
    /// A Guard Hook as the enforce-a-rule-set shape declares one: it judges the stack
    /// OPERATION, so its rule set is evaluated over the template that operation deploys.
    fn guard_hook(filters: Value, operations: Value) -> Value {
        let mut declaration = ::serde_json::json!({
            "Alias": "Private::Enforce::Gh",
            "RuleLocation": { "Uri": "s3://rules/encryption.guard" },
            "HookStatus": "ENABLED",
            "TargetOperations": operations,
        });
        if !filters.is_null() {
            declaration
                .as_object_mut()
                .expect("the declaration is an object")
                .insert("TargetFilters".to_string(), filters);
        }
        declaration
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "a stack-target Hook stating no target filters",
            properties: guard_hook(Value::Null, ::serde_json::json!(["STACK"])),
            action: "CREATE",
            point: "PRE_PROVISION",
            targeted: true,
        },
        Row {
            case: "the same Hook on an UPDATE of the stack",
            properties: guard_hook(Value::Null, ::serde_json::json!(["STACK"])),
            action: "UPDATE",
            point: "PRE_PROVISION",
            targeted: true,
        },
        Row {
            case: "a stack-target Hook whose filters state only one action",
            properties: guard_hook(
                ::serde_json::json!({ "Actions": ["CREATE"] }),
                ::serde_json::json!(["STACK"]),
            ),
            action: "UPDATE",
            point: "PRE_PROVISION",
            targeted: false,
        },
        Row {
            case: "a stack-target Hook whose filters state that action",
            properties: guard_hook(
                ::serde_json::json!({ "Actions": ["CREATE", "UPDATE"] }),
                ::serde_json::json!(["STACK"]),
            ),
            action: "UPDATE",
            point: "PRE_PROVISION",
            targeted: true,
        },
        Row {
            case: "a Hook that targets the RESOURCES of the operation",
            properties: guard_hook(Value::Null, ::serde_json::json!(["RESOURCE"])),
            action: "CREATE",
            point: "PRE_PROVISION",
            targeted: false,
        },
        Row {
            case: "a Hook that targets both",
            properties: guard_hook(Value::Null, ::serde_json::json!(["RESOURCE", "STACK"])),
            action: "CREATE",
            point: "PRE_PROVISION",
            targeted: true,
        },
        Row {
            case: "a stack-target Hook stating explicit resource Targets",
            properties: guard_hook(
                ::serde_json::json!({
                    "Targets": [{
                        "Action": "CREATE",
                        "InvocationPoint": "PRE_PROVISION",
                        "TargetName": "AWS::SQS::Queue",
                    }],
                }),
                ::serde_json::json!(["STACK"]),
            ),
            action: "CREATE",
            point: "PRE_PROVISION",
            targeted: false,
        },
    ];
    for row in rows {
        let Row {
            case,
            properties,
            action,
            point,
            targeted,
        } = row;
        let hook = ActivatedHook::read(&StoredResource {
            resource_type: GUARD_HOOK.to_string(),
            properties,
            ..hook_resource(Value::Null)
        })
        .expect("an enabled Hook naming its rule set is activated");
        assert_eq!(
            hook.targets_stack_operation(action, point),
            targeted,
            "case {case:?}: expected the {action}/{point} stack operation to be \
             targeted={targeted}, got {hook:?}"
        );
    }
}

/// The VERDICT is the one the handler's answer states: `SUCCESS` passes the target,
/// `FAILED` refuses it — each carrying the message the handler returned — and an answer that
/// states no `hookStatus` at all is a Hook that FAILED rather than one that passed.
#[test]
fn the_handlers_answer_is_the_verdict() {
    let rows: Vec<(&str, Vec<u8>, &str, Option<&str>)> = vec![
        (
            "a handler that passed the target",
            br#"{"hookStatus":"SUCCESS","message":"compliant"}"#.to_vec(),
            "HOOK_COMPLETE_SUCCEEDED",
            Some("compliant"),
        ),
        (
            "a handler that refused the target",
            br#"{"hookStatus":"FAILED","errorCode":"NonCompliant","message":"refused"}"#.to_vec(),
            "HOOK_COMPLETE_FAILED",
            Some("refused"),
        ),
        (
            "a handler that stated no message",
            br#"{"hookStatus":"SUCCESS"}"#.to_vec(),
            "HOOK_COMPLETE_SUCCEEDED",
            None,
        ),
        (
            "a handler that stated no status",
            br#"{"message":"nothing about the target"}"#.to_vec(),
            "HOOK_FAILED",
            Some(NO_HOOK_STATUS),
        ),
        ("an empty answer", Vec::new(), "HOOK_FAILED", Some(NO_HOOK_STATUS)),
        (
            "an answer that is not a document at all",
            b"not json".to_vec(),
            "HOOK_FAILED",
            Some(NO_HOOK_STATUS),
        ),
    ];
    for (case, payload, status, reason) in rows {
        let verdict = verdict_of(&payload);
        assert_eq!(
            verdict.status, status,
            "case {case:?}: expected {status}, got {:?}",
            verdict.status
        );
        assert_eq!(
            verdict.reason.as_deref(),
            reason,
            "case {case:?}: expected the reason {reason:?}, got {:?}",
            verdict.reason
        );
        assert_eq!(
            verdict.passed(),
            status == "HOOK_COMPLETE_SUCCEEDED",
            "case {case:?}: only a Hook that completed succeeded passes its target"
        );
    }
    // Nothing a handler answers sizes an event: a message past the modelled
    // `HookStatusReason` length is cut to it.
    let long = "x".repeat(MAX_STATUS_REASON_CHARS * 2);
    let answered = ::serde_json::json!({ "hookStatus": "FAILED", "message": long }).to_string();
    let verdict = verdict_of(answered.as_bytes());
    assert_eq!(
        verdict.reason.map(|reason| reason.chars().count()),
        Some(MAX_STATUS_REASON_CHARS),
        "case \"a message past the modelled length\": expected it cut to the member's length"
    );
}

/// What a resource a `FAIL`-mode Hook refused reports: the sentence names the Hook that
/// stopped it, and quotes what that Hook reported where it reported anything.
#[test]
fn a_vetoed_resource_reports_the_hook_that_stopped_it() {
    let quoted = hook_refused_reason("Private::Sqs::Lh", Some("deny- names are refused"));
    assert_eq!(
        quoted,
        "The following hook(s) failed: [Private::Sqs::Lh] : deny- names are refused",
        "case \"a Hook that reported a message\": expected the message quoted, got {quoted:?}"
    );
    let unquoted = hook_refused_reason("Private::Sqs::Lh", None);
    assert_eq!(
        unquoted, "The following hook(s) failed: [Private::Sqs::Lh]",
        "case \"a Hook that reported nothing\": expected the Hook named, got {unquoted:?}"
    );
}
