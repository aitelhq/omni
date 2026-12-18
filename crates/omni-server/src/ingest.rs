//! Binary-only native upload endpoint. Errors deliberately omit all input.
use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
};
use omni_protocol::session::{MAX_HEADER, MAX_PCM};
use omni_storage::capture::{Grant, Hello, Result, Vault};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::Semaphore,
    time::{interval, timeout},
};

enum Backend {
    Local(Vault),
    Managed(std::path::PathBuf),
}
impl Backend {
    fn run<T: Send>(&mut self, work: impl FnOnce(&mut Vault) -> Result<T> + Send) -> Result<T> {
        match self {
            Self::Local(v) => work(v),
            Self::Managed(home) => super::with_vault(home, work),
        }
    }
}

#[derive(Clone)]
struct StateDb {
    vault: Arc<Mutex<Backend>>,
    slots: Arc<Semaphore>,
}

impl StateDb {
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Vault) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let v = self.vault.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = v.lock().map_err(|_| "storage unavailable")?;
            guard.run(f)
        })
        .await?
    }
}

pub fn router(home: &std::path::Path) -> Result<Router> {
    let vault = if home.join("managed.json").try_exists()? {
        super::with_vault(home, |_| Ok(()))?;
        Backend::Managed(home.to_owned())
    } else {
        Backend::Local(super::vault(home)?)
    };
    let state = StateDb {
        vault: Arc::new(Mutex::new(vault)),
        slots: Arc::new(Semaphore::new(32)),
    };
    let weak = Arc::downgrade(&state.vault);
    tokio::spawn(async move {
        let mut tick = interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            let Some(vault) = weak.upgrade() else { break };
            let result = tokio::task::spawn_blocking(move || {
                let mut v = vault.lock().map_err(|_| "unavailable")?;
                v.run(|db| db.sweep())
            })
            .await;
            if !matches!(result, Ok(Ok(()))) {
                eprintln!("Retention sweep failed");
            }
        }
    });
    Ok(Router::new()
        .route("/v1/upload", get(upgrade))
        .route("/v1/jobs/{id}/input", get(input))
        .route(
            "/v1/jobs/{id}/result",
            post(result).layer(axum::extract::DefaultBodyLimit::max(65536)),
        )
        .with_state(state))
}

fn credential(headers: &HeaderMap) -> std::result::Result<String, StatusCode> {
    if headers.contains_key("origin") {
        return Err(StatusCode::FORBIDDEN);
    }
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|s| s.len() == 64)
        .map(str::to_owned)
        .ok_or(StatusCode::UNAUTHORIZED)
}

async fn input(
    State(db): State<StateDb>,
    axum::extract::Path(id): axum::extract::Path<String>,
    headers: HeaderMap,
) -> std::result::Result<impl axum::response::IntoResponse, StatusCode> {
    let token = credential(&headers)?;
    let data = db
        .run(move |v| v.input(&id, &token))
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok((
        [
            ("cache-control", "no-store"),
            ("content-type", "application/octet-stream"),
        ],
        data,
    ))
}

async fn result(
    State(db): State<StateDb>,
    axum::extract::Path(id): axum::extract::Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> std::result::Result<StatusCode, StatusCode> {
    let token = credential(&headers)?;
    let submission = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    db.run(move |v| v.complete(&id, &token, &submission))
        .await
        .map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn upgrade(
    State(db): State<StateDb>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> std::result::Result<Response, StatusCode> {
    let token = credential(&headers)?;
    let slot = db
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let grant = db
        .run(move |v| v.authorize(&token))
        .await
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    let limit = MAX_PCM as usize + MAX_HEADER + 4;
    Ok(ws
        .max_frame_size(limit)
        .max_message_size(limit)
        .on_upgrade(move |mut socket| async move {
            let _permit = slot;
            let _ = upload(&mut socket, db, grant).await;
            let _ = timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
        }))
}

async fn send(ws: &mut WebSocket, value: serde_json::Value) -> Result<()> {
    timeout(
        Duration::from_secs(5),
        ws.send(Message::Text(value.to_string().into())),
    )
    .await??;
    Ok(())
}

async fn upload(ws: &mut WebSocket, db: StateDb, grant: Grant) -> Result<()> {
    let mut poll = interval(Duration::from_millis(250));
    let mut upload = None;
    let mut idle = Box::pin(tokio::time::sleep(Duration::from_secs(10)));
    loop {
        tokio::select! {
            _=&mut idle=>return Ok(()),
            _=poll.tick()=>{
                let g=grant.clone();
                if !db.run(move|v|Ok(v.active(&g))).await?{return Ok(())}
            }
            msg=ws.recv()=>match msg{
                Some(Ok(Message::Text(text))) if upload.is_none() && text.len()<=MAX_HEADER=>{
                    let h:Hello=serde_json::from_str(&text)?;
                    let g=grant.clone();
                    let (session,ack)=db.run(move|v|v.start(g,h)).await?;
                    let server_ms=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as i64;
                    send(ws,serde_json::json!({"server_ms":server_ms,"session":session.session(),"ack":ack})).await?;
                    upload=Some(Arc::new(session));
                    idle.as_mut().reset(tokio::time::Instant::now()+Duration::from_secs(60));
                }
                Some(Ok(Message::Binary(bytes))) if upload.is_some()=>{
                    let u=upload.clone().ok_or("missing session")?;
                    let ack=db.run(move|v|v.commit(&u,&bytes)).await?;
                    send(ws,serde_json::json!({"ack":ack})).await?;
                    idle.as_mut().reset(tokio::time::Instant::now()+Duration::from_secs(60));
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_)))=>(),
                _=>return Ok(())
            }
        }
    }
}
