//! `/v1/auth/*` ve `/v1/users*` uçları (ADR 0016).
//!
//! İstek tipleri parola ve kod taşıdığından `Debug` türetmez. Bütün yanıtlar ortak
//! `Cache-Control: no-store` başlığını alır.

use std::sync::Arc;

use axum::{
    Extension, Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::PathRejection},
    http::{HeaderMap, StatusCode},
    routing::{MethodRouter, get, patch, post},
};
use naso_auth::{AuthError, Permission, Role, User};
use naso_contracts::{AuditAction, AuditObject, AuditOutcome, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::{
    access::{Access, Accounts, Actor, DeviceContext, Session, gate, session_token},
    clinic::{Clinic, audit_event},
    error::{ApiError, ApiJson},
};

/// Kimlik ve kullanıcı uçlarında istek gövdesi üst sınırı: 16 KiB.
pub const MAX_AUTH_BODY_BYTES: usize = 16 * 1024;

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(accounts: &Accounts) -> Router<S> {
    let session = |route: MethodRouter<Accounts>| -> MethodRouter<Accounts> {
        gate(route, accounts, Access::Session)
    };
    let manage = |route: MethodRouter<Accounts>| -> MethodRouter<Accounts> {
        gate(route, accounts, Access::Permission(Permission::ManageUsers))
    };
    Router::new()
        .route("/v1/auth/status", get(status))
        .route("/v1/auth/setup", post(setup))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/logout", session(post(logout)))
        .route("/v1/auth/me", session(get(me)))
        .route("/v1/auth/password", session(post(change_password)))
        .route("/v1/auth/totp/begin", session(post(begin_totp)))
        .route("/v1/auth/totp/confirm", session(post(confirm_totp)))
        .route("/v1/auth/totp/disable", session(post(disable_totp)))
        .route("/v1/users", manage(get(list_users).post(create_user)))
        .route(
            "/v1/users/{id}",
            manage(patch(update_user).delete(delete_user)),
        )
        .route("/v1/users/{id}/password", manage(post(reset_password)))
        .route("/v1/users/{id}/totp/reset", manage(post(reset_totp)))
        .route_layer(DefaultBodyLimit::max(MAX_AUTH_BODY_BYTES))
        .with_state(accounts.clone())
}

#[derive(Serialize)]
struct UserInfo {
    id: String,
    username: String,
    display_name: String,
    role: &'static str,
    totp_enabled: bool,
    disabled: bool,
}

impl From<User> for UserInfo {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            username: user.username,
            display_name: user.display_name,
            role: user.role.as_str(),
            totp_enabled: user.totp_enabled,
            disabled: user.disabled,
        }
    }
}

#[derive(Serialize)]
struct AuthStatus {
    setup_required: bool,
    user: Option<UserInfo>,
}

#[derive(Serialize)]
struct LoginResponse {
    session: String,
    user: UserInfo,
}

#[derive(Serialize)]
struct TotpSetupResponse {
    secret: String,
    uri: String,
}

#[derive(Serialize)]
struct RecoveryCodes {
    recovery_codes: Vec<String>,
}

#[derive(Deserialize)]
struct SetupRequest {
    username: String,
    display_name: String,
    password: String,
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
    code: Option<String>,
}

