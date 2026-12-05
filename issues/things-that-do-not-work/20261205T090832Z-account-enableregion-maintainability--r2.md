Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: f8d9d7b611fe9c9dbb200b0083e2dfdf2461d402

# The Region-opt transition decision (settle, then start / conflict / no-op) is written out twice, once per direction, instead of once beside its sibling Region rules in state.rs

_Filed: 2026-12-05T09:08:32Z_
_Operation: EnableRegion | Class: maintainability_

> _Note: this issue was identified against the code base at commit `f8d9d7b611fe9c9dbb200b0083e2dfdf2461d402`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other rule the two Region-opt calls share is stated ONCE in `state.rs` and called from both handlers: which Regions can be an opt target (`region_opt_target`), the conflict payload (`region_opt_in_progress`), the catalog lookup (`region_kind`/`catalog_region_status`), the clock settle (`Account::settle_region_opts`) and the status read (`Account::region_opt_state`). The state module even states that principle for the target half: "The ONE statement of that rule. `EnableRegion` and `DisableRegion` both decide through it ... so which Regions count as opt targets, and which refusal every other case earns, changes here alone and cannot drift between the two operations."

The TRANSITION rule itself — the last thing an opt call decides — is the one rule that is NOT stated once. It is written out twice, in mirror image, inside the two handlers: settle the account's opt statuses, read the settled status, then (a) from the opposite TERMINAL status write the transient status with `ready_at: now + REGION_OPT_TRANSITION`, (b) from the opposite TRANSIENT status refuse with `region_opt_in_progress(&region_name, status.as_wire())`, (c) otherwise do nothing and answer 200. Three branches, the due-instant computation and the conflict mapping all exist in two copies, so a change to any of them (a different due instant, an extra admitted source status, a conflict that should also fire from a terminal status) has to be made in both places and silently diverges if it is made in one. That is the same drift risk the crate already removed for the account-target composition and for the `AlternateContactType` mapping.

No response and no test needs to change: the one decision can live in `state.rs` beside `region_opt_target` (for example an `Account` method taking the asked-for direction and returning `Result<(), ConflictException>`), with each handler keeping only the mapping into its own operation's error enum — exactly the shape the crate already uses for `region_opt_target`, `creatable_account_mut` and `alternate_contact_type_target`.

## Evidence

Copy 1 — services/service-com-amazonaws-account-account/src/ops/enable_region.rs:232-258:
```
        account.settle_region_opts(now);
        match account.region_opt_state(&region_name, RegionKind::OptIn, now) {
            // Not opted in: the opt-in starts now and completes once the clock
            // reaches the stored instant.
            RegionOptState::Disabled => {
                account.region_opt_status.insert(
                    region_name,
                    RegionOptState::Enabling {
                        ready_at: now + crate::state::REGION_OPT_TRANSITION,
                    },
                );
            }
            status @ RegionOptState::Disabling { .. } => {
                return Err(EnableRegionErrorModeled::ConflictException(
                    crate::state::region_opt_in_progress(&region_name, status.as_wire()),
                )
                .into())
            }
            _ => {}
        }
```

Copy 2 — services/service-com-amazonaws-account-account/src/ops/disable_region.rs:233-259:
```
        account.settle_region_opts(now);
        match account.region_opt_state(&region_name, RegionKind::OptIn, now) {
            // Opted in: the opt-out starts now and completes once the clock
            // reaches the stored instant.
            RegionOptState::Enabled => {
                account.region_opt_status.insert(
                    region_name,
                    RegionOptState::Disabling {
                        ready_at: now + crate::state::REGION_OPT_TRANSITION,
                    },
                );
            }
            status @ RegionOptState::Enabling { .. } => {
                return Err(DisableRegionErrorModeled::ConflictException(
                    crate::state::region_opt_in_progress(&region_name, status.as_wire()),
                )
                .into())
            }
            _ => {}
        }
```

The crate's own stated principle for the SIBLING half of the same decision — services/service-com-amazonaws-account-account/src/state.rs:699-704:
```
/// The ONE statement of that rule. `EnableRegion` and `DisableRegion` both
/// decide through it — after the account-target rule, which is one decision
/// taken whole before a handler decides anything of its own, and before the
/// store is touched, so a refused call writes nothing — so which Regions count
/// as opt targets, and which refusal every other case earns, changes here alone
/// and cannot drift between the two operations.
```
and services/service-com-amazonaws-account-account/src/state.rs:57-64, which names the Region slice's single decision points (`REGION_CATALOG`, `region_opt_target`) but no single place for the transition.

Test coverage that pins both copies' behaviour (so a consolidation is verifiable without changing a single assertion):
- services/service-com-amazonaws-account-account/tests/all/region_opt_in.rs:260 `an_opt_in_region_starts_disabled_and_round_trips_through_both_transitions` — asserts DISABLED -> ENABLING -> ENABLED -> DISABLING -> DISABLED and the `ConflictException` of BOTH directions (lines 294-295 and 329-330).
- services/service-com-amazonaws-account-account/tests/all/region_opt_in.rs:343 `an_opt_call_that_asks_for_the_status_a_region_already_has_is_a_no_op` — the `_ => {}` arm of both handlers.
- services/service-com-amazonaws-account-account/tests/all/region_opt_in.rs:423 `a_regions_opt_status_is_per_account` and :496 `the_two_readers_of_the_same_record_agree`.
- services/service-com-amazonaws-account-account/tests/all/region_opt_target_rule.rs and tests/all/region_opt_in_listing.rs — the target rule and the listing projection of the same stored statuses.

## Steps to Reproduce

1. Open services/service-com-amazonaws-account-account/src/ops/enable_region.rs and read lines 227-258.
2. Open services/service-com-amazonaws-account-account/src/ops/disable_region.rs and read lines 228-259: the same four decisions (settle, start-the-transition with `now + REGION_OPT_TRANSITION`, refuse the opposite transient status via `region_opt_in_progress`, no-op otherwise) appear a second time, mirrored.
3. Compare with services/service-com-amazonaws-account-account/src/state.rs:705-711 (`region_opt_target`), where the sibling half of the same decision is stated once for both operations, with the module doc at state.rs:699-704 claiming such a rule "changes here alone and cannot drift between the two operations".
4. Change the transition rule in one handler only (for example the due instant, or add a status that may start the transition) and observe that the other opt call keeps the old rule, with no test or type forcing the two back into agreement.
