use axum::extract::{Json, State};
use axum::http::StatusCode;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::{MySql, MySqlPool, Transaction};

use crate::auth::{session_token_from_headers, ApiUser};
use crate::totp;

type SecurityResult = Result<Json<Value>, (StatusCode, Json<Value>)>;

fn error(status: StatusCode, message: impl Into<String>) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "error": message.into() })))
}

fn encryption_error(message: String) -> (StatusCode, Json<Value>) {
    tracing::error!(reason = %message, "TOTP encryption configuration or stored secret error");
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Настройка 2FA временно недоступна: проверьте TOTP_ENCRYPTION_KEY на сервере.",
    )
}

#[derive(Deserialize)]
pub struct SetupPayload {
    password: String,
}

#[derive(Deserialize)]
pub struct CodePayload {
    code: String,
}

pub async fn status(State(pool): State<MySqlPool>, user: ApiUser) -> SecurityResult {
    let enabled: Option<bool> = sqlx::query_scalar("SELECT totp_enabled FROM users WHERE id = ?")
        .bind(user.user_id())
        .fetch_optional(&pool)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    match enabled {
        Some(enabled) => Ok(Json(json!({ "enabled": enabled }))),
        None => Err(error(StatusCode::NOT_FOUND, "Пользователь не найден.")),
    }
}

pub async fn begin_setup(
    State(pool): State<MySqlPool>,
    user: ApiUser,
    Json(payload): Json<SetupPayload>,
) -> SecurityResult {
    if payload.password.is_empty() || payload.password.chars().count() > 120 {
        return Err(error(StatusCode::BAD_REQUEST, "Введите пароль аккаунта."));
    }

    let password_hash: Option<String> =
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
            .bind(user.user_id())
            .fetch_optional(&pool)
            .await
            .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let Some(password_hash) = password_hash else {
        return Err(error(StatusCode::NOT_FOUND, "Пользователь не найден."));
    };
    if crate::handlers::hash_password(&payload.password) != password_hash {
        return Err(error(
            StatusCode::UNAUTHORIZED,
            "Неверный пароль. Повторно войдите в аккаунт и попробуйте ещё раз.",
        ));
    }

    let already_enabled: bool = sqlx::query_scalar("SELECT totp_enabled FROM users WHERE id = ?")
        .bind(user.user_id())
        .fetch_one(&pool)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    if already_enabled {
        return Err(error(
            StatusCode::CONFLICT,
            "Двухфакторная аутентификация уже включена.",
        ));
    }

    let secret = totp::generate_secret();
    let encrypted = totp::encrypt_secret(&secret).map_err(encryption_error)?;
    sqlx::query(
        "UPDATE users
         SET totp_pending_secret = ?, totp_pending_expires_at = DATE_ADD(NOW(), INTERVAL 10 MINUTE)
         WHERE id = ? AND totp_enabled = 0",
    )
    .bind(encrypted)
    .bind(user.user_id())
    .execute(&pool)
    .await
    .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    let email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = ?")
        .bind(user.user_id())
        .fetch_one(&pool)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let label =
        url::form_urlencoded::byte_serialize(format!("tap:{email}").as_bytes()).collect::<String>();
    let issuer = url::form_urlencoded::byte_serialize(b"tap").collect::<String>();
    let uri = format!(
        "otpauth://totp/{label}?secret={secret}&issuer={issuer}&algorithm=SHA1&digits=6&period=30"
    );
    let qr = qrcode::QrCode::new(uri.as_bytes())
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(220, 220)
        .build();

    Ok(Json(json!({
        "secret": secret,
        "qrCode": format!("data:image/svg+xml;base64,{}", STANDARD.encode(qr)),
    })))
}

