//! Separate from the upload and worker listeners. One local operator, one library.
use super::{Result, with_vault};
use axum::{
    Json, Router,
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use omni_storage::capture::{
    Vault,
    jobs::people::review::{Confirmation, Correction},
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::net::TcpListener;

struct Session {
    manage: bool,
    home: PathBuf,
    library: String,
    host: String,
    authorization: String,
    visible: std::sync::Mutex<std::collections::HashSet<String>>,
}
type Local = Arc<Session>;

async fn protect(State(session): State<Local>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if host != Some(session.host.as_str())
        || (!matches!(request.uri().path(), "/" | "/review.js" | "/review.css")
            && auth != Some(session.authorization.as_str()))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    for (name, value) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-content-type-options", "nosniff"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; media-src blob:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ] {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn access<T: Send + 'static>(
    session: Local,
    work: impl FnOnce(&mut Vault, &str) -> Result<T> + Send + 'static,
) -> std::result::Result<T, StatusCode> {
    tokio::task::spawn_blocking(move || with_vault(&session.home, |v| work(v, &session.library)))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|_| StatusCode::CONFLICT)
}

async fn list(State(s): State<Local>) -> impl IntoResponse {
    access(s.clone(), move |v, lib| {
        let groups = v.review_voices(lib)?;
        *s.visible.lock().map_err(|_| "session unavailable")? = groups
            .iter()
            .flat_map(|g| g.clips.iter().map(|clip| clip.id.clone()))
            .collect();
        Ok(Json(
            serde_json::json!({"library":lib,"groups":groups,"manage":s.manage}),
        ))
    })
    .await
}

async fn confirm(State(s): State<Local>, Json(body): Json<Confirmation>) -> impl IntoResponse {
    if !s
        .visible
        .lock()
        .is_ok_and(|ids| body.profiles.iter().all(|id| ids.contains(id)))
    {
        return Err(StatusCode::CONFLICT);
    }
    access(s, move |v, lib| v.confirm_voice(lib, body))
        .await
        .map(|_| StatusCode::NO_CONTENT)
}

async fn correct(State(s): State<Local>, Json(edit): Json<Correction>) -> impl IntoResponse {
    let visible = s.visible.lock().is_ok_and(|ids| {
        let seen = |group: &omni_storage::capture::jobs::people::review::Selection| {
            group.profiles.iter().all(|id| ids.contains(id))
        };
        match &edit {
            Correction::Move { source, target, .. } | Correction::Merge { source, target } => {
                seen(source) && seen(target)
            }
            Correction::Split { source, .. } => seen(source),
        }
    });
    if !visible {
        return Err(StatusCode::CONFLICT);
    }
    access(s, move |v, lib| v.correct_voice(lib, edit))
        .await
        .map(|_| StatusCode::NO_CONTENT)
}

async fn peaks(State(s): State<Local>, Path(id): Path<String>) -> impl IntoResponse {
    if !s.visible.lock().is_ok_and(|ids| ids.contains(&id)) {
        return Err(StatusCode::NOT_FOUND);
    }
    access(s, move |v, lib| {
        let (_, _, pcm) = v.review_audio(lib, &id)?;
        let width = (pcm.len() / 2).div_ceil(160);
        let peaks = pcm
            .chunks(width * 2)
            .map(|chunk| {
                chunk
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| i16::from_le_bytes(*s).unsigned_abs())
                    .max()
                    .unwrap_or(0)
            })
            .collect::<Vec<_>>();
        Ok(Json(peaks))
    })
    .await
    .map_err(|_| StatusCode::NOT_FOUND)
}

async fn clip(State(s): State<Local>, Path(id): Path<String>) -> impl IntoResponse {
    if !s.visible.lock().is_ok_and(|ids| ids.contains(&id)) {
        return Err(StatusCode::NOT_FOUND);
    }
    access(s, move |v, lib| {
        let (rate, channels, pcm) = v.review_audio(lib, &id)?;
        Ok((
            [
                (
                    header::CONTENT_TYPE.as_str(),
                    "application/octet-stream".to_string(),
                ),
                ("x-rate", rate.to_string()),
                ("x-channels", channels.to_string()),
            ],
            pcm,
        ))
    })
    .await
    .map_err(|_| StatusCode::NOT_FOUND)
}

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Privacy {
    Inventory,
    Preview {
        recording: String,
    },
    Delete {
        recording: String,
        confirmation: String,
    },
    Retention {
        recording: String,
        policy: omni_storage::capture::jobs::Retention,
    },
    Revoke {
        device: String,
    },
    Withdraw {
        participant: String,
        grant: String,
    },
}

