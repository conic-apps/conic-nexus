// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

// Downloads the prebuilt EasyTier binaries for the target platform from the
// official EasyTier releases, compresses them into a single LZMA2 .7z archive
// that gets embedded into the final crate, and records the file layout through
// `cargo::rustc-env` so that the runtime can extract and spawn them.

use sevenz_rust2::encoder_options::{EncoderOptions, LZMA2Options};
use sevenz_rust2::{ArchiveEntry, EncoderConfiguration, EncoderMethod, SourceReader};
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::{env, fs, process};

struct Bundle {
    url: String,
    files: Vec<String>,
    entry: String,
    cli: String,
    platform: String,
}

fn main() {
    println!("cargo::rerun-if-changed=Cargo.toml");
    println!("cargo::rerun-if-changed=.easytier");

    let easytier_version = read_easytier_version();
    println!("cargo::rustc-env=CONNECT_ET_VERSION={}", easytier_version);
    println!(
        "cargo::rustc-env=CONNECT_VERSION={}",
        env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "snapshot".into())
    );

    release_easytier(&easytier_version);
}

fn read_easytier_version() -> String {
    let path = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("Cargo.toml");
    let document: toml::Value = fs::read_to_string(path).unwrap().parse().unwrap();

    let mut cursor = &document;
    for key in ["package", "metadata", "easytier"] {
        cursor = cursor
            .get(key)
            .unwrap_or_else(|| panic!("missing `package.metadata.easytier.{key}` in Cargo.toml"));
    }
    cursor
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| panic!("`package.metadata.easytier.version` must be a string"))
        .to_string()
}

fn bundle_for_target() -> Bundle {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();

    let make = |folder: &'static str,
                platform: &'static str,
                entry: &'static str,
                cli: &'static str|
     -> Bundle {
        Bundle {
            url: format!(
                "https://github.com/Easytier/EasyTier/releases/download/{{V}}/easytier-{}-{{V}}.zip",
                folder
            ),
            files: vec![
                format!("easytier-{}/{}", folder, entry),
                format!("easytier-{}/{}", folder, cli),
            ],
            entry: entry.to_string(),
            cli: cli.to_string(),
            platform: platform.to_string(),
        }
    };

    match (os.as_str(), arch.as_str()) {
        ("windows", "x86_64") => make(
            "windows-x86_64",
            "windows-x86_64",
            "easytier-core.exe",
            "easytier-cli.exe",
        ),
        ("windows", "aarch64") => make(
            "windows-arm64",
            "windows-arm64",
            "easytier-core.exe",
            "easytier-cli.exe",
        ),
        ("linux", "x86_64") => make(
            "linux-x86_64",
            "linux-x86_64",
            "easytier-core",
            "easytier-cli",
        ),
        ("linux", "aarch64") => make(
            "linux-aarch64",
            "linux-arm64",
            "easytier-core",
            "easytier-cli",
        ),
        ("linux", "riscv64") => make(
            "linux-riscv64",
            "linux-riscv64",
            "easytier-core",
            "easytier-cli",
        ),
        ("linux", "loongarch64") => make(
            "linux-loongarch64",
            "linux-loongarch64",
            "easytier-core",
            "easytier-cli",
        ),
        ("macos", "x86_64") => make(
            "macos-x86_64",
            "macos-x86_64",
            "easytier-core",
            "easytier-cli",
        ),
        ("macos", "aarch64") => make(
            "macos-aarch64",
            "macos-arm64",
            "easytier-core",
            "easytier-cli",
        ),
        ("freebsd", "x86_64") => make(
            "freebsd-13.2-x86_64",
            "freebsd-x86_64",
            "easytier-core",
            "easytier-cli",
        ),
        (os, arch) => panic!(
            "conic-nexus cannot be built for {}-{}: no prebuilt EasyTier binary is available.",
            os, arch
        ),
    }
}

fn release_easytier(version: &str) {
    let bundle = bundle_for_target();
    let platform = bundle.platform.clone();
    let cache_dir = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap())
        .join(".easytier")
        .join(version)
        .join(platform);

    let entry_conf = cache_dir.join("entry-conf.v1.txt");
    let cli_conf = cache_dir.join("cli-conf.v1.txt");
    let archive = cache_dir.join("easytier.7z");

    println!(
        "cargo::rustc-env=CONNECT_ET_ENTRY_CONF={}",
        entry_conf.to_str().unwrap()
    );
    println!(
        "cargo::rustc-env=CONNECT_ET_CLI_CONF={}",
        cli_conf.to_str().unwrap()
    );
    println!(
        "cargo::rustc-env=CONNECT_ET_ARCHIVE={}",
        archive.to_str().unwrap()
    );

    if fs::metadata(&entry_conf).is_ok() {
        return;
    }

    fs::create_dir_all(&cache_dir).unwrap();
    let downloaded = download_release(&bundle, version);
    repack(&downloaded, &bundle, &archive);

    fs::write(entry_conf, &bundle.entry).unwrap();
    fs::write(cli_conf, &bundle.cli).unwrap();
    fs::remove_file(downloaded).ok();
}

fn download_release(bundle: &Bundle, version: &str) -> PathBuf {
    let destination = env::temp_dir().join(format!("conic-nexus-easytier-{}.zip", process::id()));

    let mut response = reqwest::blocking::get(bundle.url.replace("{V}", version)).unwrap();
    let mut sink = io::BufWriter::new(fs::File::create(&destination).unwrap());
    response
        .copy_to(&mut sink)
        .inspect_err(|_| {
            fs::remove_file(&destination).ok();
        })
        .unwrap();
    sink.flush().unwrap();
    destination
}

fn repack(source: &Path, bundle: &Bundle, archive: &Path) {
    let mut zipped = zip::ZipArchive::new(fs::File::open(source).unwrap()).unwrap();

    let staging = archive.with_extension("7z.tmp");
    let mut writer = sevenz_rust2::ArchiveWriter::new(fs::File::create(&staging).unwrap()).unwrap();
    writer.set_content_methods(vec![
        EncoderConfiguration {
            method: EncoderMethod::LZMA2,
            options: Some(EncoderOptions::LZMA2(LZMA2Options::from_level(9))),
        },
        EncoderConfiguration {
            method: match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
                "x86_64" => EncoderMethod::BCJ_X86_FILTER,
                "aarch64" => EncoderMethod::BCJ_ARM64_FILTER,
                "riscv64" => EncoderMethod::BCJ_RISCV_FILTER,
                _ => EncoderMethod::COPY,
            },
            options: None,
        },
    ]);

    let mut entries = Vec::with_capacity(bundle.files.len());
    let mut sources = Vec::with_capacity(bundle.files.len());
    for member in &bundle.files {
        let mut file = zipped.by_name(member).unwrap();

        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();

        let name = Path::new(file.enclosed_name().unwrap())
            .file_name()
            .unwrap()
            .to_str()
            .unwrap();
        entries.push(ArchiveEntry::new_file(name));
        sources.push(SourceReader::new(Cursor::new(bytes)));
    }
    writer.push_archive_entries(entries, sources).unwrap();
    writer.finish().unwrap();

    fs::rename(staging, archive).unwrap();
}
