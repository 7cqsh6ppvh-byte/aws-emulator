// SPDX-License-Identifier: CC0-1.0

//! The RUNTIME the handler runs under, in the language the handler is written in.
//!
//! A Python runtime's job is small and entirely defined by what the handler sees: import
//! the handler's module out of the deployment package, build the context object, call the
//! handler with the event and the context, and report back either what it returned or the
//! error document Lambda answers for an exception. That is this source: it runs INSIDE the
//! interpreter [`super::python`] builds, because every one of those steps is a Python one —
//! `importlib` resolves the module, `json` reads the event and writes the response, and
//! `traceback` renders the stack of an exception the handler raised.
//!
//! What it is NOT is the containment. Nothing here is a security boundary: a module the
//! guest must not reach is not registered by the host at all ([`super::python`]), so this
//! source cannot be made to hand one over by deleting or rebinding a name in it. The two
//! host functions it does use are the ones the host deliberately exposes — the log the
//! handler's output goes into, and the bounded sleep — and both are enforced in host code.
//! No bound of the run is reachable from here either: this source neither starts nor moves
//! the deadline the handler's run is stopped at, which is why the protocol below is TWO
//! calls the host makes rather than one.
//!
//! The protocol between host and runtime is a document in and two functions out, so the
//! host's own interpreter surface stays as small as a string in and a string out:
//!
//! * `__lambda_input` — a JSON document the host hands to the first call below: the
//!   handler name, the PATHS of the package's modules and its own data files, the paths of the
//!   content the function's LAYERS mount, the modules the RUNTIME supplies beside them (the
//!   AWS SDK, whose own source does travel in it), the event and the environment the
//!   invocation runs with. What the function's own entries HOLD does not travel in it: the
//!   host holds those files and answers one when something really reads it
//!   ([`super::python::MountedFiles`]), so a mount is extracted whole however large its
//!   entries are and only a read of one is memory the run holds.
//! * `__lambda_prepare` — the INIT phase: it installs this runtime, imports the handler's
//!   module and resolves its entry point, answering the empty string when the environment
//!   is ready and an error document for an initialization that failed. None of that is the
//!   handler's run, so none of it is bounded by the function's `Timeout` — it is bounded by
//!   the span an initialization is allowed instead. That bound is the HOST's and is in force
//!   before this source is evaluated at all: the trace hook that spends the run's deadline,
//!   step count and memory ceiling is installed before `__lambda_prepare` is called, and the
//!   deadline it holds during this phase is the initialization span plus the function's
//!   `Timeout` ([`super::python`], [`super::INIT_PHASE_LIMIT`]), with the host's own watch
//!   sampling that deadline from outside the guest. So module-level code of the deployment
//!   package — a busy loop, an unbounded allocation, a blocking construct — is stopped on
//!   those bounds like any other guest frame, reaches no bound of its own and cannot wedge
//!   the interpreter: the phase simply has a longer span than one invocation, not an
//!   unbounded one.
//! * `__lambda_bind` — the NEXT invocation's own request, put on the prepared environment:
//!   the event, the request id, the ARN the call addressed, the client context, the tenant
//!   and the environment the invocation runs with. It answers the empty string when the
//!   request is bound and an error document when it could not be. An execution environment
//!   serves invocation after invocation, so what one invocation brings arrives here rather
//!   than in the initialization above — and the logging handler is re-installed with this
//!   invocation's request id, so every record a run leaves names the invocation that wrote
//!   it. The payload is unmarshalled and the context object built here too: both are the
//!   runtime's own work on receiving an invocation, so neither is charged to the handler's
//!   own run.
//! * `__lambda_invoke` — the handler's own run, which the host calls next, having begun the
//!   invoke phase itself and passing the instant the `Timeout` is up at. It answers a JSON
//!   document carrying what the handler returned, or the error it raised.
//!
//! Nothing here imports an operating-system module: the environment the handler sees is
//! installed by the HOST into the module `os` reads it from, and the context's members are
//! read out of the document above rather than out of a module this source would otherwise
//! have to reach for. What the handler reads as the FILES of its execution environment is a
//! source of its own ([`super::guest_mount`]), evaluated into this scope before this one and
//! handed the same mounts the finders here import from, with the writable `/tmp` of that
//! environment beside it ([`super::guest_ephemeral`]).

