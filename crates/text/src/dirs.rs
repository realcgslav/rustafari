//! Directories with the system's fonts, as listed in the settings of fontconfig.
//!
//! The settings are 40 files of XML, but only two elements in them say where the fonts are. Everything else is about
//! choosing a font, and [`crate::fallback`] leaves that to the library itself. So this looks for the two elements
//! and doesn't build a document, which took a sixth of the whole start of the browser.

use std::{
    env::var_os,
    fs,
    path::{Path, PathBuf},
};

/// How deep files may include one another.
const DEPTH: usize = 8;

/// Directories in the order in which fonts are to be looked up. Empty without fontconfig.
pub fn listed() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(file) = var_os("FONTCONFIG_FILE") {
        read(Path::new(&file), DEPTH, &mut out);
        return out;
    }
    if !based("XDG_CONFIG_HOME", ".config").is_some_and(|p| read(&p.join("fontconfig/fonts.conf"), DEPTH, &mut out)) {
        read(Path::new("/etc/fonts/local.conf"), DEPTH, &mut out);
    }
    read(Path::new("/etc/fonts/fonts.conf"), DEPTH, &mut out);
    out
}

/// The user's directory from the variable `name`, or its usual place in the home directory.
fn based(name: &str, usual: &str) -> Option<PathBuf> {
    var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| Some(Path::new(&var_os("HOME")?).join(usual)))
}

/// Reads a file, or all numbered files of a directory. Tells whether there was one.
fn read(path: &Path, depth: usize, out: &mut Vec<PathBuf>) -> bool {
    if depth == 0 {
        return false;
    }
    if let Ok(all) = fs::read_dir(path) {
        let numbered = |p: &PathBuf| p.extension().is_some_and(|e| e == "conf") && p.file_name().is_some_and(|n| n.as_encoded_bytes()[0].is_ascii_digit());
        let mut files: Vec<PathBuf> = all.flatten().map(|e| e.path()).filter(numbered).collect();
        files.sort();
        for f in files {
            read(&f, depth - 1, out);
        }
        return true;
    }
    let Ok(text) = fs::read_to_string(path) else { return false };
    elements(&text, |name, xdg, value| {
        let place = |usual: &Path, (var, home): (&str, &str)| match value.strip_prefix("~") {
            Some(rest) => Some(Path::new(&var_os("HOME")?).join(rest.trim_start_matches('/'))),
            None if xdg => Some(based(var, home)?.join(value)),
            None => Some(usual.join(value)),
        };
        if name == "include" {
            if let Some(p) = place(Path::new("/etc/fonts"), ("XDG_CONFIG_HOME", ".config")) {
                read(&p, depth - 1, out);
            }
        } else {
            out.extend(place(Path::new("."), ("XDG_DATA_HOME", ".local/share")).filter(|p| !out.contains(p)));
        }
    });
    true
}

/// Finds `<dir>` and `<include>`: the name, whether the path is in the user's directory, and the path.
fn elements(text: &str, mut found: impl FnMut(&str, bool, &str)) {
    let mut rest = text;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        if rest.starts_with("!--") {
            rest = rest.find("-->").map_or("", |i| &rest[i..]);
            continue;
        }
        let Some(name) = ["dir", "include"].into_iter().find(|n| rest.strip_prefix(n).is_some_and(|r| r.starts_with(|c: char| c == '>' || c.is_ascii_whitespace()))) else { continue };
        let Some((tag, after)) = rest.split_once('>') else { return };
        if !tag.ends_with('/') {
            found(name, tag.contains("\"xdg\"") || tag.contains("'xdg'"), after.split('<').next().unwrap_or_default().trim());
        }
        rest = after;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_elements_count() {
        let mut all = Vec::new();
        let text = "<?xml version='1.0'?><!-- <dir>/no</dir> --><fontconfig><dir>\n /a b </dir><dir prefix=\"xdg\">fonts</dir><dir/>
            <directory>/no</directory><include ignore_missing='yes'>conf.d</include><match><string>dir</string></match><dir>/last";
        elements(text, |name, xdg, value| all.push(format!("{name} {xdg} {value}")));
        assert_eq!(all, ["dir false /a b", "dir true fonts", "include false conf.d", "dir false /last"]);
    }
}
