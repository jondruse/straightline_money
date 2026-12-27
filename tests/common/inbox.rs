//! Stand-ins for ntfy, a webhook and a mail server. They only listen on this computer.

use std::sync::{Arc, Mutex};

use axum::{
    Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};

#[derive(Default)]
pub struct Inside {
    /// The path, the sign-in and the body of every post.
    pub posts: Vec<(String, String, Value)>,
    /// Answered instead of 200.
    pub status: Option<u16>,
}

#[derive(Clone)]
pub struct Inbox {
    pub address: String,
    pub inside: Arc<Mutex<Inside>>,
}

impl Inbox {
    pub async fn open() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let inbox = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            inside: Arc::default(),
        };
        let router = Router::new()
            .route("/", post(|s, h, b| receive(s, Path(String::new()), h, b)))
            .route("/{*path}", post(receive))
            .with_state(inbox.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        inbox
    }

    pub fn answer(&self, status: Option<u16>) {
        self.inside.lock().unwrap().status = status;
    }

    /// Everything that came since the last time.
    pub fn take(&self) -> Vec<(String, String, Value)> {
        std::mem::take(&mut self.inside.lock().unwrap().posts)
    }
}

async fn receive(
    State(inbox): State<Inbox>,
    Path(path): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let sign_in = headers.get("authorization");
    let sign_in = sign_in.map_or(String::new(), |v| v.to_str().unwrap().to_owned());
    let mut inside = inbox.inside.lock().unwrap();
    let body = serde_json::from_str(&body).unwrap();
    inside.posts.push((path, sign_in, body));
    let status = inside.status.unwrap_or(200);
    let to = format!("{}/elsewhere", inbox.address);
    (StatusCode::from_u16(status).unwrap(), [("location", to)]).into_response()
}

/// A mail server without encryption. Returns its port and everything clients say to it.
pub async fn mail_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let heard = said.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let _ = talk(stream, &heard).await;
        }
    });
    (port, said)
}

async fn talk(stream: TcpStream, heard: &Mutex<Vec<String>>) -> std::io::Result<()> {
    let mut stream = BufReader::new(stream);
    stream.write_all(b"220 mail.example\r\n").await?;
    let mut in_letter = false;
    let mut line = String::new();
    loop {
        line.clear();
        if stream.read_line(&mut line).await? == 0 {
            return Ok(());
        }
        let text = line.trim_end().to_owned();
        heard.lock().unwrap().push(text.clone());
        let answer = match text.as_str() {
            "." if in_letter => {
                in_letter = false;
                "250 OK\r\n"
            }
            _ if in_letter => continue,
            "DATA" => {
                in_letter = true;
                "354 Go on\r\n"
            }
            "QUIT" => "221 Bye\r\n",
            _ => "250 OK\r\n",
        };
        stream.write_all(answer.as_bytes()).await?;
    }
}
