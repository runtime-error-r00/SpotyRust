//! Ritorno dal browser dopo l'accesso a Spotify.

use std::{net::Ipv4Addr, time::Duration};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::timeout,
};
use url::Url;

use crate::Error;

const BROWSER_TIMEOUT: Duration = Duration::from_secs(300);
/// I browser aprono anche connessioni di riserva su cui non scrivono nulla.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REQUEST: u64 = 8 * 1024;

/// Riceve la risposta di Spotify su una porta locale libera: con PKCE la porta può
/// essere diversa da quella registrata, il percorso no.
pub struct Callback(TcpListener);

impl Callback {
    pub async fn bind() -> std::io::Result<Self> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.map(Self)
    }

    pub fn redirect_uri(&self) -> std::io::Result<String> {
        let port = self.0.local_addr()?.port();
        Ok(format!("http://127.0.0.1:{port}/callback"))
    }

    /// Attende il codice di accesso. `state` prova che la risposta è per noi.
    pub async fn wait(self, state: &str) -> Result<String, Error> {
        let wait = async {
            loop {
                let (mut stream, _) = self.0.accept().await?;
                let Ok(Some(target)) = timeout(REQUEST_TIMEOUT, read_target(&mut stream)).await
                else {
                    continue;
                };
                let result = parse(&target, state);
                let (status, text) = match &result {
                    None => ("404 Not Found", "Pagina non trovata."),
                    Some(Ok(_)) => ("200 OK", "Accesso completato. Torna a Oxide."),
                    Some(Err(_)) => ("200 OK", "Accesso non riuscito. Torna a Oxide."),
                };
                let page = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{text}",
                    text.len()
                );
                // Se il browser ha già chiuso, il codice è comunque valido.
                let _ = stream.write_all(page.as_bytes()).await;
                if let Some(result) = result {
                    return result;
                }
            }
        };
        timeout(BROWSER_TIMEOUT, wait)
            .await
            .unwrap_or(Err(Error::Timeout))
    }
}

/// Percorso richiesto nella prima riga HTTP.
async fn read_target(stream: &mut TcpStream) -> Option<String> {
    let mut request = vec![];
    let mut stream = stream.take(MAX_REQUEST);
    while !request.ends_with(b"\r\n\r\n") {
        if stream.read_buf(&mut request).await.ok()? == 0 {
            return None;
        }
    }
    let request = String::from_utf8(request).ok()?;
    request
        .strip_prefix("GET ")?
        .split(' ')
        .next()
        .map(str::to_owned)
}

/// `None` se la richiesta non è la risposta che aspettiamo.
fn parse(target: &str, state: &str) -> Option<Result<String, Error>> {
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let param = |name| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if url.path() != "/callback" || param("state")? != state {
        return None;
    }
    match param("code") {
        Some(code) => Some(Ok(code)),
        None => Some(Err(Error::Denied(param("error")?))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_our_callback() {
        assert!(matches!(
            parse("/callback?code=abc&state=s", "s"),
            Some(Ok(code)) if code == "abc"
        ));
        assert!(matches!(
            parse("/callback?error=access_denied&state=s", "s"),
            Some(Err(Error::Denied(_)))
        ));
        assert!(parse("/callback?code=abc&state=altro", "s").is_none());
        assert!(parse("/favicon.ico", "s").is_none());
    }

    #[tokio::test]
    async fn waits_through_idle_connections() {
        let callback = Callback::bind().await.unwrap();
        let address = callback.0.local_addr().unwrap();
        let browser = tokio::spawn(async move {
            let _idle = TcpStream::connect(address).await.unwrap();
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream
                .write_all(b"GET /callback?code=abc&state=s HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            let mut page = String::new();
            stream.read_to_string(&mut page).await.unwrap();
            page
        });
        assert_eq!(callback.wait("s").await.unwrap(), "abc");
        assert!(browser.await.unwrap().contains("Accesso completato"));
    }
}
