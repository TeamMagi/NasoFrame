//! Yerel HTTP ve SSE sözleşmesinin tamamen sentetik verilerle entegrasyon testleri.

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode},
    response::Response,
};
use http_body_util::BodyExt;
use naso_api::{
    API_VERSION, AppState, FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, MAX_BODY_BYTES,
    fixture_mesh, router,
};
use naso_contracts::{
    CaptureValidation, ErrorCode, ErrorInfo, GEOMETRY_SCHEMA_VERSION, GeometryResult,
    JOB_SCHEMA_VERSION, JobId, JobRequest, JobState, JobStatusResponse, MediaInput, MediaKind,
    NoseMeasurements, ProgressEvent, QualityMode, ScaleInfo, ScaleSource, StageKind,
};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, QueueLimits};
use serde::de::DeserializeOwned;
use tokio::time::timeout;
use tower::ServiceExt;

const WAIT: Duration = Duration::from_secs(5);

fn request() -> JobRequest {
    JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality: QualityMode::Fast,
        media: vec![MediaInput {
            file_id: "dosya-1".into(),
            kind: MediaKind::Photo,
            view: None,
        }],
    }
}

fn app(queue: &Arc<MemoryJobQueue>) -> Router {
    router(AppState::new(queue.clone() as Arc<dyn JobQueue>))
}

fn empty_request(method: Method, path: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap()
}

fn json_request(value: &JobRequest) -> Request<Body> {
    Request::builder()
        .method(Method::POST)
        .uri("/v1/jobs")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::to_vec(value).unwrap()))
        .unwrap()
}

async fn send(app: &Router, mut request: Request<Body>) -> Response {
    request
        .headers_mut()
        .entry("host")
        .or_insert("127.0.0.1:48080".parse().unwrap());
    timeout(WAIT, app.clone().oneshot(request))
        .await
        .expect("HTTP yanıtı zamanında gelmeli.")
        .expect("Yönlendirici isteği işlemeli.")
}

async fn bytes(response: Response) -> Vec<u8> {
    timeout(WAIT, response.into_body().collect())
        .await
        .expect("Yanıt gövdesi zamanında bitmeli.")
        .expect("Yanıt gövdesi okunmalı.")
        .to_bytes()
        .to_vec()
}

async fn json<T: DeserializeOwned>(response: Response) -> T {
    assert_eq!(response.headers()["content-type"], "application/json");
    serde_json::from_slice(&bytes(response).await).expect("Yanıt geçerli JSON olmalı.")
}

async fn checked_status(response: Response) -> JobStatusResponse {
    let status: JobStatusResponse = json(response).await;
    status.validate().expect("Durum yanıtı sözleşmeye uymalı.");
    status
}

async fn create(app: &Router, value: &JobRequest) -> JobStatusResponse {
    let response = send(app, json_request(value)).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let status = checked_status(response).await;
    assert_eq!(status.state, JobState::Queued);
    status
}

fn common_headers(response: &Response, cache_control: &str) {
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    assert_eq!(response.headers()["cache-control"], cache_control);
}

async fn assert_error(
    response: Response,
    status: StatusCode,
    code: ErrorCode,
    message: &str,
    retryable: bool,
) {
    assert_eq!(response.status(), status);
    common_headers(&response, "no-store");
    assert_eq!(response.headers()["content-type"], "application/json");
    let body = bytes(response).await;
    let info: ErrorInfo = serde_json::from_slice(&body).unwrap();
    let expected = ErrorInfo {
        code,
        message: message.into(),
        stage: None,
        file_id: None,
        view: None,
        retryable,
    };
    assert_eq!(info, expected);
    // Ek alanlarla iç hata ayrıntısı veya istek içeriği sızdırılmamalı.
    let actual: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(actual, serde_json::to_value(expected).unwrap());
}

fn terminal(state: JobState) -> bool {
    matches!(
        state,
        JobState::Succeeded | JobState::Failed | JobState::Cancelled
    )
}

// Çerçeve sınırı olayın veya UTF-8 karakterinin ortasına denk gelebilir.
struct SseReader {
    body: Body,
    pending: Vec<u8>,
    next_id: u64,
}

