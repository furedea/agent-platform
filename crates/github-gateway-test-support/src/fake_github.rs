//! A fake GitHub HTTP server: answers the calls a test stubs, and records every call.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::http::request::Parts;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};

/// What happens in the test when a stubbed call arrives.
type SideEffect = Arc<dyn Fn() + Send + Sync>;

/// A route a test stubs: an HTTP method and the path, without the query.
#[derive(Debug, Clone)]
pub struct Route {
    method: &'static str,
    path: String,
    accept: Option<String>,
    params: Vec<(String, String)>,
}

/// What the fake answers to a route.
#[derive(Clone)]
#[expect(
    missing_debug_implementations,
    reason = "a side effect is a closure, which has no Debug"
)]
pub struct Answer {
    status: u16,
    body: String,
    location: Option<String>,
    effect: Option<SideEffect>,
    gate: Option<Arc<tokio::sync::Semaphore>>,
}

/// A call the fake received.
#[derive(Debug, Clone)]
pub struct Call {
    /// The HTTP method.
    pub method: String,
    /// The path, without the query.
    pub path: String,
    /// The query, without the `?`.
    pub query: String,
    /// The `Authorization` header.
    pub authorization: Option<String>,
    /// The `Accept` header, empty when absent.
    pub accept: String,
    /// The body as JSON, `null` when it is not JSON.
    pub body: Value,
}

struct Stub {
    route: Route,
    answer: Answer,
}

#[derive(Default)]
struct State {
    stubs: Vec<Stub>,
    graphql: Vec<(String, Vec<Value>)>,
    calls: Vec<Call>,
}

/// The server. Dropping it does not stop it; each test starts its own on a free port. A clone
/// stubs and records for the same server.
#[derive(Clone)]
#[expect(
    missing_debug_implementations,
    reason = "its stubs hold closures, which have no Debug"
)]
pub struct FakeGithub {
    address: SocketAddr,
    state: Arc<Mutex<State>>,
}

impl Route {
    /// A `GET` of `path`.
    pub fn get(path: &str) -> Self {
        Self::new("GET", path)
    }

    /// A `POST` to `path`.
    pub fn post(path: &str) -> Self {
        Self::new("POST", path)
    }

    /// A `PATCH` of `path`.
    pub fn patch(path: &str) -> Self {
        Self::new("PATCH", path)
    }

    /// A `PUT` to `path`.
    pub fn put(path: &str) -> Self {
        Self::new("PUT", path)
    }

    /// A `DELETE` of `path`.
    pub fn delete(path: &str) -> Self {
        Self::new("DELETE", path)
    }

    /// Matches only calls whose query has the parameter `name` set to `value`.
    pub fn with_param(mut self, name: &str, value: &str) -> Self {
        self.params.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Matches only calls whose `Accept` header contains `media`.
    pub fn accepting(mut self, media: &str) -> Self {
        self.accept = Some(media.to_owned());
        self
    }

    fn new(method: &'static str, path: &str) -> Self {
        Self {
            method,
            path: path.to_owned(),
            accept: None,
            params: Vec::new(),
        }
    }

    fn matches(&self, call: &Call) -> bool {
        let accepted = self
            .accept
            .as_ref()
            .is_none_or(|media| call.accept.contains(media));
        let has_params = self
            .params
            .iter()
            .all(|(name, value)| call.has_param(name, value));
        self.method == call.method && self.path == call.path && accepted && has_params
    }
}

impl Answer {
    /// 200 with a JSON body.
    pub fn ok(body: &Value) -> Self {
        Self::status(200, body)
    }

    /// The given status with a JSON body.
    pub fn status(status: u16, body: &Value) -> Self {
        Self {
            status,
            body: body.to_string(),
            location: None,
            effect: None,
            gate: None,
        }
    }

    /// 200 with a plain text body.
    pub fn text(body: &str) -> Self {
        Self {
            status: 200,
            body: body.to_owned(),
            location: None,
            effect: None,
            gate: None,
        }
    }

    /// A 301 that sends the client to `location`, as GitHub does for a renamed repository.
    pub fn moved_to(location: &str) -> Self {
        Self {
            status: 301,
            body: String::new(),
            location: Some(location.to_owned()),
            effect: None,
            gate: None,
        }
    }

    /// Runs `effect` when the call arrives, before the answer is sent.
    pub fn then(mut self, effect: impl Fn() + Send + Sync + 'static) -> Self {
        self.effect = Some(Arc::new(effect));
        self
    }

    /// Waits until a permit is available on `gate` before sending the answer.
    pub fn gated(mut self, gate: Arc<tokio::sync::Semaphore>) -> Self {
        self.gate = Some(gate);
        self
    }
}

impl Call {
    fn has_param(&self, name: &str, value: &str) -> bool {
        self.query
            .split('&')
            .any(|pair| pair == format!("{name}={value}"))
    }

