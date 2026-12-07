Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync.event-publish-batch-above-five-events-rejected appsync.domain-api-association-lifecycle appsync.list-channel-namespaces-item-matches-get-and-handler-filters-publish
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync.event-publish-batch-above-five-events-rejected|run#29|Timeout|while _stored(ddb, table) != set(five):
Issue-Key: appsync.domain-api-association-lifecycle|_create_domain_name_expect_rejection#8|Timeout|time.sleep(interval_s)
Issue-Key: appsync.list-channel-namespaces-item-matches-get-and-handler-filters-publish|run#24|AssertionError|assert set(item) == set(single) - detail_only, (
Issue-Commit: b33e349913eb261ba8febe60e22fdc6bd73e4519

# appsync: a channel namespace's handlerConfigs integration never runs on publish, and two checks whose expectation this report cannot place

> _Note: this report carries the three checks left open by
> `issues/things-that-now-work/20261127T155934Z-appsync-4-net-new-causes-calls-that-never.md`.
> That issue's other seven checks pass; these three are filed here so they stay filed as not
> working, with what was established about each._

## Operation
CreateChannelNamespace

## Description

Cause 1 of 3: a channel namespace's `handlerConfigs` integration is stored and never run, so a
publish has no effect beyond the namespace's own `codeHandlers`.
AWS: `ChannelNamespace$handlerConfigs` is "the configuration for the `OnPublish` and
`OnSubscribe` handlers", each a `HandlerConfig` of a required `behavior` (`CODE` or `DIRECT`)
and a required `integration` naming a data source configured on the API
(`smithy_query(query="shape", shape="HandlerConfigs,HandlerConfig,Integration,LambdaConfig")`).
A publish to a namespace that configures one reaches that data source, so the events a
publisher POSTs become writes in the integrated resource.
Emulator: `handler_configs` is validated by `CreateChannelNamespace`/`UpdateChannelNamespace`
(`crate::state::handler_configs_refusal`), stored on the namespace record and projected back
by every reader — and consumed NOWHERE under
`services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/src/service/event_api/`.
The publish path (`src/service/event_api/publish.rs`) runs the namespace's `codeHandlers`
(`src/service/event_api/handlers.rs`) and delivers to subscribers, and that is all: the
integration is a stored reference to another component's resource and nothing ever reaches it.
Why: a client that configures an integration is told the namespace carries it (the create, the
update and both readers report it) while no event it publishes ever lands in the integrated
resource — a success reported for work nothing performed.
Fix: the publish path must run the namespace's `onPublish` handler configuration — resolve the
`integration.dataSourceName` against the API's own data sources
(`crate::state::ComAmazonawsAppsyncAwsdeepdishcontrolplaneserviceState::data_sources_of`) and
reach that data source the way the GraphQL plane reaches the same kinds
(`src/service/graphql_api/lambda.rs`, `src/service/graphql_api/dynamodb.rs`), with the
`behavior` deciding whether the handler's code or the data source answers.
Traces: appsync.event-publish-batch-above-five-events-rejected — the check's own poll
(`while _stored(ddb, table) != set(five):`) never sees the five events it published, so the
check is killed at the 60 s cap. The publish itself settles: HTTP 200 for a batch of five, and
400 `BadRequestException` "Input exceeded 5 event limit" past the limit
(`src/service/event_api/publish.rs`), both asserted by `tests/all/event_api_data_plane.rs`.

Cause 2 of 3: `appsync.domain-api-association-lifecycle` keeps retrying
`_create_domain_name_expect_rejection` and is killed at the 60 s cap, on a condition this
report could not place.
What is established: `CreateDomainName` SETTLES, promptly, with the modelled 400
`BadRequestException` "Certificate is invalid." for a certificate that is not anchored in a
public authority — an ACM-imported leaf a local root signed, an IAM-uploaded one, and the
deeper chains — and a refused create leaves no domain behind, so the per-domain read answers
404 and the listing does not carry it. That is asserted end to end over ACM and IAM through
the production router by `tests/all/domain_refusal_leaves_no_association.rs`,
`tests/all/domain_certificate_public_trust.rs`,
`tests/all/domain_certificate_provenance.rs` and
`tests/all/domain_certificate_coverage.rs`, all green, and a publicly anchored certificate
covering the name is served by the same surface.
So the check's retry loop is waiting for an answer that differs from the one above in a way
neither the replay verdict nor the emulator's own behaviour discloses: the previous report of
this same key
(`issues/things-that-now-work/20261116T135132Z-appsync-2-net-new-causes-a-graphql-error.md`)
reads the recording as 400 "Certificate is invalid.", which is what the emulator answers.
Fix: whoever picks this up needs the recorded refusal for that create — its error code and its
message — because the wording is the only thing left that the retry loop can be keyed on.
Traces: appsync.domain-api-association-lifecycle.

Cause 3 of 3: `ListChannelNamespaces` entries carry a member the check's `detail_only` set
says only `GetChannelNamespace` serves, and which member that is cannot be read off the report.
AWS: the check asserts `set(item) == set(single) - detail_only`, so a listing entry carries the
read's members MINUS a non-empty set.
Emulator: the entry is now the whole projection the reader answers
(`src/ops/list_channel_namespaces.rs`, `codeHandlers` included, which is the member the
previous report named and which the entry was missing). The remaining divergence is one or more
FURTHER members: an entry without `handlerConfigs`, one without `tags`, and one without both
`codeHandlers` and `handlerConfigs` were each replayed and each still diverges, and the entry
equal to the read diverges too — so `detail_only` names something else in
{`apiId`, `channelNamespaceArn`, `created`, `lastModified`, `name`, `publishAuthModes`,
`subscribeAuthModes`} or a combination.
Fix: the `ListChannelNamespaces` output projection, once the recorded entry's member set is
known. Note the operation's own documentation ("ListChannelNamespaces returns only high level
details for the channel namespace. To retrieve code handlers, use GetChannelNamespace")
disagrees with the recorded entry carrying `codeHandlers`, so the recording has to decide this
member by member.
Traces: appsync.list-channel-namespaces-item-matches-get-and-handler-filters-publish.

## Evidence
Cause 1: "Error: Check timed out after 60.0s" for
appsync.event-publish-batch-above-five-events-rejected, at
`while _stored(ddb, table) != set(five):`; `grep -r handler_configs
services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice/src` matches only
`src/ops/*` and `src/state.rs`.
Cause 2: "Error: Check timed out after 60.0s" for appsync.domain-api-association-lifecycle, at
`time.sleep(interval_s)` inside `_create_domain_name_expect_rejection`.
Cause 3: "AssertionError: the list entry carries ['apiId', 'channelNamespaceArn',
'codeHandlers', 'created', 'handlerConfigs', 'lastModified', 'name', 'publishAuthModes',
'subscribeAuthModes', 'tags']; GetChannelNamespace carries [the same ten]".

## Steps to Reproduce
(1) Create an Event API, a data source on it and a channel namespace whose
`handlerConfigs.onPublish` names that data source, publish five events to a channel of the
namespace, and look for them in the integrated resource. (2) Replay
appsync.domain-api-association-lifecycle. (3) Create a channel namespace carrying
`codeHandlers` and compare a `ListChannelNamespaces` entry with `GetChannelNamespace`.
