//! Where the static-info gamedata tables live in the live install.
//!
//! Crimson Desert 2.01 renamed the `0008` gamedata directory and every one
//! of its file extensions:
//!
//! ```text
//! 1.05 - 2.00   gamedata/binary__/client/bin/<table>.pabgb / .pabgh
//! 2.01+         gamedata/binarystaticinfo__/bin/<table>.staticinfobody
//!                                              /<table>.staticinfoheader
//! ```
//!
//! The file *contents* did not change — bodies and PABGH indices parse
//! byte-identically either way — so the parsers are untouched and only the
//! lookup path moved. The live-install tests resolve the layout once from
//! the install on disk and fall back to the older one, which keeps them
//! working against a pre-2.01 install (what the cross-version RE workflow
//! in `docs/historical-parser-setup.md` runs against).
//!
//! Test-only: the library itself never hardcodes an archive path — every
//! public entry point takes the directory from its caller.

use std::path::PathBuf;
use std::sync::OnceLock;

struct Layout {
    dir: &'static str,
    body_ext: &'static str,
    header_ext: &'static str,
}

/// Newest layout first.
const LAYOUTS: [Layout; 2] = [
    Layout {
        dir: "gamedata/binarystaticinfo__/bin",
        body_ext: "staticinfobody",
        header_ext: "staticinfoheader",
    },
    Layout {
        dir: "gamedata/binary__/client/bin",
        body_ext: "pabgb",
        header_ext: "pabgh",
    },
];

/// Live game install the tests read from. Overridable so a second install
/// (e.g. a kept previous version) can be pointed at without editing tests.
pub(crate) fn game_root() -> PathBuf {
    std::env::var_os("CRIMSON_GAME_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\SteamLibrary\steamapps\common\Crimson Desert"))
}

/// Resolve once against `0008/0.pamt`. When the install is missing (CI, a
/// fresh checkout) this reports the newest layout — the callers all bail
/// out on the missing PAMT before the answer matters. An install that is
/// there but unreadable, or that has none of the known layouts, panics: on a
/// new patch that is drift to fix, not "no install" to skip.
fn resolved() -> &'static Layout {
    static CACHE: OnceLock<usize> = OnceLock::new();
    let idx = *CACHE.get_or_init(|| {
        let path = game_root().join("0008").join("0.pamt");
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return 0,
            Err(e) => panic!("{}: {e}", path.display()),
        };
        let pamt = crate::binary::pamt::PackMeta::parse(&bytes, None)
            .unwrap_or_else(|e| panic!("{}: unreadable PAMT: {e}", path.display()));
        LAYOUTS
            .iter()
            .position(|l| pamt.directories.iter().any(|d| d.path == l.dir))
            .unwrap_or_else(|| {
                panic!(
                    "{}: none of the known static-info directories ({}); a new layout needs an entry in LAYOUTS",
                    path.display(),
                    LAYOUTS.iter().map(|l| l.dir).collect::<Vec<_>>().join(", ")
                )
            })
    });
    &LAYOUTS[idx]
}

/// Directory holding the static-info tables inside group `0008`.
pub(crate) fn bin_dir() -> &'static str {
    resolved().dir
}

/// Table body filename: `"skill"` -> `"skill.pabgb"` / `"skill.staticinfobody"`.
pub(crate) fn body(stem: &str) -> String {
    format!("{}.{}", stem, resolved().body_ext)
}

/// Table index filename: `"skill"` -> `"skill.pabgh"` / `"skill.staticinfoheader"`.
pub(crate) fn header(stem: &str) -> String {
    format!("{}.{}", stem, resolved().header_ext)
}

/// Extract one static-info table file — a [`body`] or [`header`] name — from
/// group `0008` of the live install. `None` when the install or the file is
/// absent.
pub(crate) fn extract_bin(name: &str) -> Option<Vec<u8>> {
    extract_bin_from(&game_root(), name)
}

