Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: osis.ingest-endpoint-unsigned-post-rejected osis.native-protocol-http-ingest-round-trip
Issue-Shape-Id: com.amazonaws.osis#AmazonOpenSearchIngestionService
Issue-Key: osis.ingest-endpoint-unsigned-post-rejected|run#12|PublishedUrlRejected|url = ctx.endpoint_url(urls[0]) + _SOURCE_PATH
Issue-Key: osis.native-protocol-http-ingest-round-trip|run#12|PublishedUrlRejected|ingest_url = f"{ctx.endpoint_url(ingest_urls[0])}/ingest"
Issue-Commit: 515a8b35f5c88a7c224fbfac891737cef781b31b

# osis: Pipeline.IngestEndpointUrls publishes a synthetic AWS-style DNS host (<pipeline>-<suffix>.<region>.osis.<domain>) that is not the emulator's own host, so no client can send data to the ingest endpoint

> _Note: this issue was identified against the code base at commit `515a8b35f5c88a7c224fbfac891737cef781b31b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPipeline

## Description
One root cause, grounded in two failing behavioral checks.

Cause 1 of 1: the ingest endpoint address the emulator publishes for a pipeline is unreachable, because it is a fabricated AWS-shaped DNS name rather than an address on a host/port the emulator actually serves. Failing checks: osis.ingest-endpoint-unsigned-post-rejected, osis.native-protocol-http-ingest-round-trip.

AWS: Smithy (com.amazonaws.osis) — Pipeline.IngestEndpointUrls targets IngestEndpointUrlsList and is documented as "The ingestion endpoints for the pipeline, which you can send data to." The contract carried by that member is that each published entry is an address a client can actually connect to and POST ingest payloads to, at the source path the pipeline's PipelineConfigurationBody declares (e.g. an http source's /<path>). In real AWS the entry is a resolvable public hostname of the form <pipeline-name>-<suffix>.<region>.osis.amazonaws.com; the request is authenticated with SigV4 for the osis-pipelines signing scope, and an unsigned POST to it is refused rather than ingested. Model documents only the member and its type; the request/response behavior above is recorded behavior only (from the two checks, which first read IngestEndpointUrls and then drive an HTTP POST against it).

Emulator: GetPipeline/CreatePipeline return an IngestEndpointUrls entry of the form https://<pipeline-name>-<random-suffix>.<region>.osis.<domain>:<port> — e.g. a value shaped like "https://sim2real-osis-<id>-<id>.us-west-2.osis.localhost:<port>". That host is not one of the emulator's own hosts and resolves to nothing the emulator is listening on, so the connection is refused before any request reaches a handler. The replay reports, for both checks: "endpoint_url was given https://...us-west-2.osis.localhost:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener". Only the host/port/name values differ per run; the defect is the shape of the published address. Consequently neither downstream assertion is ever reached: the unsigned-POST refusal (an HTTP 403-class rejection of an unsigned ingest request) and the signed native-protocol round trip (POST a document, then observe it delivered to the pipeline's sink) are both unexercised.

Why: a client that does what the API tells it to do — read Pipeline.IngestEndpointUrls and send data there — gets a name-resolution/connection failure instead of an ingest result. Every ingest-side workflow built on this service (send events, verify delivery to the sink, verify that unauthenticated sends are rejected) is impossible against the emulator, even though the control-plane calls all succeed. The published value is also misleading: it looks like a valid AWS endpoint, so the failure surfaces to the client as a network error with no indication that the emulator never intended the address to be reachable.

Fix: the osis pipeline endpoint-URL construction — the code that derives IngestEndpointUrls when a pipeline is created and when it is read back (CreatePipeline/GetPipeline/ListPipelines handlers and the pipeline state that stores the endpoint). It must publish an address on a host and port the emulator itself answers on, with the pipeline's source path, instead of synthesizing an <name>.<region>.osis.<suffix> DNS label; and that ingest listener must then enforce SigV4 on the ingest path so an unsigned POST is refused and a signed POST is accepted and delivered to the configured sink.

Traces: osis.ingest-endpoint-unsigned-post-rejected (reads IngestEndpointUrls, POSTs unsigned, expects a refusal); osis.native-protocol-http-ingest-round-trip (reads IngestEndpointUrls, POSTs a signed document, expects it in the sink). Both abort at the same point with PublishedUrlRejected.

## Evidence
Expected: Pipeline.IngestEndpointUrls contains an address a client can connect to and POST ingest payloads to at the pipeline's configured source path; an unsigned POST to it is refused (403-class error, not ingested), and a SigV4-signed POST is accepted and the document reaches the pipeline's sink.

Actual (both checks, replay output):
  simparity.published.PublishedUrlRejected: endpoint_url was given https://sim2real-ing-a286de2c23e5-8b5816d299.us-west-2.osis.localhost:37027 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:37027/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener
  simparity.published.PublishedUrlRejected: endpoint_url was given https://sim2real-osis-335c0c7ead5a-35ccb16d30.us-west-2.osis.localhost:43631 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:43631/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

The pipeline names, random suffixes, hosts and ports above are per-run values and are not part of the requirement; the fixed, diverging part is the published address being an <name>.<region>.osis.<domain> DNS label rather than an address on the emulator's own listener. Because the connection is never made, no ingest status code, error code or message was observed from the emulator at all.

## Steps to Reproduce
1. Create an OSIS pipeline via CreatePipeline with a Data Prepper configuration whose source is an http source on a path (e.g. /events) and whose sink is an S3 bucket the pipeline role can write to; wait for it to reach ACTIVE.
2. Call GetPipeline and read Pipeline.IngestEndpointUrls[0].
3. Attempt an HTTP POST of a JSON document to that URL + the source path, unsigned. Observe that the address cannot be reached because its host is not a host the emulator serves (replay rejects the egress as not one of the emulator's own hosts); AWS would instead refuse the unsigned request with a 403-class error.
4. Repeat the POST with a SigV4-signed request and then read the sink. The round trip cannot be attempted for the same reason.
5. Equivalent replay: run_behavioral_suite and observe osis.ingest-endpoint-unsigned-post-rejected and osis.native-protocol-http-ingest-round-trip both fail with PublishedUrlRejected on endpoint_url.
