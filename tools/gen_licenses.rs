//! Generates `licenses.txt` with full third-party license compliance:
//! project license, mandatory attribution notices (IJG, embedded fonts),
//! per-crate license + copyright overview, full NOTICE files, embedded font
//! licenses, and deduplicated full license texts read directly from the
//! resolved crates in the local Cargo cache.
//!
//! Usage: `cargo run --bin gen_licenses`

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug)]
enum Json {
    Null,
    Bool,
    Num,
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

impl Json {
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
    fn get(&self, k: &str) -> Option<&Json> {
        match self {
            Json::Obj(m) => m.get(k),
            _ => None,
        }
    }
}

struct Parser<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.b.len() && self.b[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn parse_val(&mut self) -> Result<Json, String> {
        self.skip_ws();
        let ch = *self.b.get(self.pos).ok_or("unexpected EOF")?;
        match ch {
            b'"' => self.parse_str().map(Json::Str),
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b't' => self.expect(b"true").map(|_| Json::Bool),
            b'f' => self.expect(b"false").map(|_| Json::Bool),
            b'n' => self.expect(b"null").map(|_| Json::Null),
            b'-' | b'0'..=b'9' => self.parse_num(),
            _ => Err(format!("unexpected byte {} at {}", ch as char, self.pos)),
        }
    }

    fn expect(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.b[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("expected {:?} at {}", lit, self.pos))
        }
    }

    fn parse_str(&mut self) -> Result<String, String> {
        self.pos += 1; // skip opening '"'
        let mut out = String::new();
        while self.pos < self.b.len() {
            let c = self.b[self.pos];
            self.pos += 1;
            if c == b'"' {
                return Ok(out);
            }
            if c == b'\\' {
                let esc = *self.b.get(self.pos).ok_or("EOF in escape")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = std::str::from_utf8(
                            self.b
                                .get(self.pos..self.pos + 4)
                                .ok_or("EOF in \\u escape")?,
                        )
                        .map_err(|e| e.to_string())?;
                        self.pos += 4;
                        let code = u16::from_str_radix(hex, 16).map_err(|e| e.to_string())?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.b.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let hex2 = std::str::from_utf8(
                                self.b
                                    .get(self.pos..self.pos + 4)
                                    .ok_or("EOF in surrogate")?,
                            )
                            .map_err(|e| e.to_string())?;
                            self.pos += 4;
                            let low = u16::from_str_radix(hex2, 16).map_err(|e| e.to_string())?;
                            let combined =
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            if let Some(ch) = char::from_u32(combined) {
                                out.push(ch);
                            }
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        }
                    }
                    other => out.push(other as char),
                }
            } else {
                // Handle multi-byte UTF-8 sequences cleanly
                let start = self.pos - 1;
                let width = if c < 0x80 {
                    1
                } else if c & 0xE0 == 0xC0 {
                    2
                } else if c & 0xF0 == 0xE0 {
                    3
                } else {
                    4
                };
                let end = (start + width).min(self.b.len());
                self.pos = end;
                out.push_str(&String::from_utf8_lossy(&self.b[start..end]));
            }
        }
        Err("unterminated string".into())
    }

    fn parse_num(&mut self) -> Result<Json, String> {
        while self.pos < self.b.len()
            && matches!(
                self.b[self.pos],
                b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E'
            )
        {
            self.pos += 1;
        }
        Ok(Json::Num)
    }

    fn parse_arr(&mut self) -> Result<Json, String> {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws();
            if self.b.get(self.pos) == Some(&b']') {
                self.pos += 1;
                return Ok(Json::Arr(items));
            }
            items.push(self.parse_val()?);
            self.skip_ws();
            match self.b.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at {}", self.pos)),
            }
        }
    }

    fn parse_obj(&mut self) -> Result<Json, String> {
        self.pos += 1;
        let mut map = BTreeMap::new();
        loop {
            self.skip_ws();
            if self.b.get(self.pos) == Some(&b'}') {
                self.pos += 1;
                return Ok(Json::Obj(map));
            }
            let key = self.parse_str()?;
            self.skip_ws();
            if self.b.get(self.pos) != Some(&b':') {
                return Err(format!("expected ':' at {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_val()?;
            map.insert(key, val);
            self.skip_ws();
            match self.b.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(map));
                }
                _ => return Err(format!("expected ',' or '}}' at {}", self.pos)),
            }
        }
    }
}

struct Pkg {
    name: String,
    version: String,
    license: String,
    authors: Vec<String>,
    dir: PathBuf,
}

fn is_license_file(name: &str) -> bool {
    let u = name.to_ascii_uppercase();
    u.starts_with("LICENSE")
        || u.starts_with("LICENCE")
        || u.starts_with("COPYING")
        || u.starts_with("COPYRIGHT")
        || u.starts_with("UNLICENSE")
}

