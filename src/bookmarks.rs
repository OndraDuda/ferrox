//! Záložky z jiných prohlížečů: import z Chrome, Edge, Brave, Opery a Vivaldi (jejich soubor
//! `Bookmarks`), import a export souboru HTML, kterému rozumí všechny prohlížeče.

use crate::store::Bookmark;
use serde_json::Value;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// Prohlížeč (profil), ze kterého jde záložky převzít.
pub struct Source {
    pub name: String,
    path: PathBuf,
}

/// Najde profily prohlížečů postavených na Chromiu, které mají uložené záložky.
pub fn sources() -> Vec<Source> {
    let mut roots: Vec<(&str, PathBuf)> = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = dirs::data_local_dir() {
            roots.push(("Chrome", local.join("Google/Chrome/User Data")));
            roots.push(("Edge", local.join("Microsoft/Edge/User Data")));
            roots.push(("Brave", local.join("BraveSoftware/Brave-Browser/User Data")));
            roots.push(("Vivaldi", local.join("Vivaldi/User Data")));
        }
        if let Some(roaming) = dirs::config_dir() {
            roots.push(("Opera", roaming.join("Opera Software/Opera Stable")));
            roots.push(("Opera GX", roaming.join("Opera Software/Opera GX Stable")));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(app) = dirs::data_dir() {
        roots.push(("Chrome", app.join("Google/Chrome")));
        roots.push(("Edge", app.join("Microsoft Edge")));
        roots.push(("Brave", app.join("BraveSoftware/Brave-Browser")));
        roots.push(("Vivaldi", app.join("Vivaldi")));
        roots.push(("Opera", app.join("com.operasoftware.Opera")));
    }
    #[cfg(target_os = "linux")]
    if let Some(config) = dirs::config_dir() {
        roots.push(("Chrome", config.join("google-chrome")));
        roots.push(("Chromium", config.join("chromium")));
        roots.push(("Edge", config.join("microsoft-edge")));
        roots.push(("Brave", config.join("BraveSoftware/Brave-Browser")));
        roots.push(("Vivaldi", config.join("vivaldi")));
        roots.push(("Opera", config.join("opera")));
    }
    roots.iter().flat_map(|(name, root)| profiles(name, root)).collect()
}

fn profiles(name: &str, root: &Path) -> Vec<Source> {
    let mut dirs = vec![root.to_path_buf(), root.join("Default")];
    let mut more: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("Profile "))
        .map(|e| e.path())
        .collect();
    more.sort();
    dirs.extend(more);
    let found: Vec<PathBuf> = dirs.into_iter().map(|d| d.join("Bookmarks")).filter(|p| p.is_file()).collect();
    let many = found.len() > 1;
    found
        .into_iter()
        .enumerate()
        .map(|(i, path)| Source { name: if many { format!("{name} (profil {})", i + 1) } else { name.to_string() }, path })
        .collect()
}

impl Source {
    pub fn load(&self) -> Option<Vec<Bookmark>> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        Some(from_chromium(&serde_json::from_str(&text).ok()?))
    }
}

