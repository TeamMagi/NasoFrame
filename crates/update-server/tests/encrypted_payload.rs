//! Şifreli model paketlerinin süreç içi HTTP taşımasında aynen korunduğunu sınar.

use std::fs;

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use naso_update_server::router;
use tower::ServiceExt;

#[tokio::test]
async fn update_server_preserves_ciphertext() {
    let directory = tempfile::tempdir().unwrap();
    let catalog = directory.path().join("catalog.json");
    fs::write(
        &catalog,
        br#"{"schema_version":1,"stable":{"models":{"detector":"1.0.0","landmarker":"1.0.0"}}}"#,
    )
    .unwrap();
    let models = directory.path().join("models");
    let package = models.join("face_detector/1.0.0");
    fs::create_dir_all(&package).unwrap();

    // Gerçek model veya anahtar içermez; birden çok akış tamponunu doldurur.
    let mut payload = b"NASOMPK1".to_vec();
    payload.extend((0_u8..=255).cycle().take(200 * 1024));
    fs::write(package.join("face_detector.onnx"), &payload).unwrap();
    fs::write(
        package.join("manifest.json"),
        br#"{ "encrypted": true, "file": { "path": "face_detector.onnx" } }
"#,
    )
    .unwrap();
    fs::write(package.join("manifest.sig"), [0x53; 64]).unwrap();
    let app = router(&catalog, &models).unwrap();

    for (name, content_type) in [
        ("manifest.json", "application/json"),
        ("manifest.sig", "application/octet-stream"),
        ("face_detector.onnx", "application/octet-stream"),
    ] {
        let expected = fs::read(package.join(name)).unwrap();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/models/face_detector/1.0.0/{name}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], content_type);
        assert_eq!(
            response.headers()[header::CONTENT_LENGTH]
                .to_str()
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            expected.len()
        );
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            response.headers()[header::X_CONTENT_TYPE_OPTIONS],
            "nosniff"
        );
        let actual = to_bytes(response.into_body(), expected.len() + 1)
            .await
            .unwrap();
        assert_eq!(actual.as_ref(), expected.as_slice());
    }
    // Yol kaçışı ve sembolik bağlantı reddi mevcut http.rs testlerinde sınanır.
}
