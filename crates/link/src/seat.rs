//! Etkin koltuk kimliği ve üst katmanın kullanıcı oturumu denetimi.

use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use axum::{
    body::{Body, Bytes},
    http::HeaderMap,
};
use hyper::body::{Body as HttpBody, Frame, SizeHint};
use tokio::sync::watch;

use crate::service::Shared;

/// Koltuk yüzeyine iletilen her isteğin uzantısında bulunan etkin cihaz kimliği.
///
/// Üretimde yalnız `naso-link` ekler; üst katman isteğin bu etkin koltuktan
/// geldiğine güvenebilir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatDevice {
    id: String,
}

impl SeatDevice {
    /// Doğrulanmış etkin koltuk kimliğini oluşturur.
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }

    /// Koltuğun kalıcı cihaz kimliğini verir.
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Koltuk yüklemesi için kullanıcı oturumu ve izin denetiminin sonucu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionVerdict {
    /// Cihaza bağlı oturum ve hasta yönetme izni geçerlidir.
    Allowed,
    /// Geçerli, bu cihaza bağlı kullanıcı oturumu yoktur.
    NoSession,
    /// Kullanıcının hasta yönetme izni yoktur.
    Forbidden,
}

/// Koltuk yükleme uçlarında cihaza bağlı kullanıcı oturumunu ve hasta yönetme
/// iznini üst katmanın doğrulamasını sağlar.
pub trait SessionGate: Send + Sync + 'static {
    /// Cihaz kimliği ve istek başlıkları üzerinden oturumu ve izni denetler.
    fn permit<'a>(
        &'a self,
        device_id: &'a str,
        headers: &'a HeaderMap,
    ) -> Pin<Box<dyn Future<Output = SessionVerdict> + Send + 'a>>;
}

/// Keşif ilanı ve koltuk Host denetiminin ortak ana makine etiketi.
pub(crate) fn host_label(server_id: &str) -> String {
    format!("nasoframe-{}", server_id.get(..8).unwrap_or(server_id))
}

/// Bir koltuğun aynı anda açık tutabileceği toplam istek sayısı.
pub(crate) const MAX_SEAT_REQUESTS: usize = 12;
/// Toplam bütçe içindeki eşzamanlı olay akışı sınırı.
pub(crate) const MAX_SEAT_STREAMS: usize = 4;

/// Bir koltuğun açık yanıt sayaçları; `Shared::budgets` kilidiyle korunur.
#[derive(Default)]
pub(crate) struct Budget {
    requests: usize,
    streams: usize,
}

/// Yanıt tamamlandığında veya düştüğünde koltuk bütçesini serbest bırakır.
pub(crate) struct RequestPermit {
    shared: Arc<Shared>,
    id: String,
    stream: bool,
}

impl Shared {
    /// Koltuğun toplam ve olay akışı bütçesinden birlikte izin alır.
    pub(crate) fn acquire_seat_request(
        self: &Arc<Self>,
        id: &str,
        stream: bool,
    ) -> Option<RequestPermit> {
        let mut budgets = self
            .budgets
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let budget = budgets.entry(id.to_owned()).or_default();
        if budget.requests >= MAX_SEAT_REQUESTS || (stream && budget.streams >= MAX_SEAT_STREAMS) {
            return None;
        }
        budget.requests += 1;
        if stream {
            budget.streams += 1;
        }
        Some(RequestPermit {
            shared: self.clone(),
            id: id.to_owned(),
            stream,
        })
    }
}

impl Drop for RequestPermit {
    fn drop(&mut self) {
        let mut budgets = self
            .shared
            .budgets
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(budget) = budgets.get_mut(&self.id) {
            budget.requests -= 1;
            if self.stream {
                budget.streams -= 1;
            }
            if budget.requests == 0 {
                budgets.remove(&self.id);
            }
        }
    }
}

/// İptal veya süre dolumunda açık yanıtı keser ve bütçe iznini bırakır.
/// Belirteç hemen geçersizleşir; kısa süren uçuştaki işlemler tamamlanabilir.
pub(crate) struct CancelBody {
    inner: Body,
    cancel: Pin<Box<dyn Future<Output = ()> + Send>>,
    permit: Option<RequestPermit>,
    done: bool,
}

impl CancelBody {
    /// Alıcıyı sahiplenen bekleyici kurar; kendine referans içermez.
    pub(crate) fn new(inner: Body, rx: watch::Receiver<bool>, permit: RequestPermit) -> Self {
        let cancel = Box::pin(async move {
            let mut rx = rx;
            loop {
                if *rx.borrow() {
                    return;
                }
                if rx.changed().await.is_err() {
                    return;
                }
            }
        });
        Self {
            inner,
            cancel,
            permit: Some(permit),
            done: false,
        }
    }

    fn finish(&mut self) {
        self.done = true;
        self.inner = Body::empty();
        drop(self.permit.take());
    }
}

impl HttpBody for CancelBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.done {
            return Poll::Ready(None);
        }
        if self.cancel.as_mut().poll(cx).is_ready() {
            self.finish();
            return Poll::Ready(Some(Err(axum::Error::new("cihaz iptal edildi"))));
        }
        let frame = Pin::new(&mut self.inner).poll_frame(cx);
        if matches!(frame, Poll::Ready(None | Some(Err(_)))) || self.inner.is_end_stream() {
            self.finish();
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
