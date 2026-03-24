// src/parser/detect.rs — BOM detection, line ending detection, delimiter sniffing.
// Step 3 of 20. Acceptance gate: unit tests for BOM, CRLF, delimiter.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use crate::types::{BomType, Delimiter, LineEnding};

/// How many bytes to read for detection heuristics.
const SNIFF_BYTES: usize = 8192;

/// Detect BOM type from the first bytes of a file.
pub fn detect_bom(data: &[u8]) -> BomType {
    if data.len() >= 3 && data[0] == 0xEF && data[1] == 0xBB && data[2] == 0xBF {
        BomType::Utf8
    } else if data.len() >= 2 && data[0] == 0xFF && data[1] == 0xFE {
        BomType::Utf16Le
    } else if data.len() >= 2 && data[0] == 0xFE && data[1] == 0xFF {
        BomType::Utf16Be
    } else {
        BomType::None
    }
}

/// Number of bytes consumed by a BOM prefix.
pub fn bom_len(bom: BomType) -> usize {
    match bom {
        BomType::None => 0,
        BomType::Utf8 => 3,
        BomType::Utf16Le | BomType::Utf16Be => 2,
    }
}

/// Strip the BOM prefix from a byte slice if present.
pub fn strip_bom(data: &[u8]) -> &[u8] {
    let bom = detect_bom(data);
    &data[bom_len(bom)..]
}

/// Detect line ending style from a sample of file content.
/// Only inspects content after BOM (if any).
pub fn detect_line_ending(data: &[u8]) -> LineEnding {
    let clean = strip_bom(data);
    let mut has_crlf = false;
    let mut has_lf = false;
    let mut has_cr = false;

    let mut i = 0;
    while i < clean.len() {
        if clean[i] == b'\r' {
            if i + 1 < clean.len() && clean[i + 1] == b'\n' {
                has_crlf = true;
                i += 2;
                continue;
            } else {
                has_cr = true;
            }
        } else if clean[i] == b'\n' {
            has_lf = true;
        }
        i += 1;
    }

    match (has_crlf, has_lf, has_cr) {
        (true, false, false) => LineEnding::CrLf,
        (false, true, false) => LineEnding::Lf,
        (false, false, true) => LineEnding::Cr,
        (false, false, false) => LineEnding::Lf, // No newlines found, default.
        _ => LineEnding::Mixed,
    }
}

/// Detect the CSV delimiter by counting candidate separators in the
/// first few lines. The candidate with the most consistent count
/// across lines wins.
///
/// Strategy: for each candidate delimiter, count occurrences per line.
/// The best delimiter has the lowest variance in per-line counts
/// (excluding zero-count lines) and a non-trivial count.
pub fn detect_delimiter(data: &[u8]) -> Delimiter {
    let clean = strip_bom(data);
    let text = String::from_utf8_lossy(clean);

    // Normalize line endings for splitting.
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized
        .split('\n')
        .filter(|l| !l.is_empty())
        .take(20) // Enough lines for a good signal.
        .collect();

    if lines.is_empty() {
        return Delimiter::Comma; // Default.
    }

    let candidates: &[(u8, Delimiter)] = &[
        (b',', Delimiter::Comma),
        (b'\t', Delimiter::Tab),
        (b';', Delimiter::Semicolon),
        (b'|', Delimiter::Pipe),
    ];

    let mut best_delim = Delimiter::Comma;
    let mut best_score = f64::MAX;

    for &(byte, delim) in candidates {
        let counts: Vec<usize> = lines
            .iter()
            .map(|line| count_unquoted(line, byte))
            .collect();

        // Skip if no occurrences.
        let total: usize = counts.iter().sum();
        if total == 0 {
            continue;
        }

        // All lines should have the same count for a good delimiter.
        let mean = total as f64 / counts.len() as f64;
        if mean < 1.0 {
            continue; // Need at least 1 separator per line on average.
        }

        let variance = counts
            .iter()
            .map(|&c| {
                let diff = c as f64 - mean;
                diff * diff
            })
            .sum::<f64>()
            / counts.len() as f64;

        // Score: lower variance is better. Tie-break on higher mean count
        // (more columns = more likely to be the real delimiter).
        let score = variance - (mean * 0.01);

        if score < best_score {
            best_score = score;
            best_delim = delim;
        }
    }

    best_delim
}