fn is_web(url: &str) -> bool {
    let l = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// Soubor `Bookmarks` z Chromia. Lišta záložek zůstane bez složky, vnořené složky se spojí
/// do názvu („Škola / Maturita“).
fn from_chromium(root: &Value) -> Vec<Bookmark> {
    fn walk(node: &Value, folder: &str, out: &mut Vec<Bookmark>, depth: usize) {
        let Some(children) = node["children"].as_array().filter(|_| depth < 30) else { return };
        for c in children {
            let name = c["name"].as_str().unwrap_or("").trim();
            if let Some(url) = c["url"].as_str() {
                if is_web(url) {
                    let title = if name.is_empty() { crate::shields::host_of(url) } else { name.to_string() };
                    out.push(Bookmark { title, url: url.into(), folder: folder.into() });
                }
            } else {
                let sub = if folder.is_empty() { name.to_string() } else { format!("{folder} / {name}") };
                walk(c, &sub, out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    let roots = &root["roots"];
    walk(&roots["bookmark_bar"], "", &mut out, 0);
    walk(&roots["other"], "Ostatní", &mut out, 0);
    walk(&roots["synced"], "Z mobilu", &mut out, 0);
    out
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest.find(';').filter(|e| *e <= 10).and_then(|e| {
            let c = match &rest[1..e] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                n => {
                    let n = n.strip_prefix('#')?;
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, e + 1))
        });
        let (c, len) = known.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Hodnota atributu ze značky (`<A HREF="…">`).
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let start = lower.find(&format!(" {name}="))? + name.len() + 2;
    let rest = &tag[start..];
    let value = match rest.chars().next()? {
        q @ ('"' | '\'') => rest[1..].split(q).next()?,
        _ => rest.split([' ', '>']).next()?,
    };
    Some(unescape(value))
}

/// Soubor HTML se záložkami („Netscape Bookmark File“ – export ze všech prohlížečů).
pub fn from_html(html: &str) -> Vec<Bookmark> {
    let mut out = Vec::new();
    // otevřené složky; `None` = seznam bez názvu (kořen) nebo lišta záložek
    let mut stack: Vec<Option<String>> = Vec::new();
    let mut next: Option<String> = None;
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        rest = &rest[i..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[..=end];
        let after = &rest[end + 1..];
        let name: String = tag[1..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '/').collect::<String>().to_ascii_lowercase();
        let text = || unescape(after.split('<').next().unwrap_or("")).trim().to_string();
        match name.as_str() {
            "h3" => {
                let bar = attr(tag, "personal_toolbar_folder").is_some_and(|v| v.eq_ignore_ascii_case("true"));
                next = (!bar).then(text);
            }
            "dl" => stack.push(next.take()),
            "/dl" => {
                stack.pop();
            }
            "a" => {
                if let Some(url) = attr(tag, "href").filter(|u| is_web(u)) {
                    let title = text();
                    let folder: Vec<&str> = stack.iter().flatten().map(String::as_str).filter(|f| !f.is_empty()).collect();
                    out.push(Bookmark {
                        title: if title.is_empty() { crate::shields::host_of(&url) } else { title },
                        url,
                        folder: folder.join(" / "),
                    });
                }
            }
            _ => {}
        }
        rest = after;
    }
    out
}

/// Záložky jako soubor HTML pro jiné prohlížeče.
pub fn to_html(list: &[Bookmark]) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    );
    let line = |b: &Bookmark| format!("<DT><A HREF=\"{}\">{}</A>\n", escape(&b.url), escape(&b.title));
    out.push_str("<DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Lišta záložek</H3>\n<DL><p>\n");
    list.iter().filter(|b| b.folder.is_empty()).for_each(|b| out.push_str(&line(b)));
    out.push_str("</DL><p>\n");
    for folder in folders(list) {
        out.push_str(&format!("<DT><H3>{}</H3>\n<DL><p>\n", escape(&folder)));
        list.iter().filter(|b| b.folder == folder).for_each(|b| out.push_str(&line(b)));
        out.push_str("</DL><p>\n");
    }
    out.push_str("</DL><p>\n");
    out
}

/// Názvy složek v pořadí, v jakém se v záložkách objevují.
pub fn folders(list: &[Bookmark]) -> Vec<String> {
    let mut seen = HashSet::new();
    list.iter().filter(|b| !b.folder.is_empty() && seen.insert(&b.folder)).map(|b| b.folder.clone()).collect()
}

/// Přidá nové záložky (podle adresy – co už tam je, zůstane beze změny). Vrací, kolik přibylo.
pub fn merge(list: &mut Vec<Bookmark>, new: Vec<Bookmark>) -> usize {
    let mut have: HashSet<String> = list.iter().map(|b| b.url.clone()).collect();
    let before = list.len();
    list.extend(new.into_iter().filter(|b| have.insert(b.url.clone())));
    list.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(title: &str, url: &str, folder: &str) -> Bookmark {
        Bookmark { title: title.into(), url: url.into(), folder: folder.into() }
    }

    #[test]
    fn chromium() {
        let json: Value = serde_json::from_str(
            r#"{"roots":{"bookmark_bar":{"children":[
                {"type":"url","name":"GitHub","url":"https://github.com/"},
                {"type":"url","name":"skript","url":"javascript:alert(1)"},
                {"type":"folder","name":"Škola","children":[
                    {"type":"url","name":"","url":"https://www.skolaonline.cz/x"},
                    {"type":"folder","name":"Maturita","children":[{"type":"url","name":"ČJ","url":"https://cj.cz/"}]}]}]},
              "other":{"children":[{"type":"url","name":"Jiné","url":"http://jine.cz/"}]},"synced":{"children":[]}},"version":1}"#,
        )
        .unwrap();
        assert_eq!(
            from_chromium(&json),
            [
                b("GitHub", "https://github.com/", ""),
                b(&crate::shields::host_of("https://www.skolaonline.cz/x"), "https://www.skolaonline.cz/x", "Škola"),
                b("ČJ", "https://cj.cz/", "Škola / Maturita"),
                b("Jiné", "http://jine.cz/", "Ostatní"),
            ]
        );
    }

    #[test]
    fn html_tam_a_zpet() {
        let list = vec![
            b("A & B <test> \"x\"", "https://a.cz/?q=1&r=2", ""),
            b("Druhá", "https://b.cz/", "Škola / Maturita"),
            b("Třetí", "https://c.cz/", ""),
        ];
        let mut back = from_html(&to_html(&list));
        back.sort_by(|x, y| x.url.cmp(&y.url));
        assert_eq!(back, list);
    }

    #[test]
    fn html_z_firefoxu() {
        let html = "<!DOCTYPE NETSCAPE-Bookmark-file-1><H1>Menu</H1><DL><p>\n<DT><A HREF=\"https://x.cz/\" ADD_DATE=\"1\" ICON=\"data:image/png;base64,AA==\">X&#39;s</A>\n\
            <DT><H3 ADD_DATE=\"1\">Práce</H3><DL><p><DT><A HREF='place:sort=8'>chytrá</A><DT><A href=\"http://y.cz/\"></A></DL><p>\
            <DT><H3 PERSONAL_TOOLBAR_FOLDER=\"true\">Lišta</H3><DL><p><DT><A HREF=\"https://z.cz/\">Z &amp; Z</A></DL><p></DL>";
        assert_eq!(
            from_html(html),
            [b("X's", "https://x.cz/", ""), b("y.cz", "http://y.cz/", "Práce"), b("Z & Z", "https://z.cz/", "")]
        );
        assert!(from_html("<a href=").is_empty());
        assert_eq!(unescape("a & b &nic; &#x10D; &"), "a & b &nic; č &");
    }

    #[test]
    fn slouceni() {
        let mut list = vec![b("Moje", "https://a.cz/", "")];
        assert_eq!(merge(&mut list, vec![b("Cizí", "https://a.cz/", "X"), b("B", "https://b.cz/", "X"), b("B2", "https://b.cz/", "Y")]), 1);
        assert_eq!(list, [b("Moje", "https://a.cz/", ""), b("B", "https://b.cz/", "X")]);
        assert_eq!(folders(&list), ["X"]);
    }
}
