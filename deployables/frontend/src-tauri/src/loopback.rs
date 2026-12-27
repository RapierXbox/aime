//! Takes the answer of a login in the system browser
//!
//! At the end the browser is sent to `http://127.0.0.1:<port>/?state=..&code=..`, or to
//! `/auth/callback?..` where the other side asks for that path. Every website and
//! every program on this computer can connect here too, and browsers open connections they never use.
//! So whatever does not carry our state gets a 404 and the wait goes on.

use std::{collections::HashMap, io, net::SocketAddr, time::Duration};

use log::{info, warn};
use oauth2::CsrfToken;
use tauri::Url;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};

/// Enough to find the phone or to type a password
const BROWSER_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Cookies are shared between all ports of a host, so the head can be bigger than expected
const MAX_HEAD: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 32;

/// The query of the redirect
pub type Answer = HashMap<String, String>;

pub struct Loopback {
    listener: TcpListener,
    addr: SocketAddr,
}

impl Loopback {
    pub async fn bind() -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        Ok(Self { listener, addr })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The first answer that carries `state`, None if there is none in time
    pub async fn answer(self, state: &CsrfToken) -> Option<Answer> {
        timeout(BROWSER_TIMEOUT, self.accept_until(state))
            .await
            .ok()
    }

    async fn accept_until(self, state: &CsrfToken) -> Answer {
        // side by side, one that connects and says nothing must not block the browser
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    match accepted {
                        Ok((stream, _)) => {
                            connections.spawn(serve(stream, state.clone()));
                        }
                        Err(e) => {
                            warn!("could not accept a connection of the browser: {e}");
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
                Some(served) = connections.join_next(), if !connections.is_empty() => {
                    if let Ok(Some(answer)) = served {
                        // the query carries the code, so it stays out of the log
                        info!("the browser came back");
                        return answer;
                    }
                }
            }
        }
    }
}

async fn serve(mut stream: TcpStream, state: CsrfToken) -> Option<Answer> {
    let head = timeout(REQUEST_TIMEOUT, read_head(&mut stream))
        .await
        .ok()??;
    let answer = parse(&head, &state);
    let (status, text) = match answer {
        Some(_) => ("200 OK", "You can close this page and go back to aime."),
        None => ("404 Not Found", "Nothing here."),
    };
    let body = format!("<!doctype html><meta charset=utf-8><title>aime</title><p>{text}</p>");
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
         Content-Security-Policy: default-src 'none'\r\nReferrer-Policy: no-referrer\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // the answer counts even if the browser did not wait for the page
    let written = async {
        stream.write_all(response.as_bytes()).await?;
        stream.shutdown().await
    };
    if !matches!(timeout(REQUEST_TIMEOUT, written).await, Ok(Ok(()))) {
        warn!("could not show the browser that the login is done");
    }
    answer
}

/// Up to the empty line. All of it, closing with unread data can take the response away again
async fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.windows(4).any(|it| it == b"\r\n\r\n") {
        if head.len() > MAX_HEAD || stream.read_buf(&mut head).await.ok()? == 0 {
            return None;
        }
    }
    String::from_utf8(head).ok()
}

pub const CALLBACK: &str = "/auth/callback";

/// "GET /?state=...&code=... HTTP/1.1"
fn parse(head: &str, state: &CsrfToken) -> Option<Answer> {
    let target = head.strip_prefix("GET ")?.split(' ').next()?;
    let (path, _) = target.split_once('?')?;
    if !["/", CALLBACK].contains(&path) {
        return None;
    }
    let url = Url::parse(&format!("http://127.0.0.1{target}")).ok()?;
    let answer: Answer = url.query_pairs().into_owned().collect();
    // compared in constant time, see the oauth2 feature `timing-resistant-secret-traits`
    (CsrfToken::new(answer.get("state")?.clone()) == *state).then_some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn send(addr: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        let _ = stream.read_to_string(&mut response).await;
        response
    }

    #[test]
    fn only_a_redirect_with_our_state_counts() {
        let state = CsrfToken::new("ours".into());
        let answer = parse("GET /?state=ours&code=a%2Bb&scope=x HTTP/1.1\r\n", &state).unwrap();
        assert_eq!(answer["code"], "a+b");
        assert!(parse("GET /auth/callback?state=ours&code=a HTTP/1.1", &state).is_some());
        // the user said no on the page of google
        let refused = parse("GET /?state=ours&error=access_denied HTTP/1.1", &state).unwrap();
        assert!(!refused.contains_key("code"));
        for other in [
            "",
            "GET",
            "GET / HTTP/1.1",
            "GET /favicon.ico HTTP/1.1",
            "GET /?code=abc HTTP/1.1",
            "GET /?state=&code=abc HTTP/1.1",
            "GET /?state=theirs&code=abc HTTP/1.1",
            "GET /?state=ours&state=theirs&code=abc HTTP/1.1",
            "GET /other?state=ours&code=abc HTTP/1.1",
            "GET http://evil/?state=ours&code=abc HTTP/1.1",
            "POST /?state=ours&code=abc HTTP/1.1",
        ] {
            assert_eq!(parse(other, &state), None, "{other}");
        }
    }

    #[tokio::test]
    async fn stray_connections_do_not_end_the_wait() {
        let loopback = Loopback::bind().await.unwrap();
        let addr = loopback.addr();
        assert!(addr.ip().is_loopback());
        let state = CsrfToken::new("ours".into());
        let waiting = tokio::spawn(async move { loopback.answer(&state).await });

        // connects early and never says anything, like the preconnect of a browser
        let _silent = TcpStream::connect(addr).await.unwrap();
        drop(TcpStream::connect(addr).await.unwrap());
        for stray in [
            "GET /favicon.ico HTTP/1.1\r\n\r\n",
            "GET /?state=guess&code=evil HTTP/1.1\r\n\r\n",
        ] {
            assert!(send(addr, stray).await.starts_with("HTTP/1.1 404"));
        }
        let page = send(addr, "GET /?state=ours&code=abc HTTP/1.1\r\nA: b\r\n\r\n").await;
        assert!(page.starts_with("HTTP/1.1 200") && !page.contains("abc"));
        assert_eq!(waiting.await.unwrap().unwrap()["code"], "abc");
        // nobody listens anymore
        assert!(TcpStream::connect(addr).await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn gives_up_when_the_browser_never_comes_back() {
        let loopback = Loopback::bind().await.unwrap();
        let state = CsrfToken::new("ours".into());
        assert_eq!(loopback.answer(&state).await, None);
    }
}
