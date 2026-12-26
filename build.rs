use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Embedded Windows Side-by-Side application manifest (identical to GPUI's gpui.manifest.xml):
/// - Enables Microsoft.Windows.Common-Controls v6.0.0.0 (required for comctl32 TaskDialogIndirect)
/// - Enables PerMonitorV2 HiDPI awareness and SegmentHeap
const WINDOWS_MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
    <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
        <security>
            <requestedPrivileges>
                <requestedExecutionLevel level="asInvoker" uiAccess="false" />
            </requestedPrivileges>
        </security>
    </trustInfo>
    <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
        <application>
            <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
        </application>
    </compatibility>
    <application xmlns="urn:schemas-microsoft-com:asm.v3">
        <windowsSettings>
            <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
            <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
            <heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType>
        </windowsSettings>
    </application>
    <dependency>
        <dependentAssembly>
            <assemblyIdentity
                type="win32"
                name="Microsoft.Windows.Common-Controls"
                version="6.0.0.0"
                processorArchitecture="*"
                publicKeyToken="6595b64144ccf1df"
            />
        </dependentAssembly>
    </dependency>
</assembly>
"#;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_MANIFEST: u16 = 24;

const MEM_MOVEABLE_PURE: u16 = 0x0030;
const MEM_MOVEABLE_DISCARDABLE: u16 = 0x1010;
const MEM_MOVEABLE_PURE_DISCARDABLE: u16 = 0x1030;
const LANG_EN_US: u16 = 0x0409;

/// Appends a single numeric-type, numeric-ID Win32 `.res` entry with strict 4-byte alignment.
fn append_res_entry(
    buf: &mut Vec<u8>,
    res_type: u16,
    res_id: u16,
    mem_flags: u16,
    data: &[u8],
) {
    assert_eq!(
        buf.len() % 4,
        0,
        "Win32 .res resource header must start on a 4-byte boundary"
    );

    let data_size = u32::try_from(data.len()).expect("resource payload exceeds u32::MAX");
    buf.extend_from_slice(&data_size.to_le_bytes()); // DataSize
    buf.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize = 32
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_type.to_le_bytes()); // Type
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&res_id.to_le_bytes()); // Name / ID
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&mem_flags.to_le_bytes()); // MemoryFlags
    buf.extend_from_slice(&LANG_EN_US.to_le_bytes()); // LanguageId
    buf.extend_from_slice(&0u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics

    buf.extend_from_slice(data);
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

struct IcoFrame<'a> {
    width: u8,
    height: u8,
    color_count: u8,
    reserved: u8,
    planes: u16,
    bit_count: u16,
    data: &'a [u8],
}

/// Parses a Windows `.ico` file (`ICONDIR` + `N × ICONDIRENTRY`) into validated raw frames.
fn parse_ico_frames(ico: &[u8]) -> Result<Vec<IcoFrame<'_>>, String> {
    if ico.len() < 6 {
        return Err(format!("ICO too short ({} bytes < 6)", ico.len()));
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    if reserved != 0 || ico_type != 1 {
        return Err(format!(
            "invalid ICONDIR header (reserved={reserved}, type={ico_type})"
        ));
    }
    if count == 0 {
        return Err("ICONDIR contains 0 icon entries".to_string());
    }

    let dir_end = 6usize
        .checked_add(usize::from(count) * 16)
        .ok_or_else(|| "ICONDIRENTRY table size overflow".to_string())?;
    if ico.len() < dir_end {
        return Err(format!(
            "ICO truncated: expected at least {dir_end} bytes for {count} directory entries, got {}",
            ico.len()
        ));
    }

    let mut frames = Vec::with_capacity(usize::from(count));
    for idx in 0..usize::from(count) {
        let base = 6 + idx * 16;
        let width = ico[base];
        let height = ico[base + 1];
        let color_count = ico[base + 2];
        let entry_reserved = ico[base + 3];
        let raw_planes = u16::from_le_bytes([ico[base + 4], ico[base + 5]]);
        let raw_bpp = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
        let bytes_in_res =
            u32::from_le_bytes([ico[base + 8], ico[base + 9], ico[base + 10], ico[base + 11]])
                as usize;
        let image_offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;

        if bytes_in_res == 0 {
            return Err(format!("ICO entry #{idx} has zero byte length"));
        }
        let image_end = image_offset
            .checked_add(bytes_in_res)
            .ok_or_else(|| format!("ICO entry #{idx} offset+size overflow"))?;
        if image_offset < dir_end || image_end > ico.len() {
            return Err(format!(
                "ICO entry #{idx} slice {image_offset}..{image_end} out of bounds (file len={})",
                ico.len()
            ));
        }

        let data = &ico[image_offset..image_end];
        let is_png = data.len() >= 8 && &data[..8] == b"\x89PNG\r\n\x1a\n";
        let is_dib = data.len() >= 40 && u32::from_le_bytes([data[0], data[1], data[2], data[3]]) == 40;
        if !is_png && !is_dib {
            return Err(format!(
                "ICO entry #{idx} payload is neither PNG nor 40-byte BITMAPINFOHEADER DIB"
            ));
        }

        frames.push(IcoFrame {
            width,
            height,
            color_count,
            reserved: entry_reserved,
            planes: if raw_planes == 0 { 1 } else { raw_planes },
            bit_count: if raw_bpp == 0 { 32 } else { raw_bpp },
            data,
        });
    }

    Ok(frames)
}