/// The Python source of the runtime, evaluated once per execution environment.
///
/// It opens with the FILESYSTEM of the execution environment ([`super::guest_mount`]) and the
/// EPHEMERAL STORAGE beside it ([`super::guest_ephemeral`]), which `_prepare` below installs
/// the mounts and the storage through: the three are one compiled unit, so the names those
/// sections leave behind are the runtime's own.
pub(super) const RUNTIME_SOURCE: &str = super::guest_mount::mount_source!(
    super::guest_ephemeral::ephemeral_source!(
    super::guest_file_system::file_system_source!(
    r##"
import sys

# Everything this runtime itself needs, imported once, before the handler's own work
# begins and before the bounds that measure that work are in place.
import base64
import datetime
import importlib
import importlib.util
import io
import json
import linecache
import logging
import time
import traceback

_host = __import__("_lambda_host")

# What the INIT phase resolved, for the INVOKE phase the host calls next: the request
# document and the handler's entry point.
_PREPARED = {}


class _LogStream:
    """One of the handler's output streams, writing into the invocation's log.

    The interpreter is built without the host's own standard streams, so this is the
    only `sys.stdout`/`sys.stderr` a handler has: `print()` and the logging handler this
    runtime installs (`_install_logging`) reach the invocation's log through it, and
    nothing reaches this process's stdio.

    It reports the DESCRIPTOR a process's own output stream is: a handler that writes by
    number rather than through the stream object — `os.write(1, ...)` — reaches the same log,
    because the filesystem of the environment answers those two descriptors through these
    streams ([`super::guest_ephemeral`]).
    """

    encoding = "utf-8"
    errors = "backslashreplace"
    name = "<log>"
    mode = "w"
    closed = False

    def __init__(self, descriptor):
        self._descriptor = descriptor

    def write(self, text):
        if not isinstance(text, str):
            text = str(text)
        _host.log(text)
        return len(text)

    def writelines(self, lines):
        for line in lines:
            self.write(line)

    def flush(self):
        return None

    def isatty(self):
        return False

    def readable(self):
        return False

    def writable(self):
        return True

    def seekable(self):
        return False

    def fileno(self):
        return self._descriptor

    def close(self):
        return None


# The two descriptors a process's output goes to, in the order a process holds them.
sys.stdout = _LogStream(1)
sys.stderr = _LogStream(2)
sys.stdin = None


class _RecordStream:
    """The stream this runtime's own logging handler writes through.

    A record the handler formats is a WHOLE record — its message and, where the record
    carries an exception, that exception's frames — so it is handed to the platform as one
    record and reaches the function's log group as one event. A write made straight to
    `sys.stdout` (`print()`, a handler writing bytes itself) is framed by the platform at
    its line breaks instead, which is what `_LogStream` above leaves it to.
    """

    encoding = "utf-8"
    errors = "backslashreplace"
    name = "<record>"
    mode = "w"
    closed = False

    def write(self, text):
        if not isinstance(text, str):
            text = str(text)
        _host.record(text)
        return len(text)

    def writelines(self, lines):
        for line in lines:
            self.write(line)

    def flush(self):
        return None

    def isatty(self):
        return False

    def readable(self):
        return False

    def writable(self):
        return True

    def seekable(self):
        return False

    def fileno(self):
        raise OSError("the invocation log has no file descriptor")

    def close(self):
        return None


# The value of `AWS_LAMBDA_LOG_FORMAT` whose records are STRUCTURED, which is the member
# `LoggingConfig.LogFormat` carries: "the format in which Lambda sends your function's
# application and system logs to CloudWatch. Select between plain text and structured JSON".
_JSON_LOG_FORMAT = "JSON"

# How this runtime renders the records of the invocation it is serving: the format the
# function is configured for, and the invocation every record names. Kept here because a
# record is rendered wherever one is written — the logging handler below, and the report this
# runtime writes for an unhandled exception.
_LOGGING = {"json": False, "requestId": None}


def _instant(created):
    """``created``, a POSIX timestamp, in the form a record of this runtime states an
    instant in: UTC to the millisecond.

    The ONE rendering, so the instants a run reports cannot drift between the records the
    logging handler writes and the report this runtime writes for an unhandled exception.
    """

    whole = int(created)
    millis = min(999, int((created - whole) * 1000.0))
    at = datetime.datetime.utcfromtimestamp(whole)
    return "%04d-%02d-%02dT%02d:%02d:%02d.%03dZ" % (
        at.year,
        at.month,
        at.day,
        at.hour,
        at.minute,
        at.second,
        millis,
    )


class _LambdaLogFormatter(logging.Formatter):
    """How this runtime renders ONE logging record into the invocation's log.

    The managed runtime's own text rendering of a record: the level in brackets, the
    instant the record was created in UTC to the millisecond, the invocation's request id
    and the message, tab separated. So a handler that logs through `logging` leaves lines
    a client can read the level and the invocation off, exactly as `print()` leaves the
    text it was given.
    """

    def __init__(self, request_id):
        logging.Formatter.__init__(self)
        self._request_id = request_id

    def formatTime(self, record, datefmt=None):
        return _instant(record.created)

    def exception(self, record):
        """The class and the message of the exception a record carries, or ``None`` for a
        record carrying none.

        How that exception's STACK is reported is each format's own: the text framing
        appends the whole rendered traceback to the line ([`_LambdaLogFormatter.format`]),
        while the structured one reports its frames as a list
        ([`_LambdaJsonLogFormatter.frames`]).
        """

        if not record.exc_info:
            return None
        kind, raised, _trace = record.exc_info
        return (getattr(kind, "__name__", str(kind)), str(raised))

    def traceback_text(self, record):
        """The whole traceback of that exception as a rendering of it reads: the header
        line, every frame and the exception line that closes it."""

        kind, raised, trace = record.exc_info
        return "".join(traceback.format_exception(kind, raised, trace))

    def format(self, record):
        message = record.getMessage()
        if record.exc_info:
            message = "%s\n%s" % (message, self.traceback_text(record).rstrip("\n"))
        return "[%s]\t%s\t%s\t%s" % (
            record.levelname,
            self.formatTime(record),
            self._request_id,
            message,
        )


class _LambdaJsonLogFormatter(_LambdaLogFormatter):
    """The same record under the STRUCTURED log format: one JSON object.

    A function whose `LogFormat` is JSON has its application records delivered as JSON
    objects rather than in the text framing above, so a client reads the level, the message
    and the invocation off named members instead of off tab-separated fields: the level is
    the emitting logger's own level NAME, the message is the formatted line, the logger is
    the one that emitted the record, the request id is the invocation's, and the timestamp is
    the instant the record was created. A record carrying an exception names its class, the
    FRAMES of its stack and where it was emitted beside them, which is what makes a failure
    readable as a record rather than as free text.

    The keys the logging CALL carried beyond the message — a `extra=` mapping, which is how a
    program states the fields of a structured record — are members of that SAME object,
    merged in at its top level and each keeping its own JSON type, because that is what makes
    a field expression over the log group find them.
    """

    def frames(self, record):
        """The stack of the exception a record carries, one entry per FRAME.

        A structured record states the stack as a LIST of frames — each the location of
        one frame and the source line at it — so a consumer that indexes frames, or counts
        them to find the throwing one, reads frames and nothing else: the header line a
        rendered traceback opens with and the exception line it closes on are no frames of
        the stack, and what they say is on the record's own members instead (`errorType`,
        `errorMessage`).

        An exception carrying no traceback at all has no frames to state, which is the
        empty stack rather than a failure to render one.
        """

        _kind, _raised, trace = record.exc_info
        return traceback.format_tb(trace) if trace is not None else []

    def location(self, record):
        """WHERE the record was emitted: the file of the frame that emitted it, the
        function in that frame and the line in it, in that order."""

        return "%s:%s:%s" % (record.pathname, record.funcName, record.lineno)

    def carried(self, record):
        """The keys the logging CALL put on the record beside the standard ones.

        A record holds one attribute per key of the call's `extra=` mapping, which the library
        puts there and nothing else does — it refuses an `extra=` key that would displace an
        attribute of its own — so the fields a program stated are exactly the attributes the
        library did not ([_RECORD_ATTRIBUTES]). They are returned as the VALUES the call
        passed, so each is serialised by its own JSON type rather than as text.
        """

        held = getattr(record, "__dict__", None) or {}
        return dict(
            (key, value)
            for key, value in held.items()
            if key not in _RECORD_ATTRIBUTES and not key.startswith("_")
        )

    def format(self, record):
        document = {
            "timestamp": self.formatTime(record),
            "level": record.levelname,
            "message": record.getMessage(),
            "logger": record.name,
            "requestId": self._request_id,
        }
        failure = self.exception(record)
        if failure is not None:
            document["errorType"] = failure[0]
            document["errorMessage"] = failure[1]
            document["stackTrace"] = self.frames(record)
            document["location"] = self.location(record)
        # The standard keys above are the record's own and are not displaced: the library
        # refuses an `extra=` key that names one of its attributes, so a carried key is a
        # field of the call's own and is written beside them.
        for key, value in self.carried(record).items():
            if key not in document:
                document[key] = value
        # A value no JSON type holds is written as its text rather than failing the record:
        # a record a program emitted is reported, and the type-preserving members above are
        # unaffected by the fallback.
        return json.dumps(document, default=str)


# The attributes the logging library itself puts on every record: the record's own framing,
# which a structured record states under its documented members instead. Anything else on a
# record came from the logging call's own `extra=` mapping
# ([`_LambdaJsonLogFormatter.carried`]).
#
# Source: the LogRecord attributes the library documents, plus the two that FORMATTING a
# record adds (`message`, `asctime`).
_RECORD_ATTRIBUTES = frozenset(
    (
        "args",
        "asctime",
        "created",
        "exc_info",
        "exc_text",
        "filename",
        "funcName",
        "levelname",
        "levelno",
        "lineno",
        "message",
        "module",
        "msecs",
        "msg",
        "name",
        "pathname",
        "process",
        "processName",
        "relativeCreated",
        "stack_info",
        "stacklevel",
        "taskName",
        "thread",
        "threadName",
    )
)


def _install_logging(request_id, log_format):
    """Give the root logger the handler the managed runtime gives it.

    A record emitted through `logging` reaches no output on its own: with no handler on
    the root logger the library falls back to one that takes nothing below a warning and
    renders the bare message, so a handler logging at the level it set its logger to
    would leave nothing in the function's log group. The managed runtime installs a
    handler instead, which is what makes `logging.getLogger().setLevel(logging.INFO)`
    followed by `logger.info(...)` appear in the log — so this runtime installs one too,
    writing into the invocation's own output.

    The FORMAT is the function's own, which the invocation's environment states: the text
    framing of the managed runtime, or the structured record its JSON format delivers.

    Installed before the handler's module is imported, so a record a module emits while it
    is being imported is carried too, and installed as the ONLY handler, so a handler
    module calling `logging.basicConfig()` adds none beside it and no record is written
    twice. It is re-installed for each invocation an environment serves, so a record names
    the invocation that wrote it; the LEVEL is not touched there ([_install_log_level]).
    """

    json_records = log_format == _JSON_LOG_FORMAT
    _LOGGING["json"] = json_records
    _LOGGING["requestId"] = request_id
    handler = logging.StreamHandler(_RecordStream())
    formatter = _LambdaJsonLogFormatter if json_records else _LambdaLogFormatter
    handler.setFormatter(formatter(request_id))
    root = logging.getLogger()
    for installed in list(root.handlers):
        root.removeHandler(installed)
    root.addHandler(handler)


def _install_log_level(log_level):
    """Put the function's configured level on the root logger, at INITIALIZATION.

    `ApplicationLogLevel` is the level Lambda filters the application logs it SENDS to
    CloudWatch at, and a managed runtime starts the environment's root logger at it, so a
    function that sets no level of its own emits that level's records and nothing more
    detailed. A function that states no level leaves the root logger exactly as the library's
    own default (a warning), because that is where the managed runtime leaves it.

    It is done ONCE, while the environment is being initialized and BEFORE the handler's
    module is imported, so it is the starting level and not a ceiling: a module that sets its
    own logger level is the last word on what the application logger admits, and every record
    it admits is emitted into the invocation's output — the log tail of that invocation
    included. What `ApplicationLogLevel` then withholds, it withholds on the DELIVERY to
    CloudWatch Logs, which is where the level is applied a second time
    ([`super::log_delivery`]).
    """

    level = _LOG_LEVELS.get(str(log_level or "").upper())
    if level is not None:
        logging.getLogger().setLevel(level)


# What each `ApplicationLogLevel` is as a level of the logging library, in the order the
# member documents them — "TRACE is the highest level and FATAL is the lowest". The library
# names four of the six; the two it does not are the level below its lowest (a trace is more
# detailed than a debug record) and its own highest (a fatal record is a critical one).
#
# Source: the model's `ApplicationLogLevel` enum (TRACE | DEBUG | INFO | WARN | ERROR |
# FATAL) against the levels `logging` declares.
_LOG_LEVELS = {
    "TRACE": logging.DEBUG - 5,
    "DEBUG": logging.DEBUG,
    "INFO": logging.INFO,
    "WARN": logging.WARNING,
    "ERROR": logging.ERROR,
    "FATAL": logging.CRITICAL,
}


def _configured_log_format(environment):
    """The log format the invocation's own environment states, as the runtime reads it."""

    return (environment or {}).get("AWS_LAMBDA_LOG_FORMAT") or ""


def _configured_log_level(environment):
    """The application log level the invocation's own environment states, as the runtime
    reads it."""

    return (environment or {}).get("AWS_LAMBDA_LOG_LEVEL") or ""


# The MOUNTS a module one run imports can come from, and the DIRECTORY each of them is
# mounted at: the deployment package at the task root, the content of the function's layers
# under the layer root, and the modules the runtime itself supplies under its own
# directories. Which mount a module came from is what its `__file__` states — its path under
# that mount — because a `sys.path` entry is a directory and a module is the file of it that
# the entry resolved to.
_TASK_ROOT = "/var/task"
_LAYER_ROOT = "/opt"
_RUNTIME_ROOT = "/var/runtime"


# The SOURCES of the runtime's own library, which belong to the ENVIRONMENT and not to any
# one function: the AWS SDK a managed runtime ships and the standard library modules this
# runtime supplies itself. They are taken in while the environment is stood up
# ([_main_library]) — before there is a function to serve in it, because nothing of them
# reads a function's configuration — and the INIT phase then mounts them where that
# function's own runtime names ([_prepare]).
_RUNTIME_LIBRARY = {"runtimeStdlib": {}, "runtimeModules": {}, "supplied": {}}


# WHICH copy of a module BOTH a mount of the function's own files and the runtime's own library
# hold ends up imported.
#
# The mount's own copy is tried first, because that is the order a managed runtime resolves
# them in and because a client library a package pins is the one the function asked for. What
# this runtime supplies for such a name, though, is an IMPLEMENTATION of that module written
# over this emulator's own seams rather than the published source, so a copy shipped beside the
# handler is the only copy of it whose own source has to be compiled and run in this
# interpreter. Where it cannot be — it raises, or its import is not done inside the span one is
# given (`span`, stated by the host) — the name resolves to the runtime's own copy instead, at
# the path the mount's copy occupies, so a function that ships its own copy of a library this
# runtime supplies is served by one that works rather than failing to be served at all.
#
# The fallback is for the ENVIRONMENT, not for the one import (`supplanted`): from the first
# copy that could not be imported here, every module both sides hold is the runtime's, so a
# handler never holds half a shipped library and half this runtime's.
_SUPPLANT = {"span": 0.0, "deadline": None, "depth": 0, "supplanted": False}


def _supplant_begin():
    """Begin the import of a MOUNT's own copy of a module the runtime also supplies, and start
    the span that import is given where this is the outermost one."""
    if _SUPPLANT["depth"] == 0 and _SUPPLANT["span"] > 0:
        _SUPPLANT["deadline"] = time.monotonic() + _SUPPLANT["span"]
    _SUPPLANT["depth"] += 1


def _supplant_end():
    """That import is over: the span is the outermost one's, so it ends with it."""
    _SUPPLANT["depth"] = _SUPPLANT["depth"] - 1 if _SUPPLANT["depth"] > 0 else 0
    if _SUPPLANT["depth"] == 0:
        _SUPPLANT["deadline"] = None


def _supplant_spent():
    """Whether the span such an import was given has run out."""
    deadline = _SUPPLANT["deadline"]
    return deadline is not None and time.monotonic() >= deadline


def _runtime_supplies(top):
    """Whether the runtime's own library holds a module under the top-level name `top`."""
    library = _RUNTIME_LIBRARY["supplied"]
    return (top + "/__init__.py") in library or (top + ".py") in library


def _refuse_mount_import(name):
    """Refuse the import of a module of a MOUNT this environment no longer imports one from.

    Two refusals, and both of them are the fallback above. A module of a library whose own
    shipped copy could not be imported here: the runtime's copy is serving that library now, and
    importing a module of the shipped copy beside it would leave the handler holding half of
    each. And any module of a mount while the span a shipped copy's import is given is spent,
    which is what ENDS that import so the fallback can happen — the handler's own modules are
    imported outside such a span and are never refused by it.
    """

    top = name.partition(".")[0]
    if _SUPPLANT["supplanted"] and _runtime_supplies(top):
        raise ImportError(
            "this runtime's own copy of %s is serving the function, so %s is not imported from "
            "the copy shipped with it" % (top, name)
        )
    if _supplant_spent():
        raise ImportError(
            "%s was not imported inside the span the copy shipped with the function is given"
            % name
        )


def _supplant_purge(name):
    """Take out of `sys.modules` every module already imported from a MOUNT for a library the
    runtime also supplies, and every submodule of `name`.

    What is imported again then comes from ONE library rather than from two: a module of the
    shipped copy that imported before the fallback is dropped — whether the runtime holds a copy
    of that module itself or only of others of its library, because a submodule of the shipped
    copy left standing is one the runtime's own copy of the library would go on binding. A
    module whose own import is still IN FLIGHT is left alone — the import machinery is holding
    it and will answer for it itself, and its own loader falls back for it the way this one is
    falling back now.
    """

    for held in list(sys.modules):
        if held == name:
            continue
        module = sys.modules.get(held)
        if getattr(getattr(module, "__spec__", None), "_initializing", False):
            continue
        loader = getattr(module, "__loader__", None)
        of_a_mount = isinstance(loader, _SupplantingLoader) or getattr(
            loader, "_of_a_mount", False
        )
        if held.startswith(name + ".") or (
            of_a_mount and _runtime_supplies(held.partition(".")[0])
        ):
            del sys.modules[held]


class _PackageLoader:
    """Imports one module of ONE mount of the execution environment, held in memory.

    `root` is the directory that mount is mounted at, so the file the module reports — and
    the file a frame of it names — is its own path under the directory it was resolved
    from, exactly as it is on a real runtime.

    `of_a_mount` says whether the entries are the FUNCTION's own files — the deployment
    package's or a layer's — which is what makes an import of this module one the fallback
    above can end (`_refuse_mount_import`); the runtime's own library is loaded by loaders that
    carry none of that.
    """

    def __init__(self, path, sources, root, of_a_mount=False):
        self._path = path
        self._sources = sources
        self._root = root
        self._of_a_mount = of_a_mount

    def create_module(self, spec):
        return None

    def exec_module(self, module):
        if self._of_a_mount:
            _refuse_mount_import(module.__name__)
        filename = self._root + "/" + self._path
        source = self._source(filename)
        module.__dict__["__file__"] = filename
        # The source is held in memory, not on a filesystem, so the lookup a traceback
        # does for the SOURCE LINE of a frame — `linecache`, which stats the file the
        # frame names — would find nothing and the frame would be rendered as its location
        # alone. Seeding the cache with the lines this mount holds under that name is what
        # makes a frame of this module read the way the managed runtime renders it: the
        # location line and the source line at it.
        linecache.cache[filename] = (
            len(source),
            None,
            source.splitlines(True),
            filename,
        )
        code = compile(source, filename, "exec")
        exec(code, module.__dict__)

    def _source(self, filename):
        """The TEXT of this module's own entry.

        A mount of the FUNCTION's own files holds its entries' paths and the host holds their
        content ([`super::guest_mount`]'s `_mount_held`), so the text is asked for when the
        module is really imported; the runtime's own modules are text this environment holds
        itself.
        """
        held = self._sources[self._path]
        return _mount_held(filename) if held is None else held

    def get_source(self, name):
        return self._source(self._root + "/" + self._path)

    def is_package(self, name):
        return self._path.endswith("/__init__.py")

    def get_resource_reader(self, name):
        """What the standard library reads this module's own FILES through.

        A package's data file is held beside its modules (`_RESOURCE_PREFIX`), so the
        resources of a package are the held entries under its own directory, and those of
        a module are the ones beside it — which is the directory each of them is at under
        the mount the module was resolved from.
        """
        directory = self._path.rpartition("/")[0]
        return _PackageResources(self._sources, directory, self._root)


class _SupplantingLoader:
    """Imports the copy a MOUNT ships of a module the runtime also supplies, and falls back to
    the runtime's own copy of that module where the shipped one cannot be imported here
    (`_SUPPLANT`).

    `own` loads the mount's copy and `supplied` the runtime's, and BOTH report the path the
    mount's copy occupies: a package that ships its own copy of a library resolved the import
    in its own directory whichever copy answered it, so that is the file the module reports and
    the file a frame of it names.

    The fallback keeps the module's own identity: what the import machinery put in the module
    before this loader ran — its name, its spec, its loader and, for a package, its search
    path — is restored before the runtime's copy is executed, so what changes is only which
    source ran.

    The library is served WHOLE: a module whose own shipped copy ran while ANOTHER module of
    the library was falling back is served by the runtime's copy too, because half a shipped
    library over half this runtime's is a library neither side wrote.
    """

    def __init__(self, own, supplied):
        self._own = own
        self._supplied = supplied

    def _reading(self):
        """WHICH copy answers a question about this module's source and its files: the
        runtime's once this environment has fallen back to it, and the mount's until then."""
        return self._supplied if _SUPPLANT["supplanted"] else self._own

    def create_module(self, spec):
        return None

    def is_package(self, name):
        return self._own.is_package(name)

    def get_source(self, name):
        return self._reading().get_source(name)

    def get_resource_reader(self, name):
        return self._reading().get_resource_reader(name)

    def exec_module(self, module):
        if _SUPPLANT["supplanted"]:
            self._supplied.exec_module(module)
            return
        held = dict(module.__dict__)
        _supplant_begin()
        try:
            try:
                self._own.exec_module(module)
                if not _SUPPLANT["supplanted"]:
                    return
                reason = (
                    "the copy of another module of the same library could not be imported in "
                    "this runtime"
                )
            except BaseException as error:
                reason = "it raised in this runtime (%s: %s)" % (
                    type(error).__name__,
                    error,
                )
            _SUPPLANT["supplanted"] = True
            _supplant_purge(module.__name__)
            module.__dict__.clear()
            module.__dict__.update(held)
            # WHY the module a handler imported is not the one its package ships, written
            # where the function's own output goes so a client can read it: silence is what
            # leaves such a function unexplainable.
            sys.stderr.write(
                "[WARNING] the copy of %s shipped with this function is not serving it, because "
                "%s; this runtime's own copy is serving it instead\n"
                % (module.__name__, reason)
            )
            self._supplied.exec_module(module)
        finally:
            _supplant_end()


# The prefix the host keys a DATA entry of the deployment package under, which is where the
# files a package ships beside its modules are held. No module name resolves to one of
# them: `_PackageFinder` resolves a name to `<name>.py` or `<name>/__init__.py`.
_RESOURCE_PREFIX = "resource:"

# The prefix the host keys an entry whose bytes are NO TEXT under, carrying the base64 of
# those bytes: an archive, an image, a packed table. It is a FILE of the mount like every
# other entry — decoded to its own bytes where the mounts are built ([_mount_entries]) — and
# no module name resolves to one either.
_BINARY_PREFIX = "binary:"


def _entry_path(held):
    """The path inside the package of the held entry `held`.

    A module is held under its own path, a data file under the first prefix above and a file
    that is no text at all under the second, and every one of them is a FILE of the package:
    a module's path is a file beside the others, which is what a package shipping its
    modules, its data and its assets in one archive holds.
    """
    if held.startswith(_RESOURCE_PREFIX):
        return held[len(_RESOURCE_PREFIX):]
    if held.startswith(_BINARY_PREFIX):
        return held[len(_BINARY_PREFIX):]
    return held


def _mount_entries(sources):
    """The FILES one mount holds: every held entry at its own path inside the mount.

    A module, a data file and a file that is no text are all files of the mount, so the prefix
    an entry is held under is taken off here: what the filesystem of the execution environment
    serves is paths ([`super::guest_mount`]), and the prefixes are this runtime's own way of
    keeping an entry where no module name resolves to it. An entry held as BYTES is decoded
    back to them, so the mount carries the bytes the archive carried.

    An entry the HOST holds carries no content here at all: the mount holds its path and the
    host answers its content when something reads it, which is how the function's own mounts
    are served ([`super::python::MountedFiles`]).
    """
    entries = {}
    for held in sources:
        value = sources[held]
        if value is not None and held.startswith(_BINARY_PREFIX):
            value = base64.b64decode(value)
        entries[_entry_path(held)] = value
    return entries


class _PackageFile:
    """One PATH inside one mount of the execution environment, as the standard library's own
    resource reading traverses one.

    The entries are the ones the host read out of the archive, so a file this answers for
    is one the mount really holds and one it does not hold reads as absent. Nothing here
    opens a host file: a file's text is the text the archive carried. The path it NAMES is
    its path under the directory the mount is mounted at (`root`).
    """

    def __init__(self, sources, path, root):
        self._sources = sources
        self._path = path
        self._root = root

    def __repr__(self):
        return "<PackageFile %r>" % (self._root + "/" + self._path,)

    @property
    def name(self):
        return self._path.rpartition("/")[2]

    def _held(self):
        """The key this path's own text is held under, or `None` when none is."""
        for key in (_RESOURCE_PREFIX + self._path, _BINARY_PREFIX + self._path, self._path):
            if key in self._sources:
                return key
        return None

    def is_file(self):
        return self._held() is not None

    def is_dir(self):
        under = self._path + "/" if self._path else ""
        return not self.is_file() and any(
            _entry_path(held).startswith(under) for held in self._sources
        )

    def iterdir(self):
        under = self._path + "/" if self._path else ""
        named = []
        for held in self._sources:
            path = _entry_path(held)
            if not path.startswith(under):
                continue
            entry = path[len(under):].partition("/")[0]
            if entry and entry not in named:
                named.append(entry)
        for entry in named:
            yield self.joinpath(entry)

    def joinpath(self, *names):
        path = self._path
        for name in names:
            for part in str(name).split("/"):
                if part:
                    path = path + "/" + part if path else part
        return _PackageFile(self._sources, path, self._root)

    def __truediv__(self, name):
        return self.joinpath(name)

    def _bytes(self):
        held = self._held()
        if held is None:
            raise FileNotFoundError(self._root + "/" + self._path)
        carried = self._sources[held]
        # An entry the HOST holds is read from it by path, exactly as the filesystem of this
        # environment reads one ([`super::guest_mount`]).
        if carried is None:
            return _mount_bytes(self._root + "/" + self._path)
        # An entry held as BYTES carries their base64, because every held entry travels as
        # text; what the file IS is those bytes.
        if held.startswith(_BINARY_PREFIX):
            return base64.b64decode(carried)
        return carried.encode("utf-8")

    def open(self, mode="r", encoding=None, errors=None, newline=None):
        held = self._bytes()
        if "b" in mode:
            return io.BytesIO(held)
        return io.TextIOWrapper(io.BytesIO(held), encoding, errors, newline)

    def read_bytes(self):
        return self._bytes()

    def read_text(self, encoding=None, errors=None, newline=None):
        with self.open("r", encoding, errors, newline) as reading:
            return reading.read()


class _PackageResources:
    """The FILES of one module of one mount, as the import system asks the loader for them.

    It answers both ways the standard library asks: `files()` for the traversable the
    current resource reading walks, and the older by-name calls beside it.
    """

    def __init__(self, sources, directory, root):
        self._sources = sources
        self._directory = directory
        self._root = root

    def files(self):
        return _PackageFile(self._sources, self._directory, self._root)

    def open_resource(self, resource):
        return self.files().joinpath(resource).open("rb")

    def resource_path(self, resource):
        # A file of this runtime is held in memory, so it is at no path of the host a
        # caller could open for itself.
        raise FileNotFoundError(self._root + "/" + self._directory)

    def is_resource(self, path):
        return self.files().joinpath(path).is_file()

    def contents(self):
        return [found.name for found in self.files().iterdir()]


class _PackageFinder:
    """Resolves a module name against the entries of ONE mount, whose own directory is
    `root`.

    The deployment package's mount is installed ahead of every other finder, so the
    handler's own modules win over a standard-library module of the same name, exactly as
    the package directory does on the real runtime's `sys.path`; a mount the RUNTIME
    supplies is installed behind the ones above it, in the order that same path lists the
    directories.

    `spec_from_loader` is handed in rather than imported here: this runs INSIDE the
    import machinery, so an import of its own would re-enter the machinery.

    `supplied` is the runtime's OWN library, handed to the finder of a mount of the FUNCTION's
    files: a module this mount ships under a path that library also holds is imported through
    the loader that falls back to the runtime's copy of it ([_SupplantingLoader]), which is what
    keeps a function that ships its own copy of such a library served. A finder OF that library
    carries none, because there is nothing behind it to fall back to.
    """

    def __init__(self, sources, spec_from_loader, root, supplied=None, of_a_mount=False):
        self._sources = sources
        self._spec_from_loader = spec_from_loader
        self._root = root
        self._supplied = supplied or {}
        self._of_a_mount = of_a_mount

    def find_spec(self, name, path=None, target=None):
        key = name.replace(".", "/")
        for candidate, is_package in ((key + "/__init__.py", True), (key + ".py", False)):
            if candidate in self._sources:
                loader = _PackageLoader(
                    candidate, self._sources, self._root, self._of_a_mount
                )
                if candidate in self._supplied:
                    loader = _SupplantingLoader(
                        loader,
                        _PackageLoader(candidate, self._supplied, self._root),
                    )
                return self._spec_from_loader(name, loader, is_package=is_package)
        return None


def _layer_import_roots(library):
    """The DIRECTORIES of the layer root a python runtime puts on its import path, in the
    order `sys.path` lists them.

    A layer's content is extracted under the layer root, and two of its directories are
    import path entries for a python runtime: the site-packages directory of the runtime's
    OWN version, then the version-independent one beside it. The version is the one the
    runtime's own library directory is named for (`_runtime_library`), so a site-packages
    directory named for another version is on no path at all and a package shipped only
    there is not importable.
    """

    version = library.rpartition("/")[2]
    roots = []
    if version:
        roots.append("python/lib/" + version + "/" + _SITE_DIRECTORY)
    roots.append("python")
    return roots


# The name of a SITE directory: the one directory of an installation whose path-configuration
# files are processed, which is what lets a dependency layer put its packages somewhere else
# and still have them importable.
_SITE_DIRECTORY = "site-packages"

# The suffix of a path-configuration file, as site processing looks for one.
_PATH_CONFIGURATION_SUFFIX = ".pth"


def _search_path(library, layer_roots):
    """The DIRECTORIES of this execution environment's import path, in the order a managed
    runtime lists them on `sys.path`.

    The task root the deployment package is mounted at comes first, so the function's own
    modules win over everything; then the import directories of the layer root
    (`_layer_import_roots`); then the runtime's own module directory and the library directory
    of the language installation it ships. Every entry is a directory this environment really
    has, which is what the mounts are.
    """

    path = [_TASK_ROOT]
    path += [_LAYER_ROOT + "/" + root for root in layer_roots]
    path.append(_RUNTIME_ROOT)
    if library:
        path.append(library)
    return path


def _add_site_directories(roots):
    """Process the path-configuration files of the layer root's import directories, extending
    `roots` and answering the directories they added, as absolute paths.

    Each import directory of the layer root is a SITE directory of this environment, so the
    `.pth` files in it are read in the order of their names, and each line of one is either an
    `import` statement site processing executes or a directory it adds to the path — which is
    the layout a dependency layer that installs its packages elsewhere relies on. A directory
    the mounts hold nothing at is not added, exactly as site processing adds only a directory
    that exists; one that is under the layer root becomes an import directory of that root as
    well, so a module shipped there is importable and not merely listed. The directories added
    are not themselves site directories, so their own `.pth` files are not processed, which is
    where site processing stops too.
    """

    added = []
    for root in list(roots):
        directory = _LAYER_ROOT + "/" + root
        names = [
            name
            for name in _mount_names(directory)
            if name.endswith(_PATH_CONFIGURATION_SUFFIX)
        ]
        for name in sorted(names):
            for line in (_mount_text(directory + "/" + name) or "").splitlines():
                entry = _site_entry(line, directory)
                if entry is None or entry in added:
                    continue
                added.append(entry)
                if entry.startswith(_LAYER_ROOT + "/"):
                    roots.append(entry[len(_LAYER_ROOT) + 1:])
    return added


def _site_entry(line, directory):
    """The directory one line of a path-configuration file adds, or `None` when it adds none.

    A blank line and a comment add nothing; an `import` line is a statement site processing
    executes, and a line that fails is reported and does not stop the rest of the file, which
    is how site processing treats one.
    """

    text = line.strip()
    if not text or text.startswith("#"):
        return None
    if text.startswith("import ") or text.startswith("import\t"):
        try:
            exec(text, {})
        except BaseException as error:
            sys.stderr.write(
                "[WARNING] a path configuration line could not be processed: %s: %s\n"
                % (type(error).__name__, error)
            )
        return None
    # The one collapse of `.` and `..` this environment has is the filesystem's own
    # ([`super::guest_mount`]), so a line is resolved through it rather than through a second
    # copy here: a line that walks out of the mounts therefore names a path of no mount, which
    # holds no directory to add.
    resolved = _mount_resolved(text if text.startswith("/") else directory + "/" + text)
    if resolved is None:
        return None
    return resolved if _mount_is_directory(resolved) else None


class _LayerFinder:
    """Resolves a module name against the content the function's LAYERS mount.

    The entries are keyed by their own path under the layer root, because that is where a
    layer's content is extracted to, and only the directories of that root which are import
    path entries (`roots`) resolve a module at all — an entry of the layer outside them is
    content of the layer and no module of the run.

    Installed behind the deployment package's own mount and ahead of every mount the
    RUNTIME supplies, which is where those directories sit on a real runtime's `sys.path`:
    a layer that ships its own copy of a package the runtime bundles shadows the runtime's,
    and only the function's own package wins over a layer's.
    """

    def __init__(self, sources, roots, spec_from_loader, supplied=None):
        self._sources = sources
        self._roots = roots
        self._spec_from_loader = spec_from_loader
        self._supplied = supplied or {}

    def find_spec(self, name, path=None, target=None):
        key = name.replace(".", "/")
        for root in self._roots:
            for tail, is_package in ((key + "/__init__.py", True), (key + ".py", False)):
                candidate = root + "/" + tail
                if candidate in self._sources:
                    loader = _PackageLoader(candidate, self._sources, _LAYER_ROOT, True)
                    if tail in self._supplied:
                        # The runtime's own copy, reported at the path the LAYER's copy
                        # occupies: the import resolved in the layer's own directory.
                        loader = _SupplantingLoader(
                            loader,
                            _PackageLoader(
                                tail, self._supplied, _LAYER_ROOT + "/" + root
                            ),
                        )
                    return self._spec_from_loader(name, loader, is_package=is_package)
        return None


class _DirectoryLoader:
    """Loads a namespace package: the DIRECTORIES one name was found at, and no module body
    at all.

    A namespace package has no file of its own, so there is nothing to compile and nothing to
    run — what the module carries is its search path, which the import machinery takes off the
    spec. The loader is stated rather than left off the spec because the module's own path is
    what an import under it resolves against, and a spec with no loader at all is a shape the
    machinery handles only through its own external bootstrap.
    """

    def create_module(self, spec):
        return None

    def exec_module(self, module):
        return None

    def is_package(self, name):
        return True

    def get_source(self, name):
        return None

    def get_code(self, name):
        return None


class _NamespaceFinder:
    """Resolves a name no mount holds a module FILE for to the DIRECTORIES the mounts hold
    under it.

    A directory of an import path entry that holds no ``__init__.py`` is a package all the
    same — the import system makes one out of the directories of that name it found, with no
    module of its own to run — so a module nested under such directories is importable by
    its dotted name, and by the path form of the same name a `Handler` may be written in
    ([_module_path]). It is the layout a bundler writes: the handler's module sits in a
    subdirectory of the deployment package and nothing shipped an ``__init__.py`` beside it.

    Installed BEHIND every finder that resolves a module file, because a real package or
    module of any import path entry wins over a directory of the same name wherever that
    directory sits: a name is a namespace package only once no entry holds a file for it.
    The directories themselves are collected in import path order, which is the order the
    package's ``__path__`` lists them.

    Each mount is ``(sources, roots, directory)``: the entries it holds, the paths INSIDE it
    that are import path entries (``""`` for the mount's own directory), and the directory it
    is mounted at. The layer mount's roots are the live list site processing extends
    ([_add_site_directories]), so a directory added to the path resolves namespaces too.
    """

    def __init__(self, mounts, spec_from_loader):
        self._mounts = mounts
        self._spec_from_loader = spec_from_loader

    def find_spec(self, name, path=None, target=None):
        key = name.replace(".", "/")
        directories = []
        for sources, roots, directory in self._mounts:
            for inside in roots:
                prefix = (inside + "/") if inside else ""
                under = prefix + key + "/"
                if not any(_entry_path(held).startswith(under) for held in sources):
                    continue
                found = directory + "/" + prefix + key
                if found not in directories:
                    directories.append(found)
        if not directories:
            return None
        # What such a package carries is the search path above: the import of a module under
        # it is resolved against those directories, by the finders of the mounts they belong
        # to.
        spec = self._spec_from_loader(name, _DirectoryLoader(), is_package=True)
        spec.submodule_search_locations = directories
        return spec


class CognitoIdentity:
    """The IDENTITY the invocation was made with, as `context.identity`.

    An object with both members present whether or not an identity was supplied, which is
    the interface a handler reads them through: a handler of a function invoked without an
    Amazon Cognito identity reads ``None`` off each member rather than having nothing to
    read them off at all.
    """

    __slots__ = ("cognito_identity_id", "cognito_identity_pool_id")

    def __init__(self):
        self.cognito_identity_id = None
        self.cognito_identity_pool_id = None


def _cognito_identity(document):
    """The identity object for the identity ``document`` names, as `context.identity`.

    The members are the two the invocation carries the caller's Amazon Cognito identity in,
    read off that document by name: an invocation made with credentials an identity pool
    vended names the identity and the pool, and one made with any other credential carries no
    such document at all — whose identity object is then the one above, with ``None`` on each
    member. So a handler always has an object to read, and what it reads says whether the
    caller is an Amazon Cognito identity.
    """

    built = CognitoIdentity()
    if document is None:
        return built
    built.cognito_identity_id = document.get("cognitoIdentityId")
    built.cognito_identity_pool_id = document.get("cognitoIdentityPoolId")
    return built


class Client:
    """The mobile CLIENT a client context names, as `context.client_context.client`."""

    __slots__ = (
        "installation_id",
        "app_title",
        "app_version_name",
        "app_version_code",
        "app_package_name",
    )

    def __init__(self):
        for member in self.__slots__:
            setattr(self, member, None)


class ClientContext:
    """The CLIENT CONTEXT the caller sent, as `context.client_context`.

    The members are the three a client context document carries, read off that document by
    name and ``None`` for one it does not carry — an OBJECT rather than the document
    itself, because a handler reads `client_context.custom` rather than indexing a mapping.
    """

    __slots__ = ("custom", "env", "client")

    def __init__(self):
        for member in self.__slots__:
            setattr(self, member, None)


def _object_from(class_, document):
    """One object of ``class_`` carrying what ``document`` holds for each of its members.

    ``None`` for a document that is not there at all, which is what a handler reads when
    the invocation carried none.
    """

    if document is None:
        return None
    built = class_()
    for member in class_.__slots__:
        setattr(built, member, document.get(member))
    return built


class _ContextFault(Exception):
    """A failure of the CONTEXT itself, under the class the runtime reports it as.

    Raised where a member of the invocation cannot be read — a client context that is not
    JSON — so the invocation is refused with that class before the handler is called.
    """

    def __init__(self, error_type, error_message):
        Exception.__init__(self, error_message)
        self.error_type = error_type
        self.error_message = error_message


def _client_context(text):
    """The client context object for the document ``text`` holds, or ``None`` for none.

    The runtime PARSES the document the caller sent: an invocation carrying one that is not
    JSON is refused under the runtime's own class for it, before the handler runs.
    """

    if not text:
        return None
    try:
        document = json.loads(text)
    except BaseException as error:
        raise _ContextFault(
            "Runtime.LambdaContextUnmarshalError",
            "Unable to parse Client Context JSON: %s" % error,
        )
    built = _object_from(ClientContext, document)
    if built is not None:
        built.client = _object_from(Client, built.client)
    return built


class LambdaContext:
    """The context object the handler is called with.

    Every member is read from the ENVIRONMENT of the invocation, which is where the
    runtime interface reads them from: the function's name, version, memory size and log
    destination are environment variables of the invocation. The host hands that
    environment in, so this runtime needs no operating-system module of its own.

    The identity and the client context are OBJECTS exposing their own members
    (`CognitoIdentity`, `ClientContext`), which is the interface a handler reads them
    through.
    """

    def __init__(self, request, environment):
        self.aws_request_id = request["requestId"]
        self.invoked_function_arn = request["invokedFunctionArn"]
        self.log_group_name = environment.get("AWS_LAMBDA_LOG_GROUP_NAME")
        self.log_stream_name = environment.get("AWS_LAMBDA_LOG_STREAM_NAME")
        self.function_name = environment.get("AWS_LAMBDA_FUNCTION_NAME")
        self.function_version = environment.get("AWS_LAMBDA_FUNCTION_VERSION")
        self.memory_limit_in_mb = environment.get("AWS_LAMBDA_FUNCTION_MEMORY_SIZE")
        self.identity = _cognito_identity(request["cognitoIdentity"])
        self.client_context = _client_context(request["clientContext"])
        self.tenant_id = request["tenantId"]
        # When this invocation's own run is up, which the host answers when the invoke
        # phase begins: the execution environment's initialization is not part of it, and
        # neither is the runtime's own work of binding this invocation, so the handler is
        # told it has its whole configured timeout left when it is entered.
        self._deadline_epoch_ms = 0

    def bind_deadline(self, deadline_epoch_ms):
        """Hand the context the instant this invocation's own run is up at.

        Called once, by this runtime, as the handler's run is begun: the deadline is the
        HOST's to decide, and until it is handed over the context reports no time left —
        the invocation's own run has not started.
        """

        self._deadline_epoch_ms = deadline_epoch_ms

    def get_remaining_time_in_millis(self):
        return max(0, int(self._deadline_epoch_ms - time.time() * 1000.0))

    def log(self, message):
        sys.stdout.write(message)


def _report(error_type, error_message, stack_trace):
    """Write the error report this runtime writes for an unhandled exception.

    The runtime reports an exception on the invocation's stderr as well as answering the
    error document, so the invocation's LOG carries what went wrong: the error's type and
    message, then the handler's own traceback. That is what a client reads out of the
    function's log group for a failed invocation.

    It is ONE record: the report is written in a single write, so the whole of it — the
    `[ERROR]` line, the traceback header and every frame — is one event of the function's
    log group rather than one event per line of it, which is what lets a client read a
    failure as the one thing that happened. The frames keep their INDENTATION as
    non-breaking spaces, which is what the managed runtime writes them with, so the shape of
    the traceback survives a reader that collapses runs of ordinary spaces.

    Under the STRUCTURED log format the same report is ONE record of that format instead:
    the class, the message and the frames become the members of a single JSON object,
    because a client that selected that format reads its function's log as records. That
    record states its level under the member the Python runtime documents for it,
    `log_level`, which is the member a consumer filtering or indexing the records that
    signal a failure reads the level off, and every other member is the one the INVOKE
    error document carries under the same name — the frames included, each as the document
    states it — so a client correlating the two reads one failure rather than two.
    """
    if _LOGGING["json"]:
        _RecordStream().write(
            json.dumps(
                {
                    "timestamp": _instant(time.time()),
                    "log_level": "ERROR",
                    "requestId": _LOGGING["requestId"],
                    "errorType": error_type,
                    "errorMessage": error_message,
                    "stackTrace": list(stack_trace),
                }
            )
            + "\n"
        )
        return
    lines = [
        "[ERROR] %s: %s" % (error_type, error_message),
        "Traceback (most recent call last):",
    ]
    for frame in stack_trace:
        for line in frame.rstrip("\n").split("\n"):
            lines.append(_indented(line))
    # ONE record the RUNTIME framed, and no break of its own: the report is one record,
    # whose last line is its last line ([`_RecordStream`]).
    _RecordStream().write("\n".join(lines))


# The space the frames of a reported traceback are indented with: a non-breaking one, which
# is what the managed runtime writes the indentation of an error report as.
_REPORT_INDENT = "\u00a0"


def _indented(line):
    """``line`` with its leading spaces written as the space above, one for one — so the
    frame keeps the depth the traceback states it at and nothing else about the line
    changes."""

    stripped = line.lstrip(" ")
    return _REPORT_INDENT * (len(line) - len(stripped)) + stripped


def _raised(error_type, error_message, stack_trace):
    _report(error_type, error_message, stack_trace)
    return {
        "outcome": "raised",
        "errorType": error_type,
        "errorMessage": error_message,
        "stackTrace": stack_trace,
    }


def _exited(code):
    """What this runtime reports for its OWN exit: the status it would end the process with.

    The language's own exit is not an exception a handler failed with: on the managed runtime
    it unwinds out of the runtime's entry point and ENDS the runtime process, so the
    invocation is never answered and the platform reports the runtime as gone rather than the
    handler as having raised. Nothing of a traceback belongs to that: the runtime serialized
    no failure, because it was not there to serialize one.

    So all this reports is HOW the process would have ended, which is what the status of an
    exit decides: the code the exit named, zero for an exit that named none, and one for an
    exit whose argument is not a status at all — which the interpreter writes to the error
    stream on its way out, as the run's log carries it.
    """

    if code is None:
        return {"outcome": "exited", "status": 0}
    if isinstance(code, int):
        return {"outcome": "exited", "status": int(code)}
    sys.stderr.write("%s\n" % (code,))
    return {"outcome": "exited", "status": 1}


def _runtime_library(environment):
    """The directory the modules the RUNTIME ITSELF supplies as FILES are mounted at.

    A managed runtime keeps the standard library it ships under the library directory of
    its own language installation, named for the runtime the function is configured with
    — which the invocation's environment states, as ``AWS_EXECUTION_ENV`` is
    ``AWS_Lambda_<runtime>``. The modules this runtime serves FROZEN have no directory of
    their own there ([_frame_origin]).
    """

    marker = "AWS_Lambda_"
    execution_env = environment.get("AWS_EXECUTION_ENV") or ""
    if not execution_env.startswith(marker):
        return ""
    return "/var/lang/lib/" + execution_env[len(marker):]


def _frame_origin(filename):
    """What a traceback frame names, and whether a SOURCE LINE may stand under it.

    A module the execution environment holds as a FILE names that file by path — the
    deployment package's own modules under the task root, a layer's content, the modules the
    runtime supplies under its own directories — and the line the frame stands on is read out
    of it, so such a frame is its location and that line.

    A module of the standard library this runtime serves is compiled INTO the interpreter
    instead, under its own module name rather than a path: no file holds it, so the frame
    names the FROZEN module it is standing in and carries no source text at all. That is how
    a managed runtime serving its standard library frozen renders such a frame.

    A pseudo-file the interpreter renders for code it was handed as text (``<string>``) is
    already written as one and is left as it is.
    """

    if filename.startswith("/") or filename.startswith("<"):
        return filename, True
    module = filename[:-3] if filename.endswith(".py") else filename
    return "<frozen %s>" % module, False


# The UNIT this runtime's own source is compiled as, which the host names it when it compiles
# it (`super::python`'s `RUNTIME_UNIT`): a frame standing in this unit is the RUNTIME's own.
_RUNTIME_UNIT = "<lambda-runtime>"


def _frames(trace):
    """One rendered frame per entry of ``trace``, as the error document carries them.

    A frame is its location line and, for a module a file holds, the source line at that
    location — and nothing else: the fine-grained error-location anchors (the ``~`` and ``^``
    run under the source line) this interpreter can render are not part of the frame the
    runtime reports, and a frozen module's frame is its location alone
    ([_frame_origin]).

    A frame of this runtime's OWN source is no frame of the reported stack: the runtime is the
    environment the code runs in, exactly as the managed runtime's own entry point is, and
    neither reports its own frames. So the stack of a failure reaches from the first frame the
    caller's own import or call stands in to the one that raised.
    """

    rendered = []
    for frame in traceback.extract_tb(trace):
        if frame.filename == _RUNTIME_UNIT:
            continue
        origin, carries_source = _frame_origin(frame.filename)
        text = '  File "%s", line %s, in %s\n' % (
            origin,
            frame.lineno,
            frame.name,
        )
        if carries_source and frame.line:
            text += "    %s\n" % frame.line.strip()
        rendered.append(text)
    return rendered


def _syntax_frames(error):
    """The ONE frame a module that does not COMPILE is reported with.

    A syntax error has no stack of its own — no line of the module ran — so what locates it is
    the compiler's own reading: the file it was compiling, the line it stopped at and that
    line's own source text, as the uploaded package holds it. The frame is written the way a
    syntax reporter writes one rather than the way a traceback frame is written ([_frames]).

    The source text is the compiler's when it carried one and the file's own line otherwise,
    read out of the same entry the module was compiled from ([_PackageLoader.exec_module],
    which seeds the line cache under that file's name).
    """

    filename = getattr(error, "filename", None) or ""
    line_number = getattr(error, "lineno", None)
    text = getattr(error, "text", None)
    if not text and filename and line_number:
        text = linecache.getline(filename, line_number)
    return ['  File "%s" Line %s\n    %s' % (filename, line_number, text or "")]


def _bounded_sleep(seconds):
    return _host.sleep(float(seconds))


def _built_in_modules():
    """The modules the RUNTIME ITSELF is built with, under the names a handler would give
    for them.

    The interpreter reports the modules compiled into it (``sys.builtin_module_names``),
    and the interpreter's own two are built in whether or not it lists them there: no file
    supplies ``sys`` or ``builtins``, so a handler naming either names the interpreter's
    module rather than anything of the deployment package.
    """

    return frozenset(sys.builtin_module_names) | {"builtins", "sys"}


def _module_path(module_name):
    """``module_name`` as the dotted path the import system resolves.

    A `Handler` may name its module by PATH as well as by dotted name — the form a handler
    organised into directories is written in — and the two name the SAME module: a directory
    separator in a handler's module name is a package separator, so the module is imported as
    a submodule of the packages above it and a relative import inside it resolves against
    them.
    """

    return module_name.replace("/", ".")


def _prepare(request, library):
    """The INIT phase: everything that has to happen before the handler can be called.

    Answers ``None`` once the handler's module is imported and its entry point resolved,
    and an error document for an initialization that failed. What it resolved is kept for
    [_invoke], which the HOST calls next: the phase boundary is the host's to decide, so
    nothing in here — and nothing the deployment package can call — says when the
    handler's own `Timeout` starts running.
    """
    sources = request["modules"]
    layer_sources = request.get("layerModules") or {}
    # The runtime's OWN library is the ENVIRONMENT's, taken into it while it was stood up
    # ([_main_library]), so it is not read out of this function's request.
    runtime_stdlib = _RUNTIME_LIBRARY["runtimeStdlib"]
    runtime_sources = _RUNTIME_LIBRARY["runtimeModules"]
    # The FILESYSTEM of the execution environment, built before any of the function's own code
    # is read: every mount's entries at the directory that mount is mounted at, so a file the
    # deployment package or one of the function's layers ships is an ordinary readable file to
    # the handler ([`super::guest_mount`]). The same held entries are what the finders below
    # import from, so a module and a file are two readings of one entry.
    _mount_install(
        [
            (_TASK_ROOT, _mount_entries(sources)),
            (_LAYER_ROOT, _mount_entries(layer_sources)),
            (library or _RUNTIME_ROOT, _mount_entries(runtime_stdlib)),
            (_RUNTIME_ROOT, _mount_entries(runtime_sources)),
        ],
        time.time(),
    )
    # The files the ENVIRONMENT itself publishes, beside those mounts: the resolver
    # configuration of the network this environment runs in, at the path a POSIX environment
    # publishes one at ([`super::environment_resolver`]). Each is ONE file at one path — no
    # directory of the environment becomes a mount root for it — so a program reads the
    # nameserver out of the file it expects and every other path of the host is as unreachable
    # as it was.
    _mount_publish(request.get("systemFiles") or {})
    # The EPHEMERAL STORAGE of the environment, built beside those mounts and after them,
    # because its calls dispatch to theirs ([`super::guest_ephemeral`]): the writable `/tmp`
    # the function's `EphemeralStorage.Size` sizes, empty, as a fresh execution environment's
    # is. It belongs to the ENVIRONMENT, so every invocation served in this one reads and
    # writes the same `/tmp`.
    _tmp_install(
        request.get("ephemeralStorageBytes") or 0,
        request.get("ephemeralWritableBytes") or 0,
        time.time(),
        request.get("storageRoot") or "",
    )
    # The NETWORK FILE SYSTEMS of the environment, mounted after both because their calls
    # dispatch to theirs ([`super::guest_file_system`]): each Amazon EFS access point the
    # function's `FileSystemConfigs` name, at the `LocalMountPath` it names, with the files
    # behind it held by the service that owns the file system. A function that configures none
    # mounts nothing here and keeps the environment it had.
    _efs_install(request.get("fileSystems") or {})
    # The import directories of the LAYER ROOT, which the finder below resolves a layer's
    # modules from and which site processing extends further down — one list, so a directory a
    # path-configuration file adds is both on the path and importable.
    layer_roots = _layer_import_roots(library)
    # The MOUNTS a module is resolved from, in the order a real runtime's `sys.path` lists
    # their directories: the deployment package at the task root first, so the handler's own
    # modules win over everything; then the content the function's LAYERS mount under the
    # layer root; then the modules of the STANDARD LIBRARY this runtime supplies itself — the
    # socket interface a Python program expects of its operating system, and the HTTP client
    # built on one — which are resolved ahead of the frozen standard library and behind the
    # two above, so a package or a layer shipping its own copy of one of them wins.
    #
    # A copy a mount ships of a module the runtime also supplies is tried first for that reason
    # and falls back to the runtime's own copy where it cannot be imported in this interpreter
    # ([_SupplantingLoader]), so a function that ships its own copy of such a library is served
    # either way.
    mounts = [
        _PackageFinder(
            sources,
            importlib.util.spec_from_loader,
            _TASK_ROOT,
            _RUNTIME_LIBRARY["supplied"],
            True,
        )
    ]
    if layer_sources:
        mounts.append(
            _LayerFinder(
                layer_sources,
                layer_roots,
                importlib.util.spec_from_loader,
                _RUNTIME_LIBRARY["supplied"],
            )
        )
    if runtime_stdlib:
        mounts.append(
            _PackageFinder(
                runtime_stdlib,
                importlib.util.spec_from_loader,
                library or _RUNTIME_ROOT,
            )
        )
    for index, finder in enumerate(mounts):
        sys.meta_path.insert(index, finder)
    # The modules the RUNTIME supplies — the AWS SDK a managed runtime ships, which it keeps
    # in a directory of its own rather than in the function's — are resolved AFTER the
    # deployment package's own entries, after the layers' content and after the standard
    # library, so a package or a layer shipping its own copy of one of them wins, exactly as
    # the task root and the layer root precede the runtime's directories on a real runtime's
    # `sys.path`.
    if runtime_sources:
        sys.meta_path.append(
            _PackageFinder(
                runtime_sources, importlib.util.spec_from_loader, _RUNTIME_ROOT
            )
        )
    # The DIRECTORIES of those same mounts, resolved last: a name every finder above answered
    # nothing for is a namespace package of the directories the mounts hold under it
    # ([_NamespaceFinder]), so a module in a subdirectory nobody shipped an `__init__.py` in
    # is importable — and a real module or package of any mount still wins over a directory of
    # the same name, because this finder is behind every one of them.
    sys.meta_path.append(
        _NamespaceFinder(
            [
                (sources, [""], _TASK_ROOT),
                (layer_sources, layer_roots, _LAYER_ROOT),
                (runtime_stdlib, [""], library or _RUNTIME_ROOT),
                (runtime_sources, [""], _RUNTIME_ROOT),
            ],
            importlib.util.spec_from_loader,
        )
    )
    # The import PATH the handler reads off `sys.path`: the directories of the mounts above,
    # in the order a managed runtime lists them. It is set once the finders are standing,
    # because site processing comes next and an `import` line of a path-configuration file is
    # resolved against them.
    sys.path[:] = _search_path(library, layer_roots)
    # The SITE directories of the layer root, processed as an installation's are: a
    # path-configuration file there extends the path with the directories it names, which is
    # what a dependency layer that installs its packages elsewhere relies on. They go at the
    # END of the path, where site processing appends them.
    sys.path.extend(_add_site_directories(layer_roots))
    time.sleep = _bounded_sleep
    # Before the handler's module is imported, which is where a module-level record is
    # emitted from.
    _install_logging(
        request["requestId"],
        _configured_log_format(request.get("environment")),
    )
    _install_log_level(_configured_log_level(request.get("environment")))

    handler = request["handler"]
    module_name, separator, attribute = handler.rpartition(".")
    if not separator or not module_name or not attribute:
        return _raised(
            "Runtime.MalformedHandlerName",
            "Bad handler '%s': not enough values to unpack (expected 2, got 1)" % handler,
            [],
        )

    # A handler naming a module the interpreter itself is built with is refused before the
    # import is attempted: such a name resolves to the runtime's own module rather than to
    # anything of the deployment package, so the runtime reports the conflict instead of
    # importing it.
    if module_name.partition(".")[0] in _built_in_modules():
        return _raised(
            "Runtime.BuiltInModuleConflict",
            "Cannot use built-in module %s as a handler module" % module_name,
            [],
        )

    try:
        module = importlib.import_module(_module_path(module_name))
    except ImportError as error:
        # A module that is not THERE, under the name the handler gave for it.
        return _raised(
            "Runtime.ImportModuleError",
            "Unable to import module '%s': %s" % (module_name, error),
            [],
        )
    except SyntaxError as error:
        # A module that is there and does not COMPILE, which is the package's own syntax
        # rather than a missing module. Nothing of it ran, so what locates the failure is the
        # compiler's own reading of the offending line ([_syntax_frames]).
        return _raised(
            "Runtime.UserCodeSyntaxError",
            "Syntax error in module '%s': %s" % (module_name, error),
            _syntax_frames(error),
        )
    except SystemExit as exiting:
        # The module's own top-level code reached the language's own exit: the runtime ends
        # where it stands, with the environment never built ([_exited]).
        return _exited(exiting.code)
    except BaseException as error:
        # The module imported and its own top-level code raised: the failure is the
        # package's own exception, so it is reported under that exception's class — and with
        # the FRAMES the raise stood on, which are the import that was running and the
        # module's own body, so the line of the package that failed to initialise is named.
        return _raised(
            type(error).__name__,
            str(error),
            _frames(error.__traceback__),
        )

    try:
        entry = getattr(module, attribute)
    except AttributeError:
        return _raised(
            "Runtime.HandlerNotFound",
            "Handler '%s' missing on module '%s'" % (attribute, module_name),
            [],
        )

    _PREPARED["request"] = request
    _PREPARED["entry"] = entry
    return None


# The MODULE a handler registers its SnapStart runtime hooks with, which this runtime supplies
# on the import path: the snapshot phase reads the registry off it, and a package that
# registered no hook never imported it at all.
_SNAPSHOT_RESTORE_MODULE = "snapshot_restore_py"


def _snapshot():
    """The SNAPSHOT phase: the before-snapshot runtime hooks the initialization registered.

    A SnapStart published version is snapshotted from an INITIALIZED execution environment, so
    this runs after [_prepare] and before any invocation is bound: the module-level code of the
    deployment package has run, which is where a hook is registered, and each registered hook is
    called with the arguments it was registered with.

    Answers ``None`` once every hook has returned, and the error document of the FIRST hook that
    raised — the environment is then not one a snapshot may be taken of, which is what fails the
    version being published.
    """

    registry = sys.modules.get(_SNAPSHOT_RESTORE_MODULE)
    if registry is None:
        return None
    for hook, args, kwargs in registry.get_before_snapshot():
        try:
            hook(*args, **kwargs)
        except BaseException as error:
            return _raised(
                type(error).__name__,
                str(error),
                _frames(error.__traceback__),
            )
    return None


def _invoke(deadline_epoch_ms):
    """The INVOKE phase: the handler's own run, which is what the ``Timeout`` bounds.

    ``deadline_epoch_ms`` is when that ``Timeout`` is up at, as the host decided it when it
    began this phase; it is what the context reports as the time remaining. Everything the
    runtime itself had to do for this invocation — unmarshalling the payload, building the
    context — is already done ([_bind]), so what this phase holds is the handler's own work
    and the handler is entered with its whole timeout left.
    """
    entry = _PREPARED["entry"]
    if "context" not in _PREPARED:
        return _raised(
            "Runtime.InternalError",
            "the execution environment has no bound invocation to run",
            [],
        )
    event = _PREPARED["event"]
    context = _PREPARED["context"]
    context.bind_deadline(deadline_epoch_ms)

    try:
        returned = entry(event, context)
    except SystemExit as exiting:
        # The handler reached the language's own exit, which ENDS the runtime rather than
        # failing the handler ([_exited]).
        return _exited(exiting.code)
    except BaseException as error:
        trace = error.__traceback__
        # The frame this runtime called the handler from is not part of the handler's
        # own stack, so the trace starts at the handler.
        if trace is not None:
            trace = trace.tb_next
        return _raised(
            type(error).__name__,
            str(error),
            _frames(trace) if trace is not None else [],
        )

    try:
        payload = json.dumps(returned)
    except BaseException as error:
        return _raised(
            "Runtime.MarshalError",
            "Unable to marshal response: %s" % error,
            [],
        )
    return {"outcome": "returned", "payload": payload}


def _main_prepare(payload):
    try:
        request = json.loads(payload)
    except BaseException as error:
        return json.dumps(_raised("Runtime.InternalError", str(error), []))
    # The DIRECTORY this runtime's own modules are mounted at, which is where the standard
    # library it supplies as files is imported from ([_prepare]). A module it serves FROZEN has
    # no directory at all, and a frame of one names the frozen module rather than a path
    # ([_frame_origin]), so nothing past this phase needs it.
    library = _runtime_library(request.get("environment") or {})
    try:
        outcome = _prepare(request, library)
    except BaseException as error:
        return json.dumps(
            _raised(
                type(error).__name__,
                str(error),
                _frames(error.__traceback__),
            )
        )
    if outcome is not None:
        return json.dumps(outcome)
    # Nothing to report: the initialization is done and the host may begin the invoke
    # phase.
    return ""


# What a JSON reader calls the fault of a document carrying data AFTER a complete value: the
# one fault whose offending region runs to the end of the document.
_EXTRA_DATA = "Extra data"


def _document_position(document, offset):
    """``offset`` in ``document`` as a line and a column, both counted from one."""

    line = document.count("\n", 0, offset) + 1
    column = offset - document.rfind("\n", 0, offset)
    return "line %d column %d" % (line, column)


def _unmarshal_fault(document, error):
    """Why ``document`` could not be unmarshalled, as this runtime reports it.

    A decode failure says WHERE in the document it happened, and where it happened is a SPAN
    whenever the offending region HAS an end: the start and the end position, each as a line
    and a column, with the character offset of both. So a consumer reads the whole of the
    region to fix and not only the point the reader stopped at.

    The region of data trailing a complete value runs to the END of the document — everything
    after that value is the data that should not be there — which is what the end position
    reports for it. A failure the reader states no region for is reported as the reader words
    it.
    """

    message = getattr(error, "msg", None)
    start = getattr(error, "pos", None)
    if message is None or start is None:
        return str(error)
    end = getattr(error, "end", None)
    if end is None:
        if message != _EXTRA_DATA:
            return str(error)
        end = len(document)
    return "%s: %s - %s (char %d - %d)" % (
        message,
        _document_position(document, start),
        _document_position(document, end),
        start,
        end,
    )


def _bind(request):
    """Put ONE invocation's own request on the prepared environment.

    An execution environment is initialized once and then serves invocation after
    invocation, so what the handler is called with — the event, the request id, the ARN
    the call addressed, the client context, the tenant and the environment of the
    invocation — is bound here rather than by the initialization. The logging handler is
    re-installed with this invocation's request id, so a record carries the invocation
    that wrote it and not the one that happened to initialize the environment.

    The payload is UNMARSHALLED and the context object BUILT here as well, because both are
    the runtime's own work on receiving an invocation rather than part of the handler's run:
    a payload that is not the JSON an invocation carries fails as this runtime's unmarshal
    error, and the handler itself is entered in the next phase with its whole timeout left.
    """
    prepared = _PREPARED.get("request")
    if prepared is None:
        return _raised(
            "Runtime.InternalError",
            "the execution environment has no prepared request to bind an invocation on",
            [],
        )
    for member in (
        "event",
        "requestId",
        "invokedFunctionArn",
        "clientContext",
        "tenantId",
        "cognitoIdentity",
    ):
        prepared[member] = request.get(member)
    environment = request.get("environment")
    if environment is not None:
        prepared["environment"] = environment
    _install_logging(
        prepared["requestId"],
        _configured_log_format(prepared.get("environment")),
    )
    _PREPARED.pop("event", None)
    _PREPARED.pop("context", None)

    event_text = prepared["event"]
    try:
        event = json.loads(event_text) if event_text else {}
    except BaseException as error:
        return _raised(
            "Runtime.UnmarshalError",
            "Unable to unmarshal input: %s" % _unmarshal_fault(event_text, error),
            [],
        )

    try:
        context = LambdaContext(prepared, prepared["environment"])
    except _ContextFault as fault:
        return _raised(fault.error_type, fault.error_message, [])

    _PREPARED["event"] = event
    _PREPARED["context"] = context
    return None


def _main_bind(payload):
    try:
        request = json.loads(payload)
    except BaseException as error:
        return json.dumps(_raised("Runtime.InternalError", str(error), []))
    try:
        outcome = _bind(request)
    except BaseException as error:
        return json.dumps(
            _raised(
                type(error).__name__,
                str(error),
                _frames(error.__traceback__),
            )
        )
    if outcome is not None:
        return json.dumps(outcome)
    # Nothing to report: the invocation is bound and the host may begin the invoke phase.
    return ""


def _main_library(payload):
    """The runtime's OWN library sources, handed over while the environment is stood up.

    They are the same for every function — the AWS SDK this runtime ships and the standard
    library modules it supplies itself — so they are read ONCE, into the environment, rather
    than being handed to each initialization with the request of the function that happens to
    be served in it. WHERE each of them is then mounted, and in which order a name resolves
    against them, is still the INIT phase's ([_prepare]): that reads the function's own
    configuration and this does not.
    """

    try:
        held = json.loads(payload)
    except BaseException as error:
        return json.dumps(_raised("Runtime.InternalError", str(error), []))
    _RUNTIME_LIBRARY["runtimeStdlib"] = held.get("runtimeStdlib") or {}
    _RUNTIME_LIBRARY["runtimeModules"] = held.get("runtimeModules") or {}
    # The library as ONE reading, which is what a mount's own copy of a module is resolved
    # against ([_SupplantingLoader]): a module the runtime supplies is one it supplies whether
    # it keeps it in its own directory or in the language installation's.
    supplied = dict(_RUNTIME_LIBRARY["runtimeStdlib"])
    supplied.update(_RUNTIME_LIBRARY["runtimeModules"])
    _RUNTIME_LIBRARY["supplied"] = supplied
    _SUPPLANT["span"] = held.get("suppliedCopySpanSeconds") or 0.0
    return ""


def _main_invoke(deadline_epoch_ms):
    try:
        return json.dumps(_invoke(deadline_epoch_ms))
    except BaseException as error:
        return json.dumps(
            _raised(
                type(error).__name__,
                str(error),
                _frames(error.__traceback__),
            )
        )


def _main_snapshot():
    try:
        outcome = _snapshot()
    except BaseException as error:
        return json.dumps(
            _raised(
                type(error).__name__,
                str(error),
                _frames(error.__traceback__),
            )
        )
    if outcome is not None:
        return json.dumps(outcome)
    # Nothing to report: every before-snapshot hook returned, so the environment is one a
    # snapshot may be taken of.
    return ""


# The five functions this source leaves behind, all called by the HOST: the first takes the
# runtime's own library sources into the environment being stood up, the second runs the init
# phase, the third binds one invocation's own request onto the prepared environment, the
# fourth runs the handler itself, and the fifth runs the before-snapshot hooks of an
# initialized environment a snapshot is being taken of. Nothing above has run any of the
# caller's own code: the imports and definitions above are this runtime's own setup.
__lambda_library = _main_library
__lambda_prepare = _main_prepare
__lambda_bind = _main_bind
__lambda_invoke = _main_invoke
__lambda_snapshot = _main_snapshot
"##
    )
    )
);

#[cfg(test)]
mod tests {
    /// The unit this runtime's own source is compiled as is the one the source itself skips
    /// the frames of, the two directories the function's own mounts are mounted at are
    /// the ones the host holds their files under, and the module the snapshot phase reads the
    /// registered hooks off is the one the host mounts that registry as, so a change to either
    /// side cannot leave the other behind.
    #[test]
    fn the_runtime_source_names_what_the_host_names_with_it() {
        let declared = [
            format!(
                "_RUNTIME_UNIT = \"{}\"",
                super::super::python::RUNTIME_UNIT
            ),
            format!("_TASK_ROOT = \"{}\"", super::super::python::TASK_ROOT),
            format!("_LAYER_ROOT = \"{}\"", super::super::python::LAYER_ROOT),
            format!(
                "_SNAPSHOT_RESTORE_MODULE = \"{}\"",
                super::super::snapshot_restore_guest::MODULE_NAME
            ),
        ];
        for statement in declared {
            assert!(
                super::RUNTIME_SOURCE.contains(&statement),
                "expected the runtime source to declare {statement:?}"
            );
        }
    }
}
