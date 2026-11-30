# Skipped operation stubs

The scaffold op-stub generator declined to emit a stub for the operations
below. Every remaining decline class is one the generator cannot TYPE: a
Unit/absent input, a `@streaming` member (event-stream union or streaming
blob), a member whose target is a shape kind that has no Rust type, or a
malformed model. A stub that does not compile would break the tenant build,
so each is left modeled-but-unwired — hand-author it in `ops/<op>.rs`, using
a rendered sibling as the pattern.

Note the difference from a SCAFFOLDED operation. Both answer HTTP 501, but a
scaffolded op has a compile-checked typed skeleton and is in the service's
`operations(...)` allow-list; an op listed here has neither, and is answered
by the framework's unroutable-operation path instead.

An output that is a SCALAR, list or map is declined: only a structure or a
union can be declared as `{Op}Output`. A `@required` union member and a
`@required`-member reference cycle are NOT decline reasons — a scaffolded
handler returns an error, so it never has to construct a value.

Nothing is currently declined for this service: `GetAccountConfiguration` was
declined for its Unit/absent input and has since been hand-authored in
`src/ops/get_account_configuration.rs`, which puts it in the service's
`operations(...)` allow-list (`build.rs` derives that list from each ops file's
`//! @op <Name>` header).

Its input and output types are hand-authored too, in
`src/ops/types/get_account_configuration_types.rs`, and that module is declared
by the handler (`#[path = "types/get_account_configuration_types.rs"]`) rather
than by `src/ops/types/mod.rs`: the registry beside it is rendered from the
model and names a module only for an operation the generator emitted, so every
model refresh rewrites it and would otherwise strand the file — which is exactly
what the refresh tracked by
`issues/things-that-now-work/acm-model-update-amu-acm-a1da0bc9d686-1-0.md` did.
If the generator ever learns to emit a Unit-input operation, it will render and
declare that module itself, and the handler's declaration must be deleted in the
same change: two declarations of one file would compile the module twice.
