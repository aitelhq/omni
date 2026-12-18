//! Local timeline listener. No reader secrets or session tokens in URLs.
use super::{Result, with_vault};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use omni_storage::capture::{
    Vault,
    jobs::timeline::{Cursor, Reader},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use tokio::net::TcpListener;

type Reply<T> = std::result::Result<T, StatusCode>;
async fn run<T: Send + 'static>(
    home: PathBuf,
    work: impl FnOnce(&mut Vault) -> Result<T> + Send + 'static,
) -> Reply<T> {
    tokio::task::spawn_blocking(move || with_vault(&home, work))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::NOT_FOUND)
}
fn bearer(headers: &HeaderMap) -> Reply<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::to_owned)
        .ok_or(StatusCode::UNAUTHORIZED)
}
async fn read<T: Send + 'static>(
    home: PathBuf,
    h: HeaderMap,
    work: impl FnOnce(&Reader<'_>) -> Result<T> + Send + 'static,
) -> Reply<T> {
    let token = bearer(&h)?;
    run(home, move |v| v.with_reader(&token, work)).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    id: String,
    secret: String,
}
async fn login(State(home): State<PathBuf>, Json(l): Json<Login>) -> Reply<Json<Value>> {
    run(home, move |v| {
        Ok(Json(json!({"token":v.login(&l.id,&l.secret)?,"ttl":900})))
    })
    .await
    .map_err(|_| StatusCode::UNAUTHORIZED)
}
async fn logout(State(home): State<PathBuf>, h: HeaderMap) -> Reply<StatusCode> {
    let token = bearer(&h)?;
    run(home, move |v| v.logout(&token)).await?;
    Ok(StatusCode::NO_CONTENT)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<Cursor>,
    limit: Option<usize>,
}
async fn list(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Json(p): Json<Page>,
) -> Reply<Json<Value>> {
    read(home, h, move |r| {
        Ok(Json(r.page(p.after, p.limit.unwrap_or(25))?))
    })
    .await
}
async fn image(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    read(home, h, move |r| {
        Ok(([(header::CONTENT_TYPE, "image/png")], r.image(&id)?))
    })
    .await
}
async fn recording(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Reply<Json<Value>> {
    read(home, h, move |r| {
        let mut snapshot = r.recording(&id)?;
        snapshot["images"] = serde_json::to_value(r.visuals(Some(&id), None)?)?;
        Ok(Json(snapshot))
    })
    .await
}
async fn segment(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path((id, job)): Path<(String, String)>,
) -> Reply<Json<Value>> {
    read(home, h, move |r| Ok(Json(r.segment(&id, &job)?))).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    start: u64,
    end: u64,
}
async fn audio<const PREVIEW: bool>(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(p): Json<Range>,
) -> impl IntoResponse {
    read(home, h, move |r| {
        let (rate, channels, pcm) = r.audio(&id, p.start, p.end, PREVIEW)?;
        Ok((
            [
                ("content-type", "application/octet-stream".to_owned()),
                ("x-rate", rate.to_string()),
                ("x-channels", channels.to_string()),
            ],
            pcm,
        ))
    })
    .await
}

async fn protect(State(host): State<String>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(&host)
        || headers
            .get(header::ORIGIN)
            .is_some_and(|v| v != format!("http://{host}").as_str())
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut res = next.run(req).await;
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; media-src blob:; img-src blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ] {
        res.headers_mut()
            .insert(name, header::HeaderValue::from_static(value));
    }
    res
}
async fn summary(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Reply<Json<omni_storage::capture::jobs::memory::Summary>> {
    read(home, h, move |r| Ok(Json(r.summary(&id)?))).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Question {
    query: String,
}
async fn ask(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Json(q): Json<Question>,
) -> Reply<Json<omni_storage::capture::jobs::memory::Answer>> {
    let token = bearer(&h)?;
    run(home, move |v| {
        let hits = v.retrieve(&token, &q.query, super::semantic::encode)?;
        Ok(Json(omni_storage::capture::jobs::memory::answer(
            &q.query, hits,
        )))
    })
    .await
}
async fn retrieve(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Json(q): Json<Question>,
) -> Reply<Json<Vec<omni_storage::capture::jobs::memory::Hit>>> {
    let token = bearer(&h)?;
    run(home, move |v| {
        Ok(Json(v.retrieve(
            &token,
            &q.query,
            super::semantic::encode,
        )?))
    })
    .await
}
async fn issue(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Json(req): Json<omni_storage::capture::jobs::integrations::Issue>,
) -> Reply<Json<Value>> {
    let token = bearer(&h)?;
    run(home, move |v| Ok(Json(v.issue_integration(&token, req)?))).await
}
async fn revoke(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Reply<StatusCode> {
    let token = bearer(&h)?;
    run(home, move |v| v.revoke_integration(&token, &id)).await?;
    Ok(StatusCode::NO_CONTENT)
}
async fn search(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Json(q): Json<omni_storage::capture::jobs::search::Search>,
) -> Reply<Json<Vec<Value>>> {
    read(home, h, move |r| {
        let mut hits = r.search(&q)?;
        if q.speaker.is_none() {
            let images = r.visuals(q.recording.as_deref(), Some(&q.query))?;
            hits.extend(images.into_iter().filter(|item| {
                item["start"]
                    .as_u64()
                    .is_some_and(|v| v >= q.start.unwrap_or(0) && v < q.end.unwrap_or(u64::MAX))
            }));
        }
        Ok(Json(hits))
    })
    .await
}
pub async fn serve(home: PathBuf) -> Result<()> {
    with_vault(&home, |_| Ok(()))?;
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let host = tcp.local_addr()?.to_string();
    let app = Router::new()
        .route(
            "/",
            get(|| async {
                axum::response::Html(include_str!("../../../apps/timeline/index.html"))
            }),
        )
        .route(
            "/timeline.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../../apps/timeline/timeline.js"),
                )
            }),
        )
        .route(
            "/timeline.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../../../apps/timeline/timeline.css"),
                )
            }),
        )
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/recordings/{id}/summary", post(summary))
        .route("/api/ask", post(ask))
        .route("/api/retrieve", post(retrieve))
        .route("/v1/archive/{operation}", post(archive))
        .route("/api/grants", post(issue))
        .route("/api/grants/{id}/revoke", post(revoke))
        .route("/api/images/{id}", get(image))
        .route("/api/search", post(search))
        .route("/api/recordings", post(list))
        .route("/api/recordings/{id}", get(recording))
        .route("/api/recordings/{id}/segments/{job}", get(segment))
        .route("/api/recordings/{id}/preview", post(audio::<true>))
        .route("/api/recordings/{id}/play", post(audio::<false>))
        .layer(middleware::from_fn_with_state(host.clone(), protect))
        .with_state(home);
    println!("http://{host}/");
    axum::serve(tcp, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lookup {
    recording: String,
    job: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    recording: String,
    start: u64,
    end: u64,
}

async fn archive(
    State(home): State<PathBuf>,
    h: HeaderMap,
    Path(operation): Path<String>,
    Json(body): Json<Value>,
) -> Reply<Response> {
    use omni_storage::capture::jobs::integrations::Scope;
    let token = bearer(&h)?;
    run(home, move |v| {
        let json = |value: Value| Ok(Json(value).into_response());
        match operation.as_str() {
            "search" => v.integration(&token, Scope::Search, |r| {
                json(serde_json::to_value(
                    r.search(&serde_json::from_value(body)?)?,
                )?)
            }),
            "recordings" => v.integration(&token, Scope::Metadata, |r| {
                let page: Page = serde_json::from_value(body)?;
                json(r.page(page.after, page.limit.unwrap_or(25))?)
            }),
            "source" => v.integration(&token, Scope::Source, |r| {
                let p: Lookup = serde_json::from_value(body)?;
                json(r.active_source(&p.recording, &p.job)?)
            }),
            "export" => v.integration(&token, Scope::Export, |r| {
                let p: Export = serde_json::from_value(body)?;
                let (rate, channels, pcm) = r.audio(&p.recording, p.start, p.end, false)?;
                Ok((
                    [
                        ("content-type", "application/octet-stream".to_string()),
                        ("x-rate", rate.to_string()),
                        ("x-channels", channels.to_string()),
                    ],
                    pcm,
                )
                    .into_response())
            }),
            _ => Err("unknown operation".into()),
        }
    })
    .await
}
