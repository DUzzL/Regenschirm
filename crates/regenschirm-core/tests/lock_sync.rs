//! Both Cargo workspaces must resolve the shared core dependency graph the same.
//!
//! The Linux/Flatpak workspace and the detached UniFFI workspace
//! (`crates/regenschirm-ffi`) each have their own `Cargo.lock`. They may
//! legitimately differ in crates only one side uses (GTK vs. UniFFI tooling,
//! feature-unified proc macros), but everything reachable from
//! `regenschirm-core` must resolve to the same versions - and to the same TLS
//! provider. That second part caught the ureq 3.5/3.6 split that pulled aws-lc
//! into the Android build while desktop used ring.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

const PROVIDERS: [&str; 3] = ["ring", "aws-lc-rs", "aws-lc-sys"];

type ByKey = HashMap<(String, String), Vec<String>>;
type ByName = HashMap<String, Vec<String>>;

fn parse_lock(text: &str) -> (ByKey, ByName) {
    let mut by_key = ByKey::new();
    let mut by_name: ByName = HashMap::new();
    for block in text.split("[[package]]").skip(1) {
        let mut name = String::new();
        let mut version = String::new();
        let mut deps = Vec::new();
        let mut in_deps = false;
        for line in block.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("name = \"") {
                name = rest.trim_end_matches('"').to_string();
            } else if let Some(rest) = line.strip_prefix("version = \"") {
                version = rest.trim_end_matches('"').to_string();
            } else if line.starts_with("dependencies = [") {
                in_deps = true;
            }
            if in_deps {
                deps.extend(line.split('"').skip(1).step_by(2).map(str::to_string));
                if line.contains(']') {
                    in_deps = false;
                }
            }
        }
        by_name.entry(name.clone()).or_default().push(version.clone());
        by_key.insert((name, version), deps);
    }
    (by_key, by_name)
}

/// Every `(name, version)` reachable from `regenschirm-core` in one lock.
fn closure(by_key: &ByKey, by_name: &ByName) -> HashSet<(String, String)> {
    let mut seen = HashSet::new();
    let mut stack: Vec<(String, String)> = by_key
        .keys()
        .filter(|(name, _)| name == "regenschirm-core")
        .cloned()
        .collect();
    while let Some(key) = stack.pop() {
        if !seen.insert(key.clone()) {
            continue;
        }
        for dep in by_key.get(&key).map(Vec::as_slice).unwrap_or(&[]) {
            let mut parts = dep.split_whitespace();
            let name = parts.next().unwrap_or_default();
            match parts.next() {
                Some(version) if version.starts_with(|c: char| c.is_ascii_digit()) => {
                    stack.push((name.to_string(), version.to_string()));
                }
                _ => {
                    for version in by_name.get(name).map(Vec::as_slice).unwrap_or(&[]) {
                        stack.push((name.to_string(), version.clone()));
                    }
                }
            }
        }
    }
    seen
}

fn versions(pkgs: &HashSet<(String, String)>, name: &str) -> BTreeSet<String> {
    pkgs.iter()
        .filter(|(pkg, _)| pkg == name)
        .map(|(_, version)| version.clone())
        .collect()
}

#[test]
fn shared_core_dependencies_match_between_workspaces() {
    let core = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = core.join("../..");
    let root_lock = std::fs::read_to_string(root.join("Cargo.lock")).expect("root Cargo.lock");
    let ffi_lock = std::fs::read_to_string(core.join("../regenschirm-ffi/Cargo.lock"))
        .expect("ffi Cargo.lock");
    let (root_key, root_name) = parse_lock(&root_lock);
    let (ffi_key, ffi_name) = parse_lock(&ffi_lock);
    let root = closure(&root_key, &root_name);
    let ffi = closure(&ffi_key, &ffi_name);
    assert!(
        !root.is_empty() && !ffi.is_empty(),
        "regenschirm-core not found in a Cargo.lock"
    );

    let mut failures = Vec::new();
    let root_names: BTreeSet<&String> = root.iter().map(|(name, _)| name).collect();
    let ffi_names: BTreeSet<&String> = ffi.iter().map(|(name, _)| name).collect();
    for name in root_names.intersection(&ffi_names) {
        let (a, b) = (versions(&root, name), versions(&ffi, name));
        if a != b {
            failures.push(format!("{name}: root={a:?} ffi={b:?}"));
        }
    }
    // Feature unification can pull a proc-macro into only one workspace.
    // TLS providers are checked separately below, so a one-sided provider
    // still fails there.
    const ONE_SIDED_ALLOWED: [&str; 1] = ["futures-macro"];
    for name in root_names.symmetric_difference(&ffi_names) {
        if !ONE_SIDED_ALLOWED.contains(&name.as_str()) && !PROVIDERS.contains(&name.as_str()) {
            let side = if root_names.contains(name) { "root" } else { "ffi" };
            failures.push(format!("{name}: only in {side}"));
        }
    }
    let providers = |set: &HashSet<(String, String)>| -> BTreeSet<String> {
        set.iter()
            .filter(|(name, _)| PROVIDERS.contains(&name.as_str()))
            .map(|(name, _)| name.clone())
            .collect()
    };
    let (root_providers, ffi_providers) = (providers(&root), providers(&ffi));
    if root_providers != ffi_providers {
        failures.push(format!(
            "TLS provider: root={root_providers:?} ffi={ffi_providers:?}"
        ));
    }

    assert!(
        failures.is_empty(),
        "Cargo.lock drift between the Linux and FFI workspaces:\n{}",
        failures.join("\n")
    );
    println!(
        "OK: TLS provider {root_providers:?} in both workspaces, shared core dependencies match"
    );
}
