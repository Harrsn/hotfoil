//! Functions: WebAssembly modules that answer requests.
//!
//! A module is a WASI program that speaks CGI (RFC 3875): the request is in
//! its environment and standard input, and it writes headers, an empty line
//! and a body to its standard output. Every language that compiles to
//! `wasm32-wasip1` can do that without a library of ours.
//!
//! Each request gets an instance of its own. It sees no files, no network and
//! no environment but the request and what the configuration gives it.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use hotfoil_server::{
    Dynamic, DynamicRequest, DynamicResponse, HeaderName, HeaderValue, StatusCode,
};
use hyper::header;
use tokio::runtime::Handle;
use tokio::sync::Semaphore;
use wasmtime::{
    Config, Engine, InstancePre, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap,
};
use wasmtime_wasi::p1::{self, WasiP1Ctx};
use wasmtime_wasi::p2::pipe::{MemoryInputPipe, MemoryOutputPipe};
use wasmtime_wasi::{I32Exit, WasiCtxBuilder};

/// How often running functions are checked for their time limit.
const TICK: Duration = Duration::from_millis(10);
/// Functions that run at the same time, on all sites together.
const MAX_RUNNING: usize = 64;
const MAX_OUTPUT: usize = 8 * 1024 * 1024;
const MAX_ERRORS: usize = 4 * 1024;

/// What a function can use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionConfig {
    /// How long it can take.
    pub timeout: Duration,
    /// How much memory it can have, in bytes.
    pub memory: usize,
    /// Its environment, for example for keys.
    pub env: BTreeMap<String, String>,
}

/// Why a module cannot be used.
#[derive(Debug)]
pub struct FunctionError(wasmtime::Error);

impl fmt::Display for FunctionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // With all of its causes on one line.
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for FunctionError {}

impl From<wasmtime::Error> for FunctionError {
    fn from(error: wasmtime::Error) -> Self {
        Self(error)
    }
}

/// Compiles and runs modules. One is enough for all of them.
#[derive(Clone)]
pub struct Runtime {
    engine: Engine,
    linker: Linker<State>,
    running: Arc<Semaphore>,
}

struct State {
    wasi: WasiP1Ctx,
    limits: StoreLimits,
}

impl Runtime {
    /// Starts a runtime, and a thread that keeps the time.
    ///
    /// # Errors
    ///
    /// Fails if this machine cannot run WebAssembly.
    pub fn new() -> Result<Self, FunctionError> {
        let mut config = Config::new();
        config.epoch_interruption(true);
        let engine = Engine::new(&config)?;
        let mut linker = Linker::new(&engine);
        p1::add_to_linker_async(&mut linker, |state: &mut State| &mut state.wasi)?;
        let clock = engine.weak();
        std::thread::spawn(move || {
            // Ends with the last use of the runtime.
            while let Some(engine) = clock.upgrade() {
                engine.increment_epoch();
                drop(engine);
                std::thread::sleep(TICK);
            }
        });
        Ok(Self {
            engine,
            linker,
            running: Arc::new(Semaphore::new(MAX_RUNNING)),
        })
    }

    /// Compiles a module, and returns something that answers requests with it.
    ///
    /// # Errors
    ///
    /// Fails if the file is not a module, or needs something that it cannot
    /// have.
    pub fn function(&self, path: &Path, config: FunctionConfig) -> Result<Dynamic, FunctionError> {
        let module = Module::from_file(&self.engine, path)?;
        // Finds out now whether everything that it imports is there.
        let module = self.linker.instantiate_pre(&module)?;
        let config = Arc::new(config);
        let running = Arc::clone(&self.running);
        Ok(Arc::new(move |request| {
            let (module, config) = (module.clone(), Arc::clone(&config));
            let running = Arc::clone(&running);
            Box::pin(async move {
                let Ok(_slot) = running.try_acquire() else {
                    return failed(StatusCode::SERVICE_UNAVAILABLE, "too many are running");
                };
                // Not on a thread that serves, because a function that computes
                // does not give way to others.
                let handle = Handle::current();
                let work = move || handle.block_on(run(&module, &config, &request));
                match tokio::task::spawn_blocking(work).await {
                    Ok(response) => response,
                    Err(_) => failed(StatusCode::INTERNAL_SERVER_ERROR, "the runtime crashed"),
                }
            })
        }))
    }
}

/// Tells the visitor little and the log everything.
fn failed(status: StatusCode, reason: &str) -> DynamicResponse {
    let mut response = DynamicResponse::new(status, "Something went wrong.\n".to_owned());
    response.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response.log = Some(format!("a function failed: {reason}"));
    response
}