impl SseReader {
    fn new(response: Response) -> Self {
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/event-stream")
        );
        common_headers(&response, "no-cache");
        Self {
            body: response.into_body(),
            pending: Vec::new(),
            next_id: 1,
        }
    }

    fn take_event(&mut self) -> Option<ProgressEvent> {
        loop {
            let boundary = self
                .pending
                .windows(2)
                .position(|pair| pair == b"\n\n")
                .map(|index| (index, 2))
                .into_iter()
                .chain(
                    self.pending
                        .windows(4)
                        .position(|part| part == b"\r\n\r\n")
                        .map(|index| (index, 4)),
                )
                .min_by_key(|&(index, _)| index)?;
            let block: Vec<_> = self.pending.drain(..boundary.0 + boundary.1).collect();
            let block = std::str::from_utf8(&block).expect("SSE metni UTF-8 olmalı.");
            let mut id = None;
            let mut data = Vec::new();
            for line in block.lines() {
                if line.is_empty() || line.starts_with(':') {
                    continue;
                }
                let (field, value) = line.split_once(':').unwrap_or((line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "id" => {
                        assert!(id.is_none(), "Her olayın tek kimliği olmalı.");
                        id = Some(value.parse::<u64>().expect("Olay kimliği sayı olmalı."));
                    }
                    "data" => data.push(value),
                    _ => panic!("Olay yalnız id ve data alanları taşımalı."),
                }
            }
            if data.is_empty() {
                assert!(id.is_none(), "Yorum bloğu olay kimliği taşımamalı.");
                continue;
            }
            assert_eq!(id, Some(self.next_id));
            self.next_id += 1;
            let event: ProgressEvent = serde_json::from_str(&data.join("\n")).unwrap();
            event.validate().expect("İlerleme olayı sözleşmeye uymalı.");
            return Some(event);
        }
    }

    async fn next(&mut self) -> Option<ProgressEvent> {
        timeout(WAIT, async {
            loop {
                if let Some(event) = self.take_event() {
                    return Some(event);
                }
                match self.body.frame().await {
                    Some(frame) => {
                        let frame = frame.expect("SSE çerçevesi okunmalı.");
                        if let Ok(data) = frame.into_data() {
                            self.pending.extend_from_slice(&data);
                        }
                    }
                    None => {
                        assert!(self.pending.is_empty(), "Yarım SSE olayı kalmamalı.");
                        return None;
                    }
                }
            }
        })
        .await
        .expect("SSE olayı veya akış sonu zamanında gelmeli.")
    }

    async fn collect(mut self, job_id: &JobId) -> Vec<ProgressEvent> {
        timeout(WAIT, async {
            let mut events: Vec<ProgressEvent> = Vec::new();
            while let Some(event) = self.next().await {
                assert_eq!(&event.job_id, job_id);
                if let Some(previous) = events.last() {
                    assert!(!terminal(previous.state), "Terminal olay son olay olmalı.");
                }
                events.push(event);
            }
            assert!(
                terminal(events.last().expect("Anlık görüntü gelmeli.").state),
                "Akış terminal olayla bitmeli."
            );
            events
        })
        .await
        .expect("SSE akışı zamanında kendiliğinden kapanmalı.")
    }
}

async fn open_events(app: &Router, job_id: &JobId) -> SseReader {
    let path = format!("/v1/jobs/{}/events", job_id.0);
    SseReader::new(send(app, empty_request(Method::GET, &path)).await)
}

async fn run_to_terminal(
    app: &Router,
    queue: &Arc<MemoryJobQueue>,
    job_id: &JobId,
) -> Vec<ProgressEvent> {
    // Önce abonelik kurulur; hızlı hat başlasa bile ilk görüntü kuyruktadır.
    let reader = open_events(app, job_id).await;
    let _runner = FakeRunner::spawn(
        queue.clone() as Arc<dyn JobWorkSource>,
        FakeConfig::instant(),
    );
    reader.collect(job_id).await
}

fn geometry(job_id: &JobId) -> GeometryResult {
    let result = GeometryResult {
        schema_version: GEOMETRY_SCHEMA_VERSION,
        job_id: job_id.clone(),
        template_hash: "sentetik".into(),
        glb_file_id: "glb-1".into(),
        rig_file_id: "rig-1".into(),
        rig_vertex_count: 3,
        glb_to_rig_vertex: vec![0, 1, 2],
        scale: ScaleInfo {
            factor: 1.0,
            sigma_rel: 0.0,
            source: ScaleSource::KnownIpd,
            estimated: false,
        },
        measurements: NoseMeasurements {
            nose_length_mm: None,
            tip_projection_mm: None,
            alar_width_mm: None,
            nasofrontal_angle_deg: None,
            nasolabial_angle_deg: None,
            dorsal_deviation_mm: None,
        },
        used_views: vec![],
        skipped_views: vec![],
    };
    result.validate().unwrap();
    result
}

