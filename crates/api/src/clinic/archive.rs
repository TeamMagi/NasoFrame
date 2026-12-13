use std::{
    collections::BTreeSet,
    io::{self, BufWriter, Read, Write},
    time::Duration,
};

use axum::{
    Extension,
    body::{Body, Bytes},
    extract::{Path, State, rejection::PathRejection},
    http::header,
    response::{IntoResponse, Response},
};
use naso_contracts::{
    AuditAction, AuditObject, JobId, JobState, PATIENT_SCHEMA_VERSION, PatientExport,
};
use naso_queue::{JobQueue, QueueError};
use tar::{Builder, Header};
use tokio::{runtime::Handle, sync::mpsc};
use tokio_stream::wrappers::ReceiverStream;

use super::{Clinic, blocking, clinic, find, id, internal, record};
use crate::{AppState, access::Actor, error::ApiError};

const CHUNK_BYTES: usize = 64 * 1024;

struct Archive {
    records: Vec<u8>,
    media: Vec<(String, u64)>,
    results: Vec<JobId>,
}

impl Archive {
    fn prepare(clinic: &Clinic, queue: &dyn JobQueue, id: &str) -> Result<Self, ApiError> {
        let patient = find(&clinic.store, id)?;
        let consents = clinic.store.consents(id)?;
        let sessions = clinic.store.sessions(id)?;
        let media = sessions
            .iter()
            .flat_map(|session| session.media.iter().map(|media| &media.file_id))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|id| Ok((id.clone(), clinic.files.size(id)?)))
            .collect::<Result<Vec<_>, ApiError>>()?;
        let mut jobs = Vec::new();
        let mut results = Vec::new();
        for id in sessions
            .iter()
            .flat_map(|session| session.jobs.iter().map(|job| &job.0))
            .collect::<BTreeSet<_>>()
        {
            let id = JobId(id.clone());
            match queue.status(&id) {
                Ok(status) => {
                    if status.state == JobState::Succeeded {
                        results.push(id);
                    }
                    jobs.push(status);
                }
                Err(QueueError::NotFound) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let records = serde_json::to_vec(&PatientExport {
            schema_version: PATIENT_SCHEMA_VERSION,
            patient,
            consents,
            sessions,
            jobs,
        })
        .map_err(|_| internal())?;
        Ok(Self {
            records,
            media,
            results,
        })
    }

    fn write(self, clinic: &Clinic, queue: &dyn JobQueue, sink: impl Write) -> io::Result<()> {
        let mut tar = Builder::new(BufWriter::with_capacity(CHUNK_BYTES, sink));
        append(
            &mut tar,
            "records.json",
            self.records.len() as u64,
            &self.records[..],
        )?;
        for (id, size) in self.media {
            let reader = clinic.files.open_reader(&id).map_err(io::Error::other)?;
            append(&mut tar, &format!("media/{id}"), size, reader)?;
        }
        for id in self.results {
            let bytes = queue.result_glb(&id).map_err(io::Error::other)?;
            append(
                &mut tar,
                &format!("results/{}.glb", id.0),
                bytes.len() as u64,
                &bytes[..],
            )?;
        }
        tar.into_inner()?.flush()
    }
}

fn append(
    tar: &mut Builder<impl Write>,
    path: &str,
    size: u64,
    contents: impl Read,
) -> io::Result<()> {
    let mut header = Header::new_ustar();
    header.set_mode(0o600);
    header.set_size(size);
    tar.append_data(&mut header, path, contents)
}

struct ArchiveWriter {
    chunks: mpsc::Sender<io::Result<Bytes>>,
    runtime: Handle,
}

impl ArchiveWriter {
    fn send(&self, chunk: io::Result<Bytes>) -> io::Result<()> {
        // İstemci okumayı bırakırsa imha ve diğer klinik işlemleri kilitli kalmaz.
        self.runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(30), self.chunks.send(chunk))
                .await
                .map_err(|_| io::ErrorKind::TimedOut)?
                .map_err(|_| io::ErrorKind::BrokenPipe.into())
        })
    }
}

impl Write for ArchiveWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = bytes.len().min(CHUNK_BYTES);
        if size != 0 {
            self.send(Ok(Bytes::copy_from_slice(&bytes[..size])))?;
        }
        Ok(size)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) async fn export(
    State(state): State<AppState>,
    Extension(actor): Extension<Actor>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Response, ApiError> {
    let id = id(path)?;
    let clinic = clinic(&state)?;
    let guard = clinic.operations.clone().lock_owned().await;
    let archive = {
        let clinic = clinic.clone();
        let queue = state.queue.clone();
        blocking(move || {
            let archive = Archive::prepare(&clinic, queue.as_ref(), &id)?;
            record(
                &clinic.store,
                &actor,
                AuditAction::PatientExported,
                Some((AuditObject::Patient, &id)),
            )?;
            Ok(archive)
        })
        .await?
    };
    let (sender, receiver) = mpsc::channel(4);
    let mut writer = ArchiveWriter {
        chunks: sender,
        runtime: Handle::current(),
    };
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        if let Err(error) = archive.write(&clinic, state.queue.as_ref(), &mut writer)
            && error.kind() != io::ErrorKind::BrokenPipe
        {
            let _ = writer.send(Err(io::Error::other("Hasta arşivi tamamlanamadı.")));
        }
    });
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-tar"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=nasoframe-patient.tar",
            ),
        ],
        Body::from_stream(ReceiverStream::new(receiver)),
    )
        .into_response())
}
