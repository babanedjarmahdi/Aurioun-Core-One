//! PC actions the Core understands itself.
//!
//! "create an excel file under name test in the desktop", "أنشئ ملف اكسل باسم test على سطح
//! المكتب", "crée un dossier Projets dans Documents": the Core reads the verb, the kind of
//! thing to make, its name and where it goes, deterministically, in English, French, Arabic
//! and Darija. It does not ask a language model what to do. It then writes a small
//! PowerShell script for the `shell.script` tool (the `exec` component), which always
//! waits for the owner's approval and shows the purpose and the whole script first.
//!
//! What is understood today: creating a file (Excel, Word, text, CSV, or any name with an
//! extension) or a folder, on the Desktop, in Documents or Downloads, or in a folder given
//! as a path. Anything else is not an action here, and the request goes on to the usual
//! routing. A request is only an action when it starts with a creation verb (after an
//! optional "please", "can you", "من فضلك"…) and names the kind of thing to create, so
//! a listing or a question is never taken for one.

use crate::text;
use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub enum FileKind {
    Excel,
    Word,
    Text,
    Csv,
    /// A name that carries its own extension ("notes.md").
    Named,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    File(FileKind),
    Folder,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    Desktop,
    Documents,
    Downloads,
    Path(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub target: Target,
    /// The final file or folder name, extension included.
    pub name: String,
    pub place: Place,
    /// False when the request named no place (the Desktop is used).
    pub place_named: bool,
}

/// Polite openings that may come before the verb.
const OPENINGS: &[&str] = &[
    "please", "pls", "can you", "could you", "would you", "i want you to", "i want to", "i need", "i want", "go ahead and",
    "s'il te plait", "s'il vous plait", "stp", "svp", "peux-tu", "peux tu", "pouvez-vous", "pouvez vous", "je veux", "je voudrais",
    "من فضلك", "لو سمحت", "عافاك", "بربي", "اريد", "اريدك ان", "حاب", "نحب", "بغيت", "ممكن",
];

/// Creation verbs (normalised: أنشئ → انشي).
const CREATE: &[&str] = &[
    "create", "make", "generate", "add", "new", "build",
    "cree", "crée", "creer", "créer", "crees", "fais", "faire", "fait", "genere", "génère", "ajoute", "nouveau", "nouvelle",
    "انشي", "انشا", "انشاء", "اعمل", "اعملي", "اعملي لي", "اصنع", "دير", "ديرلي", "ساوي", "صاوب", "صاوبلي", "حضر", "حضرلي", "جهز", "اضف", "زيد",
];

const EXCEL: &[&str] = &["excel", "exel", "xlsx", "xls", "spreadsheet", "workbook", "classeur", "tableur", "اكسل", "اكسال", "الاكسل", "اكسيل"];
const WORD: &[&str] = &["word", "docx", "وورد", "الوورد"];
const CSV: &[&str] = &["csv"];
const TEXT: &[&str] = &["txt", "text file", "fichier texte", "fichier txt", "ملف نصي", "ملف نص", "نصي", "notepad"];
const FOLDER: &[&str] = &["folder", "directory", "dossier", "repertoire", "répertoire", "مجلد", "فولدر", "دوسي", "دوسيي"];
const FILE: &[&str] = &["file", "fichier", "document", "ملف", "فيشي"];

const DESKTOP: &[&str] = &["desktop", "bureau", "سطح المكتب", "الديسكتوب", "ديسكتوب", "البيرو", "لابيرو"];
const DOCUMENTS: &[&str] = &["documents", "my documents", "mes documents", "المستندات", "مستنداتي", "الوثائق", "دوكيمون"];
const DOWNLOADS: &[&str] = &["downloads", "telechargements", "téléchargements", "التنزيلات", "التحميلات", "تحميلات"];

fn has(normalized: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text::contains_phrase(normalized, &text::normalize(w)))
}

