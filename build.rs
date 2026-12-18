//! Emit the sole RT_VERSION resource as an AMD64 COFF object. The bundled
//! Rust MinGW toolchain has a linker but no rc.exe or windres.
use std::{env, fs, path::PathBuf};

fn align(data: &mut Vec<u8>) {
    while data.len() % 4 != 0 {
        data.push(0);
    }
}
fn wide(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}
fn words(values: &[u32]) -> Vec<u8> {
    values.iter().copied().flat_map(u32::to_le_bytes).collect()
}
fn block(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let n = if text { value.len() / 2 } else { value.len() };
    let mut b = vec![0, 0];
    b.extend((n as u16).to_le_bytes());
    b.extend((text as u16).to_le_bytes());
    b.extend(wide(key));
    align(&mut b);
    b.extend(value);
    for child in children {
        align(&mut b);
        b.extend(child);
    }
    let len = u16::try_from(b.len()).unwrap();
    b[..2].copy_from_slice(&len.to_le_bytes());
    b
}
fn version_info() -> Vec<u8> {
    let version = env!("CARGO_PKG_VERSION");
    let parts: Vec<_> = version
        .split('.')
        .map(|v| v.parse::<u16>().unwrap() as u32)
        .collect();
    assert_eq!(parts.len(), 3);
    let hi = (parts[0] << 16) | parts[1];
    let lo = parts[2] << 16;
    let fixed = words(&[
        0xfeef04bd, 0x10000, hi, lo, hi, lo, 0x3f, 0, 0x40004, 1, 0, 0, 0,
    ]);
    let strings = [
        ("FileDescription", "天气组件"),
        ("ProductName", "Weather Widget"),
        ("InternalName", "weather-widget"),
        ("OriginalFilename", "weather-widget.exe"),
        ("FileVersion", version),
        ("ProductVersion", version),
    ];
    let fields: Vec<_> = strings
        .iter()
        .map(|(k, v)| block(k, true, &wide(v), &[]))
        .collect();
    let table = block("080404B0", true, &[], &fields);
    let trans = block("Translation", false, &words(&[0x04b00804]), &[]);
    block(
        "VS_VERSION_INFO",
        false,
        &fixed,
        &[
            block("StringFileInfo", true, &[], &[table]),
            block("VarFileInfo", true, &[], &[trans]),
        ],
    )
}
fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=build.rs");
    let info = version_info();
    // Directory entries: RT_VERSION -> 1 -> zh-CN -> IMAGE_RESOURCE_DATA_ENTRY.
    let mut data = Vec::new();
    for (id, offset) in [(16, 0x80000018), (1, 0x80000030), (0x804, 72)] {
        data.extend(words(&[0, 0, 0, 1 << 16, id, offset]));
    }
    data.extend(words(&[0, info.len() as u32, 1200, 0]));
    data.extend(info);
    align(&mut data);
    let size = data.len() as u32;
    let mut obj = words(&[0x18664, 0, 60 + size + 10, 1, 0]);
    obj.extend(b".rsrc\0\0\0");
    obj.extend(words(&[0, 0, size, 60, 60 + size, 0, 1, 0x40300040]));
    obj.extend(data);
    // IMAGE_REL_AMD64_ADDR32NB, resolved to the version payload's RVA.
    obj.extend(words(&[72, 0]));
    obj.extend(3u16.to_le_bytes());
    obj.extend(b"verdata\0");
    obj.extend(words(&[88, 1]));
    obj.extend([3, 0]);
    obj.extend(4u32.to_le_bytes());
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("version.obj");
    fs::write(&path, obj).unwrap();
    println!("cargo:rustc-link-arg={}", path.display());
}
