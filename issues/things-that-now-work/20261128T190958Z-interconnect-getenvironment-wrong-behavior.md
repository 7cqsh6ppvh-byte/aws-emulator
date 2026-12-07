Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: fd558399209099a6542b89310cf6ea7245b1f252

# The Environment id's facility code falls back to the Region id, so two Regions publish one environmentId and the "an id of another Region's catalog resolves to nothing" rule breaks

_Filed: 2026-11-28T19:09:58Z_
_Operation: GetEnvironment | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `fd558399209099a6542b89310cf6ea7245b1f252`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Environment ids are derived per Region by `environment_id_in`, which embeds `region_facility_code(region)`: the city code the 29-entry `REGION_FACILITY_CODES` table names for the Region, or — when the table names no code — the Region string ITSELF.

That fallback is not injective against the table. For every one of the 29 codes in the table there is a Region string equal to that code which the table does NOT name as a Region, so it falls through to the identity case and produces the same id as the Region the table maps to that code. Concretely: `region_facility_code("us-east-1")` is `"iad"` (the table entry), and `region_facility_code("iad")` is also `"iad"` (the fallback), so `environment_id_in("gcp", "iad") == environment_id_in("gcp", "us-east-1") == "mce-aws-gcp-iad"`.

The Region a request addresses is whatever its SigV4 credential scope spells (`request_region`), so both endpoints are reachable, and both publish the same `environmentId` in their catalogs. That is exactly what the three comments over this code say cannot happen, and it defeats the per-Region scoping of the catalog: an `environmentId` published by the "iad" endpoint resolves on the `us-east-1` endpoint through `environment_in_region_or_refuse`, so `GetEnvironment` (and `ListAttachPoints`/`CreateConnection`, which resolve an `environmentId` through the same judgement) accept an id out of another Region's catalog instead of refusing it.

The blast radius is small because the only member of the catalog entry that varies by Region is the id itself, so the two entries are byte-identical — hence LOW. The defect is that the identifier the crate derives is not the one-Region-per-id identifier its own code says it is.

## Evidence

The rule, stated twice directly above the code that breaks it — services/service-com-amazonaws-interconnect-interconnect/src/state.rs:2384-2388 (`REGION_FACILITY_CODES` doc):

    /// These are the city codes AWS names the facilities of a Region by — the same codes
    /// its Direct Connect locations and edge sites there carry — and an Environment's id
    /// embeds the one of the facility that publishes it (the catalog of the Oregon Region
    /// publishes `mce-aws-gcp-pdx`). A Region the table does not name is named by its Region
    /// id instead, so an id is tied to exactly ONE Region either way.

and state.rs:2439-2443 (`environment_id_in` doc):

    /// The facility — and so the Region — is part of the identifier because an Environment
    /// belongs to one: the same partner offering reached through two regional endpoints is
    /// two Environments, each producing connections that land in its own Region, so no
    /// single id can name both.

and the module-level rule, state.rs:12-14:

    //!   they were called in. So a `GetEnvironment` is byte-identical to the entry
    //!   `ListEnvironments` returned for that id, and an id of another Region's catalog
    //!   resolves to nothing.

The code that breaks it — state.rs:2415 (the table entry):

        ("us-east-1", "iad"),

state.rs:2423-2428 (the fallback returns the Region string itself, so a Region named `iad` resolves to the code `iad`):

    fn region_facility_code(region: &str) -> &str {
        REGION_FACILITY_CODES
            .iter()
            .find(|(named, _)| *named == region)
            .map_or(region, |(_, code)| *code)
    }

state.rs:2444-2446 (the id is built from that code alone):

    fn environment_id_in(partner: &str, region: &str) -> String {
        format!("mce-aws-{partner}-{}", region_facility_code(region))
    }

so `environment_catalog("iad")` and `environment_catalog("us-east-1")` both key their entry `mce-aws-gcp-iad` (state.rs:2515-2542, `environment_id: environment_id_in(MULTICLOUD_PARTNER, region)` with `MULTICLOUD_PARTNER = "gcp"` at state.rs:2451).

That the Region is caller-supplied text, not a closed set — state.rs:612-615:

    pub fn request_region(ctx: &smithy_server_runtime::OperationContext<'_>) -> String {
        ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
            .map_or_else(|| DEFAULT_REGION.to_string(), |scope| scope.region)
    }

The judgement that is supposed to refuse another Region's id, and the handler that reaches it — state.rs:2578-2584 ("an id out of ANOTHER Region's catalog is refused exactly as an id no catalog holds at all is: it names an Environment whose connections this endpoint cannot place") and src/ops/get_environment.rs:163-166:

        let environment = crate::state::environment_in_region_or_refuse::<GetEnvironmentError>(
            &region,
            &input.id,
        )?;

Test coverage: tests/all/region_scoped_environment_catalog.rs:46-52 drives the cross-Region refusal with `REGIONS = [DEFAULT_SIGNING_REGION, "eu-west-1", "ap-southeast-2", "sa-east-1", "me-south-1"]` — every one of them a Region the table names, so the fallback branch of `region_facility_code` is exercised by no test and nothing pins the collision as intended. `grep -r 'region_facility|environment_id_in' tests/` returns no hits.

## Steps to Reproduce

1. Call `ListEnvironments` signed for `us-east-1` and note the published `environmentId`: `mce-aws-gcp-iad` (state.rs:2415 maps `us-east-1` -> `iad`, state.rs:2444-2446 embeds it).
2. Call `ListEnvironments` signed for the Region string `iad` (the SigV4 credential scope's region field is caller-supplied text — state.rs:612-615). Its catalog publishes the SAME `environmentId`, `mce-aws-gcp-iad`, because the table names no Region `iad` and `region_facility_code` falls back to the Region string itself (state.rs:2423-2428).
3. Call `GetEnvironment{id: "mce-aws-gcp-iad"}` on BOTH endpoints: both succeed, although state.rs:12-14 states "an id of another Region's catalog resolves to nothing" and state.rs:2441-2443 states "no single id can name both".
4. Call `CreateConnection` signed for `us-east-1` with `environmentId: "mce-aws-gcp-iad"` — the id the `iad` endpoint publishes — and it resolves through the same `environment_in_region_or_refuse` instead of being refused with `environment_not_found_message`.
5. Repeat with any of the other 28 codes in `REGION_FACILITY_CODES` (state.rs:2389-2419) as the signing region: each collides with the Region the table maps to it.