/// The request without a polite opening, normalised.
fn without_opening(normalized: &str) -> &str {
    let mut rest = normalized;
    loop {
        let before = rest;
        for o in OPENINGS {
            let o = text::normalize(o);
            if rest == o {
                return "";
            }
            if let Some(r) = rest.strip_prefix(&format!("{o} ")) {
                rest = r.trim_start_matches(|c: char| c == ',' || c.is_whitespace());
                break;
            }
        }
        if rest == before {
            return rest;
        }
    }
}

fn starts_with_create(normalized: &str) -> bool {
    let rest = without_opening(normalized);
    CREATE.iter().any(|v| {
        let v = text::normalize(v);
        rest == v || rest.starts_with(&format!("{v} ")) || rest.starts_with(&format!("{v}:"))
    })
}

fn name_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| {
        Regex::new(concat!(
            r#"(?i)(?:\bnamed|\bcalled|\bwith\s+(?:the\s+)?name|\bunder\s+(?:the\s+)?name(?:\s+of)?|\bname\s+it|\btitled"#,
            r#"|\bnomm[ée]e?|\bappel[ée]e?|\bsous\s+le\s+nom(?:\s+de)?|\bavec\s+le\s+nom|\bau\s+nom\s+de|\bintitul[ée]e?"#,
            r#"|ب[اأإآ]سم|سم[ّ]?يه|سم[ّ]?يها|[اأإ]سمه|[اأإ]سمها|تحت\s+[اأإ]سم|عنوانه)"#,
            r#"\s*[:=]?\s*(?:"([^"]+)"|'([^']+)'|«([^»]+)»|“([^”]+)”|([^\s,،;!?"«»“”]+))"#
        ))
        .unwrap()
    })
}

fn path_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#""([A-Za-z]:[\\/][^"]*)"|'([A-Za-z]:[\\/][^']*)'|«([A-Za-z]:[\\/][^»]*)»|\b([A-Za-z]:[\\/][^\s"'«»,،]*)"#).unwrap())
}

/// A file or folder name Windows accepts.
fn clean_name(raw: &str) -> String {
    let mut s: String = raw.chars().filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') && !c.is_control()).collect();
    s = s.trim().trim_end_matches(['.', ' ']).trim().to_string();
    s = s.chars().take(100).collect();
    let stem = s.split('.').next().unwrap_or("").to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.chars().nth(3).is_some_and(|c| c.is_ascii_digit()));
    if reserved {
        s = format!("_{s}");
    }
    s
}

fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric())).then(|| ext.to_lowercase())
}

/// The language of the request's own words: paths, quoted text and the name are left out
/// ("أنشئ ملف اكسل باسم test في "E:\Docs"" is Arabic, not mixed).
pub fn language(original: &str) -> &'static str {
    let mut words = path_re().replace_all(original, " ").to_string();
    words = name_re().replace_all(&words, " ").to_string();
    let quoted = Regex::new(r#""[^"]*"|'[^']*'|«[^»]*»|“[^”]*”"#).unwrap();
    words = quoted.replace_all(&words, " ").to_string();
    match text::detect_language(&words) {
        "mixed" if words.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) => "ar",
        "mixed" => "en",
        l => l,
    }
}