fn is_notice_file(name: &str) -> bool {
    name.to_ascii_uppercase().starts_with("NOTICE")
}

fn normalize_newlines(s: &str) -> String {
    s.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_string()
}

fn is_copyright_line(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.len() > 200 {
        return false;
    }
    let low = t.to_ascii_lowercase();
    // Skip Apache-2.0 appendix placeholders and legal prose mentioning "copyright"
    if low.contains("[yyyy]")
        || low.contains("[name of copyright owner]")
        || low.starts_with("copyright notice")
        || low.starts_with("copyright and permission notice")
        || low.starts_with("copyright,")
        || low.contains("the above copyright notice")
        || low.contains("copyright notice and this permission")
        || low.contains("copyright notices")
        || low.contains("copyright holder")
        || low.contains("copyright owner")
        || low.contains("copyright license")
        || low.contains("copyright law")
    {
        return false;
    }
    low.starts_with("copyright ")
        || low.starts_with("copyright:")
        || low.starts_with("copyright (c)")
        || low.starts_with("copyright ©")
        || low.starts_with("© ")
}

fn extract_copyrights(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim().trim_start_matches(['#', '*', ' ']).trim();
        if is_copyright_line(t) && !out.iter().any(|e| e == t) {
            out.push(t.to_string());
        }
    }
    out
}

/// Canonical key for deduplicating standard license texts whose only difference
/// is per-crate copyright lines or whitespace wrapping.
fn license_body_key(text: &str) -> String {
    let stripped: Vec<&str> = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !is_copyright_line(l))
        .collect();
    // Collapse whitespace so re-wrapped copies of MIT / Apache-2.0 / BSD deduplicate.
    stripped
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

/// Classify standard license texts into canonical names (returns `Some(name)`
/// for well-known standard licenses so they deduplicate to a single full copy).
fn classify_standard_license(text: &str) -> Option<&'static str> {
    let low = text.to_ascii_lowercase();
    if low.contains("llvm exceptions to the apache 2.0 license") {
        return Some("Apache-2.0 WITH LLVM-exception");
    }
    if low.contains("apache license") && low.contains("version 2.0") {
        return Some("Apache License, Version 2.0");
    }
    // Check Unicode v3 BEFORE MIT (Unicode v3 also contains "Permission is hereby granted...").
    if low.contains("unicode license v3")
        || low.contains("unicode, inc. license agreement")
        || (low.contains("unicode") && low.contains("data files and software"))
    {
        return Some("Unicode License v3 (Unicode-3.0)");
    }
    if low.contains("boost software license - version 1.0") {
        return Some("Boost Software License 1.0 (BSL-1.0)");
    }
    if low.contains("origin of this software must not be misrepresented")
        && low.contains("altered source versions must be plainly marked")
    {
        return Some("zlib License");
    }
    if low.contains("this is free and unencumbered software released into the public domain") {
        return Some("The Unlicense");
    }
    if low.contains("zero-clause bsd")
        || (low.contains("permission to use, copy, modify, and/or distribute")
            && !low.contains("provided that the above copyright notice"))
    {
        return Some("0BSD License");
    }
    if low.contains("permission to use, copy, modify, and/or distribute this software") {
        return Some("ISC License");
    }
    if low.contains("neither the name of")
        && low.contains("nor the names of its contributors")
        && low.contains("endorse or promote")
    {
        return Some("BSD 3-Clause License");
    }
    if low.contains("redistributions of source code must retain")
        && low.contains("redistributions in binary form must reproduce")
    {
        return Some("BSD 2-Clause License");
    }
    if low.contains("permission is hereby granted, free of charge")
        && low.contains("without restriction")
    {
        return Some("MIT License");
    }
    None
}

fn is_unused_copyleft_file(pkg_license: &str, file_name: &str, text: &str) -> bool {
    let has_permissive_or = (pkg_license.contains(" OR ") || pkg_license.contains('/'))
        && (pkg_license.contains("MIT") || pkg_license.contains("Apache-2.0"));
    if !has_permissive_or {
        return false;
    }
    let u = file_name.to_ascii_uppercase();
    let low = text.to_ascii_lowercase();
    u.contains("GPL")
        || low.contains("gnu general public license")
        || low.contains("gnu lesser general public license")
}

/// Strip leading per-crate copyright lines (within the top header only) from
/// shared standard license texts so the license wording itself stays 100% intact.
fn strip_individual_copyrights_for_shared_text(text: &str) -> String {
    let mut lines = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let t = line.trim().trim_start_matches(['#', '*', ' ']).trim();
        if idx < 12 && is_copyright_line(t) {
            continue;
        }
        lines.push(line.trim_end());
    }
    lines.join("\n").trim().to_string()
}

