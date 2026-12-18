//! Gerçek güncelleme yollarını yalnız sentetik katalog ve dosyalarla sınar.

use std::{fs, path::PathBuf};

use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use naso_contracts::ModelUpdateNotice;
use naso_update_server::router;
use tower::ServiceExt;

const CATALOG: &str = r#"{
  "schema_version": 1,
  "stable": {
    "app": {
      "version": "2.1.0",
      "platforms": {"windows-x86_64": {
        "url": "https://updates.example.invalid/naso.msi",
        "signature": "dGVzdA=="
      }}
    },
    "models": {"detector": "1.2.0", "landmarker": "1.3.0"}
  },
  "beta": {
    "app": {
      "version": "2.2.0-beta.1",
      "notes": "Deneme sürümü",
      "platforms": {"darwin-aarch64": {
        "url": "https://updates.example.invalid/naso.app.tar.gz",
        "signature": "dGVzdA=="
      }}
    }
  }
}"#;

struct Fixture {
    _directory: tempfile::TempDir,
    catalog: PathBuf,
    models: PathBuf,
}

impl Fixture {
    fn new(contents: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let catalog = directory.path().join("catalog.json");
        let models = directory.path().join("models");
        fs::write(&catalog, contents).unwrap();
        fs::create_dir(&models).unwrap();
        Self {
            _directory: directory,
            catalog,
            models,
        }
    }

    fn app(&self) -> Router {
        router(&self.catalog, &self.models).unwrap()
    }
}

async fn request(app: &Router, method: Method, path: &str, payload: impl Into<Body>) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(payload.into())
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn app_feeds_offer_only_newer_versions_of_the_platform_and_channel() {
    let fixture = Fixture::new(CATALOG);
    let app = fixture.app();
    let response = request(
        &app,
        Method::GET,
        "/v1/app/stable/windows/x86_64/2.0.1",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["version"], "2.1.0");
    assert_eq!(body["url"], "https://updates.example.invalid/naso.msi");
    assert_eq!(body["signature"], "dGVzdA==");

    for (path, expected) in [
        (
            "/v1/app/stable/windows/x86_64/2.1.0+local",
            StatusCode::NO_CONTENT,
        ),
        (
            "/v1/app/stable/windows/x86_64/2.2.0",
            StatusCode::NO_CONTENT,
        ),
        (
            "/v1/app/stable/darwin/aarch64/2.0.1",
            StatusCode::NO_CONTENT,
        ),
        ("/v1/app/beta/windows/x86_64/2.0.1", StatusCode::NO_CONTENT),
        ("/v1/app/beta/darwin/aarch64/2.1.0", StatusCode::OK),
        ("/v1/app/stable/windows/x86_64/2.1", StatusCode::BAD_REQUEST),
    ] {
        assert_eq!(
            request(&app, Method::GET, path, Body::empty())
                .await
                .status(),
            expected
        );
    }
}

#[tokio::test]
async fn model_routes_expose_only_listed_packages_and_known_files() {
    let fixture = Fixture::new(CATALOG);
    let allowed = fixture.models.join("face_detector/1.2.0");
    fs::create_dir_all(&allowed).unwrap();
    fs::write(allowed.join("face_detector.onnx"), b"mock").unwrap();
    fs::write(allowed.join("manifest.sig"), [0; 131]).unwrap();
    fs::write(allowed.join("unpublished.txt"), b"not released").unwrap();
    let older = fixture.models.join("face_detector/1.1.0");
    fs::create_dir_all(&older).unwrap();
    fs::write(older.join("face_detector.onnx"), b"old").unwrap();

    let app = fixture.app();
    let response = request(&app, Method::GET, "/v1/models/stable", Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
    let notice: ModelUpdateNotice = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(notice.schema_version, 1);
    assert_eq!(notice.versions.landmarker, "1.3.0");
    assert_eq!(
        request(&app, Method::GET, "/v1/models/beta", Body::empty())
            .await
            .status(),
        StatusCode::NO_CONTENT
    );

    let response = request(
        &app,
        Method::GET,
        "/models/face_detector/1.2.0/face_detector.onnx",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_LENGTH], "4");
    assert_eq!(
        to_bytes(response.into_body(), 4).await.unwrap(),
        &b"mock"[..]
    );

    for path in [
        "/models/face_detector/1.2.0/unpublished.txt",
        "/models/face_detector/1.2.0/manifest.sig",
        "/models/face_detector/1.1.0/face_detector.onnx",
        "/models/face_detector/1.2.0/%2E%2E%2Fcatalog.json",
    ] {
        assert_eq!(
            request(&app, Method::GET, path, Body::empty())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn model_routes_do_not_follow_links() {
    use std::os::unix::fs::symlink;

    let fixture = Fixture::new(CATALOG);
    let elsewhere = fixture.catalog.parent().unwrap().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("manifest.json"), b"unpublished").unwrap();
    let allowed = fixture.models.join("face_detector/1.2.0");
    fs::create_dir_all(&allowed).unwrap();
    symlink(
        elsewhere.join("manifest.json"),
        allowed.join("manifest.json"),
    )
    .unwrap();
    symlink(&elsewhere, fixture.models.join("face_landmarker")).unwrap();
    let app = fixture.app();
    for path in [
        "/models/face_detector/1.2.0/manifest.json",
        "/models/face_landmarker/1.3.0/manifest.json",
    ] {
        assert_eq!(
            request(&app, Method::GET, path, Body::empty())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn crash_reports_accept_only_the_bounded_schema() {
    let fixture = Fixture::new(CATALOG);
    let app = fixture.app();
    for (body, expected) in [
        (
            r#"{"schema_version":1,"app_version":"1.2.3","platform":"windows"}"#,
            StatusCode::NO_CONTENT,
        ),
        (
            r#"{"schema_version":1,"app_version":"1.2.3","platform":"linux"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            r#"{"schema_version":1,"app_version":"path/to/report","platform":"macos"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            r#"{"schema_version":1,"app_version":"1.2.3","platform":"macos","patient":"unused"}"#,
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        assert_eq!(
            request(&app, Method::POST, "/v1/crashes", body)
                .await
                .status(),
            expected
        );
    }
    assert_eq!(
        request(&app, Method::POST, "/v1/crashes", " ".repeat(1025))
            .await
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
}

#[test]
fn catalog_rejects_untrusted_urls_and_stable_prereleases() {
    for bad in [
        CATALOG.replacen("https://", "http://", 1),
        CATALOG.replacen("updates.example.invalid", "user@updates.example.invalid", 1),
        CATALOG.replacen("2.1.0", "2.1.0-beta.1", 1),
        CATALOG.replacen("1.2.0", "../1.2.0", 1),
    ] {
        let fixture = Fixture::new(&bad);
        assert!(router(&fixture.catalog, &fixture.models).is_err());
    }
}
