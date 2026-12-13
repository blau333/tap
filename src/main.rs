mod api;
mod auth;
mod boards;
mod db;
mod handlers;
mod mail;
mod models;
mod polls;
mod rate_limit;
mod security;
mod totp;

use axum::http::header::{CACHE_CONTROL, HeaderValue};
use axum::routing::{delete, get, post, put};
use axum::Router;
use axum::extract::DefaultBodyLimit;
use std::net::SocketAddr;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();

    // Default level INFO, but never log sqlx query statements: they contain
    // users' messages/posts and would leak them into the server logs.
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,sqlx::query=off"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let trust_proxy = match std::env::var("TRUST_PROXY") {
        Ok(value) => value.parse::<bool>()?,
        Err(std::env::VarError::NotPresent) => false,
        Err(error) => return Err(error.into()),
    };
    let database_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "mysql://kolo:kolo@127.0.0.1:3306/kolo".to_string());
    let pool = db::init(&database_url).await?;

    let scheduler_pool = pool.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            let _ = sqlx::query(
                "UPDATE posts
                 SET status = 'published', publish_at = NULL
                 WHERE status = 'scheduled' AND publish_at <= NOW()",
            )
            .execute(&scheduler_pool)
            .await;
        }
    });

    let app = Router::new()
        .route("/", get(handlers::register_page).post(handlers::register_submit))
        .route("/login", get(handlers::login_page).post(handlers::login_submit))
        .route(
            "/forgot-password",
            get(handlers::forgot_password_page).post(handlers::forgot_password_submit),
        )
        .route("/logout", post(handlers::logout))
        .route("/verify-sent", get(handlers::verify_sent_page))
        .route("/verify", get(handlers::verify_link))
        .route("/create_account", get(handlers::create_account_page))
        .route("/resend", post(handlers::resend_verification))
        .route("/app", get(handlers::app_page))
        .route("/messages", get(handlers::app_page))
        .route("/security", get(handlers::app_page))
        .route("/2fa", get(handlers::app_page))
        .route(
            "/login/2fa",
            get(handlers::login_2fa_page).post(handlers::login_2fa_submit),
        )
        .route("/api/bootstrap", get(api::bootstrap))
        .route("/api/totp/status", get(security::status))
        .route("/api/totp/setup", post(security::begin_setup))
        .route("/api/totp/confirm", post(security::confirm_setup))
        .route("/api/totp/disable", post(security::disable))
        .route(
            "/api/posts",
            post(api::create_post).layer(DefaultBodyLimit::max(18 * 1024 * 1024)),
        )
        .route("/api/posts/:id", put(api::update_post))
        .route("/api/polls/:id", get(polls::get))
        .route("/api/polls/:id/vote", post(polls::vote))
        .route("/api/posts/:id/view", post(api::view_post))
        .route("/api/posts/:id/vote", post(api::vote))
        .route("/api/posts/:id/save", post(api::toggle_save))
        .route("/api/posts/:id/hide", post(api::toggle_hidden_post))
        .route("/api/posts/drafts", get(api::list_drafts))
        .route("/api/posts/:id/repost", post(api::repost))
        .route("/api/posts/:id/comments", post(api::add_comment))
        .route("/api/comments/:id", put(api::update_comment))
        .route("/api/comments/:id/like", post(api::like_comment))
        .route("/api/posts/:id/story", post(api::add_story))
        .route("/api/reports", post(api::create_report))
        .route("/api/admin/reports", get(api::admin_reports))
        .route(
            "/api/admin/prohibited-topics",
            get(api::admin_get_prohibited_topics).post(api::admin_update_prohibited_topics),
        )
        .route("/api/admin/reports/:id/warn", post(api::admin_warn_reporter))
        .route(
            "/api/admin/reports/:id/reporter",
            delete(api::admin_delete_reporter),
        )
        .route("/api/admin/users/:id", delete(api::admin_delete_user))
        .route("/api/boards", get(boards::list).post(boards::create))
        .route("/api/boards/:id", get(boards::get))
        .route("/api/boards/:id/posts", post(boards::create_post))
        .route("/api/boards/:id/invite", post(boards::invite))
        .route(
            "/api/boards/:id/members/:member_id",
            delete(boards::remove_member),
        )
        .route(
            "/api/boards/:id/posts/:post_id",
            delete(boards::remove_post).put(boards::move_post),
        )
        .route(
            "/api/boards/:id/keys",
            get(boards::get_key).post(boards::upsert_key),
        )
        .route("/api/pages", post(api::create_page))
        .route("/api/pages/:id", get(api::get_page))
        .route("/api/pages/:id/posts", post(api::create_page_post))
        .route("/api/pages/:id/join", post(api::join_community))
        .route("/api/users/:id/follow", post(api::toggle_follow))
        .route("/api/users/:id/following", get(boards::list_following))
        .route("/api/users/:id/block", post(api::toggle_block))
        .route("/api/blocks", get(api::list_blocks))
        .route("/api/users", get(api::list_users))
        .route("/api/search", get(api::search))
        .route("/api/ai/chat", post(api::ai_chat))
        .route("/api/ai/organize-chats", post(api::ai_organize_chats))
        .route("/api/ai/complete-post", post(api::complete_post))
        .route("/api/users/:id/profile", get(api::get_user_profile))
        .route("/api/users/check", get(api::check_user))
        .route("/api/profile", post(api::update_profile))
        .route("/api/interests", post(api::save_interests))
        .route("/api/conversations/start", post(api::start_conversation))
        .route("/api/conversations/group", post(api::create_group_conversation))
        .route(
            "/api/conversations/:id",
            put(api::update_group_conversation).delete(api::delete_group_conversation),
        )
        .route(
            "/api/conversations/:id/members",
            post(api::add_group_conversation_members),
        )
        .route(
            "/api/conversations/:id/typing",
            get(api::get_conversation_typing).post(api::signal_conversation_typing),
        )
        .route("/api/conversations/:id/read", post(api::mark_conversation_read))
        .route("/api/conversations/:id/messages", post(api::send_message))
        .route("/api/conversations/:id/keys", get(api::get_conversation_keys).post(api::upsert_conversation_keys))
        .route("/api/messages/:id/reaction", post(api::set_reaction))
        .route("/api/keys/me", get(api::get_my_key).post(api::upsert_my_key))
        .route("/api/keys/users", get(api::list_user_keys))
        .route("/api/notifications/read", post(api::mark_notifs_read))
        .route("/api/accounts", get(handlers::list_accounts))
        .route("/api/accounts/switch", post(handlers::switch_account))
        .route("/api/accounts/remove", post(handlers::remove_account))
        .nest_service("/static", ServeDir::new("static"))
        .fallback(handlers::not_found)
        .with_state(pool)
        // Never cache HTML/JS/static: the app is redeployed frequently and a
        // stale tap-app.jsx (or styles) is a common source of "updates don't
        // appear". Browsers revalidate on every load.
        .layer(SetResponseHeaderLayer::overriding(
            CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        // Voice messages arrive as base64 data URLs, which can exceed axum's
        // default 2 MB body limit.
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024));

    let app = app.layer(axum::middleware::from_fn_with_state(
        rate_limit::RateLimitState::new(trust_proxy),
        rate_limit::enforce,
    ));

    let listener = tokio::net::TcpListener::bind("0.0.0.0:3000").await?;
    tracing::info!("tap запущен на http://localhost:3000");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;

    Ok(())
}