#[tokio::test]
async fn validation_returns_exact_report_while_running_and_after_terminal_state() {
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../docs/contracts/capture_validation/example.json"
    ))
    .unwrap();
    let report: CaptureValidation = serde_json::from_value(expected.clone()).unwrap();
    report.validate().unwrap();
    for state in [JobState::Succeeded, JobState::Failed, JobState::Cancelled] {
        let queue = Arc::new(MemoryJobQueue::new());
        let app = app(&queue);
        let job_id = create(&app, &request()).await.job_id;
        assert_eq!(queue.try_claim().unwrap().job_id, job_id);
        queue.report_validation(&job_id, report.clone()).unwrap();
        let path = format!("/v1/jobs/{}/validation", job_id.0);
        for finished in [false, true] {
            if finished {
                match state {
                    JobState::Succeeded => {
                        queue.complete(&job_id, geometry(&job_id), vec![]).unwrap()
                    }
                    JobState::Failed => queue.fail(&job_id, report_error()).unwrap(),
                    JobState::Cancelled => queue.mark_cancelled(&job_id).unwrap(),
                    _ => unreachable!(),
                }
            }
            let response = send(&app, empty_request(Method::GET, &path)).await;
            assert_eq!(response.status(), StatusCode::OK);
            common_headers(&response, "no-store");
            assert_eq!(json::<serde_json::Value>(response).await, expected);
        }
    }
}

fn report_error() -> ErrorInfo {
    ErrorInfo {
        code: ErrorCode::NoFace,
        message: "Sentetik hata.".into(),
        stage: Some(StageKind::Perceive),
        file_id: None,
        view: None,
        retryable: false,
    }
}

#[tokio::test]
async fn validation_without_report_is_not_ready_then_not_found_when_finished() {
    for state in [JobState::Succeeded, JobState::Failed, JobState::Cancelled] {
        let queue = Arc::new(MemoryJobQueue::new());
        let app = app(&queue);
        let job_id = create(&app, &request()).await.job_id;
        let path = format!("/v1/jobs/{}/validation", job_id.0);
        for running in [false, true] {
            if running {
                assert_eq!(queue.try_claim().unwrap().job_id, job_id);
            }
            assert_error(
                send(&app, empty_request(Method::GET, &path)).await,
                StatusCode::CONFLICT,
                ErrorCode::Conflict,
                "İş sonucu henüz hazır değil.",
                true,
            )
            .await;
        }
        match state {
            JobState::Succeeded => queue.complete(&job_id, geometry(&job_id), vec![]).unwrap(),
            JobState::Failed => queue.fail(&job_id, report_error()).unwrap(),
            JobState::Cancelled => queue.mark_cancelled(&job_id).unwrap(),
            _ => unreachable!(),
        }
        for path in [path.as_str(), "/v1/jobs/olmayan-is/validation"] {
            assert_error(
                send(&app, empty_request(Method::GET, path)).await,
                StatusCode::NOT_FOUND,
                ErrorCode::NotFound,
                "İş bulunamadı.",
                false,
            )
            .await;
        }
    }
}

#[tokio::test]
async fn health_reports_ok_with_versions() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    let response = send(&app, empty_request(Method::GET, "/v1/health")).await;
    assert_eq!(response.status(), StatusCode::OK);
    common_headers(&response, "no-store");
    let body: serde_json::Value = json(response).await;
    assert_eq!(API_VERSION, 1);
    assert_eq!(
        body,
        serde_json::json!({
            "status": "ok",
            "api_version": API_VERSION,
            "seat_protocol": naso_api::SEAT_PROTOCOL,
            "schema_version": JOB_SCHEMA_VERSION,
        })
    );
}

#[tokio::test]
async fn create_job_returns_202_with_location_and_queued_status() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    let response = send(&app, json_request(&request())).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    common_headers(&response, "no-store");
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    let status = checked_status(response).await;
    assert!(!status.job_id.0.is_empty());
    assert_eq!(location, format!("/v1/jobs/{}", status.job_id.0));
    assert_eq!(status.state, JobState::Queued);
    assert_eq!(status.stage, None);
    assert_eq!(status.stage_progress, None);
    assert_eq!(status.error, None);
    assert_eq!(status.result, None);
}

