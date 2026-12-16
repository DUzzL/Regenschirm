//! Tiny XML tag scanner shared by the providers that cannot take an XML
//! dependency (Flatpak offline build): FMI's simple WFS + CAP Atom feeds and
//! MeteoAlarm's `cap:`-prefixed legacy Atom feeds.

pub(crate) fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn open_tag(block: &str, tag: &str) -> Option<(usize, usize)> {
    // Handles <cap:event>..</cap:event>, <BsWfs:Time>..</BsWfs:Time>,
    // <gml:pos ..>..</gml:pos> and unprefixed tags.
    for prefix in ["<cap:", "<BsWfs:", "<gml:", "<om:", "<"] {
        let open = format!("{prefix}{tag}>");
        if let Some(i) = block.find(&open) {
            return Some((i, i + open.len()));
        }
        let open_attr = format!("{prefix}{tag} ");
        if let Some(i) = block.find(&open_attr) {
            let gt = block[i..].find('>')? + i;
            return Some((i, gt + 1));
        }
    }
    None
}

/// First text content of `tag` in `block`, trimmed and unescaped.
pub(crate) fn text(block: &str, tag: &str) -> Option<String> {
    let (_, start) = open_tag(block, tag)?;
    let rest = &block[start..];
    let end = rest.find('<')?;
    Some(unescape(rest[..end].trim()))
}

/// Every text content of a repeated `tag` in `block`.
pub(crate) fn all(block: &str, tag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = block;
    while let Some((_, start)) = open_tag(rest, tag) {
        let after = &rest[start..];
        let Some(end) = after.find('<') else { break };
        out.push(unescape(after[..end].trim()));
        rest = &after[end..];
    }
    out
}

/// CAP polygon text: space-separated `lat,lon` pairs -> ring.
pub(crate) fn polygon_ring(raw: &str) -> Vec<(f64, f64)> {
    raw.split_whitespace()
        .filter_map(|pair| {
            let (lat, lon) = pair.split_once(',')?;
            Some((lat.trim().parse().ok()?, lon.trim().parse().ok()?))
        })
        .collect()
}

pub(crate) fn f64(block: &str, tag: &str) -> Option<f64> {
    let v: f64 = text(block, tag)?.parse().ok()?;
    v.is_finite().then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_cap_and_unprefixed_tags() {
        let xml = r#"<entry><cap:event>Moderate Wind</cap:event><title>T</title>
            <cap:polygon>53.1,4.8 53.2,4.9</cap:polygon><cap:polygon>1,2 3,4 5,6</cap:polygon></entry>"#;
        assert_eq!(text(xml, "event").as_deref(), Some("Moderate Wind"));
        assert_eq!(text(xml, "title").as_deref(), Some("T"));
        assert_eq!(all(xml, "polygon").len(), 2);
        assert_eq!(text(xml, "missing"), None);
        let ring = polygon_ring("53.1,4.8 53.2,4.9 nope");
        assert_eq!(ring.len(), 2);
        assert_eq!(ring[0], (53.1, 4.8));
    }
}
