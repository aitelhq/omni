//! Binary-only native upload endpoint. Errors deliberately omit all input.
use axum::{
    Router,
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::Response,
    routing::get,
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

#[derive(Clone)]
struct StateDb {
    vault: Arc<Mutex<Vault>>,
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
            f(&mut guard)
        })
        .await?
    }
}

pub fn router(vault: Vault) -> Router {
    Router::new()
        .route("/v1/upload", get(upgrade))
        .with_state(StateDb {
            vault: Arc::new(Mutex::new(vault)),
            slots: Arc::new(Semaphore::new(32)),
        })
}

async fn upgrade(
    State(db): State<StateDb>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> std::result::Result<Response, StatusCode> {
    if headers.contains_key("origin") {
        return Err(StatusCode::FORBIDDEN);
    }
    let slot = db
        .slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
    let token = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|s| s.len() == 64)
        .ok_or(StatusCode::UNAUTHORIZED)?
        .to_owned();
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
                    send(ws,serde_json::json!({"session":session.session(),"ack":ack})).await?;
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
