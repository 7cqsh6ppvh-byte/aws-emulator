Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: osis.ingest-endpoint-unsigned-post-rejected
Issue-Shape-Id: com.amazonaws.osis#AmazonOpenSearchIngestionService
Issue-Key: osis.ingest-endpoint-unsigned-post-rejected|run#11|AssertionError|assert re.fullmatch(host_shape, urls[0]), (
Issue-Commit: c3d72f5fc659db958f765a172592efae756ab403

# osis GetPipeline publishes IngestEndpointUrls as a scheme+path URL under /_aws/osis/<name> instead of a bare ingestion-endpoint host, so no client can compose the documented ingest address

> _Note: this issue was identified against the code base at commit `c3d72f5fc659db958f765a172592efae756ab403`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPipeline

## Description
One root cause (Cause 1 of 1).

Cause 1 of 1: Pipeline$IngestEndpointUrls is serialized as a full URL (scheme + reserved emulator path) rather than as a host name, so the published value is not an ingestion endpoint of the shape AWS publishes and a client cannot build the POST target from it. Failing check: osis.ingest-endpoint-unsigned-post-rejected.

AWS: Smithy: com.amazonaws.osis#Pipeline$IngestEndpointUrls -> IngestEndpointUrlsList of String, documented "The ingestion endpoints for the pipeline, which you can send data to." Each entry is a bare DNS host name for the pipeline's ingestion endpoint — no URI scheme and no path — shaped <pipeline-name>-<generated-id>.<region>.osis.<zone> (in commercial AWS, <...>.osis.amazonaws.com). A client sends data by composing https://<entry><the path its own Data Prepper `http` source declares>, e.g. https://<pipeline-name>-<id>.<region>.osis.amazonaws.com/events (recorded behavior only for the per-entry text; the model constrains the member's type, not its syntax, and the recording shows a bare host). The fixed text of the host is this service's own label `osis` and the separating dots; the variable parts are the pipeline name from the request, the generated endpoint id, the Region, and the zone — a specific name, id or zone from any one run is only a filling of that template.

Emulator: GetPipeline on an ACTIVE pipeline returns a single entry that is a complete URL carrying a scheme and a reserved path namespace instead of a host: 'https://127.0.0.1:41189/_aws/osis/sim2real-ing-b3a470628d81' (the host:port and the pipeline name there are this run's values; the defect is the shape — the `https://` scheme and the `/_aws/osis/<pipeline-name>` path segments). The emulator already mints and serves the AWS-shaped host form (state/ingest_endpoint.rs `ingest_endpoint_host`, stored on IngestEndpoint.host, resolved host-style by the ingest plane), but deliberately publishes the path-style `published_endpoint(authority, name)` value in the member instead, and only falls back to the host form when there is no own authority at all.

Why: a client that relies on AWS's behavior treats each entry as a host and builds its ingest URL as https://<entry><source-path>. Given the emulator's value it builds 'https://https://127.0.0.1:41189/_aws/osis/<name>/events' — an unusable address — or, if it parses the entry as a URI, it loses the ability to route by host, to pin TLS to the endpoint host, or to resolve the endpoint in DNS. Any assertion on the published endpoint's shape (host named after the pipeline, Region label, `osis` label, zone) fails, and the whole ingest data-plane flow behind that value (signed POST accepted, unsigned POST refused with 401, delivery to the sink) is never reached.

Fix: the GetPipeline/CreatePipeline/ListPipelines pipeline serializer and the state component that resolves the endpoint — publish the AWS-shaped host (the value already computed as IngestEndpoint.host) in IngestEndpointUrls, and keep the path-style address, if it is needed for reachability, out of the modeled member; the ingest plane must keep resolving the published host form so a client that reaches the emulator carrying that host still addresses the pipeline.

Traces: osis.ingest-endpoint-unsigned-post-rejected (assertion at check line 265: "published ingest URL is not a bare <pipeline-name>-<id>.us-west-2.osis host"). Source citations: services/service-com-amazonaws-osis-amazonopensearchingestionservice/src/state/ingest_endpoint.rs lines 77-118 (ingest_endpoint / published_endpoint) and lines 154-165 (ingest_endpoint_host).

Not covered by any open issue: the open osis issues are 20261021T234042Z-osis-validatepipeline-stub.md (ValidatePipeline scaffold stub) and 20261123T050102Z-osis-listpipelineblueprints-serves-a-10-entry-blueprint-catalog.md (blueprint catalog); neither touches IngestEndpointUrls. The open ec2__elbv2__opensearch issues describe the analogous bare-"host:port" defect in a different service and do not cover osis.

## Evidence
Check osis.ingest-endpoint-unsigned-post-rejected, after CreatePipeline reached ACTIVE:

  urls = osis.get_pipeline(PipelineName=name)["Pipeline"]["IngestEndpointUrls"]

Expected (AWS): exactly one entry, a bare host matching
  <pipeline-name>-[a-z0-9]+\.<region>\.osis\.[a-z0-9.-]+(:\d+)?
e.g. '<pipeline-name>-1a2b3c4d5e.us-west-2.osis.amazonaws.com' — no scheme, no path.

Actual (emulator): one entry
  'https://127.0.0.1:41189/_aws/osis/sim2real-ing-b3a470628d81'

AssertionError: published ingest URL is not a bare <pipeline-name>-<id>.us-west-2.osis host: 'https://127.0.0.1:41189/_aws/osis/sim2real-ing-b3a470628d81'
(check_osis_ingest_endpoint_unsigned_post_rejected.py line 265)

The host:port and the pipeline name in the actual value are this run's values and are not themselves the finding; the scheme prefix 'https://' and the '/_aws/osis/<pipeline-name>' path are.

## Steps to Reproduce
1. CreatePipeline with PipelineName=<name>, MinUnits=1, MaxUnits=1 and a PipelineConfigurationBody whose single pipeline has an `http` source with path "/events" and an s3 sink.
2. Poll GetPipeline(PipelineName=<name>) until Pipeline.Status == "ACTIVE".
3. Read Pipeline.IngestEndpointUrls from that GetPipeline response.
4. Observe the single entry is 'https://<emulator-authority>/_aws/osis/<name>' — a scheme+path URL — instead of a bare host '<name>-<id>.<region>.osis.<zone>'. Composing the documented ingest target as https://<entry>/events yields an unusable address.
