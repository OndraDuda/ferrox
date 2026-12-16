//! Našeptávání v adresním řádku: weby, stránky a dřívější hledání z historie a záložek.
//!
//! Rust jen připraví seřazený seznam (při každém kliknutí do adresního řádku), samotné
//! vyhledávání při psaní běží v liště (`ui.html`) – bez čekání na odpověď při každé klávese.

use serde_json::{Value, json};
use std::collections::HashMap;
use url::Url;

/// Jedna návštěva z historie.
pub struct Visit<'a> {
    pub url: &'a str,
    pub title: &'a str,
    /// unix čas v sekundách
    pub time: u64,
}

const MAX_SITES: usize = 400;
const MAX_PAGES: usize = 300;
const MAX_SEARCHES: usize = 150;

fn strip_www(host: &str) -> &str {
    host.strip_prefix("www.").unwrap_or(host)
}

/// Adresa bez `https://` a `www.` a bez lomítka na konci – tak, jak ji člověk píše.
fn display(u: &Url) -> String {
    let host = strip_www(u.host_str().unwrap_or(""));
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    let path = u.path().trim_end_matches('/');
    format!("{host}{port}{path}").to_lowercase()
}

/// Dotaz z adresy výsledků vyhledávače (Google, Bing, DuckDuckGo, Seznam).
fn search_query(u: &Url) -> Option<String> {
    let host = strip_www(u.host_str()?);
    let is_search = (host.starts_with("google.") && u.path().starts_with("/search"))
        || (host == "bing.com" && u.path().starts_with("/search"))
        || host == "duckduckgo.com"
        || host == "search.seznam.cz";
    if !is_search {
        return None;
    }
    let q = u.query_pairs().find(|(k, _)| k == "q").map(|(_, v)| v.trim().to_string())?;
    (!q.is_empty() && q.len() <= 200).then_some(q)
}

/// Váha návštěvy: čerstvé návštěvy víc (aby nahoře byly weby, kam chodíš teď).
fn weight(time: u64, now: u64) -> f64 {
    let age_days = now.saturating_sub(time) / 86_400;
    1.0 + match age_days {
        0 => 2.0,
        1..=6 => 1.0,
        7..=29 => 0.5,
        _ => 0.0,
    }
}

#[derive(Default)]
struct Entry {
    score: f64,
    url: String,
    title: String,
    /// titulek patří úvodní stránce webu (u webů chceme „YouTube“, ne název posledního videa)
    root_title: bool,
    last: u64,
}

