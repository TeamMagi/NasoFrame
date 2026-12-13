//! Klinik deposu için yalnız sentetik veri kullanan bütünleşme testleri.
use naso_contracts::{
    AuditAction, AuditObject, AuditOutcome, Consent, JobId, MediaInput, MediaKind,
    PATIENT_SCHEMA_VERSION, Patient, Session,
};
use naso_store::{ClinicStore, StoreError};

const P: &str = "11111111111111111111111111111111";
const Q: &str = "22222222222222222222222222222222";
const S: &str = "33333333333333333333333333333333";
const T: &str = "44444444444444444444444444444444";
const F: &str = "55555555555555555555555555555555";
const G: &str = "66666666666666666666666666666666";
const J: &str = "77777777777777777777777777777777";
const KEY: [u8; 32] = [42; 32];

fn patient(id: &str) -> Patient {
    Patient {
        schema_version: PATIENT_SCHEMA_VERSION,
        id: id.into(),
        full_name: "Sentetik Hasta Benzersiz Ad".into(),
        file_number: Some("SENTETIK-DOSYA-123".into()),
        birth_year: Some(2000),
        created_at: 100,
    }
}
fn consent(id: &str, patient_id: &str) -> Consent {
    Consent {
        schema_version: PATIENT_SCHEMA_VERSION,
        id: id.into(),
        patient_id: patient_id.into(),
        text_version: "sentetik-v1".into(),
        granted_at: 101,
        recorded_by: None,
        withdrawn_at: None,
    }
}
fn session(id: &str, patient_id: &str, files: &[&str]) -> Session {
    Session {
        schema_version: PATIENT_SCHEMA_VERSION,
        id: id.into(),
        patient_id: patient_id.into(),
        created_at: 102,
        label: Some("Sentetik seans".into()),
        media: files
            .iter()
            .map(|id| MediaInput {
                file_id: (*id).into(),
                kind: MediaKind::Photo,
                view: None,
            })
            .collect(),
        jobs: vec![JobId(J.into())],
    }
}

#[test]
fn patient_crud_reopen_key_lock_and_encryption() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(store.patients().unwrap().is_empty());
    assert!(store.patient(P).unwrap().is_none());
    assert!(matches!(
        store.update_patient(&patient(P)),
        Err(StoreError::NotFound)
    ));
    let mut p = patient(P);
    store.insert_patient(&p).unwrap();
    assert!(store.insert_patient(&p).is_err());
    assert_eq!(store.patient(P).unwrap(), Some(p.clone()));
    p.birth_year = Some(1999);
    store.update_patient(&p).unwrap();
    assert_eq!(store.patients().unwrap(), vec![p.clone()]);
    assert!(matches!(
        ClinicStore::open_with_key(dir.path(), &KEY),
        Err(StoreError::InUse)
    ));
    drop(store);
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_file() {
            let bytes = std::fs::read(entry.path()).unwrap();
            for text in [&p.full_name, p.file_number.as_ref().unwrap()] {
                assert!(
                    !bytes
                        .windows(text.len())
                        .any(|window| window == text.as_bytes())
                );
            }
        }
    }
    assert!(matches!(
        ClinicStore::open_with_key(dir.path(), &[43; 32]),
        Err(StoreError::Authentication)
    ));
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    assert_eq!(store.patient(P).unwrap(), Some(p));
    assert!(store.delete_patient(P).unwrap());
    assert!(!store.delete_patient(P).unwrap());
    assert!(store.patient(P).unwrap().is_none());
}

#[test]
fn consents_require_patient_and_withdraw_every_active_record() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    assert!(matches!(
        store.add_consent(&consent(S, P)),
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store.insert_session(&session(S, P, &[])),
        Err(StoreError::NotFound)
    ));
    store.insert_patient(&patient(P)).unwrap();
    assert!(!store.has_active_consent(P).unwrap());
    store.add_consent(&consent(S, P)).unwrap();
    store.add_consent(&consent(T, P)).unwrap();
    assert!(store.has_active_consent(P).unwrap());
    assert!(store.withdraw_consent(P, 200).unwrap());
    assert!(!store.withdraw_consent(P, 201).unwrap());
    assert!(!store.has_active_consent(P).unwrap());
    let records = store.consents(P).unwrap();
    assert_eq!(records.len(), 2);
    assert!(records.iter().all(|c| c.withdrawn_at == Some(200)));
    drop(store);
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    assert_eq!(store.consents(P).unwrap(), records);
}

