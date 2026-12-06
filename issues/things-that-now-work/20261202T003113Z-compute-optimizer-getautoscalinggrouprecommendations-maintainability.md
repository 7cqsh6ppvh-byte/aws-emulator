Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: d33f9669607e6bbf12c37aad8245eaf7bc4a56ae

# Drop the unreachable cpuVendorArchitectures enum re-check in GetAutoScalingGroupRecommendations

_Filed: 2026-12-02T00:31:13Z_
_Operation: GetAutoScalingGroupRecommendations | Class: maintainability_

> _Note: this issue was identified against the code base at commit `d33f9669607e6bbf12c37aad8245eaf7bc4a56ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Three handlers of this crate read the same input member `recommendationPreferences.cpuVendorArchitectures`, and they disagree about who enforces its modelled `CpuVendorArchitecture` vocabulary.

`get_auto_scaling_group_recommendations.rs` re-implements the vocabulary check by hand and mints its own refusal sentence. Its two siblings — `get_ec2_instance_recommendations.rs` and `get_ec2_recommendation_projected_metrics.rs` — read exactly the same member and state in a comment that the modelled enum is already enforced by the request walk, so they do not re-check it.

The crate's own tests show the siblings are right: an unmodelled architecture value is refused at the request boundary with the generated message `"Invalid Cpu Vendor Architectures."`, both for the handler that has the hand-rolled check and for the one that has none. The hand-rolled branch in the Auto Scaling group handler is therefore dead code: no request can reach it, and the message it would produce (`"... is not a CPU vendor architecture."`) can never appear on the wire. It is one rule written twice — once by the generated input schema the tests pin, once by hand in a single handler — so the copies can drift (e.g. if the model adds a `CpuVendorArchitecture` value, this one handler would keep refusing it while its siblings accept it).

Fix: delete the dead branch in the Auto Scaling group handler so the member is read the way its two siblings read it. No response and no existing test changes.

## Evidence

Hand-rolled copy of the rule — `services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/get_auto_scaling_group_recommendations.rs:280-288`:
```rust
        if let Some(architecture) = requested_architectures
            .iter()
            .find(|value| !CPU_VENDOR_ARCHITECTURE_VALUES.contains(&value.as_str()))
        {
            return Err(invalid_parameter(format!(
                "The value supplied for parameter recommendationPreferences is not valid: \
                 {architecture} is not a CPU vendor architecture.",
            )));
        }
```

Sibling reading the SAME member, which states the rule is already enforced before the handler runs — `src/ops/get_ec2_instance_recommendations.rs:219-228`:
```rust
        // `cpuVendorArchitectures` selects which candidate instance types are reported:
        // ...
        // The model's own `CpuVendorArchitecture` enum is what the request boundary enforces,
        // so what reaches here is a list of architectures.
        let requested_architectures: Vec<String> = input
            .recommendation_preferences
            .as_ref()
            .and_then(|preferences| preferences.cpu_vendor_architectures.clone())
            .unwrap_or_default();
```
and `src/ops/get_ec2_recommendation_projected_metrics.rs:285-292`:
```rust
        // ... A value outside the model's own `CpuVendorArchitecture`
        // vocabulary is refused by the request walk before this handler runs, so what
        // reaches here is a list of architectures.
        let requested_architectures: Vec<String> = input
```

Proof the branch is unreachable — the test pins the BOUNDARY's message, not the handler's: `tests/all/auto_scaling_group_recommendations.rs:480-495`:
```rust
        json!({"recommendationPreferences": {"cpuVendorArchitectures": ["AWS_ARM32"]}}),
    ...
    assert_eq!(
        body["message"].as_str(),
        Some("Invalid Cpu Vendor Architectures."),
```
and the sibling WITHOUT any handler check is refused all the same — `tests/all/ec2_recommendation_projected_metrics.rs:677-685`:
```rust
    body["recommendationPreferences"] = json!({"cpuVendorArchitectures": ["Bicycle"]});
    ...
    assert_eq!(
        status, 400,
        "a CPU vendor architecture the model does not declare must be refused, got ...
```
`tests/all/modelled_constraint_refusal_class.rs:46-49` records the same policy for every modelled constraint of this service: "a request this service refuses for a value its model rejects — ... a value outside an enum's value set ... is answered with the one bad-input error class the service models".

Test coverage that must stay unchanged: `tests/all/auto_scaling_group_recommendations.rs` (`cpuVendorArchitectures` selection + the refusal above), `tests/all/ec2_recommendation_projected_metrics.rs`, `tests/all/ec2_instance_recommendations.rs:1111-1189`, `tests/all/preferred_resource_recommendation_candidates.rs:596-636`, `tests/all/modelled_constraint_refusal_class.rs`.

## Steps to Reproduce

1. Call GetAutoScalingGroupRecommendations with {"recommendationPreferences": {"cpuVendorArchitectures": ["AWS_ARM32"]}} — observe HTTP 400 with message "Invalid Cpu Vendor Architectures.", produced by the request boundary from the model's CpuVendorArchitecture enum.
2. Observe that the handler's own refusal sentence ("... is not a CPU vendor architecture.") is never produced, as pinned by tests/all/auto_scaling_group_recommendations.rs:490-495.
3. Call GetEC2RecommendationProjectedMetrics with {"recommendationPreferences": {"cpuVendorArchitectures": ["Bicycle"]}} — observe the same HTTP 400 even though that handler contains no such check (tests/all/ec2_recommendation_projected_metrics.rs:677-685).
4. Conclude src/ops/get_auto_scaling_group_recommendations.rs:280-288 is a second, unreachable copy of a rule the generated input schema already enforces, and remove it.
