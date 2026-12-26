//! Checks that a poster is an image before it is saved.

use crate::http_client;
use reqwest::Url;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
/// Enough to recognise an image
const HEAD: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poster {
    Image,
    /// Nobody has answered, it may be an image
    Unknown,
    NotImage,
}

pub async fn check(link: &str, is_offline: bool) -> Poster {
    let is_web = |url: &Url| matches!(url.scheme(), "http" | "https") && url.has_host();
    let Some(mut url) = Url::parse(link).ok().filter(is_web) else { return Poster::NotImage };
    if is_offline {
        return Poster::Unknown;
    }
    let load = async {
        for _ in 0..10 {
            // some image hosts refuse unknown clients
            let request = http_client::shared().get(url.clone()).header("User-Agent", "Mozilla/5.0");
            let mut response = request.send().await?;
            let location = response.headers().get("Location").filter(|_| response.status().is_redirection());
            if let Some(next) = location.and_then(|to| to.to_str().ok()).and_then(|to| url.join(to).ok()).filter(is_web) {
                url = next;
                continue;
            }
            let mut head = Vec::new();
            while head.len() < HEAD
                && let Some(chunk) = response.chunk().await?
            {
                head.extend_from_slice(&chunk);
            }
            return Ok(head);
        }
        Ok(Vec::new())
    };
    match tokio::time::timeout(TIMEOUT, load).await {
        Ok(Ok(head)) if is_image(&head) => Poster::Image,
        Ok(Ok(_)) => {
            tracing::warn!("Poster {link} is not an image");
            Poster::NotImage
        }
        Ok(Err::<_, reqwest::Error>(err)) => {
            tracing::warn!("Error check image: {err}");
            Poster::Unknown
        }
        Err(_) => {
            tracing::warn!("Error check image {link}: timeout");
            Poster::Unknown
        }
    }
}

fn is_image(head: &[u8]) -> bool {
    head.starts_with(b"\xff\xd8\xff")
        || head.starts_with(b"\x89PNG\r\n\x1a\n")
        || head.starts_with(b"GIF8")
        || (head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn only_images_are_posters() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 1000];
                let length = stream.read(&mut request).await.unwrap();
                let answer: &[u8] = match &request[..length] {
                    request if request.starts_with(b"GET /moved") => b"HTTP/1.1 302 Found\r\nLocation: /image\r\nContent-Length: 0\r\n\r\n",
                    request if request.starts_with(b"GET /image") => b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\n\r\n\x89PNG\r\n\x1a\n1234",
                    _ => b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n<html>no</html>",
                };
                stream.write_all(answer).await.unwrap();
            }
        });
        assert_eq!(check(&format!("http://{address}/image"), false).await, Poster::Image);
        assert_eq!(check(&format!("http://{address}/moved"), false).await, Poster::Image);
        assert_eq!(check(&format!("http://{address}/page"), false).await, Poster::NotImage);
        assert_eq!(check("http://127.0.0.1:1/image", false).await, Poster::Unknown);
        assert_eq!(check("file:///image", false).await, Poster::NotImage);
    }
}
