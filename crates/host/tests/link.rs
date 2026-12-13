//! Ana süreçte sentetik telefon yüklemesinin işe bağlanması.

use std::{path::Path, sync::Arc, time::Duration};

use naso_host::{Host, HostConfig, StoreKey};
use naso_link::{Clock, LinkConfig, LinkService, SystemClock};
use naso_store::{FileStore, LinkStore, LinkUpload, UploadState};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

fn link_config() -> LinkConfig {
    LinkConfig {
        bind_addr: ([127, 0, 0, 1], 0).into(),
        mdns: false,
        ..Default::default()
    }
}

fn host_config(directory: &Path) -> HostConfig {
    HostConfig {
        license: None,
        data_dir: directory.to_owned(),
        store_key: StoreKey::Fixed([37; 32]),
        ort_library: Some(directory.join("missing-ort")),
        models_root: None,
        trusted_model_keys: vec![],
    }
}

#[tokio::test]
async fn host_job_creation_persists_upload_binding() {
    let directory = tempfile::tempdir().unwrap();
    let file_id = {
        let files = FileStore::open_with_key(directory.path(), &[37; 32]).unwrap();
        let file_id = files.put(&b"sentetik ortam"[..]).unwrap();
        let store = LinkStore::open_with_key(directory.path(), &[37; 32]).unwrap();
        let now = SystemClock.now();
        store
            .insert_upload(&LinkUpload {
                id: "22222222222222222222222222222222".into(),
                device_id: "11111111111111111111111111111111".into(),
                capture_id: "sentetik".into(),
                kind: naso_contracts::MediaKind::Photo,
                view: None,
                size: 14,
                sha256: [0; 32],
                offset: 14,
                chunk_file_ids: vec![],
                pending_file_ids: Vec::new(),
                state: UploadState::Complete,
                file_id: Some(file_id.clone()),
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        file_id
    };
    let host = Host::start_with_link_config(host_config(directory.path()), link_config())
        .await
        .unwrap();
    let body = format!(
        r#"{{"schema_version":1,"quality":"fast","media":[{{"file_id":"{file_id}","kind":"photo","view":null}}]}}"#
    );
    let response = tokio::time::timeout(Duration::from_secs(10), async {
        let addr = host.base_url().strip_prefix("http://").unwrap();
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let request = format!("POST /v1/jobs HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", host.token(), body.len());
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 202"), "{response}");
    host.shutdown().await;
    let store = LinkStore::open_with_key(directory.path(), &[37; 32]).unwrap();
    assert_eq!(
        store
            .upload("22222222222222222222222222222222")
            .unwrap()
            .unwrap()
            .state,
        UploadState::Bound
    );
    let files = Arc::new(FileStore::open_with_key(directory.path(), &[37; 32]).unwrap());
    let link = LinkService::open(store, files.clone(), link_config())
        .await
        .unwrap();
    assert!(link.uploads().await.unwrap()[0].bound);
    assert!(files.read(&file_id).is_ok());
    link.shutdown().await;
}
