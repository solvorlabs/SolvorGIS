//! Tool packs: optional native tools with their own runtime (the routing worker today),
//! distributed as a signed `.sgistool` zip so they can be installed, updated or repaired from
//! local media with networking disabled (decision 0010).
//!
//! A pack holds `toolpack.json` (id, version, platform, licence, every file's size and SHA-256)
//! signed with the tool-pack key (Ed25519 over the canonical manifest, as for data set catalogs),
//! and the files. Installing verifies the signature and the platform, extracts into a staging
//! folder, checks every file's size and digest, then moves the folder into place and points
//! `current` at it. The previously installed version stays until the new one has verified, and
//! is kept for going back. A pack is never executed because a project references it: only the
//! app's own tool lookup uses an installed pack.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Public key that tool packs must be signed with (base64, raw Ed25519).
pub const TOOLPACK_KEY: &str = include_str!("../toolpack-signing-key.pub");
pub const TOOLPACK_EXT: &str = "sgistool";
const MANIFEST: &str = "toolpack.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolFile {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolManifest {
    pub schema_version: u32,
    /// e.g. "routing-worker".
    pub id: String,
    pub version: String,
    /// e.g. "windows-x86_64".
    pub platform: String,
    pub title: String,
    pub licence: String,
    /// The main executable, relative to the pack root.
    pub entry: String,
    pub files: Vec<ToolFile>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledTool {
    pub id: String,
    pub version: String,
    pub dir: PathBuf,
    pub entry: PathBuf,
    /// The version that was current before this install (kept on disk), if any.
    pub previous: Option<String>,
}

/// This build's platform name, as written in tool pack manifests.
pub fn platform() -> String {
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

fn canonical(manifest: &Value) -> Vec<u8> {
    let mut body = manifest.clone();
    body.as_object_mut().map(|o| o.remove("signature"));
    serde_json::to_string(&body).expect("serializable").into_bytes()
}

/// Check the manifest's signature against `trusted_key` (base64 raw Ed25519) and parse it.
pub fn verify_manifest(manifest: &Value, trusted_key: &str) -> Result<ToolManifest> {
    let sig = manifest.get("signature").ok_or_else(|| anyhow!("the tool pack is not signed"))?;
    let trusted = trusted_key.trim();
    if sig["publicKey"].as_str().map(str::trim) != Some(trusted) {
        bail!("the tool pack is not signed by the trusted Solvor GIS tool-pack key");
    }
    let b64 = base64::engine::general_purpose::STANDARD;
    let key: [u8; 32] = b64.decode(trusted)?.try_into().map_err(|_| anyhow!("bad tool-pack public key"))?;
    let sig_bytes: [u8; 64] = b64
        .decode(sig["value"].as_str().unwrap_or_default())?
        .try_into()
        .map_err(|_| anyhow!("bad tool-pack signature length"))?;
    ed25519_dalek::VerifyingKey::from_bytes(&key)?
        .verify_strict(&canonical(manifest), &ed25519_dalek::Signature::from_bytes(&sig_bytes))
        .map_err(|_| {
            anyhow!("the tool pack signature is INVALID: the pack was changed after it was signed")
        })?;
    let m: ToolManifest = serde_json::from_value(manifest.clone()).context("tool pack manifest")?;
    if m.schema_version != 1 {
        bail!("tool pack format {} is not supported by this version", m.schema_version);
    }
    for f in &m.files {
        safe_rel(&f.path)?;
    }
    safe_rel(&m.entry)?;
    if !m.files.iter().any(|f| f.path == m.entry) {
        bail!("the tool pack's entry {} is not one of its files", m.entry);
    }
    Ok(m)
}

fn safe_rel(p: &str) -> Result<()> {
    if p.is_empty()
        || p.starts_with('/')
        || p.contains('\\')
        || p.contains(':')
        || p.split('/').any(|c| c == ".." || c.is_empty())
    {
        bail!("the tool pack has an unsafe path: {p}");
    }
    Ok(())
}

fn sha256_of(path: &Path) -> Result<(u64, String)> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let k = f.read(&mut buf)?;
        if k == 0 {
            break;
        }
        n += k as u64;
        h.update(&buf[..k]);
    }
    Ok((n, hex::encode(h.finalize())))
}

/// Check an installed version folder against its manifest (sizes and digests).
pub fn verify_dir(dir: &Path, m: &ToolManifest) -> Result<()> {
    for f in &m.files {
        let p = dir.join(&f.path);
        let (n, d) = sha256_of(&p).with_context(|| format!("{} is missing", f.path))?;
        if n != f.bytes || d != f.sha256 {
            bail!("{} does not match the tool pack (damaged or changed)", f.path);
        }
    }
    Ok(())
}

