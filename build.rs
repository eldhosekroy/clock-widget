//! Puts logo/ClockWidget.ico into the app. The resource section is written here
//! directly, so building needs no resource compiler and no extra packages.

use std::{env, fs, path::Path};

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const ENGLISH_US: u32 = 0x409;
const SUBDIRECTORY: u32 = 0x8000_0000;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=logo/ClockWidget.ico");
    let target = |name: &str| env::var(name).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" || target("CARGO_CFG_TARGET_ARCH") != "x86_64" {
        return;
    }
    let ico = fs::read("logo/ClockWidget.ico").expect("logo/ClockWidget.ico is missing");
    let object = Path::new(&target("OUT_DIR")).join("icon.o");
    fs::write(&object, object_file(&ico)).expect("could not write the icon");
    println!("cargo:rustc-link-arg-bins={}", object.display());
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The pictures of an .ico file, plus the list that Windows picks a size from.
fn resources(ico: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let count = u16_at(ico, 4);
    let mut group = ico[..6].to_vec();
    let mut all = Vec::new();
    for i in 0..count {
        let entry = &ico[6 + 16 * i as usize..][..16];
        let (size, start) = (u32_at(entry, 8) as usize, u32_at(entry, 12) as usize);
        all.push((RT_ICON, i as u32 + 1, ico[start..start + size].to_vec()));
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&(i + 1).to_le_bytes());
    }
    all.push((RT_GROUP_ICON, 1, group));
    all
}

/// A directory table: a 16-byte header, then (id, offset) pairs.
fn table(out: &mut Vec<u8>, entries: &[(u32, u32)]) {
    out.extend_from_slice(&[0; 14]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    for (id, offset) in entries {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
    }
}

/// A COFF object holding one .rsrc section: type > id > language > data.
fn object_file(ico: &[u8]) -> Vec<u8> {
    let items = resources(ico);
    let n = items.len() as u32;
    let icons = n - 1;
    let ids_at = 16 + 2 * 8;
    let group_at = ids_at + 16 + icons * 8;
    let languages_at = group_at + 16 + 8;
    let records_at = languages_at + n * 24;
    let mut data_at = records_at + n * 16;

    let mut section = Vec::new();
    table(&mut section, &[(RT_ICON, SUBDIRECTORY | ids_at), (RT_GROUP_ICON, SUBDIRECTORY | group_at)]);
    let language = |i: u32| SUBDIRECTORY | (languages_at + i * 24);
    let ids: Vec<_> = (0..icons).map(|i| (items[i as usize].1, language(i))).collect();
    table(&mut section, &ids);
    table(&mut section, &[(1, language(icons))]);
    for i in 0..n {
        table(&mut section, &[(ENGLISH_US, records_at + i * 16)]);
    }
    for (_, _, data) in &items {
        for value in [data_at, data.len() as u32, 0, 0] {
            section.extend_from_slice(&value.to_le_bytes());
        }
        data_at += (data.len() as u32 + 7) & !7;
    }
    for (_, _, data) in &items {
        section.extend_from_slice(data);
        section.resize((section.len() + 7) & !7, 0);
    }

    let relocations_at = 20 + 40 + section.len() as u32;
    let symbols_at = relocations_at + n * 10;
    let mut out = Vec::new();
    // File header: x86-64, one section, no date so builds are repeatable.
    out.extend_from_slice(&0x8664u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    for value in [0, symbols_at, 1, 0] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    // Section header: readable data, aligned to 8 bytes.
    out.extend_from_slice(b".rsrc\0\0\0");
    for value in [0, 0, section.len() as u32, 60, relocations_at, 0, n, 0x4040_0040] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&section);
    // The linker turns each data offset into an address (IMAGE_REL_AMD64_ADDR32NB).
    for i in 0..n {
        out.extend_from_slice(&(records_at + i * 16).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&3u16.to_le_bytes());
    }
    // One symbol, for the section itself, then an empty string table.
    out.extend_from_slice(b".rsrc\0\0\0");
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&[3, 0]);
    out.extend_from_slice(&4u32.to_le_bytes());
    out
}
