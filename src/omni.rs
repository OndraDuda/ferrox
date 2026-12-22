//! Chytrý adresní řádek: zkratky hledání (`!yt lopata`), čisté odkazy bez sledovacích
//! parametrů a QR kód pro otevření stránky v mobilu.

/// (zkratka, název, úvodní stránka, hledání – dotaz se přidá na konec)
pub const BANGS: &[(&str, &str, &str, &str)] = &[
    ("yt", "YouTube", "https://www.youtube.com/", "https://www.youtube.com/results?search_query="),
    ("w", "Wikipedie", "https://cs.wikipedia.org/", "https://cs.wikipedia.org/w/index.php?search="),
    ("en", "Wikipedie anglicky", "https://en.wikipedia.org/", "https://en.wikipedia.org/w/index.php?search="),
    ("mapy", "Mapy.com", "https://mapy.com/", "https://mapy.com/cs/zakladni?q="),
    ("gm", "Mapy Google", "https://www.google.com/maps", "https://www.google.com/maps/search/?api=1&query="),
    ("img", "Obrázky Google", "https://images.google.com/", "https://www.google.com/search?udm=2&q="),
    ("tr", "Překladač do češtiny", "https://translate.google.com/?sl=auto&tl=cs", "https://translate.google.com/?sl=auto&tl=cs&text="),
    ("gh", "GitHub", "https://github.com/", "https://github.com/search?q="),
    ("so", "Stack Overflow", "https://stackoverflow.com/", "https://stackoverflow.com/search?q="),
    ("crates", "crates.io", "https://crates.io/", "https://crates.io/search?q="),
    ("npm", "npm", "https://www.npmjs.com/", "https://www.npmjs.com/search?q="),
    ("csfd", "ČSFD", "https://www.csfd.cz/", "https://www.csfd.cz/hledat/?q="),
    ("al", "Alza", "https://www.alza.cz/", "https://www.alza.cz/search.htm?exps="),
    ("zb", "Zboží.cz", "https://www.zbozi.cz/", "https://www.zbozi.cz/hledat/?q="),
    ("steam", "Steam", "https://store.steampowered.com/", "https://store.steampowered.com/search/?term="),
    ("r", "Reddit", "https://www.reddit.com/", "https://www.reddit.com/search/?q="),
    ("g", "Google", "https://www.google.com/", "https://www.google.com/search?q="),
    ("s", "Seznam", "https://www.seznam.cz/", "https://search.seznam.cz/?q="),
    ("ddg", "DuckDuckGo", "https://duckduckgo.com/", "https://duckduckgo.com/?q="),
];

/// `!yt lopata` (nebo `lopata !yt`) → adresa hledání na daném webu. Neznámá zkratka → `None`
/// (hledá se normálně, takže nic nerozbije).
pub fn bang(input: &str, encode: impl Fn(&str) -> String) -> Option<String> {
    let words: Vec<&str> = input.split_whitespace().collect();
    let find = |w: &str| {
        let key = w.strip_prefix('!')?.to_lowercase();
        BANGS.iter().find(|b| b.0 == key)
    };
    let (found, rest) = match words.as_slice() {
        [first, rest @ ..] if find(first).is_some() => (find(first)?, rest),
        [rest @ .., last] => (find(last)?, rest),
        [] => return None,
    };
    if rest.is_empty() {
        return Some(found.2.to_string());
    }
    Some(format!("{}{}", found.3, encode(&rest.join(" "))))
}

/// Je to jen sledovací parametr (reklama, newsletter, sdílení)?
fn is_tracking(key: &str, host: &str) -> bool {
    let k = key.to_ascii_lowercase();
    const EXACT: &[&str] = &[
        "fbclid", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "msclkid", "yclid", "twclid", "ttclid", "igshid",
        "igsh", "mc_cid", "mc_eid", "mkt_tok", "_hsenc", "_hsmi", "vero_id", "oly_anon_id", "oly_enc_id", "wickedid",
        "srsltid", "sznclid", "_openstat", "s_cid", "ml_subscriber", "ml_subscriber_hash",
    ];
    if EXACT.contains(&k.as_str()) || k.starts_with("utm_") || k.starts_with("pk_") || k.starts_with("mtm_") {
        return true;
    }
    let on = |h: &str| host == h || host.ends_with(&format!(".{h}"));
    match k.as_str() {
        "si" => on("youtube.com") || on("youtu.be") || on("spotify.com"),
        "feature" | "pp" => on("youtube.com") || on("youtu.be"),
        "s" | "t" => on("x.com") || on("twitter.com"),
        "ved" | "ei" | "sca_esv" | "sxsrf" | "gs_lcrp" | "gs_lp" | "sourceid" | "oq" | "aqs" | "iflsig" | "sclient" | "uact" => {
            host.starts_with("www.google.") || host.starts_with("google.")
        }
        _ => false,
    }
}

