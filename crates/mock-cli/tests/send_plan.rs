//! Run the installed command against an isolated HTTP server.
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, StatusCode, Uri},
};
use serde_json::{Value, json};
use std::{
    process::Output,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::net::TcpListener;

#[derive(Debug)]
struct Hit {
    at: Instant,
    path: String,
    headers: HeaderMap,
    body: Bytes,
}
type History = Arc<Mutex<Vec<Hit>>>;

async fn peer() -> (String, History) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let history: History = Default::default();
    let seen = history.clone();
    let app = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let mut log = seen.lock().unwrap();
        log.push(Hit {
            at: Instant::now(),
            path: uri.to_string(),
            headers,
            body,
        });
        let n = log.len();
        async move {
            match uri.path() {
                "/login" => {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    (StatusCode::OK, r#"{"user":{"id":"x/y z","name":"A\"B"}}"#)
                }
                "/fail" => (StatusCode::INTERNAL_SERVER_ERROR, "fault"),
                "/retry" if n == 1 => (StatusCode::SERVICE_UNAVAILABLE, "busy"),
                "/missing" => (StatusCode::NOT_FOUND, "missing"),
                _ => (StatusCode::OK, "done"),
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, history)
}

async fn run(plan: Value, check: bool) -> Output {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("soap.xml"), "<Envelope/>").unwrap();
    let path = dir.path().join("send.json");
    std::fs::write(&path, plan.to_string()).unwrap();
    let mut cmd = tokio::process::Command::new(env!("CARGO_BIN_EXE_mock-api"));
    cmd.kill_on_drop(true).args(["send", "--config"]).arg(path);
    if check {
        cmd.arg("--check");
    }
    tokio::time::timeout(Duration::from_secs(6), cmd.output())
        .await
        .unwrap()
        .unwrap()
}
fn rows(out: &Output) -> Vec<Value> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect()
}

#[tokio::test]
async fn chain_waits_for_body_and_repeats_in_order() {
    let (url, h) = peer().await;
    let start = Instant::now();
    let out=run(json!({"version":1,"delay_ms":40,"repeat":2,"interval_ms":40,"requests":[
        {"id":"login","url":format!("{url}/login"),"capture":{"uid":"/user/id","name":"/user/name"}},
        {"id":"next","url":format!("{url}/items/")+"{{uid}}","method":"POST","headers":{"X-User":"{{uid}}"},
         "json_body":{"names":["{{name}}"]},"delay_ms":20,"repeat":2,"interval_ms":30}
    ]}),false).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let hits = h.lock().unwrap();
    assert_eq!(hits.len(), 6);
    assert!(hits[0].at.duration_since(start) >= Duration::from_millis(40));
    assert!(hits[1].at.duration_since(hits[0].at) >= Duration::from_millis(80));
    assert!(hits[2].at.duration_since(hits[1].at) >= Duration::from_millis(30));
    assert!(hits[3].at.duration_since(hits[2].at) >= Duration::from_millis(40));
    assert_eq!(hits[1].path, "/items/x%2Fy%20z");
    assert_eq!(hits[1].headers["x-user"], "x/y z");
    assert_eq!(
        serde_json::from_slice::<Value>(&hits[1].body).unwrap(),
        json!({"names":["A\"B"]})
    );
    assert_eq!(hits[3].path, "/login");
    let result = rows(&out);
    assert_eq!(result[5]["round"], 2);
    assert_eq!(result[5]["index"], 2);
}

#[tokio::test]
async fn retry_expected_status_and_relative_soap_file() {
    let (url, h) = peer().await;
    let out=run(json!({"version":1,"requests":[
        {"id":"read","url":format!("{url}/retry"),"retries":1,"retry_delay_ms":30},
        {"id":"soap","url":format!("{url}/missing"),"soap":"1.2","action":"urn:test","body_file":"soap.xml","expect_status":404}
    ]}),false).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let hits = h.lock().unwrap();
    assert!(hits[1].at.duration_since(hits[0].at) >= Duration::from_millis(30));
    assert_eq!(hits[2].body, "<Envelope/>");
    assert!(
        hits[2].headers["content-type"]
            .to_str()
            .unwrap()
            .contains("application/soap+xml")
    );
    let result = rows(&out);
    assert_eq!(result[0]["ok"], false);
    assert_eq!(result[1]["attempt"], 2);
    assert_eq!(result[2]["ok"], true);
}

