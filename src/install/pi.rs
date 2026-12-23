//! `aw install hooks --agent pi` — drop the vendored pi extension into
//! pi's auto-discovery directory.
//!
//! Pi auto-loads extensions from `~/.pi/agent/extensions/<name>/index.ts`
//! (or single `.ts` files at the same level). TypeScript runs directly via
//! pi's bundled jiti loader — no compile step. Files are embedded at
//! compile time so the binary stays self-contained.

use anyhow::Result;

const PACKAGE_JSON: &str = include_str!("../../hooks/pi/package.json");
const INDEX_TS: &str = include_str!("../../hooks/pi/index.ts");

pub fn install(clean_legacy: bool) -> Result<()> {
    let home = dirs::home_dir().ok_or_else(|| anyhow::anyhow!("no home dir"))?;
    let dest = home.join(".pi/agent/extensions/aw-dash");
    anyhow::ensure!(
        !dest.is_symlink(),
        "leaving linked extension {} intact",
        dest.display()
    );
    super::bundle(&[
        (
            dest.join("package.json"),
            PACKAGE_JSON,
            &["5b886bc455fcc97a60b75c0dc08a2b4d2eca654badc419bf7b131bc01e7ff000"],
        ),
        // Published index.ts versions from 1.20, 2.0–2.2 and 2.3–2.4.
        (
            dest.join("index.ts"),
            INDEX_TS,
            &[
                "7a9b14e45ae2ffbd40faa40c1f26bc16505fc40152aa179bb9d0bffc1be77a21",
                "428f472b9e78f55c3c94fe78f6e9b69b0bb0050d28c79ca6545498108f48f495",
                "27d27748815b6a61c678c53356b418f27321bffb23e4bbb4f0c0a627cbd1974a",
            ],
        ),
    ])?;

    // Best-effort cleanup of the wrong-path install from earlier versions.
    let stale = home.join(".config/pi/extensions/aw-dash");
    if clean_legacy && stale.is_dir() {
        let _ = std::fs::remove_dir_all(&stale);
        println!("ℹ️  Removed stale extension at {}", stale.display());
    }

    Ok(())
}
