//! Hasta ve rıza uçları; bütün adlar ve anahtarlar sentetiktir.

mod common;

use std::{collections::BTreeMap, io::Read, sync::Arc, time::Duration};

use axum::Router;
use common::{assert_response, assert_schema, auth_service, call, job_request, openapi, raw};
use naso_api::{AppState, FakeConfig, FakeRunner, SESSION_HEADER, router};
use naso_contracts::{JobId, JobState, PATIENT_SCHEMA_VERSION, Patient, PatientExport};
use naso_queue::{JobQueue, JobWorkSource, MemoryJobQueue, QueueError, SqliteJobQueue};
use naso_store::{ClinicStore, FileStore, JobStore, StoreError};
use serde_json::{Value, json};
use tempfile::TempDir;

const PASSWORD: &str = "sentetik-klinik-parolasi";
const NAME: &str = "Sentetik Hasta Bir";
const FILE: &str = "SENTETIK-DOSYA-42";
const MISSING: &str = "00000000000000000000000000000000";

struct Api {
    app: Router,
    state: AppState,
    store: Arc<ClinicStore>,
    files: Arc<FileStore>,
    queue: Arc<SqliteJobQueue>,
    _clinic: TempDir,
    _auth: TempDir,
}

impl Api {
    fn new(accounts: bool) -> Self {
        let clinic = tempfile::tempdir().unwrap();
        let store = Arc::new(ClinicStore::open_with_key(clinic.path(), &[73; 32]).unwrap());
        let files = Arc::new(FileStore::open_with_key(clinic.path(), &[73; 32]).unwrap());
        let queue = Arc::new(SqliteJobQueue::new(
            JobStore::open_with_key(clinic.path(), &[73; 32]).unwrap(),
        ));
        let (auth, service) = auth_service();
        let mut state = AppState::new(queue.clone()).with_clinic(store.clone(), files.clone());
        if accounts {
            state = state.with_auth(service);
        }
        Self {
            app: router(state.clone()),
            state,
            store,
            files,
            queue,
            _clinic: clinic,
            _auth: auth,
        }
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        session: Option<&str>,
        body: Value,
        status: u16,
    ) -> Value {
        let headers: Vec<_> = session.map(|s| (SESSION_HEADER, s)).into_iter().collect();
        let body = if body.is_null() {
            vec![]
        } else {
            serde_json::to_vec(&body).unwrap()
        };
        let response = raw(call(&self.app, method, path, &headers, body).await).await;
        assert_eq!(
            response.status,
            status,
            "{}",
            String::from_utf8_lossy(&response.body)
        );
        if response.body.is_empty() {
            Value::Null
        } else {
            response.json()
        }
    }

