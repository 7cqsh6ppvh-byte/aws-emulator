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

// SKIPPED: DeleteOrganization — unsupported shape construct: operation 'DeleteOrganization' has a Unit/absent input, which the generator does not emit yet
// SKIPPED: DeleteResourcePolicy — unsupported shape construct: operation 'DeleteResourcePolicy' has a Unit/absent input, which the generator does not emit yet
// SKIPPED: DescribeOrganization — unsupported shape construct: operation 'DescribeOrganization' has a Unit/absent input, which the generator does not emit yet
// SKIPPED: DescribeResourcePolicy — unsupported shape construct: operation 'DescribeResourcePolicy' has a Unit/absent input, which the generator does not emit yet
// SKIPPED: LeaveOrganization — unsupported shape construct: operation 'LeaveOrganization' has a Unit/absent input, which the generator does not emit yet

## Since hand-authored

`DescribeOrganization` is now hand-authored in `src/ops/describe_organization.rs`: its
empty input is declared there as `smithy.api#Unit`, and `build.rs` wires the operation
in from that file's `//! @op DescribeOrganization` header like any other. The decline
line above records only that the GENERATOR did not emit it.

`LeaveOrganization` and `DeleteOrganization` are hand-authored the same way, in
`src/ops/leave_organization.rs` and `src/ops/delete_organization.rs`: they are the two
membership writers whose input is `smithy.api#Unit`, and they are what makes an account
that belongs to no organization reachable over the wire.