/// Understand a PC action, or None when the request is not one.
pub fn parse(original: &str) -> Option<Action> {
    let normalized = text::normalize(original);
    if !starts_with_create(&normalized) {
        return None;
    }
    // Words inside a path ("E:\New folder\Docs") say nothing about what to create.
    let normalized = text::normalize(&path_re().replace_all(original, " "));

    // The name first: it may carry an extension that says what to create ("test.xlsx").
    let raw_name = name_re()
        .captures(original)
        .and_then(|c| (1..=5).find_map(|i| c.get(i)).map(|m| m.as_str().to_string()))
        .map(|n| n.trim_end_matches(['.', ',', '،']).to_string());
    let name = raw_name.as_deref().map(clean_name).filter(|n| !n.is_empty());
    let named_ext = name.as_deref().and_then(extension);

    let target = if has(&normalized, FOLDER) {
        Target::Folder
    } else if has(&normalized, EXCEL) || named_ext.as_deref().is_some_and(|e| e == "xlsx") {
        Target::File(FileKind::Excel)
    } else if has(&normalized, WORD) || named_ext.as_deref().is_some_and(|e| e == "docx") {
        Target::File(FileKind::Word)
    } else if has(&normalized, CSV) || named_ext.as_deref() == Some("csv") {
        Target::File(FileKind::Csv)
    } else if has(&normalized, TEXT) || named_ext.as_deref() == Some("txt") {
        Target::File(FileKind::Text)
    } else if has(&normalized, FILE) {
        if named_ext.is_some() { Target::File(FileKind::Named) } else { Target::File(FileKind::Text) }
    } else {
        return None;
    };

    let path = path_re().captures(original).and_then(|c| (1..=4).find_map(|i| c.get(i)).map(|m| m.as_str().trim().trim_end_matches(['.', ',']).to_string()));
    let (place, place_named) = if let Some(p) = path {
        (Place::Path(p), true)
    } else if has(&normalized, DOCUMENTS) {
        (Place::Documents, true)
    } else if has(&normalized, DOWNLOADS) {
        (Place::Downloads, true)
    } else if has(&normalized, DESKTOP) {
        (Place::Desktop, true)
    } else {
        (Place::Desktop, false)
    };

    let default = match &target {
        Target::Folder => "New Folder",
        Target::File(FileKind::Excel) => "New Workbook",
        Target::File(FileKind::Word) => "New Document",
        Target::File(_) => "New Text Document",
    };
    let mut name = name.unwrap_or_else(|| default.to_string());
    let ext = match &target {
        Target::Folder | Target::File(FileKind::Named) => None,
        Target::File(FileKind::Excel) => Some("xlsx"),
        Target::File(FileKind::Word) => Some("docx"),
        Target::File(FileKind::Csv) => Some("csv"),
        Target::File(FileKind::Text) => Some("txt"),
    };
    if let Some(e) = ext {
        if extension(&name).as_deref() != Some(e) {
            name = format!("{name}.{e}");
        }
    }
    Some(Action { target, name, place, place_named })
}