#[tokio::test]
async fn create_job_rejects_malformed_json_wrong_content_type_and_oversized_body() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    assert_eq!(MAX_BODY_BYTES, 1024 * 1024);
    // Bozuk sözdizimi ve alan türü hatası aynı 400 yanıtına çevrilmeli.
    for body in ["{", r#"{"schema_version":"bozuk"}"#] {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/v1/jobs")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap();
        assert_error(
            send(&app, request).await,
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidInput,
            "Geçersiz istek gövdesi.",
            false,
        )
        .await;
    }
    let mut wrong_type = json_request(&request());
    wrong_type
        .headers_mut()
        .insert("content-type", "text/plain".parse().unwrap());
    assert_error(
        send(&app, wrong_type).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        ErrorCode::InvalidInput,
        "İçerik türü application/json olmalı.",
        false,
    )
    .await;
    // Geçerli JSON boşlukla büyütülür; hata sözdiziminden kaynaklanamaz.
    let mut oversized = serde_json::to_vec(&request()).unwrap();
    oversized.resize(MAX_BODY_BYTES + 1, b' ');
    assert_eq!(oversized.len(), MAX_BODY_BYTES + 1);
    let oversized = Request::builder()
        .method(Method::POST)
        .uri("/v1/jobs")
        .header("content-type", "application/json")
        .body(Body::from(oversized))
        .unwrap();
    assert_error(
        send(&app, oversized).await,
        StatusCode::PAYLOAD_TOO_LARGE,
        ErrorCode::InvalidInput,
        "İstek gövdesi çok büyük.",
        false,
    )
    .await;
}

#[tokio::test]
async fn create_job_rejects_invalid_request_with_400() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    let mut invalid = request();
    invalid.media.clear();
    assert_error(
        send(&app, json_request(&invalid)).await,
        StatusCode::BAD_REQUEST,
        ErrorCode::InvalidInput,
        "Geçersiz iş isteği.",
        false,
    )
    .await;
}

#[tokio::test]
async fn create_job_returns_503_with_retry_after_when_queue_is_full() {
    let queue = Arc::new(MemoryJobQueue::with_limits(QueueLimits {
        max_pending: 1,
        max_finished: 4,
    }));
    let app = app(&queue);
    create(&app, &request()).await;
    let response = send(&app, json_request(&request())).await;
    assert_eq!(response.headers()["retry-after"], "5");
    assert_error(
        response,
        StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Internal,
        "Kuyruk dolu, biraz sonra yeniden deneyin.",
        true,
    )
    .await;
}

#[tokio::test]
async fn get_job_returns_status_and_unknown_is_404_with_not_found_code() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    let created = create(&app, &request()).await;
    let path = format!("/v1/jobs/{}", created.job_id.0);
    let response = send(&app, empty_request(Method::GET, &path)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(checked_status(response).await, created);
    assert_error(
        send(&app, empty_request(Method::GET, "/v1/jobs/olmayan-is")).await,
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "İş bulunamadı.",
        false,
    )
    .await;
}

#[tokio::test]
async fn completed_job_serves_glb_with_security_headers() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let job_id = create(&app, &request()).await.job_id;
    let events = run_to_terminal(&app, &queue, &job_id).await;
    assert_eq!(events.last().unwrap().state, JobState::Succeeded);
    let path = format!("/v1/jobs/{}/glb", job_id.0);
    let response = send(&app, empty_request(Method::GET, &path)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "model/gltf-binary");
    common_headers(&response, "no-store");
    let scene = naso_glb::read_glb(&bytes(response).await).unwrap();
    assert_eq!(scene.mesh.vertex_count(), fixture_mesh().vertex_count());
}

#[tokio::test]
async fn glb_is_409_conflict_for_queued_and_failed_jobs() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let job_id = create(&app, &request()).await.job_id;
    let path = format!("/v1/jobs/{}/glb", job_id.0);
    assert_error(
        send(&app, empty_request(Method::GET, &path)).await,
        StatusCode::CONFLICT,
        ErrorCode::Conflict,
        "İş sonucu henüz hazır değil.",
        true,
    )
    .await;
    // İlk iş iptal edilir; sahte hat yalnız hata senaryosunu çalıştırır.
    queue.request_cancel(&job_id).unwrap().validate().unwrap();
    let mut no_face = request();
    no_face.media[0].file_id = FAKE_NO_FACE_FILE_ID.into();
    let failed_id = create(&app, &no_face).await.job_id;
    let events = run_to_terminal(&app, &queue, &failed_id).await;
    assert_eq!(events.last().unwrap().state, JobState::Failed);
    let path = format!("/v1/jobs/{}/glb", failed_id.0);
    assert_error(
        send(&app, empty_request(Method::GET, &path)).await,
        StatusCode::CONFLICT,
        ErrorCode::Conflict,
        "İşin durumu bu işleme izin vermiyor.",
        false,
    )
    .await;
}