async fn run(
    module: &InstancePre<State>,
    config: &FunctionConfig,
    request: &DynamicRequest,
) -> DynamicResponse {
    let output = MemoryOutputPipe::new(MAX_OUTPUT);
    let errors = MemoryOutputPipe::new(MAX_ERRORS);
    let mut wasi = WasiCtxBuilder::new();
    wasi.stdin(MemoryInputPipe::new(request.body.clone()))
        .stdout(output.clone())
        .stderr(errors.clone());
    for (name, value) in environment(request) {
        wasi.env(name, value);
    }
    // Last, so that a request cannot replace any of them.
    for (name, value) in &config.env {
        wasi.env(name, value);
    }
    let limits = StoreLimitsBuilder::new()
        .memory_size(config.memory)
        .table_elements(100_000)
        .instances(1)
        .build();
    let state = State {
        wasi: wasi.build_p1(),
        limits,
    };
    let mut store = Store::new(module.module().engine(), state);
    store.limiter(|state| &mut state.limits);
    let ticks = config.timeout.as_millis().div_ceil(TICK.as_millis());
    store.set_epoch_deadline(u64::try_from(ticks).unwrap_or(u64::MAX).max(1));

    let work = async {
        let instance = module.instantiate_async(&mut store).await?;
        let start = instance.get_typed_func::<(), ()>(&mut store, "_start")?;
        start.call_async(&mut store, ()).await
    };
    // The deadline above stops one that computes, and this one that sleeps.
    let result = tokio::time::timeout(config.timeout, work)
        .await
        .unwrap_or_else(|_| Err(Trap::Interrupt.into()));
    // Lets go of the pipes, so that they can be read.
    drop(store);
    let errors = String::from_utf8_lossy(&errors.contents())
        .trim()
        .to_owned();
    let mut response = match result {
        Ok(()) => respond(&output.contents()),
        Err(error) => match error.downcast_ref::<I32Exit>() {
            Some(I32Exit(0)) => respond(&output.contents()),
            Some(I32Exit(code)) => failed(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("it ended with the status {code}"),
            ),
            None if error.downcast_ref::<Trap>() == Some(&Trap::Interrupt) => failed(
                StatusCode::GATEWAY_TIMEOUT,
                &format!("it took longer than {} ms", config.timeout.as_millis()),
            ),
            None => failed(
                StatusCode::INTERNAL_SERVER_ERROR,
                &error.root_cause().to_string(),
            ),
        },
    };
    if !errors.is_empty() {
        let log = response.log.take();
        response.log = Some(match log {
            Some(log) => format!("{log}: {errors}"),
            None => format!("a function says: {errors}"),
        });
    }
    response
}

/// The variables of CGI.
fn environment(request: &DynamicRequest) -> Vec<(String, String)> {
    let text = |name: HeaderName| {
        let value = request.headers.get(name).and_then(|v| v.to_str().ok());
        value.unwrap_or_default().to_owned()
    };
    let mut variables = vec![
        ("GATEWAY_INTERFACE".to_owned(), "CGI/1.1".to_owned()),
        ("SERVER_SOFTWARE".to_owned(), "hotfoil".to_owned()),
        ("REQUEST_METHOD".to_owned(), request.method.to_string()),
        ("SCRIPT_NAME".to_owned(), request.path.clone()),
        ("QUERY_STRING".to_owned(), request.query.clone()),
        (
            "REMOTE_ADDR".to_owned(),
            request.client.to_canonical().to_string(),
        ),
        ("CONTENT_TYPE".to_owned(), text(header::CONTENT_TYPE)),
        ("CONTENT_LENGTH".to_owned(), request.body.len().to_string()),
        // Not from CGI, but there is no other way to know it.
        ("HOTFOIL_ORIGIN".to_owned(), request.origin.clone()),
    ];
    for name in request.headers.keys() {
        // `Proxy` would become `HTTP_PROXY`, which means something else. And
        // `X_Forwarded_For` would look like `X-Forwarded-For`, which a server in
        // front of this one may have checked.
        if name == "proxy" || name.as_str().contains('_') {
            continue;
        }
        let values = request.headers.get_all(name).iter();
        let values: Vec<_> = values.filter_map(|value| value.to_str().ok()).collect();
        let name = name.as_str().to_ascii_uppercase().replace('-', "_");
        variables.push((format!("HTTP_{name}"), values.join(", ")));
    }
    variables
}

/// Reads headers, an empty line and a body.
fn respond(output: &[u8]) -> DynamicResponse {
    let wrong = |why: &str| failed(StatusCode::INTERNAL_SERVER_ERROR, why);
    let mut response = DynamicResponse::new(StatusCode::OK, String::new());
    let mut rest = output;
    loop {
        let Some(end) = rest.iter().position(|byte| *byte == b'\n') else {
            return wrong("it wrote no empty line after its headers");
        };
        let line = rest[..end].strip_suffix(b"\r").unwrap_or(&rest[..end]);
        rest = &rest[end + 1..];
        if line.is_empty() {
            break;
        }
        let line = String::from_utf8_lossy(line);
        let Some((name, value)) = line.split_once(':') else {
            return wrong(&format!("it wrote {line:?} instead of a header"));
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("status") {
            let code = value.split(' ').next().and_then(|code| code.parse().ok());
            match code.and_then(|code: u16| StatusCode::from_u16(code).ok()) {
                Some(status) if status.as_u16() >= 200 => response.status = status,
                _ => return wrong(&format!("it wrote the status {value:?}")),
            }
            continue;
        }
        let parsed = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        );
        let (Ok(name), Ok(value)) = parsed else {
            return wrong(&format!("it wrote the invalid header {line:?}"));
        };
        // As CGI has it: a new address means a redirect.
        if name == header::LOCATION && response.status == StatusCode::OK {
            response.status = StatusCode::FOUND;
        }
        response.headers.append(name, value);
    }
    if !response.headers.contains_key(header::CONTENT_TYPE) && !rest.is_empty() {
        return wrong("it wrote no Content-Type");
    }
    response.body = rest.to_vec().into();
    response
}