pub async fn confirm_setup(
    State(pool): State<MySqlPool>,
    user: ApiUser,
    headers: axum::http::HeaderMap,
    Json(payload): Json<CodePayload>,
) -> SecurityResult {
    let pending: Option<(Option<String>,)> = sqlx::query_as(
        "SELECT totp_pending_secret
         FROM users
         WHERE id = ? AND totp_enabled = 0 AND totp_pending_expires_at > NOW()",
    )
    .bind(user.user_id())
    .fetch_optional(&pool)
    .await
    .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let Some((Some(encrypted),)) = pending else {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Срок настройки истёк. Начните привязку заново.",
        ));
    };
    let secret = totp::decrypt_secret(&encrypted).map_err(encryption_error)?;
    let Some(step) =
        totp::matching_step(&secret, &payload.code, chrono::Utc::now().timestamp(), None)
    else {
        return Err(error(StatusCode::BAD_REQUEST, "Неверный код приложения."));
    };
    let recovery_codes = totp::generate_recovery_codes();
    let current_token = session_token_from_headers(&headers).unwrap_or_default();
    let mut tx = pool
        .begin()
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let updated = sqlx::query(
        "UPDATE users
         SET totp_secret = totp_pending_secret,
             totp_pending_secret = NULL,
             totp_pending_expires_at = NULL,
             totp_enabled = 1,
             totp_last_step = ?
         WHERE id = ? AND totp_enabled = 0 AND totp_pending_expires_at > NOW()",
    )
    .bind(step)
    .bind(user.user_id())
    .execute(&mut *tx)
    .await
    .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    if updated.rows_affected() != 1 {
        return Err(error(
            StatusCode::CONFLICT,
            "Настройка уже завершена или истекла. Обновите страницу.",
        ));
    }
    for (_, hash) in &recovery_codes {
        sqlx::query("INSERT INTO totp_recovery_codes (user_id, code_hash) VALUES (?, ?)")
            .bind(user.user_id())
            .bind(hash)
            .execute(&mut *tx)
            .await
            .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    }
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token != ?")
        .bind(user.user_id())
        .bind(current_token)
        .execute(&mut *tx)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    tx.commit()
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(json!({
        "enabled": true,
        "recoveryCodes": recovery_codes.into_iter().map(|(code, _)| code).collect::<Vec<_>>(),
    })))
}

pub async fn disable(
    State(pool): State<MySqlPool>,
    user: ApiUser,
    headers: axum::http::HeaderMap,
    Json(payload): Json<CodePayload>,
) -> SecurityResult {
    if payload.code.is_empty() || payload.code.len() > 32 {
        return Err(error(StatusCode::BAD_REQUEST, "Введите код подтверждения."));
    }

    let row: Option<(String, Option<i64>, Option<chrono::NaiveDateTime>)> =
        sqlx::query_as("SELECT totp_secret, totp_last_step, totp_locked_until FROM users WHERE id = ? AND totp_enabled = 1")
            .bind(user.user_id())
            .fetch_optional(&pool)
            .await
            .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let Some((encrypted, last_step, locked_until)) = row else {
        return Err(error(
            StatusCode::BAD_REQUEST,
            "Двухфакторная аутентификация не включена.",
        ));
    };
    if locked_until.map_or(false, |until| until > chrono::Utc::now().naive_utc()) {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "Слишком много неверных кодов. Попробуйте отключить 2FA через 5 минут.",
        ));
    }
    let secret = totp::decrypt_secret(&encrypted).map_err(encryption_error)?;
    let now = chrono::Utc::now().timestamp();
    let matching_step = totp::matching_step(&secret, &payload.code, now, last_step);
    let recovery_hash = totp::hash_recovery_code(&payload.code);

    let mut tx = pool
        .begin()
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let recovery_used = if matching_step.is_none() {
        sqlx::query("DELETE FROM totp_recovery_codes WHERE user_id = ? AND code_hash = ?")
            .bind(user.user_id())
            .bind(recovery_hash)
            .execute(&mut *tx)
            .await
            .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
            .rows_affected()
            == 1
    } else {
        false
    };
    if matching_step.is_none() && !recovery_used {
        sqlx::query(
            "UPDATE users
             SET totp_locked_until = IF(totp_failed_attempts >= 4,
                     DATE_ADD(NOW(), INTERVAL 5 MINUTE), totp_locked_until),
                 totp_failed_attempts = totp_failed_attempts + 1
             WHERE id = ? AND (totp_locked_until IS NULL OR totp_locked_until <= NOW())",
        )
        .bind(user.user_id())
        .execute(&mut *tx)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
        tx.commit()
            .await
            .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
        return Err(error(StatusCode::BAD_REQUEST, "Неверный код."));
    }

    sqlx::query(
        "UPDATE users
         SET totp_enabled = 0, totp_secret = NULL, totp_pending_secret = NULL,
             totp_pending_expires_at = NULL, totp_last_step = NULL,
             totp_failed_attempts = 0, totp_locked_until = NULL
         WHERE id = ?",
    )
    .bind(user.user_id())
    .execute(&mut *tx)
    .await
    .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    sqlx::query("DELETE FROM totp_recovery_codes WHERE user_id = ?")
        .bind(user.user_id())
        .execute(&mut *tx)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    let current_token = session_token_from_headers(&headers).unwrap_or_default();
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token != ?")
        .bind(user.user_id())
        .bind(current_token)
        .execute(&mut *tx)
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    tx.commit()
        .await
        .map_err(|err| error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(json!({ "enabled": false })))
}

