//! Read a table (CSV, TSV, JSON, XLSX) from a folder the user allowed. Nothing outside the
//! allowed roots can be read: paths are canonicalised before the check, so "..", links and
//! drive-relative tricks do not escape. No network, no writing.
//!
//! Allowed roots: `<data>/files` (created on first use) plus one absolute folder per line
//! in `<data>/files-allowed.txt`. `<data>` comes from AURIOUN_DATA_DIR, which the Core sets.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub fn allowed_roots() -> Vec<PathBuf> {
    let Some(data) = std::env::var_os("AURIOUN_DATA_DIR").map(PathBuf::from) else { return vec![] };
    let files = data.join("files");
    let _ = std::fs::create_dir_all(&files);
    let mut roots = vec![files];
    if let Ok(t) = std::fs::read_to_string(data.join("files-allowed.txt")) {
        roots.extend(t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(PathBuf::from));
    }
    roots.into_iter().filter_map(|r| r.canonicalize().ok()).collect()
}

/// The canonical path if it lies inside an allowed root; a relative path is taken from the
/// first root (`<data>/files`).
pub fn check_path(p: &str, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let raw = PathBuf::from(p);
    let full = if raw.is_absolute() { raw } else { roots.first().ok_or("no allowed folder")?.join(raw) };
    let c = full.canonicalize().map_err(|e| format!("{}: {e}", full.display()))?;
    if roots.iter().any(|r| c.starts_with(r)) {
        Ok(c)
    } else {
        Err(format!("{} is outside the allowed folders ({})", c.display(), roots.iter().map(|r| r.display().to_string()).collect::<Vec<_>>().join("; ")))
    }
}

// ---- CSV ----------------------------------------------------------------------------------

pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().unwrap_or("");
    let delim = [',', ';', '\t'].into_iter().max_by_key(|d| first.matches(*d).count()).unwrap_or(',');
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            c if c == delim && !quoted => row.push(std::mem::take(&mut field)),
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|f| !f.trim().is_empty()));
    rows
}

// ---- XLSX (zip of XML) --------------------------------------------------------------------

const MAX_ZIP_ENTRY_BYTES: usize = 64 << 20;
const MAX_ZIP_TOTAL_BYTES: usize = 128 << 20;