/// Count occurrences of `sep` in `line`, skipping quoted regions.
/// Handles double-quoted CSV fields (RFC 4180).
fn count_unquoted(line: &str, sep: u8) -> usize {
    let bytes = line.as_bytes();
    let mut count = 0;
    let mut in_quotes = false;
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            if in_quotes && i + 1 < bytes.len() && bytes[i + 1] == b'"' {
                i += 2; // Escaped quote.
                continue;
            }
            in_quotes = !in_quotes;
        } else if b == sep && !in_quotes {
            count += 1;
        }
        i += 1;
    }

    count
}

/// Read the first `SNIFF_BYTES` from a file for detection.
pub fn read_sniff_sample(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut buf = vec![0u8; SNIFF_BYTES];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

/// All-in-one detection: BOM + line ending + delimiter from a file path.
pub fn detect_file_properties(
    path: &Path,
) -> io::Result<(BomType, LineEnding, Delimiter)> {
    let sample = read_sniff_sample(path)?;
    let bom = detect_bom(&sample);
    let le = detect_line_ending(&sample);
    let delim = detect_delimiter(&sample);
    Ok((bom, le, delim))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── BOM Detection ──────────────────────────

    #[test]
    fn bom_utf8() {
        let data = b"\xEF\xBB\xBFid,name\n1,Alice\n";
        assert_eq!(detect_bom(data), BomType::Utf8);
        assert_eq!(bom_len(BomType::Utf8), 3);
        assert_eq!(strip_bom(data), b"id,name\n1,Alice\n");
    }

    #[test]
    fn bom_utf16le() {
        let data = b"\xFF\xFEid,name\n";
        assert_eq!(detect_bom(data), BomType::Utf16Le);
        assert_eq!(bom_len(BomType::Utf16Le), 2);
    }

    #[test]
    fn bom_utf16be() {
        let data = b"\xFE\xFFid,name\n";
        assert_eq!(detect_bom(data), BomType::Utf16Be);
        assert_eq!(bom_len(BomType::Utf16Be), 2);
    }

    #[test]
    fn bom_none() {
        let data = b"id,name\n1,Alice\n";
        assert_eq!(detect_bom(data), BomType::None);
        assert_eq!(bom_len(BomType::None), 0);
        assert_eq!(strip_bom(data), data.as_slice());
    }

    #[test]
    fn bom_empty_input() {
        assert_eq!(detect_bom(b""), BomType::None);
    }

    #[test]
    fn bom_too_short_for_utf8() {
        // Only 2 bytes — can't be UTF-8 BOM (needs 3).
        assert_eq!(detect_bom(b"\xEF\xBB"), BomType::None);
    }

    // ── Line Ending Detection ──────────────────

    #[test]
    fn line_ending_lf() {
        let data = b"id,name\n1,Alice\n2,Bob\n";
        assert_eq!(detect_line_ending(data), LineEnding::Lf);
    }

    #[test]
    fn line_ending_crlf() {
        let data = b"id,name\r\n1,Alice\r\n2,Bob\r\n";
        assert_eq!(detect_line_ending(data), LineEnding::CrLf);
    }

    #[test]
    fn line_ending_cr() {
        let data = b"id,name\r1,Alice\r2,Bob\r";
        assert_eq!(detect_line_ending(data), LineEnding::Cr);
    }

    #[test]
    fn line_ending_mixed() {
        let data = b"id,name\r\n1,Alice\n2,Bob\r";
        assert_eq!(detect_line_ending(data), LineEnding::Mixed);
    }

    #[test]
    fn line_ending_no_newlines() {
        let data = b"id,name";
        assert_eq!(detect_line_ending(data), LineEnding::Lf); // Default.
    }

    #[test]
    fn line_ending_with_bom() {
        // BOM should be stripped before detection.
        let data = b"\xEF\xBB\xBFid,name\r\n1,Alice\r\n";
        assert_eq!(detect_line_ending(data), LineEnding::CrLf);
    }

    // ── Delimiter Detection ────────────────────

    #[test]
    fn delim_comma() {
        let data = b"id,name,age\n1,Alice,30\n2,Bob,25\n";
        assert_eq!(detect_delimiter(data), Delimiter::Comma);
    }

    #[test]
    fn delim_tab() {
        let data = b"id\tname\tage\n1\tAlice\t30\n2\tBob\t25\n";
        assert_eq!(detect_delimiter(data), Delimiter::Tab);
    }

    #[test]
    fn delim_semicolon() {
        let data = b"id;name;age\n1;Alice;30\n2;Bob;25\n";
        assert_eq!(detect_delimiter(data), Delimiter::Semicolon);
    }

    #[test]
    fn delim_pipe() {
        let data = b"id|name|age\n1|Alice|30\n2|Bob|25\n";
        assert_eq!(detect_delimiter(data), Delimiter::Pipe);
    }

    #[test]
    fn delim_quoted_fields_dont_confuse() {
        // Commas inside quotes should not count.
        let data = b"id,name,address\n1,Alice,\"123 Main St, Apt 4\"\n2,Bob,\"456 Oak, Suite 7\"\n";
        assert_eq!(detect_delimiter(data), Delimiter::Comma);
    }

    #[test]
    fn delim_tab_with_commas_in_data() {
        // Tab-separated but data contains commas — tab should win
        // because tab has perfect consistency (2 per line).
        let data = b"id\tname\taddress\n1\tAlice\t123 Main St, Apt 4\n2\tBob\t456 Oak, Suite 7\n";
        assert_eq!(detect_delimiter(data), Delimiter::Tab);
    }

    #[test]
    fn delim_with_bom_and_crlf() {
        let data = b"\xEF\xBB\xBFid;name;age\r\n1;Alice;30\r\n2;Bob;25\r\n";
        assert_eq!(detect_delimiter(data), Delimiter::Semicolon);
    }

    #[test]
    fn delim_empty_input_defaults_to_comma() {
        assert_eq!(detect_delimiter(b""), Delimiter::Comma);
    }

    #[test]
    fn delim_single_column_defaults_to_comma() {
        // No separators at all — default to comma.
        let data = b"id\n1\n2\n3\n";
        assert_eq!(detect_delimiter(data), Delimiter::Comma);
    }

    // ── count_unquoted helper ──────────────────

    #[test]
    fn count_unquoted_basic() {
        assert_eq!(count_unquoted("a,b,c", b','), 2);
        assert_eq!(count_unquoted("a\tb\tc", b'\t'), 2);
    }

    #[test]
    fn count_unquoted_skips_quoted() {
        assert_eq!(
            count_unquoted(r#"a,"b,c",d"#, b','),
            2, // Only the commas outside quotes.
        );
    }

    #[test]
    fn count_unquoted_escaped_quotes() {
        // Field: "he said ""hello"", ok" — escaped quotes inside.
        assert_eq!(
            count_unquoted(r#"a,"he said ""hello"", ok",b"#, b','),
            2,
        );
    }

    // ── Delimiter::as_byte ─────────────────────

    #[test]
    fn delimiter_as_byte() {
        assert_eq!(Delimiter::Comma.as_byte(), b',');
        assert_eq!(Delimiter::Tab.as_byte(), b'\t');
        assert_eq!(Delimiter::Semicolon.as_byte(), b';');
        assert_eq!(Delimiter::Pipe.as_byte(), b'|');
        assert_eq!(Delimiter::Custom(b'^').as_byte(), b'^');
    }
}
