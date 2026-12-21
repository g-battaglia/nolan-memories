//! Serve one authorized snapshot to one browser. No files, ongoing server or write API.
use crate::{
    policy::{self, Access, Mode, Scope},
    store,
};
use anyhow::{Result, bail, ensure};
use rusqlite::Connection;
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// Accept only the exact one-use URL on our loopback address, not a rebinding host.
fn authorized(stream: &TcpStream, key: &str) -> Result<bool> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut request = BufReader::new(stream.take(8192));
    let mut line = String::new();
    request.read_line(&mut line)?;
    if line != format!("GET /{key} HTTP/1.1\r\n") {
        return Ok(false);
    }
    let expected = stream.local_addr()?.to_string();
    let mut host = false;
    loop {
        line.clear();
        if request.read_line(&mut line)? == 0 {
            return Ok(false);
        }
        if line == "\r\n" {
            return Ok(host);
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("host")
        {
            if host || value.trim() != expected {
                return Ok(false);
            }
            host = true;
        }
    }
}

/// Recheck policy immediately before reading, and embed untrusted notes only as JSON.
pub fn launch(
    db: &Connection,
    dir: &Path,
    access: &Access,
    no_open: bool,
    json: bool,
) -> Result<()> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let key: String = db.query_row("SELECT hex(randomblob(24))", [], |r| r.get(0))?;
    let url = format!("http://{}/{key}", listener.local_addr()?);
    let opener = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "/usr/bin/xdg-open"
    };
    if no_open
        || json
        || Command::new(opener)
            .arg(&url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_err()
    {
        crate::show(json, &url, json!({"url":url}));
        std::io::stdout().flush()?;
    }
    let end = Instant::now() + Duration::from_secs(90);
    while Instant::now() < end {
        let mut client = match listener.accept() {
            Ok((c, _)) => c,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(40));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        client.set_write_timeout(Some(Duration::from_secs(5)))?;
        if !authorized(&client, &key).unwrap_or(false) {
            let _ = client.write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n");
            continue;
        }
        ensure!(
            Instant::now() < end && policy::access(dir)? == *access,
            "access changed or link expired"
        );
        let mut spaces = serde_json::Map::new();
        for (scope, label) in [(Scope::Project, "Project"), (Scope::Global, "Global")] {
            if let Ok(space) = access.space(scope, Mode::Read) {
                spaces.insert(label.into(), json!(store::list(db, space, None)?));
            }
        }
        let data = serde_json::to_string(&spaces)?.replace('<', "\\u003c");
        let page = include_str!("explorer.html")
            .replace("@nonce@", &key)
            .replace("@data@", &data);
        write!(
            client,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; script-src 'nonce-{key}'; style-src 'nonce-{key}'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'\r\nConnection: close\r\n\r\n{page}",
            page.len()
        )?;
        return Ok(());
    }
    bail!("link expired; run memory explore again")
}