/// Install a tool pack file under `root` (`<root>/<id>/<version>/`, `<root>/<id>/current`).
pub fn install(pack: &Path, root: &Path) -> Result<InstalledTool> {
    install_with_key(pack, root, TOOLPACK_KEY)
}

pub fn install_with_key(pack: &Path, root: &Path, trusted_key: &str) -> Result<InstalledTool> {
    let f = std::fs::File::open(pack).with_context(|| format!("open {}", pack.display()))?;
    let mut zip = zip::ZipArchive::new(f).context("the file is not a tool pack (zip)")?;
    let manifest: Value = {
        let mut e = zip.by_name(MANIFEST).context("the tool pack has no toolpack.json")?;
        let mut s = String::new();
        e.read_to_string(&mut s)?;
        serde_json::from_str(&s).context("toolpack.json is not valid JSON")?
    };
    let m = verify_manifest(&manifest, trusted_key)?;
    if m.platform != platform() {
        bail!("this tool pack is for {}, not this computer ({})", m.platform, platform());
    }
    let tool_dir = root.join(&m.id);
    std::fs::create_dir_all(&tool_dir)?;
    let staging = tool_dir.join(format!(".staging-{}", crate::model::new_id()));
    std::fs::create_dir_all(&staging)?;
    let res = (|| -> Result<()> {
        for tf in &m.files {
            let mut e =
                zip.by_name(&tf.path).with_context(|| format!("{} is missing from the pack", tf.path))?;
            let out = staging.join(&tf.path);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut w = std::fs::File::create(&out)?;
            std::io::copy(&mut e, &mut w)?;
            w.flush()?;
            // Zip entries carry no Unix permissions here: the entry must be executable to run.
            #[cfg(unix)]
            if tf.path == m.entry {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o755))?;
            }
        }
        verify_dir(&staging, &m)?;
        std::fs::write(staging.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    let previous = current_version(&tool_dir);
    let target = tool_dir.join(&m.version);
    if target.exists() {
        std::fs::remove_dir_all(&target)?;
    }
    std::fs::rename(&staging, &target)?;
    // `current` is switched only after the new version verified; the old folder stays.
    let tmp = tool_dir.join("current.tmp");
    std::fs::write(&tmp, &m.version)?;
    std::fs::rename(&tmp, tool_dir.join("current"))?;
    Ok(InstalledTool {
        entry: target.join(&m.entry),
        dir: target,
        id: m.id,
        version: m.version,
        previous: previous.filter(|p| p != current_version(&tool_dir).as_deref().unwrap_or("")),
    })
}

fn current_version(tool_dir: &Path) -> Option<String> {
    std::fs::read_to_string(tool_dir.join("current"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The installed, verified current version of a tool, if any (damaged installs are ignored).
pub fn installed(root: &Path, id: &str) -> Option<InstalledTool> {
    let tool_dir = root.join(id);
    let version = current_version(&tool_dir)?;
    let dir = tool_dir.join(&version);
    let manifest: Value = serde_json::from_slice(&std::fs::read(dir.join(MANIFEST)).ok()?).ok()?;
    let m = verify_manifest(&manifest, TOOLPACK_KEY).ok()?;
    verify_dir(&dir, &m).ok()?;
    Some(InstalledTool { entry: dir.join(&m.entry), dir, id: m.id, version: m.version, previous: None })
}

/// Every installed tool (current versions) under `root`.
pub fn list(root: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let id = e.file_name().to_string_lossy().into_owned();
        let tool_dir = e.path();
        let Some(version) = current_version(&tool_dir) else { continue };
        let ok = installed(root, &id).is_some();
        let versions: Vec<String> = std::fs::read_dir(&tool_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|v| v.path().join(MANIFEST).exists())
            .map(|v| v.file_name().to_string_lossy().into_owned())
            .collect();
        out.push(serde_json::json!({"id": id, "version": version, "verified": ok, "versions": versions}));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn key() -> (SigningKey, String) {
        let k = SigningKey::from_bytes(&[7u8; 32]);
        let public = base64::engine::general_purpose::STANDARD.encode(k.verifying_key().to_bytes());
        (k, public)
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("solvor-toolpack-{tag}-{}", crate::model::new_id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A signed pack with `files`; `tamper` replaces one file's bytes after signing.
    fn pack(
        dir: &Path,
        version: &str,
        files: &[(&str, &[u8])],
        tamper: Option<(&str, &[u8])>,
        k: &SigningKey,
    ) -> PathBuf {
        let b64 = base64::engine::general_purpose::STANDARD;
        let list: Vec<Value> = files
            .iter()
            .map(|(p, b)| serde_json::json!({"path": p, "bytes": b.len(), "sha256": hex::encode(Sha256::digest(b))}))
            .collect();
        let mut m = serde_json::json!({
            "schemaVersion": 1, "id": "routing-worker", "version": version, "platform": platform(),
            "title": "Routing worker", "licence": "MIT", "entry": files[0].0, "files": list,
        });
        let sig = k.sign(&canonical(&m));
        m["signature"] = serde_json::json!({"algorithm": "ed25519", "publicKey": b64.encode(k.verifying_key().to_bytes()), "value": b64.encode(sig.to_bytes())});
        let path = dir.join(format!("routing-worker-{version}.{TOOLPACK_EXT}"));
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        let opt = zip::write::SimpleFileOptions::default();
        z.start_file(MANIFEST, opt).unwrap();
        z.write_all(serde_json::to_string(&m).unwrap().as_bytes()).unwrap();
        for (p, b) in files {
            z.start_file(*p, opt).unwrap();
            let bytes = match tamper {
                Some((tp, tb)) if tp == *p => tb,
                _ => b,
            };
            z.write_all(bytes).unwrap();
        }
        z.finish().unwrap();
        path
    }

    #[test]
    fn a_signed_pack_installs_and_replaces_the_previous_version_only_after_it_verifies() {
        let (k, public) = key();
        let d = tmp("ok");
        let root = d.join("tools");
        let v1 =
            pack(&d, "1.0.0", &[("bin/worker.exe", b"worker one"), ("bin/lib.dll", b"library")], None, &k);
        let a = install_with_key(&v1, &root, &public).unwrap();
        assert_eq!(a.version, "1.0.0");
        assert_eq!(std::fs::read(&a.entry).unwrap(), b"worker one");
        assert_eq!(a.previous, None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&a.entry).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "the entry must be executable: {mode:o}");
        }
        // A damaged v2 (a file changed after signing) is refused and v1 stays current.
        let bad = pack(
            &d,
            "2.0.0",
            &[("bin/worker.exe", b"worker two"), ("bin/lib.dll", b"library")],
            Some(("bin/lib.dll", b"evil")),
            &k,
        );
        let e = install_with_key(&bad, &root, &public).unwrap_err().to_string();
        assert!(e.contains("does not match the tool pack"), "{e}");
        assert_eq!(current_version(&root.join("routing-worker")).as_deref(), Some("1.0.0"));
        assert!(!root.join("routing-worker").join("2.0.0").exists());
        // A good v2 becomes current; v1 is kept for going back.
        let v2 =
            pack(&d, "2.0.0", &[("bin/worker.exe", b"worker two"), ("bin/lib.dll", b"library")], None, &k);
        let b = install_with_key(&v2, &root, &public).unwrap();
        assert_eq!((b.version.as_str(), b.previous.as_deref()), ("2.0.0", Some("1.0.0")));
        assert!(root.join("routing-worker").join("1.0.0").join("bin").join("worker.exe").exists());
        assert_eq!(std::fs::read(&b.entry).unwrap(), b"worker two");
        let _ = std::fs::remove_dir_all(d);
    }

    /// The pack built by scripts/tool_pack.py verifies with the key built into the app.
    #[test]
    fn the_built_routing_worker_pack_installs_with_the_app_key() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.build/tool-packs");
        let Some(pack) =
            std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()).find(|p| {
                p.extension().is_some_and(|x| x == TOOLPACK_EXT) && p.to_string_lossy().contains(&platform())
            })
        else {
            eprintln!("SKIP: no tool pack built (pixi run python scripts/tool_pack.py routing-worker)");
            return;
        };
        let root = tmp("real").join("tools");
        let t = install(&pack, &root).unwrap();
        assert!(t.entry.is_file(), "{}", t.entry.display());
        // The installed worker starts: it is executable and finds its libraries in the pack.
        #[cfg(unix)]
        {
            let out = std::process::Command::new(&t.entry).arg("--version").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let again = installed(&root, "routing-worker").unwrap();
        assert_eq!(again.version, t.version);
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
    }

    #[test]
    fn packs_signed_by_another_key_or_with_unsafe_paths_are_refused() {
        let (k, public) = key();
        let d = tmp("refuse");
        let root = d.join("tools");
        let other = SigningKey::from_bytes(&[9u8; 32]);
        let p = pack(&d, "1.0.0", &[("worker.exe", b"x")], None, &other);
        let e = install_with_key(&p, &root, &public).unwrap_err().to_string();
        assert!(e.contains("not signed by the trusted"), "{e}");
        let p = pack(&d, "1.0.1", &[("../escape.exe", b"x")], None, &k);
        let e = install_with_key(&p, &root, &public).unwrap_err().to_string();
        assert!(e.contains("unsafe path"), "{e}");
        assert!(!d.join("escape.exe").exists());
        // Not a zip at all.
        let junk = d.join("junk.sgistool");
        std::fs::write(&junk, b"not a zip").unwrap();
        assert!(install_with_key(&junk, &root, &public).unwrap_err().to_string().contains("not a tool pack"));
        let _ = std::fs::remove_dir_all(d);
    }
}
