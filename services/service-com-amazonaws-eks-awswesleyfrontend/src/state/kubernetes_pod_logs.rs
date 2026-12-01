// SPDX-License-Identifier: CC0-1.0

//! The `log` SUBRESOURCE of a pod: the lines one of its containers WROTE, as the
//! cluster's API server serves them.
//!
//! # The rule this module implements
//!
//! A client reads a workload's output through the pod's `log` subresource: `GET
//! /api/v1/namespaces/{namespace}/pods/{name}/log` is answered the lines the node's
//! log file holds for one container of that pod, written as text rather than as an
//! object — which is what `kubectl logs` reads, and the only way a client confirms
//! what a workload produced. GET is the verb that subresource routes, so a method
//! refusal is never the answer to one.
//!
//! WHICH container is asked for is the `container` parameter, and a pod that declares
//! exactly one container needs none ("if the pod has only one container, the
//! container name is optional"). A request naming none on a pod that declares several
//! addresses no one log file: the API server refuses it, naming the containers to
//! choose from, as it refuses one naming a container the pod does not declare. A
//! container whose log file does not exist yet — the node has not created the
//! container, or its image could not be fetched — is refused with the state that
//! container is WAITING in, which is what the kubelet answers for one; so is a
//! request for the log of a previous instance of a container this cluster has
//! started only once.
//!
//! The answer is bounded by what the request asked for: `tailLines` is "the number of
//! lines from the end of the logs to show" and `limitBytes` "the number of bytes to
//! read from the server before terminating the log output". Every other parameter of
//! the subresource is a parameter this server does not serve and is IGNORED, the way
//! the API server ignores a parameter it does not know — in particular `timestamps`,
//! because the only instant this emulator recorded for a run is the instant the node
//! started the container, and a per-line instant nothing recorded would be invented
//! here.
//!
//! # What is in the log file, and what bounds it
//!
//! The lines the container's program wrote, both of its streams, exactly as the
//! session that performed it reported them
//! ([`super::kubernetes_container_run::run_declared_program`]) — nothing is composed
//! here, down to whether the last line carries a newline, because a program that ended
//! its output with one and a program that did not wrote different bytes and the bytes
//! are what a client reads. A container nothing was performed for wrote nothing, and
//! neither did a container running software Amazon EKS ships, whose program this
//! emulator performs none of: both answer the empty log rather than a line nothing
//! produced.
//!
//! The file is the node's, and a kubelet ROTATES it (`containerLogMaxSize` and
//! `containerLogMaxFiles`), so a container that writes without end does not grow the
//! node without end. The figures here are this EMULATOR's own —
//! [`MAX_LOG_LINES_PER_CONTAINER`], [`MAX_LOG_LINE_BYTES`] and
//! [`MAX_LOG_BYTES_PER_POD`] across every container of one pod — because the lines are
//! held in this process for as long as the pod is, and what bounds them is what this
//! process can absorb rather than what a node would keep. What the cluster's log
//! router DELIVERS is what this file holds ([`super::kubernetes_fargate_logging`]):
//! one recording, so a client reading the log and a destination receiving it cannot
//! disagree about what a container wrote.

use super::kubernetes_container_run::ContainerLogFile;
use super::kubernetes_image_pull::WAITING_REASON_IMAGE_PULL_BACK_OFF;
use super::kubernetes_lists::unparsable_parameter;
use super::kubernetes_objects::{
    ApiRefusal, ClusterObjects, PodObject, WAITING_REASON_CONTAINER_CREATING,
};

/// The subresource segment a pod's log is addressed under.
pub const LOG_SUBRESOURCE: &str = "log";

/// The media type a container's log is written in: the plain text the subresource
/// answers, rather than the JSON every object of this API is written in.
pub const LOG_MEDIA_TYPE: &str = "text/plain; charset=utf-8";

/// How many lines of ONE container's log file are kept.
///
/// EMULATOR ceiling, under the rule the kubelet's own rotation follows: a program
/// that writes without end must not grow this process without end. The oldest lines
/// go first, which is what rotation does to a file.
pub const MAX_LOG_LINES_PER_CONTAINER: usize = 1_024;

/// How many bytes ONE kept line carries. A longer line is truncated to it on a
/// character boundary rather than dropped, so what the program wrote is still
/// readable.
pub const MAX_LOG_LINE_BYTES: usize = 16 * 1024;

