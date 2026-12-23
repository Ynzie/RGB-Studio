//! What the app fetches from the internet: updates from GitHub, GIFs picked in
//! the GIPHY search, and Steam's Workshop.

use url::Url;

/// Only giphy.com itself or a name under it, over https.
fn giphy_address(url: &str) -> Option<Url> {
    let url = Url::parse(url).ok()?;
    is_giphy(&url).then_some(url)
}

fn is_giphy(url: &Url) -> bool {
    let host = url.host_str().unwrap_or("");
    url.scheme() == "https"
        && (host == "giphy.com" || host.ends_with(".giphy.com"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
}

/// The file a GIF is kept as.
fn gif_name(id: &str) -> Option<String> {
    let id: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .collect();
    (!id.is_empty()).then(|| format!("{id}.gif"))
}

#[cfg(windows)]
pub use client::{download_gif, GitHub, Steam};

#[cfg(windows)]
mod client {
    use super::*;
    use crate::workshop::Web;
    use reqwest::{header, redirect, Client, RequestBuilder};
    use rgb_core::updater::{Body, Fetch, Response, USER_AGENT};
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const CONNECT_WITHIN: Duration = Duration::from_secs(20);
    const MAX_GIF: usize = 60 * 1024 * 1024;

    /// The message with its causes: reqwest's own says little.
    fn reason(error: reqwest::Error) -> String {
        let error = error.without_url();
        let mut text = error.to_string();
        let mut cause = std::error::Error::source(&error);
        while let Some(error) = cause {
            text = format!("{text}: {error}");
            cause = error.source();
        }
        text
    }

    /// For those who check every address themselves. So redirects are answers.
    fn without_redirects(user_agent: &str) -> Result<Client, String> {
        Client::builder()
            .user_agent(user_agent)
            .redirect(redirect::Policy::none())
            .https_only(true)
            .connect_timeout(CONNECT_WITHIN)
            .build()
            .map_err(reason)
    }

    async fn send(request: RequestBuilder) -> Result<Response, String> {
        let response = request.send().await.map_err(reason)?;
        let location = response.headers().get(header::LOCATION);
        Ok(Response {
            status: response.status().as_u16(),
            location: location.and_then(|l| Some(l.to_str().ok()?.to_string())),
            content_length: response.content_length(),
            body: Box::new(Rest(response)),
        })
    }

    /// Asks GitHub for the updater.
    pub struct GitHub(Client);

    impl GitHub {
        pub fn new() -> Result<GitHub, String> {
            without_redirects(USER_AGENT).map(GitHub)
        }
    }

    #[async_trait::async_trait]
    impl Fetch for GitHub {
        async fn get(&self, url: &Url, accept: &str) -> Result<Response, String> {
            send(self.0.get(url.clone()).header(header::ACCEPT, accept)).await
        }
    }

    /// Asks Steam for the Workshop's list. Without cookies, so nobody is signed
    /// in.
    pub struct Steam(Client);

    impl Steam {
        pub fn new() -> Result<Steam, String> {
            without_redirects("RGB-Studio").map(Steam)
        }
    }

    #[async_trait::async_trait]
    impl Web for Steam {
        async fn send(&self, url: &Url, form: Option<&str>) -> Result<Response, String> {
            const FORM: &str = "application/x-www-form-urlencoded";
            let request = match form {
                None => self.0.get(url.clone()),
                Some(form) => {
                    let request = self.0.post(url.clone()).body(form.to_string());
                    request.header(header::CONTENT_TYPE, FORM)
                }
            };
            // Tags and errors in the language that they are read in.
            send(request.header(header::ACCEPT_LANGUAGE, "en")).await
        }
    }

    struct Rest(reqwest::Response);

    #[async_trait::async_trait]
    impl Body for Rest {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, String> {
            let chunk = self.0.chunk().await.map_err(reason)?;
            Ok(chunk.map(|bytes| bytes.to_vec()))
        }
    }

    /// Keeps a GIF from GIPHY in a file, so that the cooler can play it. One
    /// that is there already isn't fetched again.
    pub async fn download_gif(dir: PathBuf, url: &str, id: &str) -> Result<PathBuf, String> {
        let url = giphy_address(url).ok_or("Only giphy.com URLs are allowed")?;
        let file = dir.join(gif_name(id).ok_or("That GIF has no name")?);
        if file.is_file() {
            return Ok(file);
        }
        let only_giphy = redirect::Policy::custom(|to| {
            if is_giphy(to.url()) && to.previous().len() < 5 {
                to.follow()
            } else {
                to.error("it leads away from giphy.com")
            }
        });
        let client = Client::builder()
            .redirect(only_giphy)
            .https_only(true)
            .connect_timeout(CONNECT_WITHIN)
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(reason)?;
        let mut response = client.get(url).send().await.map_err(reason)?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(format!("Download failed: HTTP {status}"));
        }
        const TOO_BIG: &str = "That GIF is too big (over 60 MB)";
        if response
            .content_length()
            .is_some_and(|l| l > MAX_GIF as u64)
        {
            return Err(TOO_BIG.into());
        }
        let mut gif = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(reason)? {
            if gif.len() + chunk.len() > MAX_GIF {
                return Err(TOO_BIG.into());
            }
            gif.extend_from_slice(&chunk);
        }
        tokio::task::spawn_blocking(move || {
            save(&file, &gif).map_err(|e| e.to_string())?;
            Ok(file)
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// The file is there only once it is complete.
    fn save(file: &Path, content: &[u8]) -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        let part = file.with_extension("part");
        let _ = fs::remove_file(&part);
        fs::File::create_new(&part)?.write_all(content)?;
        fs::rename(&part, file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn giphy_url_check() {
        for good in [
            "https://giphy.com/x.gif",
            "https://media.giphy.com/media/abc/giphy.gif",
            "https://media3.giphy.com/media/abc/giphy.gif?cid=1&ep=v1",
            "HTTPS://I.GIPHY.COM/a.gif",
        ] {
            assert!(giphy_address(good).is_some(), "{good}");
        }
        for bad in [
            "http://media.giphy.com/a.gif",
            "https://giphy.com.evil.com/a.gif",
            "https://evilgiphy.com/a.gif",
            "https://evil.com/giphy.com/a.gif",
            "https://giphy.com@evil.com/a.gif",
            "https://user@giphy.com/a.gif",
            "https://giphy.com:8443/a.gif",
            "https://evil.com\\@giphy.com/a.gif",
            "file:///C:/giphy.com/a.gif",
            "",
        ] {
            assert!(giphy_address(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_gif_id_can_only_name_a_file_in_the_folder() {
        assert_eq!(gif_name("aB3_x-9").as_deref(), Some("aB3_x-9.gif"));
        assert_eq!(gif_name("..\\..\\evil").as_deref(), Some("evil.gif"));
        assert_eq!(gif_name("../.."), None);
        assert_eq!(gif_name(""), None);
    }
}
