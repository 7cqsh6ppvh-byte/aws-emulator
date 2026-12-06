Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 0718644a683bced12958bbfa91e8a60f4bc245b1

# The "re-resolve the environment after the child change and project it" step is written out once per child-mutating handler, and the copies have already drifted on which error the unreachable miss answers

_Filed: 2026-12-06T01:31:42Z_
_Operation: CreateEnvironmentHost | Class: maintainability_

> _Note: this issue was identified against the code base at commit `0718644a683bced12958bbfa91e8a60f4bc245b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Three handlers end by re-resolving the environment they just changed a child record of and projecting it into the `environmentSummary` they answer with, each spelling out the same four-line step: `state.environment_in_region(&region, &input.environment_id).map(|environment| environment.to_summary()).ok_or_else(|| <this handler's error>)?`. `DeleteEnvironment` carries the same step with `to_wire()` instead of `to_summary()`.

The copies have already drifted on the part that is supposed to be shared: for the identical, lock-held-so-unreachable miss, `CreateEnvironmentHost` answers `InternalServerException` ("The environment the host was added to is no longer stored.") while `DeleteEnvironmentHost` and `DeleteEnvironmentConnector` answer `ResourceNotFoundException(environment_not_found)`. This crate already single-homes exactly this kind of step and lets each handler supply only its own error — `ComAmazonawsEvsAmazonelasticvmwareserviceState::listed_environment` does it for the four environment-scoped lists ("All this operation adds is which of ITS modelled errors carries each outcome"). A state-module helper that answers `Option<EnvironmentSummary>` for `(region, environmentId)`, with each handler mapping `None` to the error it answers today, would leave every response byte-for-byte and every existing test unchanged.

## Evidence

COPY 1 — src/ops/create_environment_host.rs:454-464: "let environment_summary = state\n    .environment_in_region(&region, &input.environment_id)\n    .map(|environment| environment.to_summary())\n    .ok_or_else(|| {\n        CreateEnvironmentHostErrorModeled::InternalServerException(\n            InternalServerException {\n                message: \"The environment the host was added to is no longer stored.\"\n                    .to_string(),\n            },\n        )\n    })?;"

COPY 2 — src/ops/delete_environment_host.rs:290-297: "let environment_summary = state\n    .environment_in_region(&region, &input.environment_id)\n    .map(|environment| environment.to_summary())\n    .ok_or_else(|| {\n        DeleteEnvironmentHostErrorModeled::ResourceNotFoundException(\n            crate::state::environment_not_found(&input.environment_id),\n        )\n    })?;"

COPY 3 — src/ops/delete_environment_connector.rs:329-336: "let environment_summary = state\n    .environment_in_region(&region, &input.environment_id)\n    .map(|environment| environment.to_summary())\n    .ok_or_else(|| {\n        DeleteEnvironmentConnectorErrorModeled::ResourceNotFoundException(\n            crate::state::environment_not_found(&input.environment_id),\n        )\n    })?;"

COPY 4 (same shape, other projection) — src/ops/delete_environment.rs:314-321: "let deleted = state\n    .environment_in_region(&region, &input.environment_id)\n    .map(|environment| environment.to_wire())\n    .ok_or_else(|| {\n        DeleteEnvironmentErrorModeled::ResourceNotFoundException(\n            crate::state::environment_not_found(&input.environment_id),\n        )\n    })?;"

THE CRATE'S OWN PATTERN FOR THIS — src/state.rs:3716-3723 (`listed_environment`): "/// The whole two-step every list addressed to ONE environment applies, stated once … It lives beside the two halves it joins, so no two environment-scoped listings of this service can" diverge, with each handler supplying only its own error (src/ops/list_environment_hosts.rs:208-217).

Test coverage that must stay unchanged: tests/all/connectors_and_hosts.rs and tests/all/host_deletion.rs (the `environmentSummary` a host add/delete answers), tests/all/connector_deletion.rs:349,530,547 (the summary a connector delete answers), tests/all/environment_lifecycle.rs:1023-1034 (the `environment` a delete answers), tests/all/environment_child_change_stamps.rs (the stamps those summaries report).

## Steps to Reproduce

1. Open src/ops/create_environment_host.rs:454, src/ops/delete_environment_host.rs:290 and src/ops/delete_environment_connector.rs:329 side by side: the same `environment_in_region(..).map(to_summary).ok_or_else(..)` step appears three times, differing only in the error the (lock-held, unreachable) miss answers.
2. Note the drift: the same miss is an InternalServerException in one copy and a ResourceNotFoundException in the other two, so the three copies no longer agree on one rule.
3. Compare with src/state.rs:3734 `listed_environment`, the step this crate single-homes for the four list handlers and parameterises only by each operation's own error.
4. Hoist one state-module helper that answers Option<EnvironmentSummary> for (region, environmentId) and have each handler map None to the error it answers today: every response and every existing test stays as it is.
