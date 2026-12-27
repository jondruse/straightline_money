#![allow(dead_code)]

pub mod bank;
pub mod inbox;

use std::{collections::BTreeMap, sync::Arc};

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode, header},
};
use http_body_util::BodyExt;
use straightline::{config::Config, db, key::Key, simplefin::Client, web};
use tempfile::TempDir;
use tower::ServiceExt;

pub const PASSWORD: &str = "a synthetic password";

pub struct Server {
    pub app: Arc<web::App>,
    pub dir: TempDir,
}

pub fn config(dir: &TempDir) -> Config {
    Config {
        data_dir: dir.path().join("data"),
        key_file: dir.path().join("keys/straightline.key"),
        bind: "127.0.0.1".into(),
        port: 0,
        public_url: None,
    }
}

impl Server {
    pub async fn start() -> Self {
        Self::start_in(tempfile::tempdir().unwrap()).await
    }

    pub async fn start_in(dir: TempDir) -> Self {
        let config = config(&dir);
        let pool = db::open(&config).await.unwrap();
        let key = Key::load_or_create(&config.key_file).unwrap();
        let app = web::App::with_client(config, pool, key, Client::for_tests())
            .await
            .unwrap();
        Self { app, dir }
    }

    pub fn browser(&self) -> Browser {
        Browser {
            router: web::router(self.app.clone()),
            cookies: BTreeMap::new(),
            headers: vec![("host".into(), "192.168.1.20:8080".into())],
        }
    }

    pub fn setup_code(&self) -> String {
        self.app.setup_code.clone().unwrap()
    }

    pub fn key(&self) -> String {
        std::fs::read_to_string(&self.app.config.key_file)
            .unwrap()
            .trim()
            .to_owned()
    }

    /// A browser signed in as Jon, on the server check screen.
    pub async fn claimed(&self) -> Browser {
        let mut jon = self.browser();
        let code = self.setup_code();
        let page = jon.submit("/setup", "/setup", &claim(&code)).await;
        assert_eq!(page.location(), "/setup/server");
        jon
    }

    /// A browser signed in as Jon, with setup finished.
    pub async fn ready(&self) -> Browser {
        let mut jon = self.claimed().await;
        let page = jon.submit("/setup/server", "/setup/server", &[]).await;
        assert_eq!(page.location(), "/setup/household");
        jon
    }
}

pub fn claim(code: &str) -> [(&str, &str); 4] {
    [
        ("code", code),
        ("name", "Jon"),
        ("username", "jon"),
        ("password", PASSWORD),
    ]
}

/// Keeps cookies and sends form tokens, like a real browser.
#[derive(Clone)]
pub struct Browser {
    router: Router,
    pub cookies: BTreeMap<String, String>,
    pub headers: Vec<(String, String)>,
}

pub struct Page {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Page {
    pub fn location(&self) -> &str {
        assert!(
            self.status.is_redirection(),
            "{} {}",
            self.status,
            self.body
        );
        self.headers[header::LOCATION].to_str().unwrap()
    }

    pub fn token(&self) -> String {
        between(&self.body, r#"name="csrf" value=""#, "\"")
            .expect("the page has no form")
            .to_owned()
    }

    pub fn set_cookies(&self) -> Vec<&str> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap())
            .collect()
    }
}

pub fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &text[text.find(start)? + start.len()..];
    Some(&rest[..rest.find(end)?])
}

impl Browser {
    pub async fn get(&mut self, path: &str) -> Page {
        self.send("GET", path, String::new()).await
    }

    /// Posts exactly these fields, without adding a token.
    pub async fn post(&mut self, path: &str, fields: &[(&str, &str)]) -> Page {
        let body = serde_urlencoded::to_string(fields).unwrap();
        self.send("POST", path, body).await
    }

    /// Opens `page`, then posts its form to `path` with the token found there.
    pub async fn submit(&mut self, page: &str, path: &str, fields: &[(&str, &str)]) -> Page {
        let token = self.get(page).await.token();
        let mut fields = fields.to_vec();
        fields.push(("csrf", &token));
        self.post(path, &fields).await
    }

    /// Chooses a file on the import page.
    pub async fn upload(&mut self, name: &str, content: &[u8]) -> Page {
        let token = self.get("/import").await.token();
        self.upload_with(&token, name, content).await
    }

    pub async fn upload_with(&mut self, token: &str, name: &str, content: &[u8]) -> Page {
        let mut body = format!(
            "--edge\r\nContent-Disposition: form-data; name=\"csrf\"\r\n\r\n{token}\r\n\
             --edge\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        body.extend(content);
        body.extend(b"\r\n--edge--\r\n");
        self.send_as(
            "POST",
            "/import",
            body,
            "multipart/form-data; boundary=edge",
        )
        .await
    }

    async fn send(&mut self, method: &str, path: &str, body: String) -> Page {
        let kind = "application/x-www-form-urlencoded";
        self.send_as(method, path, body.into_bytes(), kind).await
    }

    async fn send_as(&mut self, method: &str, path: &str, body: Vec<u8>, kind: &str) -> Page {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", kind);
        for (name, value) in &self.headers {
            request = request.header(name, value);
        }
        if !self.cookies.is_empty() {
            let cookies: Vec<_> = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            request = request.header("cookie", cookies.join("; "));
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        let page = Page {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        };
        for cookie in page.set_cookies() {
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            if value.is_empty() {
                self.cookies.remove(name);
            } else {
                self.cookies.insert(name.into(), value.into());
            }
        }
        page
    }
}
