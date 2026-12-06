Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: f5a1e3a816278b43aa4a86c65c675adf816a3cd2

# StoredCodegenJob's doc says every modelled response member is read from the record, while to_codegen_job hardcodes asset and dependencies

_Filed: 2026-12-06T08:21:13Z_
_Operation: StartCodegenJob | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `f5a1e3a816278b43aa4a86c65c675adf816a3cd2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The stored codegen-job record states an invariant about the response it backs — "Every member a modelled response carries is read from here; nothing in a response is recomputed from the request" — and the projection in the same `impl` block breaks it for two members: `CodegenJob$asset` and `CodegenJob$dependencies` are filled with the constant `None`, and the record declares no field either of them could be read from.

The sentence is what a reader or editor of this record takes as its rule: if a modelled response member exists, the record holds it, so adding a member to the response means adding a field here. For `asset` and `dependencies` that is false — they are decided in `to_codegen_job` by a literal whose own inline comment admits the emulator performs no code-generation run and therefore publishes no artifact. Both halves are defensible on their own; together they contradict each other, and nothing in the record's doc records the exception the projection takes.

This is the opposite direction from the already-filed `StoredForm` contradiction (that doc claims every FIELD is modelled while the struct carries the page cursor): this one claims every modelled MEMBER is a field, while two modelled members are constants. The sibling records (`StoredComponent`, `StoredForm`, `StoredTheme`) state no such invariant, and their projections do read every modelled member off the record, so the contradiction is this record's alone.

## Evidence

The claim, `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs:492-497`:
```rust
/// One Amplify UI Builder code generation job, as this emulator persists it.
///
/// Every member a modelled response carries is read from here; nothing in a
/// response is recomputed from the request.
#[derive(Debug, Clone)]
pub struct StoredCodegenJob {
```

The projection in the same `impl`, `src/state.rs:569-590`, which fills two of them from constants instead:
```rust
    pub fn to_codegen_job(&self) -> CodegenJob {
        CodegenJob {
...
            // `asset` carries the download URL of the artifact a code generation
            // RUN publishes, and `dependencies` the packages that run found the
            // generated code needs. This emulator performs no such run (see
            // [`CODEGEN_JOB_NOT_RUN`]), so both members are ABSENT rather than
            // carrying a URL nothing serves or a dependency list nothing computed.
            asset: None,
...
            dependencies: None,
```
(exact lines: `asset: None,` at `src/state.rs:585`, `dependencies: None,` at `src/state.rs:589`)

Both ARE members of the modelled response shape. `smithy_query(query="shape", shape="CodegenJob")` reports, among the members: `"asset": {"target": "CodegenJobAsset", "cfnMutability": "read", "doc": "<p>The <code>CodegenJobAsset</code> to use for the code generation job.</p>"}` and `"dependencies": {"target": "CodegenDependencies", "type": "list", "doc": "<p>Lists the dependency packages that may be required for the project code to run.</p>"}` — and the generated type declares them: `src/ops/types/shared_types.rs:493` `pub asset: Option<CodegenJobAsset>,` and `src/ops/types/shared_types.rs:497` `pub dependencies: Option<Vec<CodegenDependency>>,`.

The record under the doc has no field for either: `StoredCodegenJob` (`src/state.rs:497-532`) declares `app_id, environment_name, id, render_config, generic_data_schema, auto_generate_forms, features, tags, status, status_message, created_at, modified_at, next_status_due, cursor` and nothing named `asset` or `dependencies`.

Coverage: `tests/all/codegen_job_lifecycle.rs` and `tests/all/component_wire_fidelity.rs` drive `StartCodegenJob`/`GetCodegenJob` and pin the reported `CodegenJob` members, and `tests/all/codegen_job_list.rs` pins the summary — so the projection is exercised, while nothing pins the record's sentence.

## Steps to Reproduce

1. Open services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/state.rs at line 492 and read the record's doc: "Every member a modelled response carries is read from here; nothing in a response is recomputed from the request."
2. Read the field list under it (lines 497-532) and confirm there is no field named `asset` or `dependencies`.
3. Read `StoredCodegenJob::to_codegen_job` (lines 569-591) and confirm `asset: None` (line 585) and `dependencies: None` (line 589) are constants, not reads off the record.
4. Run smithy_query(query="shape", shape="CodegenJob") and confirm `asset` and `dependencies` are members of the response shape `StartCodegenJob` and `GetCodegenJob` return (and that src/ops/types/shared_types.rs:493,497 declare them).
5. The doc's stated rule is therefore false for the projection it documents: two modelled response members are not read from the record.