/// A PowerShell single-quoted string.
fn ps(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

const XLSX_PARTS: &[(&str, &str)] = &[
    ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/><Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/></Types>"#),
    ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#),
    ("xl/workbook.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#),
    ("xl/_rels/workbook.xml.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#),
    ("xl/worksheets/sheet1.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#),
];

const DOCX_PARTS: &[(&str, &str)] = &[
    ("[Content_Types].xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#),
    ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#),
    ("word/document.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/></w:body></w:document>"#),
];

impl Action {
    pub fn kind_label(&self, language: &str) -> &'static str {
        match (&self.target, language) {
            (Target::Folder, "ar") => "مجلد",
            (Target::Folder, "fr") => "un dossier",
            (Target::Folder, _) => "a folder",
            (Target::File(FileKind::Excel), "ar") => "ملف Excel",
            (Target::File(FileKind::Excel), "fr") => "un classeur Excel",
            (Target::File(FileKind::Excel), _) => "an Excel workbook",
            (Target::File(FileKind::Word), "ar") => "مستند Word",
            (Target::File(FileKind::Word), "fr") => "un document Word",
            (Target::File(FileKind::Word), _) => "a Word document",
            (Target::File(_), "ar") => "ملف",
            (Target::File(_), "fr") => "un fichier",
            (Target::File(_), _) => "a file",
        }
    }

    /// Where, with its preposition ("on the Desktop", "في المستندات").
    pub fn place_label(&self, language: &str) -> String {
        match (&self.place, language) {
            (Place::Desktop, "ar") => "على سطح المكتب".into(),
            (Place::Desktop, "fr") => "sur le Bureau".into(),
            (Place::Desktop, _) => "on the Desktop".into(),
            (Place::Documents, "ar") => "في المستندات".into(),
            (Place::Documents, "fr") => "dans Documents".into(),
            (Place::Documents, _) => "in Documents".into(),
            (Place::Downloads, "ar") => "في التنزيلات".into(),
            (Place::Downloads, "fr") => "dans Téléchargements".into(),
            (Place::Downloads, _) => "in Downloads".into(),
            (Place::Path(p), "ar") => format!("في {p}"),
            (Place::Path(p), "fr") => format!("dans {p}"),
            (Place::Path(p), _) => format!("in {p}"),
        }
    }

    /// One sentence for the approval and the answer.
    pub fn describe(&self, language: &str) -> String {
        let kind = self.kind_label(language);
        let place = self.place_label(language);
        match language {
            "ar" => format!("إنشاء {kind} باسم «{}» {place}", self.name),
            "fr" => format!("Créer {kind} nommé « {} » {place}", self.name),
            _ => format!("Create {kind} named \"{}\" {place}", self.name),
        }
    }

    pub fn to_json(&self) -> Value {
        let target = match &self.target {
            Target::Folder => "folder",
            Target::File(FileKind::Excel) => "excel",
            Target::File(FileKind::Word) => "word",
            Target::File(FileKind::Csv) => "csv",
            Target::File(FileKind::Text) => "text",
            Target::File(FileKind::Named) => "file",
        };
        let place = match &self.place {
            Place::Desktop => json!("desktop"),
            Place::Documents => json!("documents"),
            Place::Downloads => json!("downloads"),
            Place::Path(p) => json!({"path": p}),
        };
        json!({"action": "create", "target": target, "name": self.name, "place": place, "place_named": self.place_named})
    }

    /// The PowerShell script that does it. It refuses to overwrite anything, creates a
    /// missing target folder only for an explicit path, and prints the created path.
    pub fn script(&self) -> String {
        let mut s = String::from("$ErrorActionPreference = 'Stop'\n");
        let dir = match &self.place {
            Place::Desktop => "[Environment]::GetFolderPath('Desktop')".to_string(),
            Place::Documents => "[Environment]::GetFolderPath('MyDocuments')".to_string(),
            Place::Downloads => "(Join-Path $env:USERPROFILE 'Downloads')".to_string(),
            Place::Path(p) => ps(p),
        };
        s.push_str(&format!("$dir = {dir}\n"));
        if matches!(self.place, Place::Path(_)) {
            s.push_str("if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }\n");
        }
        s.push_str(&format!("$path = Join-Path $dir {}\n", ps(&self.name)));
        s.push_str("if (Test-Path -LiteralPath $path) { throw \"Already exists, nothing changed: $path\" }\n");
        match &self.target {
            Target::Folder => s.push_str("New-Item -ItemType Directory -Path $path | Out-Null\n"),
            Target::File(FileKind::Excel) => push_package(&mut s, XLSX_PARTS),
            Target::File(FileKind::Word) => push_package(&mut s, DOCX_PARTS),
            Target::File(_) => s.push_str("New-Item -ItemType File -Path $path | Out-Null\n"),
        }
        s.push_str("Write-Output $path\n");
        s
    }
}

/// An Office Open XML package (a zip of XML parts), written without Office installed.
fn push_package(s: &mut String, parts: &[(&str, &str)]) {
    s.push_str("Add-Type -AssemblyName System.IO.Compression\nAdd-Type -AssemblyName System.IO.Compression.FileSystem\n");
    s.push_str("$zip = [System.IO.Compression.ZipFile]::Open($path, 'Create')\n");
    s.push_str("try {\n");
    for (name, xml) in parts {
        s.push_str(&format!(
            "  $e = $zip.CreateEntry({}); $w = New-Object System.IO.StreamWriter($e.Open(), (New-Object System.Text.UTF8Encoding($false))); $w.Write({}); $w.Dispose()\n",
            ps(name),
            ps(xml)
        ));
    }
    s.push_str("} finally { $zip.Dispose() }\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: &str) -> Action {
        parse(t).unwrap_or_else(|| panic!("not understood: {t}"))
    }

    #[test]
    fn the_owners_request() {
        let a = p("create an excel file under name test in the desktop");
        assert_eq!(a.target, Target::File(FileKind::Excel));
        assert_eq!(a.name, "test.xlsx");
        assert_eq!(a.place, Place::Desktop);
        assert!(a.place_named);
    }

    #[test]
    fn arabic_french_darija() {
        let a = p("أنشئ ملف اكسل باسم تجربة على سطح المكتب");
        assert_eq!((a.target, a.name.as_str(), a.place), (Target::File(FileKind::Excel), "تجربة.xlsx", Place::Desktop));
        let a = p("crée un dossier nommé Projets dans mes documents");
        assert_eq!((a.target, a.name.as_str(), a.place), (Target::Folder, "Projets", Place::Documents));
        let a = p("ديرلي ملف وورد سميه عقد في البيرو");
        assert_eq!((a.target, a.name.as_str(), a.place), (Target::File(FileKind::Word), "عقد.docx", Place::Desktop));
        let a = p("من فضلك اعمل مجلد باسم \"عملاء 2026\" في التنزيلات");
        assert_eq!((a.target, a.name.as_str(), a.place), (Target::Folder, "عملاء 2026", Place::Downloads));
    }

    #[test]
    fn names_paths_and_defaults() {
        let a = p("please create a file named notes.md");
        assert_eq!((a.target, a.name.as_str(), a.place_named), (Target::File(FileKind::Named), "notes.md", false));
        let a = p("make a new spreadsheet called report.xlsx in \"E:\\New folder (3)\\Reports\"");
        assert_eq!((a.name.as_str(), a.place), ("report.xlsx", Place::Path("E:\\New folder (3)\\Reports".into())));
        let a = p("create a folder");
        assert_eq!(a.name, "New Folder");
        let a = p("create a text file named a/b:c?");
        assert_eq!(a.name, "abc.txt");
        let a = p("create a file named con");
        assert_eq!(a.name, "_con.txt");
    }

    #[test]
    fn not_actions() {
        for t in [
            "ارض 200م حي 300 و 400 عقد مسجل طالب 500 مليون",
            "what is an excel file?",
            "how do I create an excel file",
            "open excel",
            "calculate 2 + 2",
            "صنف هذه الملفات",
            "create a summary of this listing",
        ] {
            assert_eq!(parse(t), None, "{t}");
        }
    }

    #[test]
    fn scripts_are_quoted_and_never_overwrite() {
        let a = p("create a text file named it's.txt in the desktop");
        let s = a.script();
        assert!(s.contains("Join-Path $dir 'it''s.txt'"), "{s}");
        assert!(s.contains("Already exists, nothing changed"));
        let x = p("create an excel file named test").script();
        assert!(x.contains("[Environment]::GetFolderPath('Desktop')"));
        assert!(x.contains("'xl/worksheets/sheet1.xml'"));
        assert!(x.contains("ZipFile]::Open($path, 'Create')"));
    }

    #[test]
    fn language_ignores_paths_and_names() {
        assert_eq!(language("أنشئ ملف اكسل باسم test في \"E:\\New folder\\Docs\""), "ar");
        assert_eq!(language("crée un dossier nommé Projets dans \"C:\\Temp\""), "fr");
        assert_eq!(language("create an excel file under name تجربة in the desktop"), "en");
    }

    #[test]
    fn descriptions() {
        let a = p("create an excel file under name test in the desktop");
        assert_eq!(a.describe("en"), "Create an Excel workbook named \"test.xlsx\" on the Desktop");
        assert_eq!(p("أنشئ مجلد باسم تجربة").describe("ar"), "إنشاء مجلد باسم «تجربة» على سطح المكتب");
        assert_eq!(p("crée un dossier nommé Projets dans mes documents").describe("fr"), "Créer un dossier nommé « Projets » dans Documents");
    }
}