async fn privacy(State(s): State<Local>, Json(action): Json<Privacy>) -> impl IntoResponse {
    use omni_storage::capture::jobs::people::{Consent, Decision, Scope};
    use serde_json::{json, to_value};
    if !s.manage {
        return Err(StatusCode::FORBIDDEN);
    }
    access(s, move |v, lib| {
        match action {
            Privacy::Inventory => return Ok(Json(v.privacy_inventory(lib)?)),
            Privacy::Preview { recording } => {
                return Ok(Json(to_value(v.preview(lib, &recording)?)?));
            }
            Privacy::Delete {
                recording,
                confirmation,
            } => v.delete(lib, &recording, &confirmation)?,
            Privacy::Retention { recording, policy } => v.set_retention(lib, &recording, policy)?,
            Privacy::Revoke { device } => v.revoke_in_library(lib, &device)?,
            Privacy::Withdraw { participant, grant } => {
                v.record_consent(&Consent {
                    library: lib.to_string(),
                    participant,
                    decision: Decision::Withdraw,
                    scope: Scope::VoiceProfileAndMatching,
                    previous: Some(grant),
                    evidence: "local-operator".into(),
                })?;
            }
        }
        Ok(Json(json!({"ok":true})))
    })
    .await
}

async fn image(
    State(s): State<Local>,
    Path((recording, frame, stamp, kind)): Path<(String, u64, u64, String)>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    use omni_protocol::visual::{Clock, Source};
    if !s.manage {
        return Err(StatusCode::FORBIDDEN);
    }
    let source = match kind.as_str() {
        "photo" => Source::Photo,
        "region" => Source::ScreenRegion,
        _ => return Err(StatusCode::BAD_REQUEST),
    };
    let clock = Clock {
        recording,
        anchor_us: stamp,
        until_us: stamp.saturating_add(1),
        anchor_frame: frame,
    };
    access(s, move |v, lib| {
        Ok(Json(v.attach_image(lib, clock, stamp, source, &body)?))
    })
    .await
}
pub async fn serve(home: PathBuf, library: String, manage: bool) -> Result<()> {
    with_vault(&home, |_| Ok(()))?;
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let host = tcp.local_addr()?.to_string();
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "randomness unavailable")?;
    let token = bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    let session = Arc::new(Session {
        manage,
        home,
        library,
        host: host.clone(),
        authorization: format!("Bearer {token}"),
        visible: Default::default(),
    });
    let app = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../../../apps/review/index.html")) }),
        )
        .route(
            "/review.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript")],
                    include_str!("../../../apps/review/review.js"),
                )
            }),
        )
        .route(
            "/review.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css")],
                    include_str!("../../../apps/review/review.css"),
                )
            }),
        )
        .route(
            "/api/image/{recording}/{frame}/{stamp}/{kind}",
            post(image).layer(axum::extract::DefaultBodyLimit::max(8_388_608)),
        )
        .route("/api/privacy", post(privacy))
        .route("/api/groups", get(list))
        .route("/api/confirm", post(confirm))
        .route("/api/correct", post(correct))
        .route("/api/clip/{id}", get(clip))
        .route("/api/peaks/{id}", get(peaks))
        .layer(middleware::from_fn_with_state(session.clone(), protect))
        .with_state(session);
    println!("http://{host}/#{token}");
    axum::serve(tcp, app)
        .with_graceful_shutdown(async {
            tokio::select! {
                _=tokio::signal::ctrl_c()=>{},
                _=tokio::time::sleep(Duration::from_secs(3600))=>{},
            }
        })
        .await?;
    Ok(())
}