#[tokio::test]
async fn stop_continue_and_missing_capture() {
    let (url, h) = peer().await;
    let mut plan = json!({"version":1,"requests":[
        {"id":"a","url":format!("{url}/fail"),"capture":{"id":"/id"}},
        {"id":"b","url":format!("{url}/") + "{{id}}"},
        {"id":"c","url":format!("{url}/last")}
    ]});
    let out = run(plan.clone(), false).await;
    assert!(!out.status.success());
    assert_eq!(rows(&out).len(), 1);
    plan["on_error"] = "continue".into();
    let out = run(plan, false).await;
    assert!(!out.status.success());
    assert_eq!(rows(&out)[1]["ok"], false);
    let hits = h.lock().unwrap();
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[2].path, "/last");
}

#[tokio::test]
async fn preflight_prevents_partial_execution() {
    let (url, h) = peer().await;
    let first = json!({"id":"a","url":url});
    let good = json!({"version":1,"repeat":"forever","requests":[first]});
    assert!(run(good, true).await.status.success());
    for bad in [
        json!({"id":"a","url":url}),
        json!({"id":"b","url":url,"repeat":0}),
        json!({"id":"b","url":url,"body_file":"missing"}),
        json!({"id":"b","url":url,"body":"{{unknown}}"}),
        json!({"id":"b","url":url,"soap":"1.1"}),
        json!({"id":"b","url":url,"typo":1}),
    ] {
        assert!(
            !run(json!({"version":1,"requests":[first,bad]}), false)
                .await
                .status
                .success()
        );
    }
    assert!(h.lock().unwrap().is_empty());
}

#[tokio::test]
async fn scheduled_start_and_period() {
    use std::time::SystemTime;
    let (url, h) = peer().await;
    let start = Instant::now();
    let at = chrono::DateTime::<chrono::Utc>::from(SystemTime::now() + Duration::from_millis(150));
    let out=run(json!({"version":1,"start_at":at.to_rfc3339(),"repeat":2,"period_ms":60,"requests":[{"id":"one","url":url}]}),false).await;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let hits = h.lock().unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits[0].at.duration_since(start) >= Duration::from_millis(145));
    assert!(hits[1].at.duration_since(start) >= Duration::from_millis(205));
}

#[test]
fn published_schema_and_examples_match_cli() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = std::process::Command::new(env!("CARGO_BIN_EXE_mock-api"))
        .args(["send", "--schema"])
        .output()
        .unwrap();
    assert!(schema.status.success());
    let published = std::fs::read(root.join("schemas/send.schema.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&schema.stdout).unwrap(),
        serde_json::from_slice::<Value>(&published).unwrap()
    );
    for name in ["chain", "poll", "soap"] {
        let check = std::process::Command::new(env!("CARGO_BIN_EXE_mock-api"))
            .args(["send", "--check", "-c"])
            .arg(root.join(format!("examples/send/{name}.json")))
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
}

#[tokio::test]
async fn rejects_ambiguous_schedules_and_invalid_dates() {
    for opts in [
        json!({"period_ms":1,"interval_ms":1}),
        json!({"period_ms":0}),
        json!({"repeat":0}),
        json!({"start_at":"2030-01-01T08:00:00"}),
        json!({"start_at":"not-a-date"}),
    ] {
        let mut doc = json!({"version":1,"requests":[{"id":"one","url":"http://127.0.0.1:1"}]});
        doc.as_object_mut()
            .unwrap()
            .extend(opts.as_object().unwrap().clone());
        assert!(!run(doc, true).await.status.success());
    }
}