/// How many bytes of log ONE POD's containers hold together.
///
/// EMULATOR ceiling, and the one that dominates: a pod may declare many containers
/// ([`super::kubernetes_container_run::MAX_CONTAINERS_PERFORMED_PER_POD`]), so
/// bounding each container alone would let a manifest multiply the per-container
/// ceiling. Once it is spent nothing more of that pod's output is kept, which is what
/// keeps one pod's run from growing this process past a stated figure — and the pods
/// one cluster holds are bounded in their own right
/// ([`super::kubernetes_objects::MAX_PODS_PER_NAMESPACE`]).
pub const MAX_LOG_BYTES_PER_POD: usize = 64 * 1024;

/// What one request for a pod's log asked for.
#[derive(Debug, Clone, Default)]
pub struct LogRequest {
    /// `container`: "the container for which to stream logs". `None` for a request
    /// that named none, which a pod declaring one container needs not.
    container: Option<String>,
    /// `tailLines`: "if set, the number of lines from the end of the logs to show".
    tail_lines: Option<usize>,
    /// `limitBytes`: "if set, the number of bytes to read from the server before
    /// terminating the log output".
    limit_bytes: Option<usize>,
    /// `previous`: "return previous terminated container logs".
    previous: bool,
}

impl LogRequest {
    /// The parameters `query` carries, or the `Status` the API server refuses a
    /// parameter it could not read with.
    ///
    /// A parameter this server does not serve is ignored, as the API server ignores
    /// one it does not know; an empty value is the unset parameter, which is what the
    /// conversion from the query string's text to the parameter's own type makes of
    /// it.
    pub fn from_query(query: Option<&str>) -> Result<Self, ApiRefusal> {
        let mut parsed = Self::default();
        for parameter in query.unwrap_or_default().split('&') {
            let Some((name, value)) = parameter.split_once('=') else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            match name {
                "container" => {
                    parsed.container = Some(::smithy_server_runtime::percent_decode(value));
                }
                "tailLines" => {
                    parsed.tail_lines =
                        Some(value.parse().map_err(|_| unparsable_parameter(name, value))?);
                }
                "limitBytes" => {
                    parsed.limit_bytes =
                        Some(value.parse().map_err(|_| unparsable_parameter(name, value))?);
                }
                "previous" => {
                    parsed.previous = match value {
                        "true" | "1" => true,
                        "false" | "0" => false,
                        _ => return Err(unparsable_parameter(name, value)),
                    };
                }
                _ => {}
            }
        }
        Ok(parsed)
    }
}

impl ClusterObjects {
    /// `GET /api/v1/namespaces/{namespace}/pods/{name}/log`: the lines the node's log
    /// file holds for the container the request asked for.
    ///
    /// A READ: nothing of the pod changes, so the lines a later caller reads are the
    /// lines this one read.
    pub fn pod_log(
        &self,
        namespace: &str,
        name: &str,
        request: &LogRequest,
    ) -> Result<String, ApiRefusal> {
        let pod = self
            .namespace(namespace)?
            .pods
            .get(name)
            .ok_or_else(|| ApiRefusal::not_found("pods", name))?;
        let container = chosen_container(pod, name, request.container.as_deref())?;
        // The pod as the kubelet names one in a sentence about a container of it.
        let addressed = format!("{namespace}/{name}");
        // A container the node has not created has no log file at all, and neither has
        // a previous instance of a container this cluster started once: the API server
        // refuses the read rather than answering an empty log, which a client would
        // read as a program that wrote nothing.
        if let Some(waiting) = waiting_reason(pod, &container) {
            return Err(ApiRefusal::bad_request(format!(
                "container \"{container}\" in pod \"{addressed}\" is waiting to start: {waiting}"
            )));
        }
        if request.previous {
            return Err(ApiRefusal::bad_request(format!(
                "previous terminated container \"{container}\" in pod \"{addressed}\" not found"
            )));
        }
        let file = pod.run.as_ref().and_then(|run| run.wrote(&container));
        Ok(match file {
            Some(file) => rendered_log(file, request),
            // The container wrote nothing, so its log file holds nothing: the empty
            // answer is what a read of an empty file is.
            None => String::new(),
        })
    }
}

