// SPDX-License-Identifier: CC0-1.0

//! The value half of a constraint refusal's clause: the bytes the caller submitted,
//! however long they were.
//!
//! # The gap this closes
//!
//! A constraint-validation message is built FROM THE REQUEST — `1 validation error
//! detected: Value '<value>' at '<member path>' failed to satisfy constraint:
//! <requirement>` — and the value between the quotes is the caller's own, in full: the
//! message is the only place the server reports the offending input back, so a caller
//! comparing the echo against what it sent has to find its own bytes there. The
//! framework's own constraint walk renders that value through a ceiling of its own
//! instead (a byte-bounded prefix followed by `... [<n> bytes]`), which is wire text AWS
//! never emits — so every refusal of a value longer than that ceiling quoted something
//! the caller never submitted, and the invented marker makes the message unparseable by
//! anything matching the format.
//!
//! The rule is the PROTOCOL's, not this service's, and the walk it belongs in cannot be
//! edited here (`vendor/` is read-only), so it is applied at the one seam a service owns:
//! each operation is served behind the shared wrapper
//! ([`service_common::quoted_refusals::QuotedRefusals`]), which re-reads the request
//! through the framework's OWN deserializer and constraint walk (which owns every bound
//! on what one clause may quote) and hands the violations to this service's own wording
//! ([`crate::service::EmulatedService::override_refusal`] and the generated envelope)
//! exactly as that walk would have. The envelope, the clause count, the member path, the
//! requirement and the stated enum value-set order are therefore unchanged.
//!
//! ONE clause is touched, and only its value half: the one whose stored text IS the
//! framework's elision of the value the request carried, which is the wrapper's
//! [`service_common::quoted_refusals::QuotedRefusals::restoring_elided_values`] mode. A
//! clause the framework wrote from something else — the `<n> items` summary of a
//! collection whose own `@length` was broken, a value with no text rendering — keeps the
//! framework's own text, because what AWS quotes there is that operation's own recorded
//! fact rather than this rule.
//!
//! # Which operations are served through it
//!
//! EVERY modelled operation. The rule reaches a value wherever a request can carry one
//! past the walk's ceiling, and this model's constrained string members are spread across
//! the whole surface: a name or an identifier bound to the URI (`JobName` 1..240,
//! `DatasetName`/`RecipeName`/`ScheduleName` 1..255), a description in the body
//! (`RecipeDescription` 0..1024), a tag key or value, a page token. So there is no
//! operation whose refusals could not quote an elided value. An operation whose request
//! breaks no modelled constraint pays nothing for the row: the walk finds no violation and
//! the wrapper hands the request straight to the operation behind it.

use std::sync::Arc;

use service_common::quoted_refusals::QuotedRefusals;
use smithy_server_runtime::{ErasedOperation, Operation, OperationRoutingTable};

/// Serve one already-constructed operation behind the shared wrapper, filed under the
/// operation's own [`Operation::NAME`] — the model-derived key the generated routing table
/// uses, so a wrapped operation cannot land under a key the protocol never resolves.
fn serve<O: Operation + ErasedOperation + 'static>(table: &mut OperationRoutingTable, operation: O) {
    table.add_operation(
        O::NAME,
        Box::new(QuotedRefusals::restoring_elided_values(operation)),
    );
}

/// File each named operation, constructed from the shared engine, through [`serve`].
macro_rules! quoting_refused_values {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident ),* $(,)?
    ) => {{
        $(
            serve(
                $table,
                crate::ops::$module::$operation::new(::std::sync::Arc::clone($engine)),
            );
        )*
    }};
}

/// Every modelled operation of this service, each constructed from the shared engine and
/// served behind the wrapper above.
pub fn table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    quoting_refused_values!(
        &mut table, engine,
        batch_delete_recipe_version::BatchDeleteRecipeVersion,
        create_dataset::CreateDataset,
        create_profile_job::CreateProfileJob,
        create_project::CreateProject,
        create_recipe::CreateRecipe,
        create_recipe_job::CreateRecipeJob,
        create_ruleset::CreateRuleset,
        create_schedule::CreateSchedule,
        delete_dataset::DeleteDataset,
        delete_job::DeleteJob,
        delete_project::DeleteProject,
        delete_recipe_version::DeleteRecipeVersion,
        delete_ruleset::DeleteRuleset,
        delete_schedule::DeleteSchedule,
        describe_dataset::DescribeDataset,
        describe_job::DescribeJob,
        describe_job_run::DescribeJobRun,
        describe_project::DescribeProject,
        describe_recipe::DescribeRecipe,
        describe_ruleset::DescribeRuleset,
        describe_schedule::DescribeSchedule,
        list_datasets::ListDatasets,
        list_job_runs::ListJobRuns,
        list_jobs::ListJobs,
        list_projects::ListProjects,
        list_recipe_versions::ListRecipeVersions,
        list_recipes::ListRecipes,
        list_rulesets::ListRulesets,
        list_schedules::ListSchedules,
        list_tags_for_resource::ListTagsForResource,
        publish_recipe::PublishRecipe,
        send_project_session_action::SendProjectSessionAction,
        start_job_run::StartJobRun,
        start_project_session::StartProjectSession,
        stop_job_run::StopJobRun,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_dataset::UpdateDataset,
        update_profile_job::UpdateProfileJob,
        update_project::UpdateProject,
        update_recipe::UpdateRecipe,
        update_recipe_job::UpdateRecipeJob,
        update_ruleset::UpdateRuleset,
        update_schedule::UpdateSchedule,
    );
    table
}

#[cfg(test)]
mod tests {
    use super::table;
    use std::sync::Arc;

    /// Every operation the service shape BINDS, read off this service's own Smithy model
    /// rather than written out here, so the enumeration above cannot drift from the model:
    /// an operation left out of it fails this test instead of silently falling back to the
    /// generated table.
    fn modelled_operations() -> Vec<String> {
        let path = ::std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("smithy-model/com-amazonaws-databrew-awsgluedatabrew.json");
        let text = ::std::fs::read_to_string(&path).expect("this service's own Smithy model");
        let model: ::serde_json::Value =
            ::serde_json::from_str(&text).expect("a Smithy JSON AST model");
        let shapes = model["shapes"].as_object().expect("the model's shapes");
        let service = shapes
            .values()
            .find(|shape| shape["type"] == "service")
            .expect("the model's service shape");
        service["operations"]
            .as_array()
            .expect("the operations the service binds")
            .iter()
            .filter_map(|bound| bound["target"].as_str())
            // The routing key the protocol resolves is the operation's shape NAME, the
            // last segment of its shape id.
            .filter_map(|target| target.split('#').next_back())
            .map(::std::string::ToString::to_string)
            .collect()
    }

    /// Every operation this service models is filed under the key the protocol resolves —
    /// its modelled operation name — and nothing else is.
    #[test]
    fn every_modelled_operation_is_served_behind_the_wrapper() {
        let table = table(&Arc::new(()));
        let modelled = modelled_operations();
        assert!(
            modelled.len() > 40,
            "expected the model to bind this service's whole surface, got {} operation(s)",
            modelled.len()
        );
        for name in &modelled {
            assert!(
                table.get(name).is_some(),
                "case {name:?}: expected the operation to be served behind the quoting wrapper"
            );
        }
        for name in ["Nonesuch", "DescribeJobRuns", "CreateJob"] {
            assert!(
                table.get(name).is_none(),
                "case {name:?}: expected no row for a name this service does not model"
            );
        }
    }
}