    fn of(parts: &Parts, body: &Bytes) -> Self {
        Self {
            method: parts.method.to_string(),
            path: parts.uri.path().to_owned(),
            query: parts.uri.query().unwrap_or_default().to_owned(),
            authorization: header(parts, "authorization"),
            accept: header(parts, "accept").unwrap_or_default(),
            body: serde_json::from_slice(body).unwrap_or(Value::Null),
        }
    }
}

impl FakeGithub {
    /// Starts a server on a free local port, on the current Tokio runtime.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        tokio::spawn(accept_loop(listener, Arc::clone(&state)));
        Self { address, state }
    }

    /// The base URL of the fake API.
    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Answers `route` with `answer`; a later stub of the same route replaces an earlier one.
    pub fn on(&self, route: Route, answer: Answer) {
        lock(&self.state).stubs.push(Stub { route, answer });
    }

    /// Answers a GraphQL call whose query contains `marker` with `response`.
    pub fn on_graphql(&self, marker: &str, response: &Value) {
        self.on_graphql_pages(marker, std::slice::from_ref(response));
    }

    /// Answers the first GraphQL call whose query contains `marker` with the first response, the
    /// second with the second, and so on; later calls get the last response.
    pub fn on_graphql_pages(&self, marker: &str, responses: &[Value]) {
        lock(&self.state)
            .graphql
            .push((marker.to_owned(), responses.to_vec()));
    }

    /// Every call received so far, oldest first.
    pub fn calls(&self) -> Vec<Call> {
        lock(&self.state).calls.clone()
    }

    /// The calls to `route`.
    pub fn calls_to(&self, route: &Route) -> Vec<Call> {
        let matches = |call: &Call| route.matches(call);
        self.calls().into_iter().filter(matches).collect()
    }

    /// The GraphQL calls whose query contains `marker`.
    pub fn graphql_calls(&self, marker: &str) -> Vec<Call> {
        let matches = |call: &Call| is_graphql(call) && query_of(call).contains(marker);
        self.calls().into_iter().filter(matches).collect()
    }
}

async fn accept_loop(listener: TcpListener, state: Arc<Mutex<State>>) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        tokio::spawn(serve(stream, Arc::clone(&state)));
    }
}

async fn serve(stream: TcpStream, state: Arc<Mutex<State>>) {
    let service = service_fn(move |request| handle(Arc::clone(&state), request));
    // A client that hangs up early is not a failure of the fake.
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

async fn handle(
    state: Arc<Mutex<State>>,
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let bytes = body
        .collect()
        .await
        .map(http_body_util::Collected::to_bytes)
        .unwrap_or_default();
    let call = Call::of(&parts, &bytes);
    let answer = answer_to(&state, call);
    if let Some(effect) = &answer.effect {
        effect();
    }
    if let Some(gate) = &answer.gate
        && let Ok(permit) = gate.acquire().await
    {
        permit.forget();
    }
    let mut builder = Response::builder()
        .status(answer.status)
        .header("content-type", "application/json");
    if let Some(location) = &answer.location {
        builder = builder.header("location", location);
    }
    let response = builder.body(Full::new(Bytes::from(answer.body))).unwrap();
    Ok(response)
}

/// Records `call` and finds the answer a test stubbed for it.
fn answer_to(state: &Mutex<State>, call: Call) -> Answer {
    let mut state = lock(state);
    let answer = find_answer(&state, &call);
    state.calls.push(call);
    answer
}

fn find_answer(state: &State, call: &Call) -> Answer {
    if is_graphql(call) {
        return graphql_answer(state, call);
    }
    state
        .stubs
        .iter()
        .rev()
        .find(|stub| stub.route.matches(call))
        .map_or_else(|| unstubbed(call), |stub| stub.answer.clone())
}

fn graphql_answer(state: &State, call: &Call) -> Answer {
    let query = query_of(call);
    let stub = state
        .graphql
        .iter()
        .rev()
        .find(|(marker, _)| query.contains(marker.as_str()));
    stub.map_or_else(
        || unstubbed(call),
        |(marker, responses)| Answer::ok(page_of(state, marker, responses)),
    )
}

/// The response for the next GraphQL call that matches `marker`.
fn page_of<'a>(state: &State, marker: &str, responses: &'a [Value]) -> &'a Value {
    let earlier = state
        .calls
        .iter()
        .filter(|call| is_graphql(call) && query_of(call).contains(marker))
        .count();
    responses
        .get(earlier)
        .or_else(|| responses.last())
        .unwrap_or(&Value::Null)
}

/// The answer to a call no test stubbed: a status no real GitHub call produces here.
fn unstubbed(call: &Call) -> Answer {
    let message = format!("unstubbed call: {} {}", call.method, call.path);
    Answer::status(501, &json!({ "message": message }))
}

fn is_graphql(call: &Call) -> bool {
    call.method == "POST" && call.path == "/graphql"
}

fn query_of(call: &Call) -> String {
    call.body["query"].as_str().unwrap_or_default().to_owned()
}

fn header(parts: &Parts, name: &str) -> Option<String> {
    let value = parts.headers.get(name)?;
    value.to_str().ok().map(str::to_owned)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
