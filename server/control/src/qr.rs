//! A QR code as inline SVG, for the subscription link on the order page.
//! Drawn on the server: no image request, no script.

use qrcodegen::{QrCode, QrCodeEcc};

/// Light modules around the symbol, as the QR standard asks.
const QUIET: i32 = 4;

/// `text` as an SVG QR code (error correction M), black on white whatever
/// the page's colours, so phone cameras read it in dark mode too. `label`
/// is its accessible name, a fixed text put in as is (no `"`, `<`, `&`).
/// `None` if the text is too long for a QR code.
pub fn svg(text: &str, label: &'static str) -> Option<String> {
    let qr = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let size = qr.size();
    let full = size + 2 * QUIET;
    let mut path = String::new();
    for y in 0..size {
        let mut x = 0;
        while x < size {
            if !qr.get_module(x, y) {
                x += 1;
                continue;
            }
            // One run of dark modules on the row: a single rectangle.
            let start = x;
            while x < size && qr.get_module(x, y) {
                x += 1;
            }
            path.push_str(&format!(
                "M{} {}h{}v1h-{}z",
                start + QUIET,
                y + QUIET,
                x - start,
                x - start
            ));
        }
    }
    Some(format!(
        "<svg class=\"qr\" xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {full} {full}\" \
         role=\"img\" aria-label=\"{}\" shape-rendering=\"crispEdges\">\
         <rect width=\"{full}\" height=\"{full}\" fill=\"#fff\"/><path fill=\"#000\" d=\"{path}\"/></svg>",
        label
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_a_square_symbol_with_a_quiet_zone() {
        let s = svg("https://shop.example:8443/sub/abc", "QR code").unwrap();
        // 33 bytes at level M: version 3, 29 modules, plus 2 × 4.
        assert!(s.contains("viewBox=\"0 0 37 37\""), "{s}");
        // The top-left finder pattern starts at the quiet zone: 7 dark.
        assert!(s.contains("M4 4h7v1h-7z"), "{s}");
        assert!(s.contains("aria-label=\"QR code\""), "{s}");
        assert!(svg(&"x".repeat(5000), "QR").is_none());
    }
}