pub async fn validate_login_code(
    pool: &MySqlPool,
    user_id: i64,
    code: &str,
) -> Result<bool, String> {
    let mut tx = pool.begin().await.map_err(|err| err.to_string())?;
    let valid = validate_login_code_in_transaction(&mut tx, user_id, code).await?;
    tx.commit().await.map_err(|err| err.to_string())?;
    Ok(valid)
}

pub async fn validate_login_code_in_transaction(
    tx: &mut Transaction<'_, MySql>,
    user_id: i64,
    code: &str,
) -> Result<bool, String> {
    if code.is_empty() || code.len() > 32 {
        return Ok(false);
    }

    let row: Option<(String, Option<i64>, Option<chrono::NaiveDateTime>)> =
        sqlx::query_as("SELECT totp_secret, totp_last_step, totp_locked_until FROM users WHERE id = ? AND totp_enabled = 1 FOR UPDATE")
            .bind(user_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(|err| err.to_string())?;
    let Some((encrypted, last_step, locked_until)) = row else {
        return Ok(false);
    };
    let secret = totp::decrypt_secret(&encrypted)?;
    if locked_until.map_or(false, |until| until > chrono::Utc::now().naive_utc()) {
        return reset_after_recovery(tx, user_id, code).await;
    }
    let Some(step) = totp::matching_step(&secret, code, chrono::Utc::now().timestamp(), last_step)
    else {
        return reset_after_recovery(tx, user_id, code).await;
    };
    let updated = sqlx::query(
        "UPDATE users SET totp_last_step = ?, totp_failed_attempts = 0, totp_locked_until = NULL
         WHERE id = ? AND totp_enabled = 1 AND (totp_last_step IS NULL OR totp_last_step < ?)",
    )
    .bind(step)
    .bind(user_id)
    .bind(step)
    .execute(&mut **tx)
    .await
    .map_err(|err| err.to_string())?;
    Ok(updated.rows_affected() == 1)
}

async fn reset_after_recovery(
    tx: &mut Transaction<'_, MySql>,
    user_id: i64,
    code: &str,
) -> Result<bool, String> {
    if !consume_recovery_code(tx, user_id, code).await? {
        return Ok(false);
    }
    let updated = sqlx::query(
        "UPDATE users SET totp_failed_attempts = 0, totp_locked_until = NULL
         WHERE id = ? AND totp_enabled = 1",
    )
    .bind(user_id)
    .execute(&mut **tx)
    .await
    .map_err(|err| err.to_string())?;
    Ok(updated.rows_affected() == 1)
}

async fn consume_recovery_code(
    tx: &mut Transaction<'_, MySql>,
    user_id: i64,
    code: &str,
) -> Result<bool, String> {
    let hash = totp::hash_recovery_code(code);
    let result = sqlx::query("DELETE FROM totp_recovery_codes WHERE user_id = ? AND code_hash = ?")
        .bind(user_id)
        .bind(hash)
        .execute(&mut **tx)
        .await
        .map_err(|err| err.to_string())?;
    Ok(result.rows_affected() == 1)
}
