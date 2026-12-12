//! Sentetik işlerin gerçek IPv4 loopback soketi üzerinden uçtan uca sınanması.

mod common;

use std::{net::SocketAddr, sync::Arc, time::Duration};

use common::*;
use naso_api::{AppState, FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, bind, serve};
use naso_contracts::{ErrorCode, JobState, JobStatusResponse, ProgressEvent, StageKind};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, SqliteJobQueue};
use naso_store::JobStore;
use serde_json::Value;
use tokio::{sync::oneshot, task::JoinHandle, time::timeout};

struct Server<Q = MemoryJobQueue> {
    addr: SocketAddr,
    queue: Arc<Q>,
    shutdown: Option<oneshot::Sender<()>>,
    handle: Option<JoinHandle<std::io::Result<()>>>,
}

impl Server<MemoryJobQueue> {
    async fn start() -> Self {
        Self::start_with(Arc::new(MemoryJobQueue::new())).await
    }
}

impl<Q: JobQueue + 'static> Server<Q> {
    async fn start_with(queue: Arc<Q>) -> Self {
        let listener = timeout(WAIT, bind("127.0.0.1:0".parse().unwrap()))
            .await
            .expect("Dinleyici zamanında açılmalı.")
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let state = AppState::new(queue.clone());
        let (shutdown, receiver) = oneshot::channel();
        let handle = tokio::spawn(serve(listener, state, async {
            let _ = receiver.await;
        }));
        Self {
            addr,
            queue,
            shutdown: Some(shutdown),
            handle: Some(handle),
        }
    }

    async fn stop(mut self) {
        self.shutdown
            .take()
            .unwrap()
            .send(())
            .expect("Kapanış alıcısı açık olmalı.");
        // Zaman aşımında Drop görevi iptal edebilsin diye handle yerinde tutulur.
        timeout(WAIT, self.handle.as_mut().unwrap())
            .await
            .expect("Sunucu beş saniyede kapanmalı.")
            .expect("Sunucu görevi paniklememeli.")
            .expect("Sunucu Ok(()) ile bitmeli.");
        self.handle.take();
    }

    async fn checked(&self, doc: &Value, id: &str, method: &str, path: &str) -> RawResponse {
        let response = http(self.addr, method, path, &[], None).await;
        assert_response(doc, id, &response);
        response
    }

    async fn create(&self, doc: &Value, no_face: bool) -> JobStatusResponse {
        let mut input = job_request();
        if no_face {
            input.media[0].file_id = FAKE_NO_FACE_FILE_ID.into();
        }
        let body = serde_json::to_vec(&input).unwrap();
        let response = http(
            self.addr,
            "POST",
            "/v1/jobs",
            &[("content-type", "application/json")],
            Some(&body),
        )
        .await;
        assert_eq!(response.status, 202);
        assert_response(doc, "createJob", &response);
        let status = status(&response);
        assert_eq!(status.state, JobState::Queued);
        status
    }
}

impl<Q> Drop for Server<Q> {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

fn status(response: &RawResponse) -> JobStatusResponse {
    let value: JobStatusResponse = serde_json::from_value(response.json()).unwrap();
    value.validate().expect("İş durumu sözleşmeye uymalı.");
    value
}

fn events(
    doc: &Value,
    response: &RawResponse,
    job_id: &naso_contracts::JobId,
) -> Vec<ProgressEvent> {
    assert_eq!(response.status, 200);
    assert_response(doc, "streamJobEvents", response);
    let events: Vec<ProgressEvent> = parse_sse(std::str::from_utf8(&response.body).unwrap())
        .into_iter()
        .map(|event| serde_json::from_str(&event.data).unwrap())
        .collect();
    assert_eq!(events[0].state, JobState::Queued);
    assert_eq!(events[0].stage, None);
    assert_eq!(events[0].stage_progress, None);
    for event in &events {
        assert_eq!(&event.job_id, job_id);
    }
    events
}

// Koşucu ancak SSE'nin ilk anlık görüntüsü soketten okunduğunda başlatılır.
async fn run_to_terminal<Q: JobQueue + JobWorkSource + 'static>(
    server: &Server<Q>,
    path: &str,
    config: FakeConfig,
) -> RawResponse {
    let mut runner = None;
    let response = http_observe(
        server.addr,
        "GET",
        &format!("{path}/events"),
        &[],
        None,
        |_| {
            if runner.is_none() {
                runner = Some(FakeRunner::spawn(server.queue.clone(), config));
            }
        },
    )
    .await;
    assert!(runner.is_some(), "İlk anlık görüntü koşucuyu başlatmalı.");
    response
}