/// The container the request addressed: the one it named, or — for a pod that
/// declares exactly one — that container.
///
/// A request naming none on a pod that declares several addresses no one log file, so
/// it is refused naming the containers to choose from; a request naming a container
/// the pod declares none of is refused naming it. Both are the API server's own
/// sentences.
fn chosen_container(
    pod: &PodObject,
    name: &str,
    asked_for: Option<&str>,
) -> Result<String, ApiRefusal> {
    let containers = declared_containers(pod, "containers");
    let initialising = declared_containers(pod, "initContainers");
    let Some(asked_for) = asked_for else {
        if let [only] = containers.as_slice() {
            return Ok(only.clone());
        }
        if containers.is_empty() {
            return Err(ApiRefusal::bad_request(format!(
                "a container name must be specified for pod {name}"
            )));
        }
        let mut message = format!(
            "a container name must be specified for pod {name}, choose one of: [{}]",
            containers.join(" ")
        );
        if !initialising.is_empty() {
            message.push_str(&format!(
                " or one of the init containers: [{}]",
                initialising.join(" ")
            ));
        }
        return Err(ApiRefusal::bad_request(message));
    };
    if containers
        .iter()
        .chain(initialising.iter())
        .any(|declared| declared == asked_for)
    {
        return Ok(asked_for.to_string());
    }
    Err(ApiRefusal::bad_request(format!(
        "container {asked_for} is not valid for pod {name}"
    )))
}

/// The names of the containers the pod's spec declares under `member`, in the order
/// it declares them.
fn declared_containers(pod: &PodObject, member: &str) -> Vec<String> {
    pod.spec
        .get(member)
        .and_then(::serde_json::Value::as_array)
        .map(|containers| containers.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|container| {
            container
                .get("name")
                .and_then(::serde_json::Value::as_str)
                .filter(|name| !name.is_empty())
                .map(str::to_string)
        })
        .collect()
}

/// The state the container `container` of this pod is WAITING in, and `None` for one
/// the node has created — which is the container whose log file exists.
///
/// Read off the same two recordings the container's status is read off
/// ([`super::kubernetes_objects`]), so the sentence this refusal carries names the
/// state a read of the pod reports: the pull its image could not be served by, and
/// the run its node has not made yet.
fn waiting_reason(pod: &PodObject, container: &str) -> Option<&'static str> {
    let withheld = pod
        .pull
        .as_ref()
        .and_then(|pull| pull.failure.as_ref())
        .is_some_and(|failure| failure.container == container);
    if withheld {
        return Some(WAITING_REASON_IMAGE_PULL_BACK_OFF);
    }
    match &pod.run {
        None => Some(WAITING_REASON_CONTAINER_CREATING),
        // A container of the pod the run holds no entry for is one the kubelet never
        // created — an init container, which this emulator performs no program of.
        Some(run) if run.of(container).is_none() => Some(WAITING_REASON_CONTAINER_CREATING),
        Some(_) => None,
    }
}

/// `file` as the text the subresource answers: the lines it holds, each ended the way
/// the container wrote it, holding what the request asked for of it.
fn rendered_log(file: &ContainerLogFile, request: &LogRequest) -> String {
    let lines = file.lines.as_slice();
    let from = request
        .tail_lines
        .map_or(0, |tail| lines.len().saturating_sub(tail));
    let mut text = String::new();
    for (at, line) in lines.iter().enumerate().skip(from) {
        text.push_str(line);
        // The file's last line carries a newline exactly when the container's last write
        // did: a program that wrote `printf '%s' value` wrote no newline, and the bytes
        // are what a client reads.
        if at + 1 < lines.len() || file.newline_terminated {
            text.push('\n');
        }
    }
    if let Some(limit) = request.limit_bytes {
        truncated_to(&mut text, limit);
    }
    text
}

/// Truncate `text` to at most `limit` bytes, on a character boundary — so the answer
/// stays the text a client reads rather than half a character.
fn truncated_to(text: &mut String, limit: usize) {
    if text.len() <= limit {
        return;
    }
    let mut at = limit;
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    text.truncate(at);
}

/// The log answer as the BYTES it is written in, and the content type to write them
/// with — `None` for every other answer of this API server, which is written in the
/// JSON a Kubernetes client reads an object in.
///
/// The one other surface of this API whose body is not that JSON is the published
/// OpenAPI document the client negotiated an encoding for
/// ([`super::kubernetes_openapi::negotiated_body`]); both are applied where the answer
/// is written rather than inside the routing, so the routing answers one document
/// type.
#[must_use]
pub fn text_body(
    path: &str,
    status: u16,
    document: &::serde_json::Value,
) -> Option<(&'static str, Vec<u8>)> {
    if status != 200 || path.split('/').next_back()? != LOG_SUBRESOURCE {
        return None;
    }
    // A refusal is the `Status` object every other refusal of this API server is, and
    // an object is not a log: only the text the subresource answers is written as
    // text.
    let text = document.as_str()?;
    Some((LOG_MEDIA_TYPE, text.as_bytes().to_vec()))
}
