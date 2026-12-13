//! A local stand-in for Google's token endpoint and the Google Health API,
//! serving the synthetic fixtures. It records every request (method, path,
//! query, the bearer token's last segment) so a test can assert what was
//! asked.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone)]
pub struct Hit {
    pub method: String,
    pub path: String,
    pub query: String,
    pub body: String,
    pub bearer: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub hits: Vec<Hit>,
    /// Answer the next request to a path containing the key with this
    /// status once (a 429 or a 401).
    pub fail_once: HashMap<String, u16>,
    /// Answer every request to a path containing the key with this status.
    pub fail_always: HashMap<String, (u16, String)>,
    /// What another process does while the next request to a path containing
    /// the key is being answered.
    pub meanwhile: Option<(String, Box<dyn FnOnce() + Send>)>,
}

pub struct Mock {
    pub base: String,
    pub state: Arc<Mutex<State>>,
}

fn fixture(name: &str) -> Option<String> {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .ok()
}

impl Mock {
    pub fn start() -> Mock {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let s = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s = s.clone();
                std::thread::spawn(move || serve(stream, &s));
            }
        });
        Mock { base, state }
    }

    pub fn hits(&self) -> Vec<Hit> {
        self.state.lock().unwrap().hits.clone()
    }

    pub fn fail_once(&self, path_part: &str, status: u16) {
        self.state
            .lock()
            .unwrap()
            .fail_once
            .insert(path_part.into(), status);
    }

    pub fn clear_failures(&self) {
        let mut s = self.state.lock().unwrap();
        s.fail_always.clear();
        s.fail_once.clear();
    }

    /// Runs on the mock's thread, where a failed assertion fails no test: send
    /// what it found back.
    pub fn meanwhile(&self, path_part: &str, change: impl FnOnce() + Send + 'static) {
        self.state.lock().unwrap().meanwhile = Some((path_part.into(), Box::new(change)));
    }

    pub fn fail_always(&self, path_part: &str, status: u16, body: &str) {
        self.state
            .lock()
            .unwrap()
            .fail_always
            .insert(path_part.into(), (status, body.into()));
    }
}

fn serve(stream: TcpStream, state: &Arc<Mutex<State>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() || line.is_empty() {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut len = 0usize;
    let mut bearer = None;
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).unwrap();
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap_or((h, ""));
        let v = v.trim();
        if k.eq_ignore_ascii_case("content-length") {
            len = v.parse().unwrap_or(0);
        }
        if k.eq_ignore_ascii_case("authorization") {
            bearer = v.strip_prefix("Bearer ").map(str::to_string);
        }
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8_lossy(&body).to_string();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let hit = Hit {
        method: method.clone(),
        path: path.to_string(),
        query: query.to_string(),
        body: body.clone(),
        bearer: bearer.clone(),
    };
    let due = {
        let mut s = state.lock().unwrap();
        let here = |(part, _): &mut (String, _)| hit.path.contains(part.as_str());
        s.meanwhile.take_if(here)
    };
    if let Some((_, change)) = due {
        change();
    }
    let (status, text) = route(state, &hit);
    state.lock().unwrap().hits.push(hit);
    let mut out = stream;
    let _ = write!(
        out,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 0\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
}

fn route(state: &Arc<Mutex<State>>, hit: &Hit) -> (u16, String) {
    {
        let mut s = state.lock().unwrap();
        if let Some((k, (status, body))) = s
            .fail_always
            .iter()
            .find(|(k, _)| hit.path.contains(k.as_str()))
        {
            let _ = k;
            return (*status, body.clone());
        }
        let key = s
            .fail_once
            .keys()
            .find(|k| hit.path.contains(k.as_str()))
            .cloned();
        if let Some(k) = key {
            let status = s.fail_once.remove(&k).unwrap();
            return (
                status,
                r#"{"error":{"code":0,"message":"try again","status":"X"}}"#.into(),
            );
        }
    }
    if hit.path == "/token" {
        return if hit.body.contains("grant_type=authorization_code") {
            (200, fixture("token.json").unwrap())
        } else if hit.body.contains("grant_type=refresh_token") {
            (200, fixture("token_refresh.json").unwrap())
        } else {
            (400, r#"{"error":"unsupported_grant_type"}"#.into())
        };
    }
    if hit.path == "/revoke" {
        return (200, "{}".into());
    }
    if hit
        .bearer
        .as_deref()
        .is_none_or(|b| !b.starts_with("synthetic-access"))
    {
        return (
            401,
            r#"{"error":{"code":401,"status":"UNAUTHENTICATED","message":"no"}}"#.into(),
        );
    }
    if hit.path == "/v4/users/me/identity" {
        return (200, fixture("identity.json").unwrap());
    }
    let Some(rest) = hit.path.strip_prefix("/v4/users/me/dataTypes/") else {
        return (
            404,
            r#"{"error":{"code":404,"status":"NOT_FOUND","message":"no"}}"#.into(),
        );
    };
    let (dt, op) = rest.split_once("/dataPoints").unwrap();
    let snake = dt.replace('-', "_");
    let name = match op {
        ":dailyRollUp" => format!("rollup_{snake}.json"),
        ":reconcile" if dt == "sleep" => "sleep_reconcile.json".into(),
        ":reconcile" if fixture(&format!("{snake}.json")).is_some() => format!("{snake}.json"),
        ":reconcile" => format!("{snake}_list.json"),
        _ => format!("{snake}_list.json"),
    };
    match fixture(&name) {
        // Sleep comes in two pages, to exercise the pager.
        Some(text) if dt == "sleep" => {
            let v: serde_json::Value = serde_json::from_str(&text).unwrap();
            let pts = v["dataPoints"].as_array().unwrap();
            if hit.query.contains("pageToken=page2") {
                (200, serde_json::json!({"dataPoints": [pts[1]]}).to_string())
            } else {
                (
                    200,
                    serde_json::json!({"dataPoints": [pts[0]], "nextPageToken": "page2"})
                        .to_string(),
                )
            }
        }
        Some(text) => (200, text),
        None => (200, "{}".into()),
    }
}
