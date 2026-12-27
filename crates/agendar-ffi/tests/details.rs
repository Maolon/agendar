#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

use agendar_core::error::details;

fn rust_sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("read source dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

fn sources(krate: &str) -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .join(krate)
        .join("src");
    let mut files = Vec::new();
    rust_sources(&root, &mut files);
    assert!(!files.is_empty(), "{krate} has sources");
    files
        .into_iter()
        .map(|file| {
            let name = file
                .strip_prefix(&root)
                .unwrap_or(&file)
                .display()
                .to_string();
            (name, fs::read_to_string(&file).expect("read source"))
        })
        .collect()
}

const CALLS: [(&str, usize); 4] = [
    ("with_detail(", 0),
    ("validation_at(", 1),
    ("invalid(", 1),
    ("named(", 2),
];

fn argument(rest: &str, index: usize) -> &str {
    let (mut depth, mut in_string, mut escaped) = (0_i32, false, false);
    let (mut start, mut seen) = (0, 0);
    for (at, c) in rest.char_indices() {
        if in_string {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => return rest[start..at].trim(),
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                if seen == index {
                    return rest[start..at].trim();
                }
                seen += 1;
                start = at + 1;
            }
            _ => {}
        }
    }
    rest[start..].trim()
}

fn constant(argument: &str) -> Option<String> {
    argument
        .strip_prefix("details::")
        .map(str::to_ascii_lowercase)
}

#[test]
fn every_detail_the_facade_writes_is_listed() {
    let mut written = 0;
    for (name, text) in sources("agendar-ffi") {
        let code = text.split("#[cfg(test)]").next().unwrap_or_default();
        for (call, index) in CALLS {
            for (at, _) in code.match_indices(call) {
                let before = &code[..at];
                if before.ends_with("fn ")
                    || before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                {
                    continue;
                }
                let detail = argument(&code[at + call.len()..], index);
                if detail == "detail" {
                    continue;
                }
                let code = match detail.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    Some(literal) => literal.to_owned(),
                    None => constant(detail).unwrap_or_else(|| {
                        panic!("{name}: `{call}` takes `{detail}`, not a detail the list can check")
                    }),
                };
                assert_eq!(
                    details::listed(&code),
                    Some(code.as_str()),
                    "{name}: `{code}` is not in agendar_core::error::details"
                );
                written += 1;
            }
        }
    }
    assert!(written >= 15, "{written}");
}

#[test]
fn the_scan_reads_a_call_as_rust_does() {
    assert_eq!(argument(r#""a_b") .into()"#, 0), r#""a_b""#);
    assert_eq!(
        argument(
            "\n    \"/x\",\n    details::ECHO_MISSING,\n    \"m\",\n)",
            1
        ),
        "details::ECHO_MISSING"
    );
    assert_eq!(
        argument(
            r#"format!("{a}, {b}", a, b), "second, not this", third)"#,
            1
        ),
        r#""second, not this""#
    );
    assert_eq!(
        argument(r#"Id::parse(v), field, details::X)"#, 2),
        "details::X"
    );
    assert_eq!(constant("details::NOT_FOUND").as_deref(), Some("not_found"));
}

#[test]
fn every_listed_detail_is_still_raised() {
    let core = sources("agendar-core");
    let facade = sources("agendar-ffi");
    let list = core
        .iter()
        .find(|(name, _)| name.ends_with("details.rs"))
        .map(|(_, text)| text.as_str())
        .expect("the list");
    for code in details::CORE {
        let literal = format!("\"{code}\"");
        assert!(
            core.iter()
                .any(|(name, text)| !name.ends_with("details.rs") && text.contains(&literal)),
            "`{code}` is listed and the core no longer raises it"
        );
    }
    for code in details::HOST {
        let constant = code.to_ascii_uppercase();
        assert!(
            list.contains(&format!("pub const {constant}: &str = \"{code}\";")),
            "`{code}` has no constant of its name"
        );
        assert!(
            facade
                .iter()
                .any(|(_, text)| text.contains(&format!("details::{constant}"))),
            "`{code}` is listed and the facade no longer sets it"
        );
    }
}