/// Adresa bez sledovacích parametrů – pro zkopírování a sdílení. Ostatní nechá přesně, jak je.
pub fn clean_url(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else { return url.to_string() };
    let (Some(host), Some(query)) = (parsed.host_str(), parsed.query()) else { return url.to_string() };
    if !matches!(parsed.scheme(), "http" | "https") {
        return url.to_string();
    }
    // (na textu dotazu, ne přes query_pairs – ať se zbytek adresy nepřekóduje)
    let kept: Vec<&str> = query
        .split('&')
        .filter(|p| !is_tracking(p.split('=').next().unwrap_or(""), host))
        .collect();
    if kept.len() == query.split('&').count() {
        return url.to_string();
    }
    let mut out = parsed.clone();
    out.set_query((!kept.is_empty()).then(|| kept.join("&")).as_deref());
    out.to_string()
}

/// QR kód jako cesta do SVG: (velikost v modulech včetně okraje, `d`).
pub fn qr_path(text: &str) -> Option<(i32, String)> {
    use qrcodegen::{QrCode, QrCodeEcc};
    let qr = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
    const BORDER: i32 = 3;
    let mut d = String::new();
    for y in 0..qr.size() {
        let mut x = 0;
        while x < qr.size() {
            let start = x;
            while x < qr.size() && qr.get_module(x, y) {
                x += 1;
            }
            if x > start {
                d.push_str(&format!("M{} {}h{}v1h-{}z", start + BORDER, y + BORDER, x - start, x - start));
            }
            x += 1;
        }
    }
    Some((qr.size() + 2 * BORDER, d))
}

/// Další stupeň přiblížení stránky (stejné kroky jako Chrome).
pub fn zoom_step(current: f64, up: bool) -> f64 {
    const STEPS: [f64; 16] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];
    if up {
        STEPS.iter().copied().find(|s| *s > current + 0.01).unwrap_or(STEPS[STEPS.len() - 1])
    } else {
        STEPS.iter().rev().copied().find(|s| *s < current - 0.01).unwrap_or(STEPS[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zkratky_hledani() {
        let enc = |s: &str| s.replace(' ', "+");
        assert_eq!(bang("!yt lopata test", enc).unwrap(), "https://www.youtube.com/results?search_query=lopata+test");
        assert_eq!(bang("lopata !W", enc).unwrap(), "https://cs.wikipedia.org/w/index.php?search=lopata");
        assert_eq!(bang(" !gh ", enc).unwrap(), "https://github.com/");
        assert_eq!(bang("!neznam lopata", enc), None);
        assert_eq!(bang("pozor! lopata", enc), None);
        assert_eq!(bang("yt lopata", enc), None);
        assert_eq!(bang("", enc), None);
        assert_eq!(bang("!yt !gh", enc).unwrap(), "https://www.youtube.com/results?search_query=!gh");
        for (i, b) in BANGS.iter().enumerate() {
            assert!(b.2.starts_with("https://") && b.3.starts_with("https://"), "{}", b.0);
            assert!(BANGS[..i].iter().all(|o| o.0 != b.0), "dvakrát: {}", b.0);
        }
    }

    #[test]
    fn ciste_odkazy() {
        assert_eq!(clean_url("https://x.cz/a?utm_source=fb&id=5&fbclid=abc#kap"), "https://x.cz/a?id=5#kap");
        assert_eq!(clean_url("https://x.cz/a?utm_source=fb"), "https://x.cz/a");
        assert_eq!(clean_url("https://youtu.be/abc?si=XYZ&t=30"), "https://youtu.be/abc?t=30");
        assert_eq!(clean_url("https://www.youtube.com/watch?v=abc&feature=share&t=1m"), "https://www.youtube.com/watch?v=abc&t=1m");
        assert_eq!(clean_url("https://eshop.cz/?s=boty&t=1"), "https://eshop.cz/?s=boty&t=1"); // s/t jen na X
        assert_eq!(clean_url("https://x.com/a/status/1?s=20&t=abc"), "https://x.com/a/status/1");
        // nic ke smazání → beze změny, i když je adresa zvláštně zapsaná
        assert_eq!(clean_url("https://x.cz/?q=a%20b+c&&d"), "https://x.cz/?q=a%20b+c&&d".to_string());
        assert_eq!(clean_url("ferrox://historie"), "ferrox://historie");
        assert_eq!(clean_url("nesmysl"), "nesmysl");
    }

    #[test]
    fn stupne_zoomu() {
        assert_eq!(zoom_step(1.0, true), 1.1);
        assert_eq!(zoom_step(1.0, false), 0.9);
        assert_eq!(zoom_step(4.0, true), 4.0);
        assert_eq!(zoom_step(0.25, false), 0.25);
        assert_eq!(zoom_step(1.17, true), 1.25);
    }

    #[test]
    fn qr() {
        let (size, d) = qr_path("https://qrstv.eu/").unwrap();
        assert!((27..60).contains(&size));
        assert!(d.starts_with("M3 3h7v1h-7z")); // rohová značka
        assert!(qr_path(&"x".repeat(5000)).is_none());
    }
}
