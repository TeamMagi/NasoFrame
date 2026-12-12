use std::{
    convert::Infallible,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::response::{
    IntoResponse, Response, Sse,
    sse::{Event, KeepAlive},
};
use naso_contracts::{JOB_SCHEMA_VERSION, JobId, JobState, JobStatusResponse, ProgressEvent};
use naso_queue::{JobQueue, Subscription};
use tokio::sync::{broadcast::error::RecvError, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::routes::queue_call;

type EventSender = mpsc::Sender<Result<Event, Infallible>>;

/// İşin artık ilerleme üretmeyecek durumda olup olmadığını bildirir.
pub(crate) fn terminal(state: JobState) -> bool {
    matches!(
        state,
        JobState::Succeeded | JobState::Failed | JobState::Cancelled
    )
}

/// Aboneliği sınırlı tamponlu, canlılık yorumları içeren SSE yanıtına dönüştürür.
pub(crate) fn response(
    queue: Arc<dyn JobQueue>,
    job_id: JobId,
    subscription: Subscription,
) -> Response {
    let (tx, rx) = mpsc::channel(16);
    tokio::spawn(pump(queue, job_id, subscription, tx));
    Sse::new(ReceiverStream::new(rx))
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("canlı"),
        )
        .into_response()
}

async fn pump(
    queue: Arc<dyn JobQueue>,
    job_id: JobId,
    subscription: Subscription,
    tx: EventSender,
) {
    let mut next_id = 1_u64;
    let finished = terminal(subscription.snapshot.state);
    if !send_event(&tx, subscription.snapshot, &mut next_id).await || finished {
        return;
    }
    let Some(mut updates) = subscription.updates else {
        return;
    };
    loop {
        let update = tokio::select! {
            biased;
            _ = tx.closed() => return,
            update = updates.recv() => update,
        };
        let event = match update {
            Ok(event) => event,
            Err(RecvError::Lagged(_)) => {
                // Kaçan olaylar yerine yeniden abone olunur: kuyruk anlık görüntüyü ve yeni
                // alıcıyı aynı kilit altında verdiği için araya giren olay yinelenmez veya
                // geri gitmez.
                let id = job_id.clone();
                let Ok(fresh) =
                    queue_call(Arc::clone(&queue), move |queue| queue.subscribe(&id)).await
                else {
                    return;
                };
                let done = terminal(fresh.snapshot.state);
                if !send_event(&tx, fresh.snapshot, &mut next_id).await || done {
                    return;
                }
                let Some(next_updates) = fresh.updates else {
                    return;
                };
                updates = next_updates;
                continue;
            }
            Err(RecvError::Closed) => {
                // Son olay kaybolmuşsa da istemciye en güncel durum iletilir.
                if let Ok(status) = queue_call(queue, move |queue| queue.status(&job_id)).await {
                    let _ = send_event(&tx, snapshot(status), &mut next_id).await;
                }
                return;
            }
        };
        let finished = terminal(event.state);
        if !send_event(&tx, event, &mut next_id).await || finished {
            return;
        }
    }
}

async fn send_event(tx: &EventSender, progress: ProgressEvent, next_id: &mut u64) -> bool {
    let Ok(event) = Event::default().id(next_id.to_string()).json_data(progress) else {
        return false;
    };
    if tx.send(Ok(event)).await.is_err() {
        return false;
    }
    let Some(incremented) = next_id.checked_add(1) else {
        return false;
    };
    *next_id = incremented;
    true
}

fn snapshot(status: JobStatusResponse) -> ProgressEvent {
    let at_unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    ProgressEvent {
        schema_version: JOB_SCHEMA_VERSION,
        job_id: status.job_id,
        state: status.state,
        stage: status.stage,
        stage_progress: status.stage_progress,
        message: None,
        error: status.error,
        at_unix_ms,
    }
}