    async fn login(&self, username: &str) -> String {
        self.send(
            "POST",
            "/v1/auth/login",
            None,
            json!({"username": username, "password": PASSWORD}),
            200,
        )
        .await["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn setup(&self) -> String {
        self.send("POST", "/v1/auth/setup", None, json!({"username": "yonetici", "display_name": "Sentetik Yönetici", "password": PASSWORD}), 201).await;
        self.login("yonetici").await
    }

    async fn user(&self, admin: &str, role: &str) -> String {
        self.send(
            "POST", "/v1/users", Some(admin),
            json!({"username": role, "display_name": "Sentetik Kullanıcı", "password": PASSWORD, "role": role}),
            201,
        ).await;
        self.login(role).await
    }

    async fn session(&self, login: Option<&str>) -> (String, String) {
        let patient = self.send("POST", "/v1/patients", login, input(), 201).await;
        let patient = format!("/v1/patients/{}", patient["id"].as_str().unwrap());
        let session = self
            .send(
                "POST",
                &format!("{patient}/sessions"),
                login,
                json!({"label": "Sentetik"}),
                201,
            )
            .await;
        (
            patient,
            format!("/v1/sessions/{}", session["id"].as_str().unwrap()),
        )
    }
}

fn input() -> Value {
    json!({"full_name": NAME, "file_number": FILE, "birth_year": 1999})
}

#[tokio::test]
async fn patients_and_consents_are_audited_without_names() {
    let api = Api::new(true);
    let admin = api.setup().await;
    let session = Some(admin.as_str());
    let actor = api
        .send("GET", "/v1/auth/me", session, Value::Null, 200)
        .await["id"]
        .clone();
    let patient = api
        .send("POST", "/v1/patients", session, input(), 201)
        .await;
    let id = patient["id"].as_str().unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(patient["created_at"].as_i64().unwrap() > 1_700_000_000);
    let path = format!("/v1/patients/{id}");
    assert_eq!(
        api.send("GET", &path, session, Value::Null, 200).await,
        patient
    );
    let updated = api
        .send(
            "PUT",
            &path,
            session,
            json!({"full_name": "Sentetik Hasta İki"}),
            200,
        )
        .await;
    assert_eq!(updated["id"], patient["id"]);
    assert_eq!(updated["created_at"], patient["created_at"]);
    assert!(updated["file_number"].is_null());
    assert!(updated["birth_year"].is_null());

    // Zaman sırasını beklemeden sınar; daha eski kayıt doğrudan sentetik depoya yazılır.
    api.store
        .insert_patient(&Patient {
            schema_version: PATIENT_SCHEMA_VERSION,
            id: "11111111111111111111111111111111".into(),
            full_name: "Sentetik Eski Hasta".into(),
            file_number: None,
            birth_year: None,
            created_at: 1,
        })
        .unwrap();
    let patients = api
        .send("GET", "/v1/patients", session, Value::Null, 200)
        .await;
    assert_eq!(patients.as_array().unwrap().len(), 2);
    assert_eq!(patients[0], updated);

    let consent_path = format!("{path}/consent");
    assert_eq!(
        api.send("GET", &consent_path, session, Value::Null, 200)
            .await,
        json!([])
    );
    for version in ["v1", "v2"] {
        let consent = api
            .send(
                "POST",
                &consent_path,
                session,
                json!({"text_version": version}),
                201,
            )
            .await;
        assert_eq!(consent["patient_id"], id);
        assert_eq!(consent["recorded_by"], actor);
        assert!(consent["withdrawn_at"].is_null());
    }
    for _ in 0..2 {
        api.send("DELETE", &consent_path, session, Value::Null, 204)
            .await;
    }
    let consents = api
        .send("GET", &consent_path, session, Value::Null, 200)
        .await;
    assert_eq!(consents.as_array().unwrap().len(), 2);
    assert!(
        consents
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["withdrawn_at"].is_i64())
    );
    let audit = api
        .send("GET", "/v1/audit", session, Value::Null, 200)
        .await;
    let entries = audit.as_array().unwrap();
    let actions: Vec<_> = entries
        .iter()
        .map(|e| e["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "consent_withdrawn",
            "consent_granted",
            "consent_granted",
            "patient_viewed",
            "patient_updated",
            "patient_viewed",
            "patient_created",
            "login",
            "user_created",
        ]
    );
    for entry in [
        &entries[0],
        &entries[1],
        &entries[2],
        &entries[4],
        &entries[5],
        &entries[6],
    ] {
        assert_eq!(entry["object"], "patient");
        assert_eq!(entry["object_id"], id);
        assert_eq!(entry["user_id"], actor);
        assert_eq!(entry["outcome"], "success");
    }
    assert!(entries[3]["object_id"].is_null());
    assert_eq!(entries[3]["user_id"], actor);
    assert_eq!(entries[7]["object_id"], actor);
    assert!(entries[8]["user_id"].is_null());
    let serialized = audit.to_string();
    for forbidden in [NAME, FILE, "Sentetik Hasta İki", "full_name", "file_number"] {
        assert!(!serialized.contains(forbidden));
    }
    let page = api
        .send(
            "GET",
            "/v1/audit?before=9&limit=2",
            session,
            Value::Null,
            200,
        )
        .await;
    assert_eq!(page.as_array().unwrap().len(), 2);
    assert_eq!(page[0]["seq"], 8);
    assert_eq!(page[1]["seq"], 7);
    assert_eq!(
        api.send("GET", "/v1/audit?limit=900", session, Value::Null, 200)
            .await,
        audit
    );
    api.store.verify_audit().unwrap();
}

