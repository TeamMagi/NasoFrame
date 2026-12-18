//! Diğer yerel yönlendiriciler için ortak kabuk korumaları ve sunucu yardımcısı.

use std::{future::Future, sync::Arc};

use axum::{
    Router,
    middleware::{from_fn, from_fn_with_state, map_response},
};

use crate::{
    auth::{SessionToken, require_token},
    routes::common_headers,
    security::{SecurityPolicy, access_log, cors_layer_with, guard},
    server::ensure_loopback,
};

/// Durumu tamamlanmış yönlendiriciyi yerel API'nin bütün kabuk korumalarıyla sarar.
/// CORS ön kontrolleri belirteç istemez; oturum ve yükleme başlıklarına izin verilir.
pub fn protect_local(router: Router, policy: SecurityPolicy, token: SessionToken) -> Router {
    let cors = cors_layer_with(&policy, true, true, true, true);
    router
        .layer(from_fn_with_state(token, require_token))
        .layer(cors)
        .layer(from_fn_with_state(Arc::new(policy), guard))
        .layer(from_fn(access_log))
        .layer(map_response(common_headers))
}

/// Yerel statik sayfaları Host/Origin denetimi, erişim günlüğü ve ortak başlıklarla sarar.
/// Belirteç denetimi veya CORS katmanı eklemez.
pub fn guard_local(router: Router, policy: SecurityPolicy) -> Router {
    router
        .layer(from_fn_with_state(Arc::new(policy), guard))
        .layer(from_fn(access_log))
        .layer(map_response(common_headers))
}

/// Yönlendiriciyi loopback dinleyicide sunar; kapanışta açık bağlantıların bitmesini bekler.
/// Dinleyici loopback değilse `InvalidInput` hatası verir; korumalar ayrıca eklenmelidir.
pub async fn serve_router<F>(
    listener: tokio::net::TcpListener,
    router: Router,
    shutdown: F,
) -> std::io::Result<()>
where
    F: Future<Output = ()> + Send + 'static,
{
    ensure_loopback(listener.local_addr()?)?;
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown)
        .await
}
