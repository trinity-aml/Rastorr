//! Keeps passwords and keys out of the log, which people show to others when they ask for help.

use regex::{Captures, Regex};
use std::borrow::Cow;
use std::sync::LazyLock;

static MAGNET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"(?i)magnet:\?[^\s"'<>]+"#).ok());
/// Scheme, account, host and the rest
static ADDRESS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"([A-Za-z][A-Za-z0-9+.-]*://)(?:[^\s"'<>/?#]*@)?([^\s"'<>/?#|]*)([^\s"'<>]*)"#).ok());

/// Leaves only the host of an address: trackers and indexers have keys in the rest. Of a magnet link the hash
/// and the name stay.
pub fn hide(text: &str) -> Cow<'_, str> {
    let mut text = Cow::Borrowed(text);
    if text.to_ascii_lowercase().contains("magnet:?")
        && let Some(magnet) = &*MAGNET
    {
        text = magnet.replace_all(&text, |link: &Captures| without_trackers(&link[0])).into_owned().into();
    }
    if text.contains("://")
        && let Some(address) = &*ADDRESS
    {
        text = address.replace_all(&text, |parts: &Captures| {
            // the sentence may go on after the address
            let path = parts[3].trim_end_matches([')', ']', ',', ':', ';', '.']);
            let (end, rest) = (&parts[3][path.len()..], if path.len() > 1 { "/…" } else { "" });
            format!("{}{}{rest}{end}", &parts[1], &parts[2])
        }).into_owned().into();
    }
    text
}

fn without_trackers(link: &str) -> String {
    let (start, parameters) = link.split_at("magnet:?".len());
    let is_kept = |part: &&str| ["xt=", "dn="].iter().any(|name| part.get(..3).is_some_and(|start| start.eq_ignore_ascii_case(name)));
    let kept: Vec<&str> = parameters.split('&').filter(is_kept).collect();
    format!("{start}{}", kept.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_do_not_get_into_the_log() {
        for (text, want) in [
            ("no links: here", "no links: here"),
            ("Tracker http://t.org/ann?pk=SECRET: timeout", "Tracker http://t.org/…: timeout"),
            ("Tracker udp://t.org:80/SECRET/announce", "Tracker udp://t.org:80/…"),
            ("list (https://x.io/a/SECRET): 404", "list (https://x.io/…): 404"),
            ("(see http://t.org/SECRET)", "(see http://t.org/…)"),
            ("jackett http://10.0.0.2:9117|SECRET|name", "jackett http://10.0.0.2:9117/…"),
            ("proxy socks5://user:SEC@RET@10.0.0.1:1080 is used", "proxy socks5://10.0.0.1:1080 is used"),
            ("open http://127.0.0.1:8090/ now", "open http://127.0.0.1:8090 now"),
            ("two http://a/SECRET, https://[::1]:80/SECRET", "two http://a/…, https://[::1]:80/…"),
            ("add torrent magnet:?xt=urn:btih:ab&tr=http%3A%2F%2Ft%2FSECRET&DN=Имя&tr=udp://t/SECRET ok", "add torrent magnet:?xt=urn:btih:ab&DN=Имя ok"),
        ] {
            assert_eq!(hide(text), want);
        }
    }
}