/// [`extract_bin`] from an installed DLC's tree (`<install>/dlc/<dlc>/0008`),
/// e.g. `extract_dlc_bin("dlc_01", &body("faction.dlc_01"))`. `None` when the
/// DLC is not installed (Steam installs `dlc_01` only for owners).
pub(crate) fn extract_dlc_bin(dlc: &str, name: &str) -> Option<Vec<u8>> {
    extract_bin_from(&game_root().join("dlc").join(dlc), name)
}

/// `None` only when the install (no `0008/0.pamt`) or the file is absent. A
/// PAMT that does not parse, a missing static-info directory or a failed
/// extraction panics instead, so drift fails the test rather than reading as
/// "not installed".
fn extract_bin_from(root: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    let group_dir = root.join("0008");
    let pamt_path = group_dir.join("0.pamt");
    let pamt_bytes = match std::fs::read(&pamt_path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => panic!("{}: {e}", pamt_path.display()),
    };
    let pamt = crate::binary::pamt::PackMeta::parse(&pamt_bytes, None)
        .unwrap_or_else(|e| panic!("{}: unreadable PAMT: {e}", pamt_path.display()));
    let dir = pamt
        .directories
        .iter()
        .find(|d| d.path == bin_dir())
        .unwrap_or_else(|| panic!("{}: no {} directory", pamt_path.display(), bin_dir()));
    let f = dir.files.iter().find(|f| f.name == name)?;
    let enc = &pamt.header.encrypt_info.encrypt_info;
    Some(
        crate::binary::paz::extract_file(&group_dir, f, &dir.path, enc)
            .unwrap_or_else(|e| panic!("{}: cannot extract {name}: {e}", group_dir.display())),
    )
}

// ── Localization ───────────────────────────────────────────────────────────
//
// 2.01 also split each language's single paloc blob into one file per
// namespace, inside a per-language subdirectory:
//
//     1.05 - 2.00   gamedata/stringtable/binary__/localizationstring_<lang>.paloc
//     2.01+         gamedata/stringtable/binary__/<lang>/<namespace>.paloc
//
// The namespace is already encoded in every entry's `string_key`
// (`(key << 32) | group`), and the container is a flat entry list with a
// trailing count and no header — so the split is presentational only, and
// re-serialising the concatenated entry lists reproduces the pre-2.01 blob.
// 2.03 then wrapped each file in an LZ4 container (`binary::paloc`); the
// entry list inside is unchanged.

/// Directory holding the localization files (or, since 2.01, the
/// per-language subdirectories holding them).
const PALOC_ROOT: &str = "gamedata/stringtable/binary__";

/// Where one language's paloc file(s) live: the archive directory plus
/// every filename in it, sorted. One entry pre-2.01, one per namespace from
/// 2.01 on.
/// `None` when the group's PAMT or the language is absent.
pub(crate) fn paloc_files(group: &str, lang: &str) -> Option<(String, Vec<String>)> {
    let pamt_bytes = std::fs::read(game_root().join(group).join("0.pamt")).ok()?;
    let pamt = crate::binary::pamt::PackMeta::parse(&pamt_bytes, None).ok()?;

    let lang_dir = format!("{PALOC_ROOT}/{lang}");
    if let Some(d) = pamt.directories.iter().find(|d| d.path == lang_dir) {
        // 2.01+: the directory itself is the language.
        let mut names: Vec<String> = d
            .files
            .iter()
            .filter(|f| f.name.ends_with(".paloc"))
            .map(|f| f.name.clone())
            .collect();
        names.sort();
        return (!names.is_empty()).then_some((d.path.clone(), names));
    }

    let d = pamt.directories.iter().find(|d| d.path == PALOC_ROOT)?;
    let name = format!("localizationstring_{lang}.paloc");
    let f = d.files.iter().find(|f| f.name == name)?;
    Some((d.path.clone(), vec![f.name.clone()]))
}