fn u16le(b: &[u8], i: usize) -> Result<usize, String> {
    let end = i.checked_add(2).ok_or("zip offset overflow")?;
    let s = b.get(i..end).ok_or("truncated zip")?;
    Ok(u16::from_le_bytes([s[0], s[1]]) as usize)
}
fn u32le(b: &[u8], i: usize) -> Result<usize, String> {
    let end = i.checked_add(4).ok_or("zip offset overflow")?;
    let s = b.get(i..end).ok_or("truncated zip")?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

fn unzip_with_limits(b: &[u8], max_entry: usize, max_total: usize) -> Result<Vec<(String, Vec<u8>)>, String> {
    if b.len() < 22 {
        return Err("not a zip file".into());
    }
    let min_eocd = b.len().saturating_sub(22 + 65_535);
    let eocd = (min_eocd..=b.len() - 22)
        .rev()
        .find(|&i| b.get(i..i + 4) == Some(&[0x50, 0x4b, 5, 6]))
        .ok_or("not a zip file")?;
    let n = u16le(b, eocd + 10)?;
    let mut p = u32le(b, eocd + 16)?;
    let mut out = Vec::new();
    let mut total = 0usize;
    for _ in 0..n {
        let cd_end = p.checked_add(46).ok_or("zip offset overflow")?;
        let cd_hdr = b.get(p..cd_end).ok_or("corrupt zip directory")?;
        if !cd_hdr.starts_with(&[0x50, 0x4b, 1, 2]) {
            return Err("corrupt zip directory".into());
        }
        let method = u16le(b, p + 10)?;
        let csize = u32le(b, p + 20)?;
        let nlen = u16le(b, p + 28)?;
        let xlen = u16le(b, p + 30)?;
        let clen = u16le(b, p + 32)?;
        let local = u32le(b, p + 42)?;
        let name_end = cd_end.checked_add(nlen).ok_or("zip offset overflow")?;
        let name_bytes = b.get(cd_end..name_end).ok_or("corrupt zip directory")?;
        let name = String::from_utf8_lossy(name_bytes).to_string();
        let next_p = name_end.checked_add(xlen).and_then(|v| v.checked_add(clen)).ok_or("zip offset overflow")?;
        if next_p > b.len() {
            return Err("corrupt zip directory".into());
        }
        let lhdr_end = local.checked_add(30).ok_or("zip offset overflow")?;
        let lhdr = b.get(local..lhdr_end).ok_or("truncated zip local header")?;
        if !lhdr.starts_with(&[0x50, 0x4b, 3, 4]) {
            return Err("corrupt zip local header".into());
        }
        let lnlen = u16le(b, local + 26)?;
        let lxlen = u16le(b, local + 28)?;
        let data_at = lhdr_end.checked_add(lnlen).and_then(|v| v.checked_add(lxlen)).ok_or("zip offset overflow")?;
        let data_end = data_at.checked_add(csize).ok_or("zip offset overflow")?;
        let raw = b.get(data_at..data_end).ok_or("truncated zip entry")?;

        let remaining = max_total.saturating_sub(total);
        let entry_limit = max_entry.min(remaining);
        let data = match method {
            0 => {
                if raw.len() > entry_limit {
                    return Err(format!("{name}: uncompressed entry exceeds size limit"));
                }
                raw.to_vec()
            }
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(raw, entry_limit)
                .map_err(|e| format!("{name}: {e:?}"))?,
            m => return Err(format!("{name}: unsupported compression {m}")),
        };
        total = total.checked_add(data.len()).ok_or("zip total size overflow")?;
        out.push((name, data));
        p = next_p;
    }
    Ok(out)
}

/// Every file in a zip archive (stored or deflated), from the central directory.
pub fn unzip(b: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    unzip_with_limits(b, MAX_ZIP_ENTRY_BYTES, MAX_ZIP_TOTAL_BYTES)
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Text of every `<tag ...>…</tag>` (non-nested) in `xml`.
fn elements<'a>(xml: &'a str, tag: &str) -> Vec<(&'a str, &'a str)> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        if !after.starts_with([' ', '>', '/']) {
            rest = after;
            continue;
        }
        let Some(gt) = after.find('>') else { break };
        let attrs = &after[..gt];
        if attrs.ends_with('/') {
            out.push((attrs, ""));
            rest = &after[gt + 1..];
            continue;
        }
        let body = &after[gt + 1..];
        let end = body.find(&close).unwrap_or(body.len());
        out.push((attrs, &body[..end]));
        rest = &body[end..];
    }
    out
}

/// Value of attribute `name` (whole name: "Id" does not match "sheetId").
fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let k = format!("{name}=\"");
    let mut from = 0;
    while let Some(i) = attrs[from..].find(&k) {
        let at = from + i;
        let start = at + k.len();
        if at == 0 || attrs.as_bytes()[at - 1].is_ascii_whitespace() {
            let end = attrs[start..].find('"')?;
            return Some(&attrs[start..start + end]);
        }
        from = start;
    }
    None
}

fn text_of(body: &str) -> String {
    elements(body, "t").iter().map(|(_, t)| unescape(t)).collect()
}

fn col_index(r: &str) -> Option<usize> {
    let mut acc = 0usize;
    let mut any = false;
    for c in r.chars().take_while(|c| c.is_ascii_alphabetic()) {
        any = true;
        acc = acc.checked_mul(26)?.checked_add(c.to_ascii_uppercase() as usize - 'A' as usize + 1)?;
        if acc > 16_384 {
            return None;
        }
    }
    any.then(|| acc - 1)
}