#[tokio::test]
async fn cancel_endpoint_cancels_queued_job_and_rejects_terminal_and_unknown() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    let job_id = create(&app, &request()).await.job_id;
    let path = format!("/v1/jobs/{}/cancel", job_id.0);
    let response = send(&app, empty_request(Method::POST, &path)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let cancelled = checked_status(response).await;
    assert_eq!(cancelled.job_id, job_id);
    assert_eq!(cancelled.state, JobState::Cancelled);
    assert_error(
        send(&app, empty_request(Method::POST, &path)).await,
        StatusCode::CONFLICT,
        ErrorCode::Conflict,
        "İşin durumu bu işleme izin vermiyor.",
        false,
    )
    .await;
    assert_error(
        send(
            &app,
            empty_request(Method::POST, "/v1/jobs/olmayan-is/cancel"),
        )
        .await,
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "İş bulunamadı.",
        false,
    )
    .await;
}

#[tokio::test]
async fn every_response_carries_common_headers() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    for (method, path, expected) in [
        (Method::GET, "/v1/health", StatusCode::OK),
        (Method::GET, "/v1/jobs/olmayan-is", StatusCode::NOT_FOUND),
        (Method::GET, "/bilinmeyen-yol", StatusCode::NOT_FOUND),
        (Method::DELETE, "/v1/jobs", StatusCode::METHOD_NOT_ALLOWED),
    ] {
        let response = send(&app, empty_request(method, path)).await;
        assert_eq!(response.status(), expected);
        common_headers(&response, "no-store");
    }
}

#[tokio::test]
async fn unknown_route_and_wrong_method_return_error_info() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    assert_error(
        send(&app, empty_request(Method::GET, "/bilinmeyen-yol")).await,
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "Yol bulunamadı.",
        false,
    )
    .await;
    assert_error(
        send(&app, empty_request(Method::DELETE, "/v1/jobs")).await,
        StatusCode::METHOD_NOT_ALLOWED,
        ErrorCode::InvalidInput,
        "Bu yol bu yöntemi desteklemiyor.",
        false,
    )
    .await;
}

#[tokio::test]
async fn events_stream_starts_with_snapshot_and_ends_after_terminal_event() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let created = create(&app, &request()).await;
    let events = run_to_terminal(&app, &queue, &created.job_id).await;
    let first = &events[0];
    assert_eq!(first.schema_version, created.schema_version);
    assert_eq!(first.state, created.state);
    assert_eq!(first.stage, created.stage);
    assert_eq!(first.stage_progress, created.stage_progress);
    assert_eq!(first.error, created.error);
    assert_eq!(first.message, None);
    assert!(events.len() > 1);
    assert_eq!(events.last().unwrap().state, JobState::Succeeded);
}

#[tokio::test]
async fn events_for_unknown_job_is_404_error_info() {
    let app = app(&Arc::new(MemoryJobQueue::new()));
    assert_error(
        send(
            &app,
            empty_request(Method::GET, "/v1/jobs/olmayan-is/events"),
        )
        .await,
        StatusCode::NOT_FOUND,
        ErrorCode::NotFound,
        "İş bulunamadı.",
        false,
    )
    .await;
}

#[tokio::test]
async fn events_for_terminal_job_send_one_event_and_204_on_reconnect() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let job_id = create(&app, &request()).await.job_id;
    let events = run_to_terminal(&app, &queue, &job_id).await;
    assert_eq!(events.last().unwrap().state, JobState::Succeeded);
    let events = open_events(&app, &job_id).await.collect(&job_id).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].state, JobState::Succeeded);
    let path = format!("/v1/jobs/{}/events", job_id.0);
    let reconnect = Request::builder()
        .uri(&path)
        .header("last-event-id", "1")
        .body(Body::empty())
        .unwrap();
    let response = send(&app, reconnect).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    common_headers(&response, "no-store");
    assert!(bytes(response).await.is_empty());

    // İş elle alınır ve bitirilmez; çalışan durum zamanlamadan bağımsızdır.
    let running_id = create(&app, &request()).await.job_id;
    assert_eq!(queue.try_claim().unwrap().job_id, running_id);
    let path = format!("/v1/jobs/{}/events", running_id.0);
    let reconnect = Request::builder()
        .uri(&path)
        .header("last-event-id", "1")
        .body(Body::empty())
        .unwrap();
    let mut reader = SseReader::new(send(&app, reconnect).await);
    let snapshot = reader.next().await.unwrap();
    assert_eq!(snapshot.job_id, running_id);
    assert_eq!(snapshot.state, JobState::Running);
    drop(reader);
    queue.mark_cancelled(&running_id).unwrap();
}