#[tokio::test]
async fn invalid_inputs_and_unknown_patients_use_safe_errors() {
    let api = Api::new(false);
    for body in [
        json!({}),
        json!({"full_name": ""}),
        json!({"full_name": " "}),
        json!({"full_name": NAME, "birth_year": 1800}),
        json!({"full_name": NAME, "extra": true}),
        json!({"full_name": NAME, "file_number": "x".repeat(65)}),
    ] {
        assert_eq!(
            api.send("POST", "/v1/patients", None, body, 400).await["code"],
            "invalid_input"
        );
    }
    let patient = api.send("POST", "/v1/patients", None, input(), 201).await;
    let path = format!("/v1/patients/{}", patient["id"].as_str().unwrap());
    for body in [
        json!({"full_name": NAME, "id": MISSING}),
        json!({"full_name": "x".repeat(201)}),
    ] {
        assert_eq!(
            api.send("PUT", &path, None, body, 400).await["code"],
            "invalid_input"
        );
    }
    for body in [
        json!({"text_version": ""}),
        json!({"text_version": "v1", "recorded_by": MISSING}),
        json!({"text_version": "x".repeat(65)}),
    ] {
        assert_eq!(
            api.send("POST", &format!("{path}/consent"), None, body, 400)
                .await["code"],
            "invalid_input"
        );
    }
    for (method, suffix, body) in [
        ("GET", "", Value::Null),
        ("PUT", "", input()),
        ("GET", "/consent", Value::Null),
        ("POST", "/consent", json!({"text_version": "v1"})),
        ("DELETE", "/consent", Value::Null),
    ] {
        for (id, status, code) in [
            ("bad-id", 400, "invalid_input"),
            (MISSING, 404, "not_found"),
        ] {
            assert_eq!(
                api.send(
                    method,
                    &format!("/v1/patients/{id}{suffix}"),
                    None,
                    body.clone(),
                    status
                )
                .await["code"],
                code
            );
        }
    }
    for query in ["before=no", "before=-1", "limit=no", "limit=-1"] {
        assert_eq!(
            api.send("GET", &format!("/v1/audit?{query}"), None, Value::Null, 400)
                .await["code"],
            "invalid_input"
        );
    }
    let consent = api
        .send(
            "POST",
            &format!("{path}/consent"),
            None,
            json!({"text_version": "v1"}),
            201,
        )
        .await;
    assert!(consent["recorded_by"].is_null());
    assert!(
        api.store
            .audit(None, 500)
            .unwrap()
            .iter()
            .all(|e| e.user_id.is_none())
    );
}

#[tokio::test]
async fn clinic_permissions_require_sessions_even_during_setup() {
    let api = Api::new(true);
    let requests = [
        ("GET", "/v1/patients".to_owned(), Value::Null),
        ("POST", "/v1/patients".to_owned(), input()),
        ("GET", format!("/v1/patients/{MISSING}"), Value::Null),
        ("PUT", format!("/v1/patients/{MISSING}"), input()),
        (
            "GET",
            format!("/v1/patients/{MISSING}/consent"),
            Value::Null,
        ),
        (
            "POST",
            format!("/v1/patients/{MISSING}/consent"),
            json!({"text_version": "v1"}),
        ),
        (
            "DELETE",
            format!("/v1/patients/{MISSING}/consent"),
            Value::Null,
        ),
        ("GET", "/v1/audit".to_owned(), Value::Null),
    ];
    for (method, path, body) in &requests {
        assert_eq!(
            api.send(method, path, None, body.clone(), 401).await["code"],
            "unauthorized"
        );
    }
    let admin = api.setup().await;
    for (method, path, body) in &requests {
        api.send(method, path, None, body.clone(), 401).await;
    }
    for role in ["doctor", "assistant"] {
        let session = api.user(&admin, role).await;
        let session = Some(session.as_str());
        let patient = api
            .send("POST", "/v1/patients", session, input(), 201)
            .await;
        let path = format!("/v1/patients/{}", patient["id"].as_str().unwrap());
        api.send("GET", "/v1/patients", session, Value::Null, 200)
            .await;
        api.send("GET", &path, session, Value::Null, 200).await;
        api.send("PUT", &path, session, input(), 200).await;
        let path = format!("{path}/consent");
        api.send("GET", &path, session, Value::Null, 200).await;
        api.send("POST", &path, session, json!({"text_version": "v1"}), 201)
            .await;
        api.send("DELETE", &path, session, Value::Null, 204).await;
        assert_eq!(
            api.send("GET", "/v1/audit", session, Value::Null, 403)
                .await["code"],
            "forbidden"
        );
    }
}

