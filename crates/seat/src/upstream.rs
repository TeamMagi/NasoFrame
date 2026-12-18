//! Ana bilgisayara sabitlenmiş TLS ile akış halinde istek iletimi.

use std::{
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use axum::{
    body::{Body, Bytes},
    http::{HeaderValue, Request, Response, StatusCode, header},
};
use hyper::{
    body::{Body as HttpBody, Frame, Incoming, SizeHint},
    client::conn::http1,
};
use hyper_util::rt::TokioIo;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::{
    SeatError, SeatStatus, Target, Upstream, UpstreamError, UpstreamFuture, app::Shared, connect,
};

/// Kayıttaki kimlikten başka bir TLS kimliğine güvenmeyen iletici.
pub(crate) struct PinnedUpstream {
    /// Eşleştirme kaydı ve durum makinesi.
    pub(crate) shared: Arc<Shared>,
}

impl Upstream for PinnedUpstream {
    fn send(&self, request: Request<Body>) -> UpstreamFuture {
        let shared = self.shared.clone();
        Box::pin(send(shared, request))
    }
}

fn gate(status: SeatStatus) -> Result<(), UpstreamError> {
    match status {
        SeatStatus::Unpaired | SeatStatus::Revoked => Err(UpstreamError::Revoked),
        SeatStatus::Pending => Err(UpstreamError::Pending),
        SeatStatus::IdentityChanged => Err(UpstreamError::IdentityChanged),
        SeatStatus::VersionMismatch => Err(UpstreamError::VersionMismatch),
        SeatStatus::Connected | SeatStatus::Unreachable => Ok(()),
    }
}

async fn send(
    shared: Arc<Shared>,
    mut request: Request<Body>,
) -> Result<Response<Body>, UpstreamError> {
    let record = {
        let current = shared.record_guard();
        gate(*shared.status.borrow())?;
        current.clone().ok_or(UpstreamError::Revoked)?
    };
    let (stream, address) = match connect(&Target::from_record(&record), shared.timeouts).await {
        Ok(connected) => connected,
        Err(SeatError::IdentityChanged) => {
            shared.update_status(&record, SeatStatus::IdentityChanged, None);
            return Err(UpstreamError::IdentityChanged);
        }
        Err(_) => {
            shared.update_status(
                &record,
                SeatStatus::Unreachable,
                Some(SeatStatus::Connected),
            );
            return Err(UpstreamError::Unreachable);
        }
    };
    shared.note_address(&record, address);
    let host = record.server_id.get(..8).ok_or(UpstreamError::Protocol)?;
    let host = HeaderValue::from_str(&format!("nasoframe-{host}.local"))
        .map_err(|_| UpstreamError::Protocol)?;
    let bearer = Zeroizing::new(format!("Bearer {}", record.token()));
    let mut authorization = HeaderValue::from_str(&bearer).map_err(|_| UpstreamError::Protocol)?;
    authorization.set_sensitive(true);
    request.headers_mut().insert(header::HOST, host);
    request
        .headers_mut()
        .insert(header::AUTHORIZATION, authorization);
    request
        .headers_mut()
        .insert(header::CONNECTION, HeaderValue::from_static("close"));

    // Süre sınırı başlıklarda biter; gövde ve SSE için toplam süre sınırı yoktur.
    let result = tokio::time::timeout(shared.timeouts.request, async move {
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| UpstreamError::Protocol)?;
        let task = ConnectionTask(tokio::spawn(async move {
            let _ = connection.await;
        }));
        let response = sender
            .send_request(request)
            .await
            .map_err(|_| UpstreamError::Unreachable)?;
        Ok::<_, UpstreamError>((response, task))
    })
    .await;
    let (response, task) = match result {
        Ok(Ok(response)) => response,
        Ok(Err(error)) => {
            shared.update_status(
                &record,
                SeatStatus::Unreachable,
                Some(SeatStatus::Connected),
            );
            return Err(error);
        }
        Err(_) => {
            shared.update_status(
                &record,
                SeatStatus::Unreachable,
                Some(SeatStatus::Connected),
            );
            return Err(UpstreamError::Timeout);
        }
    };
    if response.status() == StatusCode::UNAUTHORIZED
        && response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .is_some_and(|value| value.as_bytes() == b"Bearer")
    {
        shared.update_status(&record, SeatStatus::Revoked, None);
        return Err(UpstreamError::Revoked);
    }
    shared.update_status(
        &record,
        SeatStatus::Connected,
        Some(SeatStatus::Unreachable),
    );
    let (parts, inner) = response.into_parts();
    Ok(Response::from_parts(
        parts,
        Body::new(ConnBody { inner, task }),
    ))
}

// İstek geleceği iptal edildiğinde veya yanıt gövdesi bırakıldığında soket kapanır.
struct ConnectionTask(JoinHandle<()>);

impl Drop for ConnectionTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct ConnBody {
    inner: Incoming,
    task: ConnectionTask,
}

impl HttpBody for ConnBody {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let frame = Pin::new(&mut self.inner).poll_frame(cx);
        if matches!(frame, Poll::Ready(None | Some(Err(_)))) || self.inner.is_end_stream() {
            self.task.0.abort();
        }
        frame
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}