#[derive(Deserialize)]
struct PasswordChangeRequest {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct TotpBeginRequest {
    password: String,
}

#[derive(Deserialize)]
struct TotpConfirmRequest {
    code: String,
}

#[derive(Deserialize)]
struct TotpDisableRequest {
    password: String,
    code: String,
}

#[derive(Deserialize)]
struct CreateUserRequest {
    username: String,
    display_name: String,
    role: String,
    password: String,
}

#[derive(Deserialize)]
struct UpdateUserRequest {
    role: Option<String>,
    disabled: Option<bool>,
}

#[derive(Deserialize)]
struct PasswordResetRequest {
    new_password: String,
}

type UserPath = Result<Path<String>, PathRejection>;
type Audit = Extension<Option<Arc<Clinic>>>;

async fn user_event(
    clinic: Option<&Arc<Clinic>>,
    actor: Actor,
    action: AuditAction,
    user_id: String,
) -> Result<(), ApiError> {
    audit_event(
        clinic,
        actor,
        action,
        Some((AuditObject::User, user_id)),
        AuditOutcome::Success,
    )
    .await
}

fn role(value: &str) -> Result<Role, AuthError> {
    Role::parse(value).ok_or(AuthError::InvalidInput)
}

// Oturum geçitten geçmişken ya da girişte "yetkisiz", verilen bilginin yanlış olduğunu söyler.
fn credentials(error: AuthError, message: &'static str) -> ApiError {
    match error {
        AuthError::Unauthorized => ApiError::unauthorized(ErrorCode::Unauthorized, message),
        error => error.into(),
    }
}

const WRONG_PROOF: &str = "Parola ya da doğrulama kodu hatalı.";

async fn status(
    State(accounts): State<Accounts>,
    DeviceContext(device): DeviceContext,
    headers: HeaderMap,
) -> Result<Json<AuthStatus>, ApiError> {
    let session = session_token(&headers);
    let status = accounts
        .call(move |service| {
            let setup_required = service.is_setup_mode()?;
            let user = match session.map(|session| {
                service.session_matches_device(&session, device.as_deref())?;
                service.resolve(&session)
            }) {
                Some(Ok(user)) => Some(user.into()),
                None | Some(Err(AuthError::Unauthorized)) => None,
                Some(Err(error)) => return Err(error),
            };
            Ok(AuthStatus {
                setup_required,
                user,
            })
        })
        .await?;
    Ok(Json(status))
}

async fn setup(
    State(accounts): State<Accounts>,
    Extension(clinic): Audit,
    ApiJson(body): ApiJson<SetupRequest>,
) -> Result<(StatusCode, Json<UserInfo>), ApiError> {
    let user = accounts
        .call(move |service| {
            // Kurulum bittiyse parola özeti hesaplanmadan reddedilir; asıl denetim atomiktir.
            if !service.is_setup_mode()? {
                return Err(AuthError::Conflict);
            }
            service.setup(&body.username, &body.display_name, &body.password)
        })
        .await?;
    user_event(
        clinic.as_ref(),
        Actor::default(),
        AuditAction::UserCreated,
        user.id.clone(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

async fn login(
    State(accounts): State<Accounts>,
    DeviceContext(device): DeviceContext,
    Extension(clinic): Audit,
    ApiJson(body): ApiJson<LoginRequest>,
) -> Result<Json<LoginResponse>, ApiError> {
    let response = accounts
        .call(move |service| {
            let session = service.login_for_device(
                &body.username,
                &body.password,
                body.code.as_deref(),
                device.as_deref(),
            )?;
            let user = service.resolve(session.expose())?;
            Ok(LoginResponse {
                session: session.expose().to_owned(),
                user: user.into(),
            })
        })
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            let outcome = match error {
                AuthError::Crypto | AuthError::Store(_) => AuditOutcome::Failed,
                _ => AuditOutcome::Denied,
            };
            audit_event(
                clinic.as_ref(),
                Actor::default(),
                AuditAction::LoginFailed,
                None,
                outcome,
            )
            .await?;
            return Err(credentials(
                error,
                "Kullanıcı adı, parola ya da doğrulama kodu hatalı.",
            ));
        }
    };
    if let Err(error) = user_event(
        clinic.as_ref(),
        Actor(Some(response.user.id.clone())),
        AuditAction::Login,
        response.user.id.clone(),
    )
    .await
    {
        accounts
            .call(move |service| {
                service.logout(&response.session);
                Ok(())
            })
            .await?;
        return Err(error);
    }
    Ok(Json(response))
}

async fn logout(
    State(accounts): State<Accounts>,
    Session(session): Session,
) -> Result<StatusCode, ApiError> {
    accounts
        .call(move |service| {
            service.logout(&session);
            Ok(())
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn me(
    State(accounts): State<Accounts>,
    Session(session): Session,
) -> Result<Json<UserInfo>, ApiError> {
    let user = accounts
        .call(move |service| service.resolve(&session))
        .await?;
    Ok(Json(user.into()))
}

async fn change_password(
    State(accounts): State<Accounts>,
    Session(session): Session,
    ApiJson(body): ApiJson<PasswordChangeRequest>,
) -> Result<StatusCode, ApiError> {
    accounts
        .call(move |service| {
            service.change_password(&session, &body.current_password, &body.new_password)
        })
        .await
        .map_err(|error| credentials(error, WRONG_PROOF))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn begin_totp(
    State(accounts): State<Accounts>,
    Session(session): Session,
    ApiJson(body): ApiJson<TotpBeginRequest>,
) -> Result<Json<TotpSetupResponse>, ApiError> {
    let setup = accounts
        .call(move |service| service.begin_totp(&session, &body.password))
        .await
        .map_err(|error| credentials(error, WRONG_PROOF))?;
    Ok(Json(TotpSetupResponse {
        secret: setup.secret.expose().to_owned(),
        uri: setup.uri.expose().to_owned(),
    }))
}

async fn confirm_totp(
    State(accounts): State<Accounts>,
    Session(session): Session,
    ApiJson(body): ApiJson<TotpConfirmRequest>,
) -> Result<Json<RecoveryCodes>, ApiError> {
    let codes = accounts
        .call(move |service| service.confirm_totp(&session, &body.code))
        .await
        .map_err(|error| credentials(error, WRONG_PROOF))?;
    Ok(Json(RecoveryCodes {
        recovery_codes: codes.iter().map(|code| code.expose().to_owned()).collect(),
    }))
}

async fn disable_totp(
    State(accounts): State<Accounts>,
    Session(session): Session,
    ApiJson(body): ApiJson<TotpDisableRequest>,
) -> Result<StatusCode, ApiError> {
    accounts
        .call(move |service| service.disable_totp(&session, &body.password, &body.code))
        .await
        .map_err(|error| credentials(error, WRONG_PROOF))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_users(
    State(accounts): State<Accounts>,
    Session(session): Session,
) -> Result<Json<Vec<UserInfo>>, ApiError> {
    let users = accounts
        .call(move |service| service.list_users(&session))
        .await?;
    Ok(Json(users.into_iter().map(UserInfo::from).collect()))
}

async fn create_user(
    State(accounts): State<Accounts>,
    Extension(clinic): Audit,
    Extension(actor): Extension<Actor>,
    Session(session): Session,
    ApiJson(body): ApiJson<CreateUserRequest>,
) -> Result<(StatusCode, Json<UserInfo>), ApiError> {
    let user = accounts
        .call(move |service| {
            let role = role(&body.role)?;
            service.create_user(
                &session,
                &body.username,
                &body.display_name,
                role,
                &body.password,
            )
        })
        .await?;
    user_event(
        clinic.as_ref(),
        actor,
        AuditAction::UserCreated,
        user.id.clone(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

// Gönderilmeyen alan korunur. Değişiklik hedefin oturumlarını düşürür.
async fn update_user(
    State(accounts): State<Accounts>,
    Extension(clinic): Audit,
    Extension(actor): Extension<Actor>,
    Session(session): Session,
    path: UserPath,
    ApiJson(body): ApiJson<UpdateUserRequest>,
) -> Result<Json<UserInfo>, ApiError> {
    let Path(id) = path?;
    let user = accounts
        .call(move |service| {
            if body.role.is_none() && body.disabled.is_none() {
                return Err(AuthError::InvalidInput);
            }
            let new_role = body.role.as_deref().map(role).transpose()?;
            let current = service
                .list_users(&session)?
                .into_iter()
                .find(|user| user.id == id)
                .ok_or(AuthError::NotFound)?;
            service.update_user(
                &session,
                &id,
                new_role.unwrap_or(current.role),
                body.disabled.unwrap_or(current.disabled),
            )
        })
        .await?;
    user_event(
        clinic.as_ref(),
        actor,
        AuditAction::UserUpdated,
        user.id.clone(),
    )
    .await?;
    Ok(Json(user.into()))
}

async fn delete_user(
    State(accounts): State<Accounts>,
    Extension(clinic): Audit,
    Extension(actor): Extension<Actor>,
    Session(session): Session,
    path: UserPath,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path?;
    let target = id.clone();
    accounts
        .call(move |service| service.delete_user(&session, &id))
        .await?;
    user_event(clinic.as_ref(), actor, AuditAction::UserDeleted, target).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reset_password(
    State(accounts): State<Accounts>,
    Extension(clinic): Audit,
    Extension(actor): Extension<Actor>,
    Session(session): Session,
    path: UserPath,
    ApiJson(body): ApiJson<PasswordResetRequest>,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path?;
    let target = id.clone();
    accounts
        .call(move |service| service.reset_password(&session, &id, &body.new_password))
        .await?;
    user_event(clinic.as_ref(), actor, AuditAction::UserUpdated, target).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn reset_totp(
    State(accounts): State<Accounts>,
    Extension(clinic): Audit,
    Extension(actor): Extension<Actor>,
    Session(session): Session,
    path: UserPath,
) -> Result<StatusCode, ApiError> {
    let Path(id) = path?;
    let target = id.clone();
    accounts
        .call(move |service| service.reset_totp(&session, &id))
        .await?;
    user_event(clinic.as_ref(), actor, AuditAction::UserUpdated, target).await?;
    Ok(StatusCode::NO_CONTENT)
}