#[tokio::test]
async fn clinic_workflow_exports_records_and_erases_running_and_finished_jobs() {
    let api = Api::new(true);
    let admin = api.setup().await;
    let doctor = api.user(&admin, "doctor").await;
    let assistant = api.user(&admin, "assistant").await;
    let login = Some(assistant.as_str());
    let (patient, session) = api.session(login).await;
    let patient_id = patient.rsplit('/').next().unwrap();
    let jobs = format!("{session}/jobs");
    let export = format!("{patient}/export");

    let large_media = vec![42; 512 * 1024];
    let shared_media = b"ortak sentetik medya";
    let file = api.files.put(&large_media[..]).unwrap();
    let shared = api.files.put(&shared_media[..]).unwrap();
    let media = |id: &str| json!({"file_id": id, "kind": "photo", "view": "front"});
    for item in [&file, &shared, &file] {
        api.send("POST", &format!("{session}/media"), login, media(item), 200)
            .await;
    }
    assert_eq!(
        api.send("GET", &session, login, Value::Null, 200).await["media"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    api.send(
        "POST",
        &format!("{session}/media"),
        login,
        json!({"file_id": file, "kind": "video"}),
        409,
    )
    .await;
    let (_, other_session) = api.session(login).await;
    api.send(
        "POST",
        &format!("{other_session}/media"),
        login,
        media(&shared),
        200,
    )
    .await;

    let work = json!({"quality": "fast"});
    assert_eq!(
        api.send("POST", &jobs, login, work.clone(), 403).await["code"],
        "forbidden"
    );
    let consent = format!("{patient}/consent");
    api.send("POST", &consent, login, json!({"text_version": "v1"}), 201)
        .await;
    let result = api.send("POST", &jobs, login, work.clone(), 202).await;
    let done = JobId(result["job_id"].as_str().unwrap().into());
    let fake = FakeRunner::spawn(api.queue.clone(), FakeConfig::instant());
    tokio::time::timeout(Duration::from_secs(5), async {
        while api.queue.status(&done).unwrap().state != JobState::Succeeded {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Sentetik iş tamamlanmalı.");
    fake.abort();

    let running = api.send("POST", &jobs, login, work.clone(), 202).await;
    let claimed = api.queue.try_claim().unwrap();
    assert_eq!(running["job_id"], claimed.job_id.0);
    api.send("DELETE", &consent, login, Value::Null, 204).await;
    api.send("POST", &jobs, login, work, 403).await;

    api.send("GET", &export, login, Value::Null, 403).await;
    api.send("DELETE", &patient, login, Value::Null, 403).await;
    let doc = openapi();
    let response = raw(call(
        &api.app,
        "GET",
        &export,
        &[(SESSION_HEADER, &doctor)],
        vec![],
    )
    .await)
    .await;
    assert_eq!(response.status, 200);
    assert_response(&doc, "exportPatient", &response);
    let mut archive = tar::Archive::new(&response.body[..]);
    let mut entries = BTreeMap::new();
    for entry in archive.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry.path().unwrap().to_str().unwrap().to_owned();
        let mut content = Vec::new();
        entry.read_to_end(&mut content).unwrap();
        assert!(entries.insert(path, content).is_none());
    }
    let records: PatientExport = serde_json::from_slice(&entries["records.json"]).unwrap();
    assert_schema(
        &doc,
        "PatientExport",
        &serde_json::to_value(&records).unwrap(),
    );
    assert_eq!(records.patient.id, patient_id);
    assert_eq!(records.patient.full_name, NAME);
    assert!(records.consents[0].withdrawn_at.is_some());
    assert_eq!(records.sessions[0].jobs.len(), 2);
    assert_eq!(records.jobs.len(), 2);
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[&format!("media/{file}")], large_media);
    assert_eq!(entries[&format!("media/{shared}")], shared_media);
    assert_eq!(
        entries[&format!("results/{}.glb", done.0)],
        &*api.queue.result_glb(&done).unwrap()
    );

    api.send("DELETE", &patient, Some(&doctor), Value::Null, 204)
        .await;
    assert!(claimed.cancel.is_stopped());
    assert_eq!(api.queue.status(&done), Err(QueueError::NotFound));
    assert_eq!(api.queue.status(&claimed.job_id), Err(QueueError::NotFound));
    assert!(matches!(api.files.read(&file), Err(StoreError::NotFound)));
    assert_eq!(api.files.read(&shared).unwrap(), shared_media);
    assert!(api.store.consents(patient_id).unwrap().is_empty());
    assert!(api.store.pending_cleanups().unwrap().is_empty());
    api.send("GET", &session, login, Value::Null, 404).await;
    api.send("GET", &export, Some(&doctor), Value::Null, 404)
        .await;

    api.send(
        "POST",
        "/v1/auth/login",
        None,
        json!({"username": "sentetik-deneme", "password": "hatali-sentetik-parola"}),
        401,
    )
    .await;
    let legacy = api
        .send(
            "POST",
            "/v1/jobs",
            Some(&doctor),
            serde_json::to_value(job_request()).unwrap(),
            202,
        )
        .await;
    let audit = api
        .send("GET", "/v1/audit", Some(&admin), Value::Null, 200)
        .await;
    let audit = audit.as_array().unwrap();
    for action in ["patient_exported", "patient_deleted"] {
        assert!(
            audit
                .iter()
                .any(|e| e["action"] == action && e["object_id"] == patient_id)
        );
    }
    assert!(audit.iter().any(|e| e["action"] == "login_failed"
        && e["object_id"].is_null()
        && e["user_id"].is_null()));
    assert!(
        audit
            .iter()
            .any(|e| e["action"] == "job_created" && e["object_id"] == legacy["job_id"])
    );
    api.store.verify_audit().unwrap();
}

#[tokio::test]
async fn interrupted_work_is_reconciled_and_queue_rejection_leaves_no_job_link() {
    let api = Api::new(false);
    let (patient, session) = api.session(None).await;
    let session_id = session.rsplit('/').next().unwrap();
    let file = api.files.put(&b"sentetik medya"[..]).unwrap();
    api.send(
        "POST",
        &format!("{session}/media"),
        None,
        json!({"file_id": file, "kind": "photo"}),
        200,
    )
    .await;
    api.send(
        "POST",
        &format!("{patient}/consent"),
        None,
        json!({"text_version": "v1"}),
        201,
    )
    .await;
    let mut pending = Vec::new();
    for _ in 0..32 {
        pending.push(api.queue.submit(job_request()).unwrap().job_id);
    }
    api.send(
        "POST",
        &format!("{session}/jobs"),
        None,
        json!({"quality": "fast"}),
        503,
    )
    .await;
    assert!(
        api.store
            .session(session_id)
            .unwrap()
            .unwrap()
            .jobs
            .is_empty()
    );

    api.store
        .modify_session(session_id, |session| {
            session.jobs.push(JobId(MISSING.into()));
            Ok::<_, StoreError>(())
        })
        .unwrap();
    api.state.recover_clinic().await;
    assert!(
        api.store
            .session(session_id)
            .unwrap()
            .unwrap()
            .jobs
            .is_empty()
    );

    api.queue.cancel_and_delete(&pending[0]).unwrap();
    let job = api
        .send(
            "POST",
            &format!("{session}/jobs"),
            None,
            json!({"quality": "fast"}),
            202,
        )
        .await;
    let id = JobId(job["job_id"].as_str().unwrap().into());
    assert!(
        api.store
            .delete_patient(patient.rsplit('/').next().unwrap())
            .unwrap()
    );
    assert!(api.queue.status(&id).is_ok());
    assert!(api.files.read(&file).is_ok());
    api.state.recover_clinic().await;
    assert_eq!(api.queue.status(&id), Err(QueueError::NotFound));
    assert!(matches!(api.files.read(&file), Err(StoreError::NotFound)));
    assert!(api.store.pending_cleanups().unwrap().is_empty());
}

#[tokio::test]
async fn clinic_routes_are_absent_without_a_store() {
    let (directory, service) = auth_service();
    for state in [
        AppState::new(Arc::new(MemoryJobQueue::new())),
        AppState::new(Arc::new(MemoryJobQueue::new())).with_auth(service),
    ] {
        let app = router(state);
        for path in [
            "/v1/patients".to_owned(),
            format!("/v1/patients/{MISSING}"),
            format!("/v1/patients/{MISSING}/consent"),
            "/v1/audit".to_owned(),
        ] {
            let response = raw(call(&app, "GET", &path, &[], vec![]).await).await;
            assert_eq!(response.status, 404);
        }
    }
    drop(directory);
}