#[test]
fn session_modifications_are_atomic_and_identity_is_immutable() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    store.insert_patient(&patient(P)).unwrap();
    let original = session(S, P, &[F]);
    store.insert_session(&original).unwrap();
    let result: Result<(), StoreError> = store.modify_session(S, |s| {
        s.label = Some("geri alinacak".into());
        Err(StoreError::InvalidRecord)
    });
    assert!(result.is_err());
    assert_eq!(store.session(S).unwrap(), Some(original.clone()));
    for field in 0..4 {
        let result: Result<(), StoreError> = store.modify_session(S, |s| {
            match field {
                0 => s.id = T.into(),
                1 => s.patient_id = Q.into(),
                2 => s.created_at += 1,
                _ => s.media.resize(65, s.media[0].clone()),
            }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(store.session(S).unwrap(), Some(original.clone()));
    }
    let result: Result<usize, StoreError> = store.modify_session(S, |s| {
        s.label = Some("Yeni sentetik etiket".into());
        Ok(s.media.len())
    });
    assert_eq!(result.unwrap(), 1);
    assert_eq!(
        store.sessions(P).unwrap()[0].label.as_deref(),
        Some("Yeni sentetik etiket")
    );
    let missing: Result<(), StoreError> = store.modify_session(T, |_| Ok(()));
    assert!(matches!(missing, Err(StoreError::NotFound)));
}

#[test]
fn deletion_persists_cleanup_and_preserves_shared_media_and_audit() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    store.insert_patient(&patient(P)).unwrap();
    store.insert_patient(&patient(Q)).unwrap();
    store.add_consent(&consent(S, P)).unwrap();
    store.insert_session(&session(S, P, &[F, G, G])).unwrap();
    let mut shared = session(T, Q, &[F]);
    shared.jobs.clear();
    store.insert_session(&shared).unwrap();
    store
        .append_audit(
            110,
            None,
            AuditAction::PatientCreated,
            Some((AuditObject::Patient, P)),
            AuditOutcome::Success,
        )
        .unwrap();
    assert!(store.delete_patient(P).unwrap());
    assert!(store.consents(P).unwrap().is_empty());
    assert!(store.sessions(P).unwrap().is_empty());
    assert_eq!(store.session(T).unwrap(), Some(shared));
    assert_eq!(store.audit(None, 500).unwrap().len(), 1);
    drop(store);
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    let pending = store.pending_cleanups().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, P);
    assert_eq!(pending[0].files, vec![G.to_owned()]);
    assert_eq!(pending[0].jobs, vec![JobId(J.into())]);
    let mut reserved = session("88888888888888888888888888888888", Q, &[G]);
    reserved.jobs.clear();
    assert!(store.insert_session(&reserved).is_err());
    let result: Result<(), StoreError> = store.modify_session(T, |session| {
        session.media.push(MediaInput {
            file_id: G.into(),
            kind: MediaKind::Photo,
            view: None,
        });
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(store.session(T).unwrap().unwrap().media.len(), 1);
    assert!(store.finish_cleanup(P).unwrap());
    assert!(!store.finish_cleanup(P).unwrap());
    assert!(store.pending_cleanups().unwrap().is_empty());
    store.verify_audit().unwrap();
}

#[test]
fn audit_pagination_and_reopen_preserve_chain() {
    let dir = tempfile::tempdir().unwrap();
    let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
    store.verify_audit().unwrap();
    for at in 1..=4 {
        let entry = store
            .append_audit(at, Some(P), AuditAction::Login, None, AuditOutcome::Success)
            .unwrap();
        assert_eq!(entry.seq, at as u64);
    }
    assert_eq!(
        store
            .audit(None, 2)
            .unwrap()
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>(),
        vec![4, 3]
    );
    assert_eq!(
        store
            .audit(Some(3), 500)
            .unwrap()
            .iter()
            .map(|e| e.seq)
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    assert!(store.audit(None, 0).unwrap().is_empty());
    drop(store);
    ClinicStore::open_with_key(dir.path(), &KEY)
        .unwrap()
        .verify_audit()
        .unwrap();
}

#[test]
fn audit_detects_row_changes_middle_tail_and_insertion() {
    // İkinci alan: kurcalama zincirin sonundaysa ekleme de reddedilir.
    for (sql, blocks_append) in [
        (
            "UPDATE audit SET payload=zeroblob(length(payload)) WHERE seq=2",
            false,
        ),
        ("DELETE FROM audit WHERE seq=2", false),
        ("DELETE FROM audit WHERE seq=3", true),
        ("DELETE FROM audit", true),
        (
            "INSERT INTO audit(seq,payload) SELECT 4,payload FROM audit WHERE seq=3",
            true,
        ),
        (
            "UPDATE audit SET payload=(SELECT payload FROM audit WHERE seq=1) WHERE seq=2",
            false,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let store = ClinicStore::open_with_key(dir.path(), &KEY).unwrap();
        for at in 1..=3 {
            store
                .append_audit(
                    at,
                    None,
                    AuditAction::LoginFailed,
                    None,
                    AuditOutcome::Failed,
                )
                .unwrap();
        }
        store.verify_audit().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("clinic.sqlite3")).unwrap();
        conn.execute_batch(sql).unwrap();
        assert!(
            store.verify_audit().is_err(),
            "mutation escaped verification: {sql}"
        );
        assert!(store.audit(None, 500).is_err());
        assert_eq!(
            store
                .append_audit(4, None, AuditAction::Login, None, AuditOutcome::Success)
                .is_err(),
            blocks_append,
            "{sql}"
        );
        // Ortadaki kurcalama yeni girdi eklendikten sonra da yakalanır.
        assert!(store.verify_audit().is_err(), "{sql}");
    }
}