fn main() {
    let output = Command::new("cargo")
        .args(["metadata", "--format-version", "1"])
        .output()
        .expect("failed to run `cargo metadata`");
    if !output.status.success() {
        eprintln!(
            "cargo metadata failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        std::process::exit(1);
    }

    let mut parser = Parser {
        b: &output.stdout,
        pos: 0,
    };
    let root = parser
        .parse_val()
        .expect("failed to parse cargo metadata JSON");
    let packages = root
        .get("packages")
        .and_then(|v| v.as_arr())
        .expect("missing packages array");

    let mut pkgs: Vec<Pkg> = Vec::new();
    let mut seen = BTreeSet::new();
    for p in packages {
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or_default();
        let version = p
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if name == "hdrmapviewer" || name == "hdrmapviewer-web" {
            continue;
        }
        if !seen.insert((name.to_string(), version.to_string())) {
            continue;
        }
        let license = p
            .get("license")
            .and_then(|v| v.as_str())
            .or_else(|| p.get("license_file").and_then(|v| v.as_str()))
            .unwrap_or("unbekannt")
            .to_string();
        let manifest_path = p
            .get("manifest_path")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let dir = Path::new(manifest_path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let authors = p
            .get("authors")
            .and_then(|v| v.as_arr())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        pkgs.push(Pkg {
            name: name.to_string(),
            version: version.to_string(),
            license,
            authors,
            dir,
        });
    }
    pkgs.sort_by(|a, b| a.name.cmp(&b.name).then(a.version.cmp(&b.version)));

    // Collected structures
    let mut overview_lines: Vec<String> = Vec::new();
    let mut notices: Vec<(String, String)> = Vec::new();
    let mut font_licenses: Vec<(String, String)> = Vec::new();
    // key -> (heading, full_text, crate_labels)
    let mut unique_licenses: BTreeMap<String, (String, String, BTreeSet<String>)> = BTreeMap::new();
    let mut has_jpeg_encoder = false;

    for pkg in &pkgs {
        let label = format!("{} {}", pkg.name, pkg.version);
        if pkg.name == "jpeg-encoder" {
            has_jpeg_encoder = true;
        }

        let mut pkg_copyrights: Vec<String> = Vec::new();
        if let Ok(entries) = fs::read_dir(&pkg.dir) {
            let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            files.sort();
            for path in files {
                if !path.is_file() {
                    continue;
                }
                let fname = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if is_notice_file(&fname) {
                    if let Ok(raw) = fs::read_to_string(&path) {
                        let text = normalize_newlines(&raw);
                        if !text.is_empty() {
                            notices.push((format!("{label} ({fname})"), text));
                        }
                    }
                } else if is_license_file(&fname) {
                    if let Ok(raw) = fs::read_to_string(&path) {
                        let text = normalize_newlines(&raw);
                        if text.is_empty() || is_unused_copyleft_file(&pkg.license, &fname, &text) {
                            continue;
                        }
                        for c in extract_copyrights(&text) {
                            if !pkg_copyrights.contains(&c) {
                                pkg_copyrights.push(c);
                            }
                        }
                        let (key, heading) = match classify_standard_license(&text) {
                            Some(std_name) => (format!("std:{std_name}"), std_name.to_string()),
                            None => (
                                format!("custom:{}", license_body_key(&text)),
                                format!("Lizenztext ({fname})"),
                            ),
                        };
                        let cleaned = strip_individual_copyrights_for_shared_text(&text);
                        let entry = unique_licenses
                            .entry(key)
                            .or_insert_with(|| (heading, cleaned.clone(), BTreeSet::new()));
                        // Keep the most complete canonical wording for standard licenses.
                        if cleaned.len() > entry.1.len() {
                            entry.1 = cleaned;
                        }
                        entry.2.insert(label.clone());
                    }
                }
            }
        }

        // Embedded font license texts (e.g. epaint_default_fonts/fonts/*.txt)
        let fonts_dir = pkg.dir.join("fonts");
        if fonts_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&fonts_dir) {
                let mut ffiles: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
                ffiles.sort();
                for path in ffiles {
                    if !path.is_file() {
                        continue;
                    }
                    let fname = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if fname.ends_with(".txt") {
                        if let Ok(raw) = fs::read_to_string(&path) {
                            let text = normalize_newlines(&raw);
                            if !text.is_empty() {
                                font_licenses.push((format!("{label} — fonts/{fname}"), text));
                            }
                        }
                    }
                }
            }
        }

        if pkg_copyrights.is_empty() && !pkg.authors.is_empty() {
            let joined = pkg.authors.join(", ");
            overview_lines.push(format!(
                "{} {} — {} | Autoren: {}",
                pkg.name, pkg.version, pkg.license, joined
            ));
        } else if !pkg_copyrights.is_empty() {
            let joined = pkg_copyrights.join("; ");
            overview_lines.push(format!(
                "{} {} — {} | {}",
                pkg.name, pkg.version, pkg.license, joined
            ));
        } else {
            overview_lines.push(format!("{} {} — {}", pkg.name, pkg.version, pkg.license));
        }
    }

    // Group unique_licenses by heading for clean, readable ordering
    let mut license_sections: Vec<(String, String, Vec<String>)> = unique_licenses
        .into_values()
        .map(|(h, t, crates)| (h, t, crates.into_iter().collect()))
        .collect();
    // Put well-known standard licenses first, sorted by crate count descending then heading
    license_sections.sort_by(|a, b| b.2.len().cmp(&a.2.len()).then(a.0.cmp(&b.0)));

    let mut doc = String::new();
    doc.push_str("========================================================================\n");
    doc.push_str("LIZENZEN, COPYRIGHT-HINWEISE UND NOTICE-DATEIEN – hdrmapviewer\n");
    doc.push_str("========================================================================\n\n");

    doc.push_str("1. PROJEKTLIZENZ & ALLGEMEINE HINWEISE\n");
    doc.push_str("------------------------------------------------------------------------\n");
    if let Ok(own_lic) = fs::read_to_string("LICENSE") {
        doc.push_str(&normalize_newlines(&own_lic));
        doc.push_str("\n\n");
    } else {
        doc.push_str("hdrmapviewer steht unter der MIT-Lizenz (Copyright (c) 2026 hdrmapviewer contributors).\n\n");
    }
    doc.push_str("Datenschutz-Hinweis: Alle Bilddateien werden ausschliesslich lokal auf dem\n");
    doc.push_str("eigenen Geraet (Desktop bzw. im Browser via WebAssembly) verarbeitet.\n");
    doc.push_str(
        "Es werden keine Bilddaten hochgeladen und keine externen Schriftarten geladen.\n\n",
    );

    if has_jpeg_encoder {
        doc.push_str("IJG-Pflichthinweis (jpeg-encoder):\n");
        doc.push_str(
            "This software is based in part on the work of the Independent JPEG Group.\n\n",
        );
    }

    doc.push_str("========================================================================\n");
    doc.push_str(&format!(
        "2. ABHAENGIGKEITEN, LIZENZEN & COPYRIGHT-VERMERKE ({} Pakete)\n",
        overview_lines.len()
    ));
    doc.push_str("------------------------------------------------------------------------\n");
    for line in &overview_lines {
        doc.push_str(line);
        doc.push('\n');
    }
    doc.push('\n');

    if !notices.is_empty() {
        doc.push_str("========================================================================\n");
        doc.push_str("3. NOTICE-DATEIEN VON ABHAENGIGKEITEN\n");
        doc.push_str(
            "------------------------------------------------------------------------\n\n",
        );
        for (title, body) in &notices {
            doc.push_str(&format!("--- {title} ---\n"));
            doc.push_str(body);
            doc.push_str("\n\n");
        }
    }

    if !font_licenses.is_empty() {
        doc.push_str("========================================================================\n");
        doc.push_str("4. LIZENZEN EINGEBETTETER SCHRIFTARTEN (epaint_default_fonts)\n");
        doc.push_str(
            "------------------------------------------------------------------------\n\n",
        );
        for (title, body) in &font_licenses {
            doc.push_str(&format!("--- {title} ---\n"));
            doc.push_str(body);
            doc.push_str("\n\n");
        }
    }

    doc.push_str("========================================================================\n");
    doc.push_str(&format!(
        "5. VOLLSTAENDIGE DRITTANBIETER-LIZENZTEXTE ({} eindeutige Texte)\n",
        license_sections.len()
    ));
    doc.push_str("------------------------------------------------------------------------\n\n");
    for (idx, (heading, body, crates)) in license_sections.iter().enumerate() {
        doc.push_str(&format!(
            "--- [{}] {} ({} Pakete) ---\n",
            idx + 1,
            heading,
            crates.len()
        ));
        // List up to 12 crate names directly; if more, indicate total
        if crates.len() <= 12 {
            doc.push_str(&format!("Pakete: {}\n\n", crates.join(", ")));
        } else {
            doc.push_str(&format!(
                "Pakete (Auszug): {}, ... (+{} weitere, siehe Abschnitt 2)\n\n",
                crates[..12].join(", "),
                crates.len() - 12
            ));
        }
        doc.push_str(body);
        doc.push_str("\n\n");
    }

    fs::write("licenses.txt", &doc).expect("failed to write licenses.txt");
    println!(
        "licenses.txt geschrieben: {} Pakete, {} NOTICE-Dateien, {} Font-Lizenzen, {} eindeutige Lizenztexte ({} Bytes)",
        overview_lines.len(),
        notices.len(),
        font_licenses.len(),
        license_sections.len(),
        doc.len()
    );
}
