# Local additions to the Smithy model snapshot

`com-amazonaws-cognitoidentityprovider-awscognitoidentityproviderservice.json`
in this directory is a snapshot of the published Amazon Cognito user pools model
and is kept EXACTLY as shipped: it is a third-party artefact consumed at build
time by `#[smithy_macros::smithy]`, so an edit there would be invisible to a
reader of the crate's source and lost on the next refresh of the snapshot.

Three things this service carries on the wire differ from that snapshot: a member
a recorded response carries that a shape's member list lacks, a value a modelled
operation's own documentation requires that an enumerated type's value list
lacks, and a member a response OMITS in a state the snapshot leaves no rendering
for. Each shape concerned is declared in this crate's own source instead, from a
small overlay model beside the snapshot
(`local-additions.json`), so the declaration is generated the same way every
modelled shape is — one member list, one set of constraint traits, no
hand-written schema and no hand-written serializer. The same mechanism is used by
`services/service-com-amazonaws-ecr-amazonec2containerregistry-v20150921`
(`smithy-model/local-additions.json` + `src/ops/types/image_types.rs`) and, for
an enumerated type's value set, by
`services/service-com-amazonaws-iot-awsiotservice`.

## `UICustomizationType.CSSUrl`

- **What AWS does**: every answer that renders a classic hosted UI customization
  holding a style sheet publishes WHERE that style sheet is served, beside the
  `CSSVersion` it is published under. `GetUICustomization` and
  `SetUICustomization` both report `UICustomization.CSSUrl`, a URL under the
  pool's hosted UI asset distribution addressing the stored document of that
  level at that version. A browser rendering the hosted UI fetches the style
  sheet from it; without it the customization appears not to have been applied.
- **What the snapshot declares**: `UICustomizationType` with `UserPoolId`,
  `ClientId`, `ImageUrl`, `CSS`, `CSSVersion`, `LastModifiedDate` and
  `CreationDate`, and no member for the style sheet's location.
- **Where it is declared**: `src/ops/types/ui_customization_wire.rs`, generated
  from `local-additions.json`, which restates the shape with that member beside
  the seven the snapshot declares, each against the snapshot's own target.
  `src/ops/types/shared_types.rs` — rendered from the snapshot — therefore
  declares every other multi-operation shape but not this one, and `types/mod.rs`
  re-exports the local declaration like any other, so `UICustomizationType`
  resolves unchanged wherever it is named.
- **What the member carries**: the locator of the document the level has STORED
  (`crate::state::hosted_css_url`), rooted at the endpoint of this emulator the
  request reached and falling back to the pool's hosted UI asset domain — the
  same authority `DescribeUserPoolDomain` reports as
  `DomainDescription.CloudFrontDistribution`. A level holding no style sheet
  publishes no locator.

## `ExplicitAuthFlowsType.ALLOW_CLIENT_TOKEN_AUTH`

- **What AWS does**: an app client is configured for the machine-to-machine (M2M)
  authorization grant by enabling that flow. `GetClientToken`'s own documentation
  states the requirement: "you must configure the app client with a client secret
  and enable the `ALLOW_CLIENT_TOKEN_AUTH` authentication flow. The
  `ALLOW_CLIENT_TOKEN_AUTH` flow is mutually exclusive with user authentication
  flows. It must be the only authentication flow that you configure for the app
  client."
- **What the snapshot declares**: `ExplicitAuthFlowsType` without that value, so
  the two halves of the snapshot disagree and the enumerated type is the narrower
  one. Taken literally, the only configuration a modelled operation requires
  would be refused as naming a value that does not exist, and this service's whole
  client-credentials surface — `GetClientToken`, the app client's secrets, the
  resource-server scopes an M2M token carries — would be unreachable.
