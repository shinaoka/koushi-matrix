//! Turns the shipping client's message catalogue into one JSON file for each
//! language and the table of languages, so that product text keeps a single
//! owner. The TypeScript objects are flat lists of `"id": "text",`, whose
//! strings are valid JSON strings.

use std::{collections::BTreeMap, env, fmt::Write as _, fs, path::Path};

/// Every language, in one place: a new one is one line here (and one variant
/// of Core's `CatalogLocale`). Its BCP 47 tag, its own name, its English name,
/// and where its texts are.
const LANGUAGES: [(&str, &str, &str, &str, &str); 5] = [
    (
        "en",
        "English",
        "English",
        "messages.ts",
        "const en: Catalog = {",
    ),
    (
        "ja",
        "日本語",
        "Japanese",
        "messages.ts",
        "const ja: Catalog = {",
    ),
    (
        "ko",
        "한국어",
        "Korean",
        "messages.ko.ts",
        "const ko: Catalog = {",
    ),
    (
        "zh-Hans",
        "简体中文",
        "Simplified Chinese",
        "messages.zhHans.ts",
        "const zhHans: Catalog = {",
    ),
    (
        "zh-Hant",
        "繁體中文",
        "Traditional Chinese",
        "messages.zhHant.ts",
        "const zhHant: Catalog = {",
    ),
];

fn main() {
    let dir =
        Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../apps/desktop/src/i18n");
    let out = env::var("OUT_DIR").unwrap();
    println!("cargo:rerun-if-changed=build.rs");
    let mut table = format!(
        "/// English is the first; texts another language lacks come from it.\n\
         pub static LANGUAGES: [Language; {}] = [",
        LANGUAGES.len()
    );
    for (tag, name, english, file, start) in LANGUAGES {
        let path = dir.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let source = fs::read_to_string(&path).expect("message catalogue");
        let body = source.split_once(start).expect("catalogue start").1;
        let texts = Path::new(&out).join(format!("messages.{tag}.json"));
        fs::write(&texts, serde_json::to_vec(&entries(body, file)).unwrap()).unwrap();
        writeln!(
            table,
            "Language::new({tag:?}, {name:?}, {english:?}, include_str!({texts:?})),"
        )
        .unwrap();
    }
    table.push_str("];");
    fs::write(Path::new(&out).join("languages.rs"), table).unwrap();
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resource();
    }
}

/// The icon and version of the Windows executable. Its version is the package
/// version inherited from `spikes/gpui-client/Cargo.toml`, the workspace
/// version `scripts/native-release.mjs` and `release-native.yml` release. The
/// icon is the repository's app icon.
fn windows_resource() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap();
    let manifest = Path::new(&manifest_dir);
    let icon = manifest.join("../../../apps/desktop/src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let raw_version = env::var("CARGO_PKG_VERSION").unwrap();
    let version = escape_rc(&raw_version);
    let version_part = |part: &str| -> u16 {
        let name = format!("CARGO_PKG_VERSION_{part}");
        env::var(&name)
            .unwrap_or_else(|_| panic!("missing {name}"))
            .parse()
            .unwrap_or_else(|_| panic!("{name} is not a u16"))
    };
    let (major, minor, patch) = (
        version_part("MAJOR"),
        version_part("MINOR"),
        version_part("PATCH"),
    );
    let flags = if env::var("CARGO_PKG_VERSION_PRE").is_ok_and(|pre| !pre.is_empty()) {
        "0x2L"
    } else {
        "0x0L"
    };
    let name = if env::var_os("CARGO_FEATURE_OFFICIAL").is_some() {
        "Koushi"
    } else {
        "Koushi GPUI"
    };
    let rc = format!(
        "#pragma code_page(65001)\n\
         1 VERSIONINFO\n\
         FILEVERSION {major}, {minor}, {patch}, 0\n\
         PRODUCTVERSION {major}, {minor}, {patch}, 0\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS {flags}\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904b0\"\n\
             BEGIN\n\
               VALUE \"CompanyName\", \"Koushi contributors\"\n\
               VALUE \"FileDescription\", \"{name}\"\n\
               VALUE \"FileVersion\", \"{version}\"\n\
               VALUE \"InternalName\", \"koushi-gpui-client\"\n\
               VALUE \"OriginalFilename\", \"koushi-gpui-client.exe\"\n\
               VALUE \"ProductName\", \"{name}\"\n\
               VALUE \"ProductVersion\", \"{version}\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x409, 1200\n\
           END\n\
         END\n\
         1 ICON \"{icon}\"\n",
        icon = escape_rc(&icon.display().to_string()),
    );
    let path = Path::new(&env::var("OUT_DIR").unwrap()).join("windows-resource.rc");
    fs::write(&path, rc).unwrap();
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}

fn escape_rc(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        match ch {
            '"' => escaped.push_str("\"\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn entries(body: &str, file: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut id: Option<String> = None;
    let mut rest = body;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',' || c == ':');
        if rest.starts_with('}') {
            return map;
        }
        // Texts a language lacks fall back to English at run time.
        if let Some(after) = rest.strip_prefix("...en") {
            rest = after;
            continue;
        }
        if rest.starts_with("//") {
            rest = rest.split_once('\n').expect("comment end").1;
            continue;
        }
        let mut strings = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        let text = strings
            .next()
            .and_then(Result::ok)
            .unwrap_or_else(|| panic!("{file}: not a string: {:.60}", rest));
        rest = &rest[strings.byte_offset()..];
        match id.take() {
            Some(id) => drop(map.insert(id, text)),
            None => id = Some(text),
        }
    }
}