#[tokio::test]
async fn jobs_and_glb_survive_api_restart() {
    let doc = openapi();
    let directory = tempfile::tempdir().unwrap();
    let open = || {
        Arc::new(SqliteJobQueue::new(
            JobStore::open_with_key(directory.path(), &[83; 32]).unwrap(),
        ))
    };

    let server = Server::start_with(open()).await;
    let completed = server.create(&doc, false).await;
    let path = format!("/v1/jobs/{}", completed.job_id.0);
    let response = run_to_terminal(&server, &path, FakeConfig::instant()).await;
    assert_eq!(
        events(&doc, &response, &completed.job_id)
            .last()
            .unwrap()
            .state,
        JobState::Succeeded
    );
    let previous_status = status(&server.checked(&doc, "getJob", "GET", &path).await);
    let previous_glb = server
        .checked(&doc, "getJobGlb", "GET", &format!("{path}/glb"))
        .await;
    assert_eq!(previous_glb.status, 200);
    let previous_validation = server
        .checked(
            &doc,
            "getJobValidation",
            "GET",
            &format!("{path}/validation"),
        )
        .await;
    assert_eq!(previous_validation.status, 200);

    let pending = server.create(&doc, false).await;
    let pending_path = format!("/v1/jobs/{}", pending.job_id.0);
    server.stop().await;

    let server = Server::start_with(open()).await;
    let reopened_status = status(&server.checked(&doc, "getJob", "GET", &path).await);
    assert_eq!(reopened_status, previous_status);
    let reopened_glb = server
        .checked(&doc, "getJobGlb", "GET", &format!("{path}/glb"))
        .await;
    assert_eq!(reopened_glb.status, 200);
    assert_eq!(reopened_glb.body, previous_glb.body);
    let reopened_validation = server
        .checked(
            &doc,
            "getJobValidation",
            "GET",
            &format!("{path}/validation"),
        )
        .await;
    assert_eq!(reopened_validation.status, 200);
    assert_eq!(reopened_validation.json(), previous_validation.json());
    assert_eq!(
        status(&server.checked(&doc, "getJob", "GET", &pending_path).await),
        pending
    );
    let response = run_to_terminal(&server, &pending_path, FakeConfig::instant()).await;
    assert_eq!(
        events(&doc, &response, &pending.job_id)
            .last()
            .unwrap()
            .state,
        JobState::Succeeded
    );
    server.stop().await;
}