/// (sheet names, rows of the chosen sheet).
pub fn parse_xlsx(bytes: &[u8], sheet: Option<&str>) -> Result<(Vec<String>, Vec<Vec<String>>), String> {
    let files = unzip(bytes)?;
    let get = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, d)| String::from_utf8_lossy(d).to_string());
    let wb = get("xl/workbook.xml").ok_or("xl/workbook.xml missing")?;
    let rels = get("xl/_rels/workbook.xml.rels").unwrap_or_default();
    let sheets: Vec<(String, String)> = elements(&wb, "sheet")
        .iter()
        .filter_map(|(a, _)| Some((unescape(attr(a, "name")?), attr(a, "r:id")?.to_string())))
        .collect();
    let names: Vec<String> = sheets.iter().map(|(n, _)| n.clone()).collect();
    let (_, rid) = match sheet {
        Some(s) => sheets.iter().find(|(n, _)| n == s).ok_or(format!("no sheet '{s}' (sheets: {})", names.join(", ")))?,
        None => sheets.first().ok_or("workbook has no sheets")?,
    };
    let target = elements(&rels, "Relationship").iter().find(|(a, _)| attr(a, "Id") == Some(rid)).and_then(|(a, _)| attr(a, "Target")).ok_or("sheet relationship missing")?;
    let path = if let Some(t) = target.strip_prefix('/') { t.to_string() } else { format!("xl/{target}") };
    let xml = get(&path).ok_or(format!("{path} missing"))?;
    let shared: Vec<String> = get("xl/sharedStrings.xml").map(|s| elements(&s, "si").iter().map(|(_, b)| text_of(b)).collect()).unwrap_or_default();
    let mut rows = Vec::new();
    for (_, row) in elements(&xml, "row") {
        let mut cells: Vec<String> = Vec::new();
        for (a, body) in elements(row, "c") {
            let idx = attr(a, "r").and_then(col_index).unwrap_or(cells.len());
            let v = elements(body, "v").first().map(|(_, v)| unescape(v)).unwrap_or_default();
            let val = match attr(a, "t") {
                Some("s") => v.parse::<usize>().ok().and_then(|i| shared.get(i).cloned()).unwrap_or_default(),
                Some("inlineStr") => text_of(body),
                _ => v,
            };
            if cells.len() <= idx {
                cells.resize(idx + 1, String::new());
            }
            cells[idx] = val;
        }
        if cells.iter().any(|c| !c.trim().is_empty()) {
            rows.push(cells);
        }
    }
    Ok((names, rows))
}

// ---- reading ------------------------------------------------------------------------------

fn records(rows: Vec<Vec<String>>, limit: usize) -> Value {
    let mut it = rows.into_iter();
    let header: Vec<String> = it.next().unwrap_or_default().into_iter().enumerate().map(|(i, h)| if h.trim().is_empty() { format!("col{}", i + 1) } else { h.trim().to_string() }).collect();
    let all: Vec<Vec<String>> = it.collect();
    let rows: Vec<Value> = all
        .iter()
        .take(limit)
        .map(|r| Value::Object(header.iter().enumerate().map(|(i, h)| (h.clone(), json!(r.get(i).cloned().unwrap_or_default()))).collect::<Map<_, _>>()))
        .collect();
    json!({"columns": header, "rows": rows, "total_rows": all.len(), "truncated": all.len() > limit})
}