/// The extracted bytes of each paloc file for one language, as they sit on
/// disk — one blob pre-2.01, one per namespace from 2.01 on, each inside the
/// LZ4 container from 2.03 on. Paired with the filename so a failure can name
/// it.
///
/// Use this over [`paloc_bytes`] when the test is about the on-disk bytes
/// (roundtrip), not about whole-language lookups.
pub(crate) fn paloc_blobs(group: &str, lang: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let (dir_path, names) = paloc_files(group, lang)?;
    let group_dir = game_root().join(group);
    let pamt_bytes = std::fs::read(group_dir.join("0.pamt")).ok()?;
    let pamt = crate::binary::pamt::PackMeta::parse(&pamt_bytes, None).ok()?;
    let dir = pamt.directories.iter().find(|d| d.path == dir_path)?;
    let enc = &pamt.header.encrypt_info.encrypt_info;

    names
        .into_iter()
        .map(|n| {
            let f = dir.files.iter().find(|f| f.name == n)?;
            let bytes = crate::binary::paz::extract_file(&group_dir, f, &dir_path, enc).ok()?;
            Some((n, bytes))
        })
        .collect()
}

/// Every paloc byte for one language in `group`, as a single bare entry
/// list.
///
/// Reads whichever layout the install ships, strips the 2.03 container,
/// and on 2.01+ merges the per-namespace files so callers keep seeing one
/// whole-language PALOC. The merged blob is a re-serialisation, so it is
/// **not** the on-disk bytes — see [`paloc_blobs`] for those.
pub(crate) fn paloc_bytes(group: &str, lang: &str) -> Option<Vec<u8>> {
    use crate::binary::paloc::{LocalizationFile, unwrap_container};

    let blobs = paloc_blobs(group, lang)?;
    let bodies: Vec<_> = blobs
        .iter()
        .map(|(_, blob)| unwrap_container(blob).ok())
        .collect::<Option<_>>()?;
    if let [only] = bodies.as_slice() {
        return Some(only.to_vec());
    }
    let mut entries = Vec::new();
    for body in &bodies {
        entries.extend(LocalizationFile::parse(body).ok()?.entries);
    }
    LocalizationFile { entries }.to_bytes().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::pamt::{Compression, CryptoType};
    use crate::binary::paz::PackGroupBuilder;

    /// An install root whose group `0008` holds `directory/name`.
    fn install(directory: &str, name: &str, data: &[u8]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let group = root.path().join("0008");
        std::fs::create_dir(&group).unwrap();
        let mut b = PackGroupBuilder::new(&group, Compression::Lz4, CryptoType::ChaCha20, [2, 14, 97], 1 << 20);
        b.add_file(directory, name, data).unwrap();
        b.finish().unwrap();
        root
    }

    /// Absent means `None`, for the install and for the file.
    #[test]
    fn extracts_a_table_and_reports_absence_as_none() {
        let name = body("synthetictable");
        let root = install(bin_dir(), &name, b"table bytes");
        assert_eq!(extract_bin_from(root.path(), &name).as_deref(), Some(&b"table bytes"[..]));
        assert_eq!(extract_bin_from(root.path(), &header("synthetictable")), None);
        assert_eq!(extract_bin_from(&root.path().join("dlc"), &name), None);
        assert_eq!(extract_dlc_bin("no_such_dlc", &name), None);
    }

    /// An install that is there but not readable is drift, which must fail a
    /// test instead of skipping it.
    #[test]
    #[should_panic(expected = "unreadable PAMT")]
    fn damaged_pamt_panics() {
        let root = install(bin_dir(), "t", b"x");
        std::fs::write(root.path().join("0008").join("0.pamt"), [0x55; 64]).unwrap();
        extract_bin_from(root.path(), "t");
    }

    #[test]
    #[should_panic(expected = "directory")]
    fn install_without_the_static_info_directory_panics() {
        let root = install("gamedata/elsewhere", "t", b"x");
        extract_bin_from(root.path(), "t");
    }

    #[test]
    #[should_panic(expected = "cannot extract t")]
    fn table_with_a_missing_chunk_panics() {
        let root = install(bin_dir(), "t", b"x");
        std::fs::remove_file(root.path().join("0008").join("0.paz")).unwrap();
        extract_bin_from(root.path(), "t");
    }
}