#[tokio::test]
async fn successful_fake_job_end_to_end() {
    let doc = openapi();
    let server = Server::start().await;
    let created = server.create(&doc, false).await;
    let path = format!("/v1/jobs/{}", created.job_id.0);
    let response = run_to_terminal(&server, &path, FakeConfig::instant()).await;
    let progress = events(&doc, &response, &created.job_id);
    let order = [
        StageKind::Ingest,
        StageKind::Perceive,
        StageKind::Fit,
        StageKind::Refine,
        StageKind::Texture,
        StageKind::Package,
    ];
    let mut observed = Vec::new();
    let mut previous_stage = None;
    let mut previous_progress = 0.0;
    for event in &progress {
        if let Some(stage) = event.stage {
            if previous_stage != Some(stage) {
                observed.push(stage);
                previous_stage = Some(stage);
                previous_progress = 0.0;
            }
            let value = event.stage_progress.expect("Aşama ilerlemesi bulunmalı.");
            assert!((0.0..=1.0).contains(&value));
            assert!(
                value >= previous_progress,
                "Aşama içinde ilerleme azalmamalı."
            );
            previous_progress = value;
        }
    }
    assert_eq!(observed, order);
    let last = progress.last().unwrap();
    assert_eq!(last.state, JobState::Succeeded);
    assert_eq!(last.stage, Some(StageKind::Package));
    assert_eq!(last.stage_progress, Some(1.0));
    let response = server.checked(&doc, "getJob", "GET", &path).await;
    assert_eq!(response.status, 200);
    let finished = status(&response);
    assert_eq!(finished.state, JobState::Succeeded);
    let result = finished.result.unwrap();
    assert_schema(
        &doc,
        "GeometryResult",
        &serde_json::to_value(&result).unwrap(),
    );
    result.validate().unwrap();
    assert_eq!(
        result.rig_vertex_count as usize,
        result.glb_to_rig_vertex.len()
    );
    let response = server
        .checked(&doc, "getJobGlb", "GET", &format!("{path}/glb"))
        .await;
    assert_eq!(response.status, 200);
    assert_eq!(response.header("content-type"), Some("model/gltf-binary"));
    assert_eq!(response.body, naso_api::fixture_glb());
    let scene = naso_glb::read_glb(&response.body).expect("GLB okunmalı.");
    assert_eq!(scene.mesh.vertex_count(), result.rig_vertex_count as usize);
    let response = http(
        server.addr,
        "GET",
        &format!("{path}/events"),
        &[("last-event-id", "1")],
        None,
    )
    .await;
    assert_response(&doc, "streamJobEvents", &response);
    assert_eq!(response.status, 204);
    let response = server
        .checked(&doc, "cancelJob", "POST", &format!("{path}/cancel"))
        .await;
    assert_eq!(response.status, 409);
    assert_eq!(response.json()["retryable"], false);
    server.stop().await;
}

#[tokio::test]
async fn no_face_job_fails_end_to_end() {
    let doc = openapi();
    let server = Server::start().await;
    let created = server.create(&doc, true).await;
    let path = format!("/v1/jobs/{}", created.job_id.0);
    let response = run_to_terminal(&server, &path, FakeConfig::instant()).await;
    let progress = events(&doc, &response, &created.job_id);
    let last = progress.last().unwrap();
    assert_eq!(last.state, JobState::Failed);
    let error = last.error.as_ref().unwrap();
    assert_eq!(error.code, ErrorCode::NoFace);
    assert_eq!(error.stage, Some(StageKind::Perceive));
    let response = server.checked(&doc, "getJob", "GET", &path).await;
    assert_eq!(response.status, 200);
    let finished = status(&response);
    assert_eq!(finished.state, JobState::Failed);
    assert_eq!(finished.error.as_ref(), Some(error));
    assert!(finished.result.is_none());
    let response = server
        .checked(&doc, "getJobGlb", "GET", &format!("{path}/glb"))
        .await;
    assert_eq!(response.status, 409);
    assert_eq!(response.json()["retryable"], false);
    server.stop().await;
}

