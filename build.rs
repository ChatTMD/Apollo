// Convert each PNG in the multi-resolution ICO to an RT_ICON resource and
// rebuild its directory as RT_GROUP_ICON for the Windows linker.
use std::{env, fs, path::PathBuf};

fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for field in [0xffff, kind, 0xffff, id] {
        out.extend(field.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes());
    out.extend((if kind == 0 { 0u16 } else { 0x1030u16 }).to_le_bytes());
    out.extend([0; 10]);
    out.extend(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn main() {
    println!("cargo:rerun-if-changed=assets/Barrox.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let ico = include_bytes!("assets/Barrox.ico");
    assert_eq!(&ico[..4], &[0, 0, 1, 0]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert!(count > 0);
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    let mut group = ico[..6].to_vec();
    for (i, entry) in ico[6..6 + count * 16].chunks_exact(16).enumerate() {
        let id = i as u16 + 1;
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
        let png = &ico[offset..offset + size];
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        resource(&mut res, 3, id, png);
        group.extend_from_slice(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    resource(&mut res, 14, 1, &group);
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("Barrox.res");
    fs::write(&path, res).expect("write Barrox icon resources");
    println!("cargo:rustc-link-arg-bin=Barrox={}", path.display());
}