/// Seznam návrhů: `{"s": [[text, url, titulek], …], "p": […], "q": [[dotaz], …]}`, seřazený podle skóre.
pub fn build<'a>(
    visits: impl Iterator<Item = Visit<'a>>,
    bookmarks: impl Iterator<Item = (&'a str, &'a str)>,
    now: u64,
) -> Value {
    let mut sites: HashMap<String, Entry> = HashMap::new();
    let mut pages: HashMap<String, Entry> = HashMap::new();
    let mut searches: HashMap<String, (f64, String, u64)> = HashMap::new();

    let mut add = |url: &str, title: &str, w: f64, time: u64| {
        let Ok(u) = Url::parse(url) else { return };
        if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() {
            return;
        }
        if let Some(q) = search_query(&u) {
            let e = searches.entry(q.to_lowercase()).or_insert((0.0, q.clone(), 0));
            e.0 += w;
            if time >= e.2 {
                e.1 = q;
                e.2 = time;
            }
            return;
        }
        let host = u.host_str().unwrap_or("");
        let site_key = format!("{}{}", strip_www(host), u.port().map(|p| format!(":{p}")).unwrap_or_default());
        let is_root = u.path() == "/" && u.query().is_none();
        let site = sites.entry(site_key).or_default();
        site.score += w;
        if site.url.is_empty() || is_root {
            // úvodní stránka webu (zachová http/https i www tak, jak je web používá)
            site.url = format!("{}://{}{}/", u.scheme(), host, u.port().map(|p| format!(":{p}")).unwrap_or_default());
        }
        if !title.is_empty() && (is_root || !site.root_title) && time >= site.last {
            site.title = title.to_string();
            site.root_title = is_root;
        }
        site.last = site.last.max(time);

        // konkrétní stránky jen bez parametrů (?…) – ty bývají jednorázové
        if !is_root && u.query().is_none() {
            let mut clean = u.clone();
            clean.set_fragment(None);
            let page = pages.entry(display(&u)).or_default();
            page.score += w;
            page.url = clean.to_string();
            if !title.is_empty() && time >= page.last {
                page.title = title.to_string();
            }
            page.last = page.last.max(time);
        }
    };

    for v in visits {
        add(v.url, v.title, weight(v.time, now), v.time);
    }
    // záložky = silný signál
    for (url, title) in bookmarks {
        add(url, title, 8.0, now);
    }

    let sorted = |map: HashMap<String, Entry>, max: usize| -> Vec<Value> {
        let mut v: Vec<(String, Entry)> = map.into_iter().collect();
        v.sort_by(|a, b| b.1.score.total_cmp(&a.1.score).then(b.1.last.cmp(&a.1.last)));
        v.into_iter().take(max).map(|(text, e)| json!([text, e.url, e.title])).collect()
    };
    let mut q: Vec<(f64, String, u64)> = searches.into_values().collect();
    q.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.2.cmp(&a.2)));

    json!({
        "s": sorted(sites, MAX_SITES),
        "p": sorted(pages, MAX_PAGES),
        "q": q.into_iter().take(MAX_SEARCHES).map(|(_, text, _)| json!([text])).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_sites_pages_and_searches() {
        let now = 1_800_000_000;
        let h = [
            ("https://www.youtube.com/watch?v=abc", "Video – YouTube", now - 100),
            ("https://www.youtube.com/", "YouTube", now - 50),
            ("https://www.youtube.com/watch?v=def", "Jiné video – YouTube", now - 10),
            ("https://github.com/OndraDuda/ferrox", "ferrox", now - 5),
            ("https://www.google.com/search?q=github+ferrox", "github ferrox - Hledat Googlem", now - 3),
            ("https://www.google.com/search?q=GitHub+ferrox", "", now - 2),
            ("https://ferrox.internal/historie", "Historie", now),
            ("file:///C:/x.html", "x", now),
        ];
        let v = build(
            h.iter().map(|(u, t, time)| Visit { url: u, title: t, time: *time }),
            [("https://qrstv.eu/", "QRS Hub")].into_iter(),
            now,
        );
        let sites = v["s"].as_array().unwrap();
        let yt = sites.iter().find(|s| s[0] == "youtube.com").unwrap();
        assert_eq!(yt[1], "https://www.youtube.com/");
        assert_eq!(yt[2], "YouTube");
        assert_eq!(sites[0][0], "youtube.com"); // nejčastěji navštěvovaný web je první
        let qrs = sites.iter().find(|s| s[0] == "qrstv.eu").unwrap(); // záložka bez návštěv
        assert_eq!(qrs[2], "QRS Hub");
        assert!(sites.iter().any(|s| s[0] == "github.com"));
        // výsledky vyhledávání nejsou weby, ale dotazy
        assert!(!sites.iter().any(|s| s[0] == "google.com"));
        let q = v["q"].as_array().unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0][0], "GitHub ferrox");
        let pages = v["p"].as_array().unwrap();
        assert!(pages.iter().any(|p| p[0] == "github.com/ondraduda/ferrox"));
        assert!(!pages.iter().any(|p| p[0].as_str().unwrap().contains("watch")));
        // file:// a neplatné adresy se ignorují
        assert!(!sites.iter().any(|s| s[0].as_str().unwrap().is_empty()));
    }
}
