//! 仅在用户请求时启动的本机配置服务，静态资源随 Espanso 一同打包。
mod model;
mod store;
mod yaml;

use anyhow::{Context, Result};
use hyper::{
    body::HttpBody,
    header,
    service::{make_service_fn, service_fn},
    Body, Method, Request, Response, Server, StatusCode,
};
use rand::{rngs::OsRng, RngCore};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    net::{Ipv4Addr, TcpListener},
    path::Path,
    sync::Arc,
    time::Duration,
};
use store::Store;
pub use store::BACKUPS;
use tokio::sync::oneshot;

pub struct Manager {
    url: String,
    // 持有发送端，宿主进程释放管理器时结束服务。
    _shutdown: oneshot::Sender<()>,
}

struct Session {
    host: String,
    token: String,
    store: Store,
}

impl Manager {
    pub fn start(config: &Path) -> Result<Self> {
        let store = Store::new(config)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let host = listener.local_addr()?.to_string();
        let mut secret = [0u8; 32];
        OsRng.try_fill_bytes(&mut secret)?;
        let token = format!("{:x}", Sha256::digest(&secret));
        // 片段不会被浏览器发送到 HTTP 日志，页面接收后立即清除地址栏中的凭据。
        let url = format!("http://{host}/#{token}");
        let session = Arc::new(Session { host, token, store });
        let (shutdown, closed) = oneshot::channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let server = {
            let _guard = runtime.enter();
            Server::from_tcp(listener)?
                .http1_only(true)
                .http1_header_read_timeout(Duration::from_secs(10))
                .serve(make_service_fn(move |_| {
                    let session = session.clone();
                    async move {
                        Ok::<_, Infallible>(service_fn(move |request| {
                            let session = session.clone();
                            async move { Ok::<_, Infallible>(session.respond(request).await) }
                        }))
                    }
                }))
        };
        std::thread::Builder::new()
            .name("config-manager".into())
            .spawn(move || {
                if let Err(err) = runtime.block_on(server.with_graceful_shutdown(async {
                    let _ = closed.await;
                })) {
                    log::error!("本机配置服务已停止: {err}");
                }
            })?;
        Ok(Self {
            url,
            _shutdown: shutdown,
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

fn response(status: StatusCode, kind: &str, body: impl Into<Body>) -> Response<Body> {
    Response::builder().status(status)
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cross-Origin-Resource-Policy","same-origin")
        .header("Referrer-Policy", "no-referrer")
        .body(body.into()).expect("静态响应头无效")
}

impl Session {
    async fn respond(&self, request: Request<Body>) -> Response<Body> {
        let headers = request.headers();
        let denied = || response(StatusCode::FORBIDDEN, "text/plain", "Forbidden");
        if headers
            .get(header::HOST)
            .is_none_or(|host| host != self.host.as_str())
        {
            return denied();
        }
        let route = request.uri().path();
        if request.method() == Method::GET {
            return match route {
                "/" => response(
                    StatusCode::OK,
                    "text/html; charset=utf-8",
                    include_str!("../web/index.html"),
                ),
                "/app.js" => response(
                    StatusCode::OK,
                    "text/javascript; charset=utf-8",
                    include_str!("../web/app.js"),
                ),
                "/style.css" => response(
                    StatusCode::OK,
                    "text/css; charset=utf-8",
                    include_str!("../web/style.css"),
                ),
                "/icon.png" => response(
                    StatusCode::OK,
                    "image/png",
                    &include_bytes!("../../espanso/src/res/icon.png")[..],
                ),
                _ => response(StatusCode::NOT_FOUND, "text/plain", "Not Found"),
            };
        }
        // 不开放跨域访问。读取配置和写入配置都需要本次会话的随机凭据。
        if request.method() != Method::POST
            || !matches!(route, "/state" | "/change")
            || headers
                .get(header::ORIGIN)
                .is_none_or(|s| s != format!("http://{}", self.host).as_str())
            || headers
                .get(header::AUTHORIZATION)
                .is_none_or(|s| s != format!("Bearer {}", self.token).as_str())
            || headers
                .get(header::CONTENT_TYPE)
                .is_none_or(|s| s != "application/json")
        {
            return denied();
        }
        let change = route == "/change";
        let result = self.process(change, request.into_body()).await;
        let (status, data) = match result {
            Ok(value) => (StatusCode::OK, value),
            Err(err) => (StatusCode::BAD_REQUEST, json!({"error":format!("{err:#}")})),
        };
        response(status, "application/json; charset=utf-8", data.to_string())
    }

    async fn process(&self, change: bool, mut body: Body) -> Result<serde_json::Value> {
        if change {
            let bytes = tokio::time::timeout(Duration::from_secs(10), async {
                let mut bytes = vec![];
                while let Some(chunk) = body.data().await {
                    let chunk = chunk?;
                    anyhow::ensure!(
                        bytes.len() + chunk.len() <= 2 * 1024 * 1024,
                        "单次修改不能超过 2 MiB"
                    );
                    bytes.extend_from_slice(&chunk);
                }
                Ok::<_, anyhow::Error>(bytes)
            })
            .await??;
            let request = serde_json::from_slice(&bytes).context("无法识别修改内容")?;
            self.store.change(request)?;
            Ok(json!({"saved":true}))
        } else {
            self.store.state()
        }
    }
}

#[cfg(test)]
mod tests;