#[tokio::test]
async fn events_for_failed_and_cancelled_jobs_end_with_terminal_event() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let mut no_face = request();
    no_face.media[0].file_id = FAKE_NO_FACE_FILE_ID.into();
    let failed_id = create(&app, &no_face).await.job_id;
    let events = run_to_terminal(&app, &queue, &failed_id).await;
    let last = events.last().unwrap();
    assert_eq!(last.state, JobState::Failed);
    assert_eq!(last.error.as_ref().unwrap().code, ErrorCode::NoFace);
    let snapshot = open_events(&app, &failed_id)
        .await
        .collect(&failed_id)
        .await;
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].state, JobState::Failed);
    assert_eq!(snapshot[0].error.as_ref().unwrap().code, ErrorCode::NoFace);

    let cancelled_id = create(&app, &request()).await.job_id;
    let reader = open_events(&app, &cancelled_id).await;
    let path = format!("/v1/jobs/{}/cancel", cancelled_id.0);
    let response = send(&app, empty_request(Method::POST, &path)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(checked_status(response).await.state, JobState::Cancelled);
    let events = reader.collect(&cancelled_id).await;
    assert_eq!(events[0].state, JobState::Queued);
    assert_eq!(events.last().unwrap().state, JobState::Cancelled);
}

#[tokio::test]
async fn events_lag_resyncs_with_status_snapshot() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let submitted = queue.submit(request()).unwrap();
    submitted.validate().unwrap();
    let job_id = submitted.job_id;
    assert_eq!(queue.try_claim().unwrap().job_id, job_id);
    let reader = open_events(&app, &job_id).await;
    // Tek iş parçacığında arada await yoktur; pompa taşmadan önce çalışamaz.
    for _ in 0..600 {
        queue
            .report_progress(&job_id, StageKind::Fit, 0.5, None)
            .unwrap();
    }
    queue
        .complete(&job_id, geometry(&job_id), vec![0, 1, 2])
        .unwrap();
    let events = reader.collect(&job_id).await;
    assert_eq!(events[0].state, JobState::Running);
    assert_eq!(events[0].stage, None);
    assert!(
        events.len() < 32,
        "Taşma geçmişi yinelemek yerine eşitlemeli."
    );
    let last = events.last().unwrap();
    assert_eq!(last.state, JobState::Succeeded);
    assert_eq!(last.message, None);
    let status = queue.status(&job_id).unwrap();
    status.validate().unwrap();
    assert_eq!(last.schema_version, status.schema_version);
    assert_eq!(last.stage, status.stage);
    assert_eq!(last.stage_progress, status.stage_progress);
    assert_eq!(last.error, status.error);
}

#[tokio::test]
async fn events_pump_exits_when_client_disconnects() {
    let queue = Arc::new(MemoryJobQueue::new());
    let app = app(&queue);
    let job_id = create(&app, &request()).await.job_id;
    let reader = open_events(&app, &job_id).await;
    drop(reader);
    // Pompanın kapalı istemciyi gözlemesine izin verilir; uyku veya yoklama yoktur.
    timeout(WAIT, tokio::task::yield_now()).await.unwrap();
    let cancelled = queue.request_cancel(&job_id).unwrap();
    cancelled.validate().unwrap();
    assert_eq!(cancelled.state, JobState::Cancelled);
    let status = queue.status(&job_id).unwrap();
    status.validate().unwrap();
    assert_eq!(status, cancelled);
    let path = format!("/v1/jobs/{}", job_id.0);
    let response = send(&app, empty_request(Method::GET, &path)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(checked_status(response).await, cancelled);
    // Yeni iş de kabul edilir; kopan bağlantı kuyruğu kullanılmaz hale getirmemeli.
    create(&app, &request()).await;
}