/// Emits a valid Win32 binary `.res` file containing:
/// - `RT_MANIFEST` (type=24, id=1, lang=0x0409)
/// - Optionally `RT_ICON` (type=3, ids=1..=N) + `RT_GROUP_ICON` (type=14, id=1) from `ico_bytes`
/// without requiring `rc.exe`, `windres.exe`, or the Windows SDK.
fn build_windows_res(xml: &[u8], ico_bytes: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let extra_cap = ico_bytes.map_or(0, |b| b.len() + 1024);
    let mut buf = Vec::with_capacity(64 + xml.len() + extra_cap);

    // 1. Standard 32-byte empty RES signature header
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataSize = 0
    buf.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize = 32
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // Type = 0
    buf.extend_from_slice(&0xFFFFu16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // Name = 0
    buf.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // MemoryFlags
    buf.extend_from_slice(&0u16.to_le_bytes()); // LanguageId
    buf.extend_from_slice(&0u32.to_le_bytes()); // Version
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics

    // 2. RT_MANIFEST (24), CREATEPROCESS_MANIFEST_RESOURCE_ID (1), en-US (0x0409)
    append_res_entry(&mut buf, RT_MANIFEST, 1, MEM_MOVEABLE_PURE, xml);

    // 3. Optional RT_ICON (3, IDs 1..=N) + RT_GROUP_ICON (14, ID 1)
    if let Some(ico) = ico_bytes {
        let frames = parse_ico_frames(ico)?;
        let count = u16::try_from(frames.len())
            .map_err(|_| "ICO contains more than u16::MAX frames".to_string())?;

        // GRPICONDIR (6 bytes) + N × GRPICONDIRENTRY (14 bytes each)
        let mut group_dir = Vec::with_capacity(6 + usize::from(count) * 14);
        group_dir.extend_from_slice(&0u16.to_le_bytes()); // idReserved
        group_dir.extend_from_slice(&1u16.to_le_bytes()); // idType = 1 (ICON)
        group_dir.extend_from_slice(&count.to_le_bytes()); // idCount

        for (idx, frame) in frames.iter().enumerate() {
            let n_id = (idx + 1) as u16;
            append_res_entry(&mut buf, RT_ICON, n_id, MEM_MOVEABLE_DISCARDABLE, frame.data);

            let bytes_in_res = u32::try_from(frame.data.len())
                .map_err(|_| format!("ICO frame #{idx} exceeds u32::MAX"))?;
            group_dir.push(frame.width);
            group_dir.push(frame.height);
            group_dir.push(frame.color_count);
            group_dir.push(frame.reserved);
            group_dir.extend_from_slice(&frame.planes.to_le_bytes());
            group_dir.extend_from_slice(&frame.bit_count.to_le_bytes());
            group_dir.extend_from_slice(&bytes_in_res.to_le_bytes());
            group_dir.extend_from_slice(&n_id.to_le_bytes());
        }

        append_res_entry(
            &mut buf,
            RT_GROUP_ICON,
            1,
            MEM_MOVEABLE_PURE_DISCARDABLE,
            &group_dir,
        );
    }

    Ok(buf)
}

fn check_module(manifest_dir: &Path, cfg_name: &str, candidates: &[&str]) {
    println!("cargo::rustc-check-cfg=cfg({cfg_name})");
    let mut exists = false;
    for rel in candidates {
        let p = manifest_dir.join(rel);
        println!("cargo:rerun-if-changed={}", p.display());
        if p.is_file() {
            exists = true;
        }
    }
    if exists {
        println!("cargo:rustc-cfg={cfg_name}");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=assets/brand/aether_icon.ico");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    check_module(&manifest_dir, "has_api", &["src/api/mod.rs", "src/api.rs"]);
    check_module(&manifest_dir, "has_core", &["src/core/mod.rs", "src/core.rs"]);
    check_module(
        &manifest_dir,
        "has_player",
        &["src/player/mod.rs", "src/player.rs"],
    );
    check_module(&manifest_dir, "has_ui", &["src/ui/mod.rs", "src/ui.rs"]);
    check_module(&manifest_dir, "has_app", &["src/app.rs", "src/app/mod.rs"]);

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let ico_path = manifest_dir.join("assets/brand/aether_icon.ico");
        let ico_bytes = if ico_path.is_file() {
            Some(
                fs::read(&ico_path)
                    .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display())),
            )
        } else {
            println!(
                "cargo:warning=aether-gpui: {} not found; building without embedded application icon",
                ico_path.display()
            );
            None
        };

        let res_bytes = build_windows_res(WINDOWS_MANIFEST_XML.as_bytes(), ico_bytes.as_deref())
            .unwrap_or_else(|e| panic!("corrupted {}: {e}", ico_path.display()));

        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let res_path = out_dir.join("aether_resources.res");
        fs::write(&res_path, res_bytes).expect("failed to write Windows resources .res");
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/MANIFEST:NO");
        }
        println!("cargo:rustc-link-arg={}", res_path.display());
    }
}