- **Where it is declared**: `local-additions.json` restates
  `ExplicitAuthFlowsType` with every value the snapshot declares plus that one,
  and restates `CreateUserPoolClientRequest` and `UpdateUserPoolClientRequest` —
  the two inputs that reach it — against the snapshot's own targets, so every
  length, pattern, range and default is captured exactly as the snapshot spells
  it. `src/ops/types/create_user_pool_client_types.rs` and
  `update_user_pool_client_types.rs` name that overlay as their model, and
  `src/ops/types/client_auth_flow_wire.rs` carries the value list this crate
  states the admissible set from, so the set the framework validates against and
  the set a refusal names are one set.
- **What still refuses**: the documented exclusivity. A request naming that flow
  beside any other is refused with `InvalidParameterException`
  (`crate::ops::create_user_pool_client`, `crate::ops::update_user_pool_client`),
  and a value no declaration names is still refused by the framework's own enum
  constraint.

## `LimitType.ProvisionedLimitValue`

- **What AWS does**: an account-level limit always reports the definition that
  identifies it and the rate it includes at no additional cost
  (`FreeLimitValue`). The PROVISIONED rate is a rate the ACCOUNT has set, so a
  limit the account has set nothing on carries none and the answer omits the
  member: a client reads the rate in force from `ProvisionedLimitValue` when the
  limit carries one and from `FreeLimitValue` otherwise, which is exactly how the
  recorded clients of this API read a limit before provisioning it
  (`ProvisionedLimitValue` when the account carries one, otherwise
  `FreeLimitValue`). That presence is also the only thing this API exposes about
  the distinction, and `UpdateProvisionedLimit` answers for it: a request for the
  rate the account already carries adjusts nothing and is refused
  `InvalidParameterException`, while the first write of any rate in the limit's
  range — the included rate itself included — is stored.
- **What the snapshot declares**: `LimitType` with `ProvisionedLimitValue`
  `@required` (and `@default: 0`), which leaves the "account has provisioned
  nothing" state no rendering at all: every limit would have to claim a
  provisioned rate, and the rate a read reports could not be the rate the
  refusal above is made against.
- **Where it is declared**: `src/ops/types/limit_wire.rs`, generated from
  `local-additions.json`, which restates the shape with each member against the
  snapshot's own target and with `@required` on the two members every limit
  carries. `src/ops/types/shared_types.rs` — rendered from the snapshot —
  therefore declares every other multi-operation shape but not this one, and
  `types/mod.rs` re-exports the local declaration like any other, so `LimitType`
  resolves unchanged wherever it is named.
- **What the member carries**: the rate the account has provisioned
  (`crate::state::ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState::provisioned_api_rate`),
  which `UpdateProvisionedLimit` stores and `GetProvisionedLimit` reports, and
  nothing at all for a limit the account has provisioned no rate for.

## What else is in the overlay

Only the shapes those member lists target, and only as much of each as codegen
reads: the strings, integers, lists and enumerated types with the constraint and
default traits the snapshot spells for them, and the timestamp the two date
members target. A structure reached only as a NESTED member
(`TokenValidityUnitsType`, `AnalyticsConfigurationType`,
`RefreshTokenRotationType`) is declared as the structure it is with no member of
it restated: codegen takes a nested shape's member list from that shape's own
Rust type, generated from the snapshot in `src/ops/types/shared_types.rs`.
`CSSUrl` targets the same `ImageUrlType` the other locator of its shape does.

`tests/all/hosted_ui_css_locator.rs`, `tests/all/hosted_ui_asset_domain.rs` and
`tests/all/hosted_ui_asset_endpoint.rs` pin the CSS locator on the wire;
`tests/all/explicit_auth_flows.rs` pins the admitted flow set and the exclusivity
rule, `tests/all/stated_enum_value_set_order.rs` pins the set a refusal
states, and `tests/all/provisioned_limit_carried_rate.rs` pins which state a
limit reports a provisioned rate in. If the snapshot is ever refreshed WITH
either addition, the local declaration should give way to the modelled one:
delete the local file and its overlay entry and let the rendered module declare
it again.
