//! Tiny XML tag scanner shared by the providers that cannot take an XML
//! dependency (Flatpak offline build): FMI's simple WFS + CAP Atom feeds and
//! MeteoAlarm's `cap:`-prefixed legacy Atom feeds.

pub(crate) fn unescape(s: &str) -> String {
    let named = s
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'");
    // Numeric references first: `&amp;#244;` must stay the literal text "&#244;".
    decode_numeric(&named).replace("&amp;", "&")
}

/// Decode `&#NNN;` and `&#xHH;` character references; unknown ones stay literal.
fn decode_numeric(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("&#") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let (radix, digits) = match after.strip_prefix(['x', 'X']) {
            Some(hex) => (16, hex),
            None => (10, after),
        };
        let decoded = digits.find(';').and_then(|end| {
            let code = u32::from_str_radix(&digits[..end], radix).ok()?;
            Some((char::from_u32(code)?, end))
        });
        match decoded {
            Some((ch, end)) => {
                out.push(ch);
                rest = &digits[end + 1..];
            }
            None => {
                out.push_str("&#");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// All `start..end` blocks in order; the delimiters are included in each slice.
pub(crate) fn blocks<'a>(xml: &'a str, start: &str, end: &str) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(open) = rest.find(start) {
        let segment = &rest[open..];
        let Some(close) = segment.find(end) else { break };
        let block_end = close + end.len();
        out.push(&segment[..block_end]);
        rest = &segment[block_end..];
    }
    out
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
        assert_eq!(blocks("a<x>1</x>b<x>2</x>", "<x>", "</x>"), vec!["<x>1</x>", "<x>2</x>"]);
        // Numeric character references (decimal and hex) are decoded once.
        assert_eq!(unescape("C&#244;te &#x26; &#39;"), "Côte & '");
        assert_eq!(unescape("&amp;#244;"), "&#244;", "double-escaped text stays literal");
        assert_eq!(unescape("&#xD800; &#xZZ;"), "&#xD800; &#xZZ;", "invalid references stay literal");
    }
}
