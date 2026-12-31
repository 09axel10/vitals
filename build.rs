//! Embeds the icon, version details and manifest by writing a small COFF object, so no resource
//! compiler (Windows SDK or MinGW) is needed to build.
use std::{env, fs, path::PathBuf};

const MANIFEST: &str = r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<trustInfo xmlns="urn:schemas-microsoft-com:asm.v3"><security><requestedPrivileges>
<requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security></trustInfo>
<compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1"><application>
<supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/></application></compatibility>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings>
<dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
</windowsSettings></application></assembly>"#;

fn p16(v: &mut Vec<u8>, x: u16) {
    v.extend(x.to_le_bytes());
}
fn p32(v: &mut Vec<u8>, x: u32) {
    v.extend(x.to_le_bytes());
}
/// Resource directory header for `n` numbered entries.
fn dir(v: &mut Vec<u8>, n: usize) {
    v.extend([0; 12]);
    p16(v, 0);
    p16(v, n as u16);
}

/// One block of a version resource. A string's length counts characters, other values count bytes.
fn block(key: &str, value: &[u8], string: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    p16(&mut v, 0);
    p16(&mut v, (if string { value.len() / 2 } else { value.len() }) as u16);
    p16(&mut v, string as u16);
    v.extend(utf16(key));
    for part in std::iter::once(value).chain(children.iter().map(|c| &c[..])) {
        v.resize(v.len().next_multiple_of(4), 0);
        v.extend(part);
    }
    let len = v.len() as u16;
    v[..2].copy_from_slice(&len.to_le_bytes());
    v
}
fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}
/// The name Windows shows in Task Manager, the admin prompt and file properties.
fn version_info(name: &str) -> Vec<u8> {
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let n: Vec<u32> = version.split('.').map(|p| p.parse().unwrap()).collect();
    let (high, low) = (n[0] << 16 | n[1], n[2] << 16);
    let mut fixed = Vec::new();
    // Signature, layout version, file and product version, flags, Windows NT, application.
    for x in [0xFEEF_04BD, 0x1_0000, high, low, high, low, 0x3F, 0, 0x4_0004, 1, 0, 0, 0] {
        p32(&mut fixed, x);
    }
    let text = |k: &str, v: &str| block(k, &utf16(v), true, &[]);
    let strings = [
        text("CompanyName", "Bori3Design"),
        text("FileDescription", name),
        text("FileVersion", &version),
        text("ProductName", "Vitals by Bori3Design"),
        text("ProductVersion", &version),
    ];
    let table = block("040904b0", &[], true, &strings);
    let language = block("Translation", &[0x09, 0x04, 0xB0, 0x04], false, &[]);
    let parts = [block("StringFileInfo", &[], true, &[table]), block("VarFileInfo", &[], true, &[language])];
    block("VS_VERSION_INFO", &fixed, false, &parts)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Shared with the installer, which lives one folder down and always needs admin rights.
    let setup = env::var("CARGO_PKG_NAME").unwrap() == "vitals-setup";
    let icon = if setup { "../assets/vitals.ico" } else { "assets/vitals.ico" };
    let level = if setup { "requireAdministrator" } else { "asInvoker" };
    let manifest = MANIFEST.replace("asInvoker", level);
    println!("cargo:rerun-if-changed={icon}");
    let ico = fs::read(icon).unwrap();
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;

    // An icon resource is the .ico header with file offsets replaced by resource ids.
    let mut group = ico[..6].to_vec();
    let mut icons = Vec::new();
    for i in 0..count {
        let e = &ico[6 + i * 16..22 + i * 16];
        let n = |o: usize| u32::from_le_bytes(e[o..o + 4].try_into().unwrap()) as usize;
        group.extend(&e[..12]);
        p16(&mut group, i as u16 + 1);
        icons.push((i as u32 + 1, ico[n(12)..n(12) + n(8)].to_vec()));
    }
    const ICON: u32 = 3;
    const GROUP_ICON: u32 = 14;
    const VERSION: u32 = 16;
    const MANIFEST_TYPE: u32 = 24;
    let name = if setup { "Vitals by Bori3Design Setup" } else { "Vitals by Bori3Design" };
    let types = [
        (ICON, icons),
        (GROUP_ICON, vec![(1, group)]),
        (VERSION, vec![(1, version_info(name))]),
        (MANIFEST_TYPE, vec![(1, manifest.into())]),
    ];

    // Tree: types -> ids -> language -> data entry -> bytes.
    const SUBDIR: u32 = 0x8000_0000;
    let items: usize = types.iter().map(|t| t.1.len()).sum();
    let ids_at = 16 + 8 * types.len();
    let langs_at = ids_at + 16 * types.len() + 8 * items;
    let entries_at = langs_at + 24 * items;
    let mut data_at = entries_at + 16 * items;

    let mut sec = Vec::new();
    dir(&mut sec, types.len());
    let mut at = ids_at;
    for (ty, list) in &types {
        p32(&mut sec, *ty);
        p32(&mut sec, SUBDIR | at as u32);
        at += 16 + 8 * list.len();
    }
    let mut k = 0;
    for (_, list) in &types {
        dir(&mut sec, list.len());
        for (id, _) in list {
            p32(&mut sec, *id);
            p32(&mut sec, SUBDIR | (langs_at + 24 * k) as u32);
            k += 1;
        }
    }
    for i in 0..items {
        dir(&mut sec, 1);
        p32(&mut sec, 0x409);
        p32(&mut sec, (entries_at + 16 * i) as u32);
    }
    let (mut bytes, mut relocs) = (Vec::new(), Vec::new());
    for (_, d) in types.iter().flat_map(|t| &t.1) {
        relocs.push(sec.len() as u32);
        p32(&mut sec, data_at as u32);
        p32(&mut sec, d.len() as u32);
        p32(&mut sec, 0);
        p32(&mut sec, 0);
        let padded = d.len().next_multiple_of(8);
        bytes.extend(d);
        bytes.resize(bytes.len() + padded - d.len(), 0);
        data_at += padded;
    }
    sec.extend(bytes);

    let raw_at = 60;
    let relocs_at = raw_at + sec.len();
    let symbols_at = relocs_at + 10 * relocs.len();
    let mut o = Vec::new();
    p16(&mut o, 0x8664);
    p16(&mut o, 1);
    p32(&mut o, 0);
    p32(&mut o, symbols_at as u32);
    p32(&mut o, 1);
    p32(&mut o, 0);
    o.extend(b".rsrc\0\0\0");
    p32(&mut o, 0);
    p32(&mut o, 0);
    p32(&mut o, sec.len() as u32);
    p32(&mut o, raw_at as u32);
    p32(&mut o, relocs_at as u32);
    p32(&mut o, 0);
    p16(&mut o, relocs.len() as u16);
    p16(&mut o, 0);
    p32(&mut o, 0x4030_0040); // initialised, readable, 4-byte aligned
    o.extend(sec);
    for r in relocs {
        p32(&mut o, r);
        p32(&mut o, 0);
        p16(&mut o, 3); // image-relative address
    }
    o.extend(b".rsrc\0\0\0");
    p32(&mut o, 0);
    p16(&mut o, 1);
    p16(&mut o, 0);
    o.extend([3, 0]); // static symbol
    p32(&mut o, 4); // empty string table

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("resources.o");
    fs::write(&out, o).unwrap();
    println!("cargo:rustc-link-arg-bins={}", out.display());
}