#[tokio::test]
async fn cancel_running_job_end_to_end() {
    let doc = openapi();
    let server = Server::start().await;
    let created = server.create(&doc, false).await;
    let path = format!("/v1/jobs/{}", created.job_id.0);
    let mut runner = None;
    let mut cancel = None;
    let response = http_observe(
        server.addr,
        "GET",
        &format!("{path}/events"),
        &[],
        None,
        |event| {
            let event: ProgressEvent = serde_json::from_str(&event.data).unwrap();
            assert_schema(
                &doc,
                "ProgressEvent",
                &serde_json::to_value(&event).unwrap(),
            );
            if runner.is_none() {
                assert_eq!(event.state, JobState::Queued);
                runner = Some(FakeRunner::spawn(
                    server.queue.clone(),
                    FakeConfig {
                        steps_per_stage: 5,
                        step_delay: Duration::from_millis(50),
                    },
                ));
            }
            if cancel.is_none()
                && event.state == JobState::Running
                && event.stage.is_some()
                && event.stage_progress.is_some_and(|value| value > 0.0)
            {
                let addr = server.addr;
                let cancel_path = format!("{path}/cancel");
                cancel = Some(tokio::spawn(async move {
                    http(addr, "POST", &cancel_path, &[], None).await
                }));
            }
        },
    )
    .await;
    let cancel_response = timeout(WAIT, cancel.expect("İlerleme olayı iptali tetiklemeli."))
        .await
        .expect("İptal isteği zamanında tamamlanmalı.")
        .unwrap();
    assert_eq!(cancel_response.status, 200);
    assert_response(&doc, "cancelJob", &cancel_response);
    // request_cancel belirteci iptal edip kilit altında Running durumunu kopyalar.
    assert_eq!(status(&cancel_response).state, JobState::Running);
    let progress = events(&doc, &response, &created.job_id);
    assert_eq!(progress.last().unwrap().state, JobState::Cancelled);
    let response = server.checked(&doc, "getJob", "GET", &path).await;
    assert_eq!(response.status, 200);
    assert_eq!(status(&response).state, JobState::Cancelled);
    let response = server
        .checked(&doc, "getJobGlb", "GET", &format!("{path}/glb"))
        .await;
    assert_eq!(response.status, 409);
    assert_eq!(response.json()["retryable"], false);
    drop(runner);
    server.stop().await;
}

#[tokio::test]
async fn rejections_over_the_wire() {
    let doc = openapi();
    let server = Server::start().await;
    for headers in [
        vec![("host", "evil.example")],
        vec![("origin", "http://evil.example")],
    ] {
        let response = http(server.addr, "GET", "/v1/health", &headers, None).await;
        assert_eq!(response.status, 403);
        assert_response(&doc, "getHealth", &response);
        assert_eq!(response.json()["code"], "invalid_input");
    }
    let response = http(
        server.addr,
        "OPTIONS",
        "/v1/jobs",
        &[
            ("origin", "http://localhost:5173"),
            ("access-control-request-method", "POST"),
        ],
        None,
    )
    .await;
    assert!((200..300).contains(&response.status));
    assert_eq!(
        response.header("access-control-allow-origin"),
        Some("http://localhost:5173")
    );
    assert!(
        response
            .header("access-control-allow-credentials")
            .is_none()
    );
    assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
    assert_eq!(response.header("referrer-policy"), Some("no-referrer"));
    assert_eq!(response.header("cache-control"), Some("no-store"));
    for (method, path, expected, code) in [
        ("GET", "/bilinmeyen-yol", 404, "not_found"),
        ("DELETE", "/v1/jobs", 405, "invalid_input"),
    ] {
        let response = http(server.addr, method, path, &[], None).await;
        assert_eq!(response.status, expected);
        assert_eq!(response.header("content-type"), Some("application/json"));
        assert_schema(&doc, "ErrorInfo", &response.json());
        let error: naso_contracts::ErrorInfo = serde_json::from_value(response.json()).unwrap();
        assert_eq!(response.json()["code"], code);
        assert!(!error.retryable);
        assert_eq!(response.header("x-content-type-options"), Some("nosniff"));
        assert_eq!(response.header("referrer-policy"), Some("no-referrer"));
        assert_eq!(response.header("cache-control"), Some("no-store"));
    }
    server.stop().await;
}

#[tokio::test]
async fn graceful_shutdown_after_traffic() {
    let doc = openapi();
    let server = Server::start().await;
    let response = server.checked(&doc, "getHealth", "GET", "/v1/health").await;
    assert_eq!(response.status, 200);
    let created = server.create(&doc, false).await;
    let path = format!("/v1/jobs/{}", created.job_id.0);
    let response = server.checked(&doc, "getJob", "GET", &path).await;
    assert_eq!(response.status, 200);
    assert_eq!(status(&response).state, JobState::Queued);
    server.stop().await;
}
