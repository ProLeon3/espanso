//! 用独立目录和真实进程覆盖本机服务、保存及另一个 Espanso 进程的配置加载。
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::Duration,
};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn post(addr: SocketAddr, route: &str, origin: &str, token: &str, body: &Value) -> (u16, String) {
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let payload = body.to_string();
    write!(stream,
        "POST /{route} HTTP/1.1\r\nHost: {addr}\r\nOrigin: {origin}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, data) = response.split_once("\r\n\r\n").unwrap();
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        data.into(),
    )
}

#[test]
fn local_service_saves_for_next_launch() {
    let dir = tempdir::TempDir::new("espanso-manager").unwrap();
    fs::create_dir(dir.path().join("packages")).unwrap();
    let exe = env!("CARGO_BIN_EXE_espanso");
    let command = || {
        let mut cmd = Command::new(exe);
        cmd.env("ESPANSO_CONFIG_DIR", dir.path())
            .env("ESPANSO_RUNTIME_DIR", dir.path())
            .env("ESPANSO_PACKAGE_DIR", dir.path().join("packages"));
        cmd
    };
    let mut child = ChildGuard(
        command()
            .args(["manager", "--no-open"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let out = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // 持续读取输出，直到子进程退出；会话地址不写入测试日志。
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if line.starts_with("http://") {
                let _ = tx.send(line);
            }
        }
    });
    let url = rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let (origin, token) = url.split_once("/#").unwrap();
    let addr: SocketAddr = origin.trim_start_matches("http://").parse().unwrap();
    assert!(addr.ip().is_loopback());
    assert_eq!(post(addr, "state", origin, "invalid", &json!({})).0, 403);
    assert_eq!(
        post(addr, "change", "https://example.invalid", token, &json!({})).0,
        403
    );
    let (status, data) = post(addr, "state", origin, token, &json!({}));
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(&data).unwrap();
    let revision = &state["files"][0]["revision"];
    let save = json!({"path":"match/base.yml","revision":revision,"action":"save","triggers":[":hello"],"replace":"你好，世界！"});
    assert_eq!(post(addr, "change", origin, token, &save).0, 200);
    assert_eq!(post(addr, "change", origin, token, &save).0, 400);
    drop(child);
    assert!(fs::read_to_string(dir.path().join("match/base.yml"))
        .unwrap()
        .contains("你好，世界！"));
    let result = command()
        .args(["match", "list", "--json"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{:?}", result.stderr);
    let rules: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(rules
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["triggers"][0] == ":hello" && r["replace"] == "你好，世界！"));
}