pub fn read(path: &Path, sheet: Option<&str>, limit: usize) -> Result<Value, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() > 50 << 20 {
        return Err("file larger than 50 MB".into());
    }
    let mut v = match ext.as_str() {
        "csv" | "tsv" | "txt" => records(parse_csv(&String::from_utf8_lossy(&bytes)), limit),
        "xlsx" | "xlsm" => {
            let (names, rows) = parse_xlsx(&bytes, sheet)?;
            let mut v = records(rows, limit);
            v["sheets"] = json!(names);
            v
        }
        "json" | "jsonl" => {
            let text = String::from_utf8_lossy(&bytes);
            let items: Vec<Value> = if ext == "jsonl" {
                text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).map_err(|e| e.to_string())).collect::<Result<_, _>>()?
            } else {
                match serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())? {
                    Value::Array(a) => a,
                    Value::Object(o) => o.get("rows").and_then(Value::as_array).cloned().unwrap_or_else(|| vec![Value::Object(o)]),
                    other => vec![other],
                }
            };
            let mut cols: Vec<String> = Vec::new();
            for it in &items {
                for k in it.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default() {
                    if !cols.contains(&k) {
                        cols.push(k);
                    }
                }
            }
            json!({"columns": cols, "rows": items.iter().take(limit).collect::<Vec<_>>(), "total_rows": items.len(), "truncated": items.len() > limit})
        }
        e => return Err(format!("unsupported file type '.{e}' (csv, tsv, txt, json, jsonl, xlsx)")),
    };
    v["path"] = json!(path);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_delimiters_and_bom() {
        let r = parse_csv("\u{feff}a;b;c\n1;\"x;y\";\"say \"\"hi\"\"\"\n\n2;;3\n");
        assert_eq!(r, vec![vec!["a", "b", "c"], vec!["1", "x;y", "say \"hi\""], vec!["2", "", "3"]]);
    }

    #[test]
    fn paths_cannot_escape_the_allowed_root() {
        let root = std::env::temp_dir().join("aurioun-tools-test-root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("ok.csv"), "a\n1\n").unwrap();
        let roots = vec![root.canonicalize().unwrap()];
        assert!(check_path("ok.csv", &roots).is_ok());
        assert!(check_path("../", &roots).is_err());
        assert!(check_path(&std::env::temp_dir().to_string_lossy(), &roots).is_err());
    }

    #[test]
    fn xlsx_from_a_hand_built_zip() {
        // A stored (uncompressed) minimal workbook: one sheet, shared + inline strings.
        let files: Vec<(&str, String)> = vec![
            ("xl/workbook.xml", r#"<workbook><sheets><sheet name="العقارات" sheetId="1" r:id="rId1"/></sheets></workbook>"#.into()),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="rId1" Type="x" Target="worksheets/sheet1.xml"/></Relationships>"#.into()),
            ("xl/sharedStrings.xml", r#"<sst><si><t>النوع</t></si><si><t>منزل</t></si></sst>"#.into()),
            ("xl/worksheets/sheet1.xml", r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="inlineStr"><is><t>price</t></is></c></row><row r="2"><c r="A2" t="s"><v>1</v></c><c r="C2"><v>12</v></c></row></sheetData></worksheet>"#.into()),
        ];
        let mut zip = Vec::new();
        let mut central = Vec::new();
        for (name, data) in &files {
            let off = zip.len() as u32;
            let (n, d) = (name.as_bytes(), data.as_bytes());
            let mut h = vec![0x50, 0x4b, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            h.extend((d.len() as u32).to_le_bytes());
            h.extend((d.len() as u32).to_le_bytes());
            h.extend((n.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            zip.extend(&h);
            zip.extend(n);
            zip.extend(d);
            let mut c = vec![0x50, 0x4b, 1, 2, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
            c.extend((d.len() as u32).to_le_bytes());
            c.extend((d.len() as u32).to_le_bytes());
            c.extend((n.len() as u16).to_le_bytes());
            c.extend([0u8; 12]);
            c.extend(off.to_le_bytes());
            c.extend(n);
            central.extend(c);
        }
        let cd_off = zip.len() as u32;
        zip.extend(&central);
        let mut e = vec![0x50, 0x4b, 5, 6, 0, 0, 0, 0];
        e.extend((files.len() as u16).to_le_bytes());
        e.extend((files.len() as u16).to_le_bytes());
        e.extend((central.len() as u32).to_le_bytes());
        e.extend(cd_off.to_le_bytes());
        e.extend(0u16.to_le_bytes());
        zip.extend(e);
        let (names, rows) = parse_xlsx(&zip, None).unwrap();
        assert_eq!(names, vec!["العقارات"]);
        assert_eq!(rows, vec![vec!["النوع", "price"], vec!["منزل", "", "12"]]);
    }

    fn build_zip(entries: &[(&str, u16, &[u8])]) -> Vec<u8> {
        let mut zip = Vec::new();
        let mut central = Vec::new();
        for (name, method, payload) in entries {
            let off = zip.len() as u32;
            let n = name.as_bytes();
            let mut h = vec![0x50, 0x4b, 3, 4, 20, 0, 0, 0];
            h.extend((*method).to_le_bytes());
            h.extend([0u8; 8]);
            h.extend((payload.len() as u32).to_le_bytes());
            h.extend((payload.len() as u32).to_le_bytes());
            h.extend((n.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes());
            zip.extend(&h);
            zip.extend(n);
            zip.extend(*payload);
            let mut c = vec![0x50, 0x4b, 1, 2, 20, 0, 20, 0, 0, 0];
            c.extend((*method).to_le_bytes());
            c.extend([0u8; 8]);
            c.extend((payload.len() as u32).to_le_bytes());
            c.extend((payload.len() as u32).to_le_bytes());
            c.extend((n.len() as u16).to_le_bytes());
            c.extend([0u8; 12]);
            c.extend(off.to_le_bytes());
            c.extend(n);
            central.extend(c);
        }
        let cd_off = zip.len() as u32;
        zip.extend(&central);
        let mut e = vec![0x50, 0x4b, 5, 6, 0, 0, 0, 0];
        e.extend((entries.len() as u16).to_le_bytes());
        e.extend((entries.len() as u16).to_le_bytes());
        e.extend((central.len() as u32).to_le_bytes());
        e.extend(cd_off.to_le_bytes());
        e.extend(0u16.to_le_bytes());
        zip.extend(e);
        zip
    }

    #[test]
    fn rejects_malformed_and_truncated_zip_headers_without_panicking() {
        assert!(unzip(b"").is_err());
        assert!(unzip(b"PK\x05\x06").is_err());

        let valid = build_zip(&[("a.txt", 0, b"hello")]);
        // Truncate right before end (corrupting central dir/EOCD)
        for cut in 1..valid.len() {
            assert!(unzip(&valid[..cut]).is_err(), "expected error at truncation {cut}");
        }

        // Corrupt central directory filename length (nlen exceeds slice)
        let mut bad_nlen = valid.clone();
        let cd_pos = valid.windows(4).position(|w| w == [0x50, 0x4b, 1, 2]).unwrap();
        bad_nlen[cd_pos + 28] = 255;
        bad_nlen[cd_pos + 29] = 255;
        assert!(unzip(&bad_nlen).is_err());

        // Out-of-bounds local header offset
        let mut bad_local = valid.clone();
        bad_local[cd_pos + 42..cd_pos + 46].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(unzip(&bad_local).is_err());

        // Bad local header signature
        let mut bad_sig = valid.clone();
        bad_sig[0] = 0;
        assert!(unzip(&bad_sig).is_err());

        // Local header truncated inside filename length
        let mut bad_lnlen = valid.clone();
        bad_lnlen[26] = 200;
        bad_lnlen[27] = 200;
        assert!(unzip(&bad_lnlen).is_err());

        // csize overflow beyond end of buffer
        let mut bad_csize = valid;
        bad_csize[cd_pos + 20..cd_pos + 24].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(unzip(&bad_csize).is_err());
    }

    #[test]
    fn rejects_zip_bomb_exceeding_entry_or_total_limit() {
        // Single deflated entry exceeding 64 MiB per-entry cap
        let huge = vec![b'A'; (64 << 20) + 1024];
        let compressed = miniz_oxide::deflate::compress_to_vec(&huge, 1);
        let bomb_single = build_zip(&[("bomb.xml", 8, &compressed)]);
        assert!(unzip(&bomb_single).is_err());

        // Multiple deflated entries each under 64 MiB, totaling > 128 MiB
        let chunk = vec![b'B'; 48 << 20];
        let chunk_deflated = miniz_oxide::deflate::compress_to_vec(&chunk, 1);
        let bomb_total = build_zip(&[
            ("part1.xml", 8, &chunk_deflated),
            ("part2.xml", 8, &chunk_deflated),
            ("part3.xml", 8, &chunk_deflated),
        ]);
        assert!(unzip(&bomb_total).is_err());

        // Stored entry exceeding limit via unzip_with_limits
        let stored_zip = build_zip(&[("big.txt", 0, &[0u8; 2048])]);
        assert!(unzip_with_limits(&stored_zip, 1024, 4096).is_err());
        assert!(unzip_with_limits(&stored_zip, 2048, 2048).is_ok());
    }
}
