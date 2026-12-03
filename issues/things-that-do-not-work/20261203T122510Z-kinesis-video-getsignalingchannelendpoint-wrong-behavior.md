Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: dc6a889aa231bdf6c89872a9cfaca06214d92797

# A repeated ChannelProtocol is announced twice: the endpoint list is built per request element, not per protocol

_Filed: 2026-12-03T12:25:10Z_
_Operation: GetSignalingChannelEndpoint | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `dc6a889aa231bdf6c89872a9cfaca06214d92797`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetSignalingChannelEndpoint` builds its `ResourceEndpointList` by walking the request's `Protocols` list element by element and pushing one `ResourceEndpointListItem` per element, so a request that names the same `ChannelProtocol` more than once is answered with that protocol's endpoint more than once.

The model admits such a request: `ListOfProtocols` is a plain list of the `ChannelProtocol` enum bounded only by `@length(min: 1, max: 5)`, with no `uniqueItems`, so `{"Protocols": ["WSS", "WSS"]}` passes the framework's validating walk untouched and reaches the handler.

That contradicts the rule this crate states for the operation: its own endpoint suite declares that the answer carries ONE endpoint per `ChannelProtocol` the request asks for, and that the same SET of protocols is answered the same way whichever order (and therefore however many times) the request names them in. With a duplicate, the answer instead varies with how many times one protocol was named: `["WSS"]` yields one entry and `["WSS","WSS"]` two identical ones, and `["HTTPS","WSS","WSS"]` three entries for the two-protocol set. A client that keys its session table by `Protocol` reads the duplicate as two distinct endpoints of the same channel.

The duplicate also repeats the work the entry costs: the `WSS` branch calls the signaling crate's `ensure_wss_endpoint` once per element rather than once per protocol.

## Evidence

The input the model admits — `smithy_query(query="shape", shape="ListOfProtocols")`:
```
"ListOfProtocols": {"shape_id": "com.amazonaws.kinesisvideo#ListOfProtocols", "type": "list", "length": {"min": 1, "max": 5}, "member": {"target": "ChannelProtocol", "type": "enum"}}
```
(no `uniqueItems`, so a repeated member is a legal request; the member enum has three values and the list holds up to five).

The rule this crate states for the answer — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/tests/all/signaling_channel_lifecycle.rs:982-987:
```
/// RULE: `GetSignalingChannelEndpoint` answers with ONE endpoint per `ChannelProtocol`
/// the request asks for, in the scheme that protocol names, addressed at the emulator
/// the request arrived on — so a client can connect to what it is handed. The entries
/// are listed by `ChannelProtocol` value, which is the service's own order rather than
/// the request's, so the same set of protocols is answered the same way whichever order
/// the request names them in.
```

The code that breaks it — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/get_signaling_channel_endpoint.rs:302 and 346-384:
```
        let mut requested: Vec<String> = protocols;
...
        requested.sort();

        let mut endpoints = Vec::with_capacity(requested.len());
        for protocol in requested {
...
            endpoints.push(ResourceEndpointListItem {
                resource_endpoint: Some(resource_endpoint),
                protocol: Some(protocol),
            });
        }
```
The list is sorted but never deduplicated, and one item is pushed per element, so `requested.len()` — the number of ELEMENTS the request carried — is the number of endpoints announced. The `WSS` arm inside that loop resolves the socket per element — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/get_signaling_channel_endpoint.rs:357-358:
```
            let resource_endpoint = if protocol == PROTOCOL_WSS {
                let Some(announced) = ::service_com_amazonaws_kinesisvideosignaling_awsacuitysignalingservice::state::ensure_wss_endpoint(
```

Test coverage: the rule's own rows only ever name distinct protocols — tests/all/signaling_channel_lifecycle.rs:1022-1053 (`vec!["WSS"]`, `vec!["HTTPS"]`, `vec!["WSS", "HTTPS"]`, `vec!["HTTPS", "WSS"]`), and the length assertion at tests/all/signaling_channel_lifecycle.rs:1078-1083 (`assert_eq!(listed.len(), expected.len(), ...)`) is therefore never exercised with a repeated protocol. No test or comment in the crate states a reason for answering one protocol twice.

## Steps to Reproduce

1. POST /createSignalingChannel {"ChannelName": "duplicate-protocols"} and wait for the channel to reach ACTIVE (poll /describeSignalingChannel until ChannelStatus is ACTIVE)
2. POST /getSignalingChannelEndpoint {"ChannelARN": "<the ARN>", "SingleMasterChannelEndpointConfiguration": {"Protocols": ["WSS"], "Role": "MASTER"}} — 200 with one ResourceEndpointList entry, Protocol "WSS"
3. POST /getSignalingChannelEndpoint {"ChannelARN": "<the ARN>", "SingleMasterChannelEndpointConfiguration": {"Protocols": ["WSS", "WSS"], "Role": "MASTER"}} — the request is admitted (ListOfProtocols declares no uniqueItems) and the answer carries TWO identical entries for the one ChannelProtocol WSS, so the same set of protocols is answered differently from step 2
4. POST the same with {"Protocols": ["HTTPS", "WSS", "WSS"]} — three entries for a two-protocol set
