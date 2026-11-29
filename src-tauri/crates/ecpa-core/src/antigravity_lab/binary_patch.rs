//! Binary patchers for the copied Antigravity `language_server` binary.
//!
//! Ported faithfully from `agy-lab/scripts/bundle_login.py`, `bundle_context.py`,
//! and `renderer_patch.py`:
//! 1. Credential storage isolation (PE64 x64 & Mach-O ARM64) for supported versions
//!    (`2.35.1`, `2.35.2`, `2.36.0`), so Lab never overwrites original Antigravity's
//!    system keyring or `~/.gemini` credential slot.
//! 2. Lifting the 256K compaction cap in `utils.GetCheckpointConfig` (PE64 x64 & Mach-O ARM64).
//! 3. Patching the embedded renderer ZIP (`main.js`) so `agy-ext-*` CPA/external models
//!    are allowed in Orchestrator planner & executor role pickers.
//! 4. Stripping any invalidated trailing PE Authenticode signature & zeroing PE checksum.

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use regex::Regex;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

pub(crate) const SUPPORTED_VERSIONS: &[&str] = &["2.35.1", "2.35.2", "2.36.0"];

const IMAGE_BASE: u64 = 0x10000_0000;
const STORAGE_LITERALS: &[u8] = b"agy-lab-001\0.agy-lab\0agy-lab-001.plugins\0";
const ARM64_MACHO_MAGIC: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01];
const ARM64_NOP: [u8; 4] = [0x1f, 0x20, 0x03, 0xd5];
const X64_CAP_REPLACEMENT: [u8; 3] = [0x8b, 0xf2, 0x90]; // mov esi, edx ; nop

fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if hex.len() % 2 != 0 {
        return Err(format!("Odd hex length: {}", hex.len()));
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&hex[i..i + 2], 16)
                .map_err(|e| format!("Invalid hex byte at {i}: {e}"))
        })
        .collect()
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

// ---------- PE64 Image Helper ----------

#[derive(Clone, Debug)]
struct PeSection {
    virtual_address: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
}

pub(crate) struct Pe64Image {
    bytes: Vec<u8>,
    size_of_headers: u32,
    checksum_offset: usize,
    certificate_directory_offset: Option<usize>,
    sections: Vec<PeSection>,
}

impl Pe64Image {
    pub(crate) fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
            return Err("Expected a PE32+ x86-64 language server".to_string());
        }
        let pe_offset = u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize;
        if pe_offset + 24 > bytes.len() || &bytes[pe_offset..pe_offset + 4] != b"PE\0\0" {
            return Err("Expected a PE32+ x86-64 language server".to_string());
        }
        let coff = &bytes[pe_offset + 4..pe_offset + 24];
        let machine = u16::from_le_bytes(coff[0..2].try_into().unwrap());
        let section_count = u16::from_le_bytes(coff[2..4].try_into().unwrap()) as usize;
        let optional_size = u16::from_le_bytes(coff[16..18].try_into().unwrap()) as usize;
        let optional_offset = pe_offset + 24;
        if optional_size < 112 || optional_offset + optional_size > bytes.len() {
            return Err("Truncated PE32+ optional header".to_string());
        }
        let optional = &bytes[optional_offset..optional_offset + optional_size];
        let magic = u16::from_le_bytes(optional[0..2].try_into().unwrap());
        if machine != 0x8664 || magic != 0x20B {
            return Err("Expected a PE32+ x86-64 language server".to_string());
        }
        let size_of_headers = u32::from_le_bytes(optional[60..64].try_into().unwrap());
        let checksum_offset = optional_offset + 64;
        let directory_count = u32::from_le_bytes(optional[108..112].try_into().unwrap());
        let certificate_directory_offset = if optional_size >= 152 && directory_count > 4 {
            Some(optional_offset + 112 + 4 * 8)
        } else {
            None
        };

        let section_table_offset = optional_offset + optional_size;
        if section_table_offset + section_count * 40 > bytes.len() {
            return Err("Truncated PE section table".to_string());
        }
        let mut sections = Vec::with_capacity(section_count);
        for i in 0..section_count {
            let off = section_table_offset + i * 40;
            let raw = &bytes[off..off + 40];
            let virtual_size = u32::from_le_bytes(raw[8..12].try_into().unwrap());
            let virtual_address = u32::from_le_bytes(raw[12..16].try_into().unwrap());
            let raw_size = u32::from_le_bytes(raw[16..20].try_into().unwrap());
            let raw_offset = u32::from_le_bytes(raw[20..24].try_into().unwrap());
            sections.push(PeSection {
                virtual_address,
                virtual_size,
                raw_offset,
                raw_size,
            });
        }

        Ok(Self {
            bytes,
            size_of_headers,
            checksum_offset,
            certificate_directory_offset,
            sections,
        })
    }

    fn rva_to_offset(&self, rva: u32) -> Result<usize, String> {
        if rva < self.size_of_headers {
            return Ok(rva as usize);
        }
        for section in &self.sections {
            let span = section.virtual_size.max(section.raw_size);
            if rva >= section.virtual_address && rva < section.virtual_address.saturating_add(span) {
                let delta = rva - section.virtual_address;
                if delta >= section.raw_size {
                    return Err(format!(
                        "RVA {rva:#x} is outside the file-backed part of its section"
                    ));
                }
                return Ok((section.raw_offset + delta) as usize);
            }
        }
        Err(format!("RVA {rva:#x} is not mapped by the PE section table"))
    }

    fn read_rva(&self, rva: u32, size: usize) -> Result<&[u8], String> {
        let off = self.rva_to_offset(rva)?;
        if off + size > self.bytes.len() {
            return Err(format!("RVA {rva:#x} (+{size}) exceeds file bounds"));
        }
        Ok(&self.bytes[off..off + size])
    }

    fn write_rva(&mut self, rva: u32, data: &[u8]) -> Result<(), String> {
        let off = self.rva_to_offset(rva)?;
        if off + data.len() > self.bytes.len() {
            return Err(format!("RVA {rva:#x} (+{}) exceeds file bounds", data.len()));
        }
        self.bytes[off..off + data.len()].copy_from_slice(data);
        Ok(())
    }

    pub(crate) fn strip_pe_signature(&mut self) -> Result<(), String> {
        let Some(cert_dir_off) = self.certificate_directory_offset else {
            return Ok(());
        };
        let cert_offset = u32::from_le_bytes(self.bytes[cert_dir_off..cert_dir_off + 4].try_into().unwrap()) as usize;
        let cert_size = u32::from_le_bytes(self.bytes[cert_dir_off + 4..cert_dir_off + 8].try_into().unwrap()) as usize;
        if cert_size == 0 {
            return Ok(());
        }
        if cert_offset + cert_size != self.bytes.len() || cert_offset >= self.bytes.len() {
            return Err("PE certificate table does not describe a trailing signature block".to_string());
        }
        self.bytes[cert_dir_off..cert_dir_off + 8].fill(0);
        self.bytes.truncate(cert_offset);
        self.bytes[self.checksum_offset..self.checksum_offset + 4].fill(0);
        Ok(())
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

// ---------- Windows x64 Login & Context Cap Layouts ----------

#[derive(Clone, Copy)]
enum LiteralKind {
    Account,
    Fallback,
    Plugin,
}

#[derive(Clone, Copy)]
struct X64LeaPatch {
    rva: u32,
    expected_hex: &'static str,
    literal: LiteralKind,
    function: &'static str,
}

#[derive(Clone, Copy)]
struct X64LengthPatch {
    rva: u32,
    expected_hex: &'static str,
    immediate_offset: usize,
    function: &'static str,
}

struct X64Layout {
    cave_rva: u32,
    account_rva: u32,
    fallback_rva: u32,
    plugin_rva: u32,
    original_account_rva: u32,
    original_fallback_rva: u32,
    original_plugin_rva: u32,
    loads: &'static [X64LeaPatch],
    length_loads: &'static [X64LengthPatch],
}

const WINDOWS_X64_2_35_LOADS: &[X64LeaPatch] = &[
    X64LeaPatch { rva: 0x30508F7, expected_hex: "488d15609ed900", literal: LiteralKind::Account, function: "authclient.NewAuthClient" },
    X64LeaPatch { rva: 0x10533E6, expected_hex: "488d157173d902", literal: LiteralKind::Account, function: "authstore.pluginFallbackPath" },
    X64LeaPatch { rva: 0x1054611, expected_hex: "488d154661d902", literal: LiteralKind::Account, function: "authstore.scopeFilePath" },
    X64LeaPatch { rva: 0x2B1FF59, expected_hex: "488d15a1b22601", literal: LiteralKind::Fallback, function: "codeassistclient.DefaultKeyringMarkerPath" },
    X64LeaPatch { rva: 0x2B532A6, expected_hex: "488d15547f2301", literal: LiteralKind::Fallback, function: "codeassistclient.NewFileTokenStorage" },
    X64LeaPatch { rva: 0x1052753, expected_hex: "488d0ddf05e402", literal: LiteralKind::Plugin, function: "authstore.pluginKeychain.Get" },
    X64LeaPatch { rva: 0x10527B8, expected_hex: "488d357a05e402", literal: LiteralKind::Plugin, function: "authstore.pluginKeychain.Set" },
    X64LeaPatch { rva: 0x1052813, expected_hex: "488d0d1f05e402", literal: LiteralKind::Plugin, function: "authstore.pluginKeychain.Delete" },
    X64LeaPatch { rva: 0x1053039, expected_hex: "488d1df9fce302", literal: LiteralKind::Plugin, function: "authstore.keychainAvailable" },
    X64LeaPatch { rva: 0x1055CBE, expected_hex: "488d0d74d0e302", literal: LiteralKind::Plugin, function: "authstore.(*pluginKeychain).Delete" },
    X64LeaPatch { rva: 0x1055D1E, expected_hex: "488d0d14d0e302", literal: LiteralKind::Plugin, function: "authstore.(*pluginKeychain).Get" },
    X64LeaPatch { rva: 0x1055D89, expected_hex: "488d35a9cfe302", literal: LiteralKind::Plugin, function: "authstore.(*pluginKeychain).Set" },
];

const WINDOWS_X64_2_35_LENGTHS: &[X64LengthPatch] = &[
    X64LengthPatch { rva: 0x2B1FF4D, expected_hex: "48c78424b000000007000000", immediate_offset: 8, function: "codeassistclient.DefaultKeyringMarkerPath" },
    X64LengthPatch { rva: 0x2B5329D, expected_hex: "48c744245007000000", immediate_offset: 5, function: "codeassistclient.NewFileTokenStorage" },
];

const WINDOWS_X64_2_35: X64Layout = X64Layout {
    cave_rva: 0x4DD4A60,
    account_rva: 0x4DD4A60,
    fallback_rva: 0x4DD4A6C,
    plugin_rva: 0x4DD4A75,
    original_account_rva: 0x3DEA75E,
    original_fallback_rva: 0x3D8B201,
    original_plugin_rva: 0x3E92D39,
    loads: WINDOWS_X64_2_35_LOADS,
    length_loads: WINDOWS_X64_2_35_LENGTHS,
};

const WINDOWS_X64_2_36_LOADS: &[X64LeaPatch] = &[
    X64LeaPatch { rva: 0x3213057, expected_hex: "488d1506ade200", literal: LiteralKind::Account, function: "authclient.NewAuthClient" },
    X64LeaPatch { rva: 0x11C8646, expected_hex: "488d151757e702", literal: LiteralKind::Account, function: "authstore.pluginFallbackPath" },
    X64LeaPatch { rva: 0x11C9871, expected_hex: "488d15ec44e702", literal: LiteralKind::Account, function: "authstore.scopeFilePath" },
    X64LeaPatch { rva: 0x2D69E39, expected_hex: "488d1500452701", literal: LiteralKind::Fallback, function: "codeassistclient.DefaultKeyringMarkerPath" },
    X64LeaPatch { rva: 0x2DA5CC6, expected_hex: "488d1573862301", literal: LiteralKind::Fallback, function: "codeassistclient.NewFileTokenStorage" },
    X64LeaPatch { rva: 0x11C79B3, expected_hex: "488d0d7cfff102", literal: LiteralKind::Plugin, function: "authstore.pluginKeychain.Get" },
    X64LeaPatch { rva: 0x11C7A18, expected_hex: "488d3517fff102", literal: LiteralKind::Plugin, function: "authstore.pluginKeychain.Set" },
    X64LeaPatch { rva: 0x11C7A73, expected_hex: "488d0dbcfef102", literal: LiteralKind::Plugin, function: "authstore.pluginKeychain.Delete" },
    X64LeaPatch { rva: 0x11C8299, expected_hex: "488d1d96f6f102", literal: LiteralKind::Plugin, function: "authstore.keychainAvailable" },
    X64LeaPatch { rva: 0x11CAF1E, expected_hex: "488d0d11caf102", literal: LiteralKind::Plugin, function: "authstore.(*pluginKeychain).Delete" },
    X64LeaPatch { rva: 0x11CAF7E, expected_hex: "488d0db1c9f102", literal: LiteralKind::Plugin, function: "authstore.(*pluginKeychain).Get" },
    X64LeaPatch { rva: 0x11CAFE9, expected_hex: "488d3546c9f102", literal: LiteralKind::Plugin, function: "authstore.(*pluginKeychain).Set" },
];

const WINDOWS_X64_2_36_LENGTHS: &[X64LengthPatch] = &[
    X64LengthPatch { rva: 0x2D69E2D, expected_hex: "48c78424b000000007000000", immediate_offset: 8, function: "codeassistclient.DefaultKeyringMarkerPath" },
    X64LengthPatch { rva: 0x2DA5CBD, expected_hex: "48c744245007000000", immediate_offset: 5, function: "codeassistclient.NewFileTokenStorage" },
];

const WINDOWS_X64_2_36: X64Layout = X64Layout {
    cave_rva: 0x400,
    account_rva: 0x400,
    fallback_rva: 0x40C,
    plugin_rva: 0x415,
    original_account_rva: 0x403DD64,
    original_fallback_rva: 0x3FDE340,
    original_plugin_rva: 0x40E7936,
    loads: WINDOWS_X64_2_36_LOADS,
    length_loads: WINDOWS_X64_2_36_LENGTHS,
};

struct X64ContextCapPatch {
    sequence_rva: u32,
    sequence_hex: &'static str,
    cap_rva: u32,
    original_hex: &'static str,
}

const WINDOWS_CAP_SEQUENCE: &str = "8b54244c81fa00e80300be00e803000f42f289742450";
const WINDOWS_CAP_ORIGINAL: &str = "0f42f2";

fn windows_x64_login_layout(version: &str) -> Result<&'static X64Layout, String> {
    match version {
        "2.35.1" | "2.35.2" => Ok(&WINDOWS_X64_2_35),
        "2.36.0" => Ok(&WINDOWS_X64_2_36),
        other => Err(format!("Unsupported Windows x64 language server version: {other}")),
    }
}

fn windows_x64_cap_patch(version: &str) -> Result<X64ContextCapPatch, String> {
    match version {
        "2.35.1" | "2.35.2" => Ok(X64ContextCapPatch {
            sequence_rva: 0x183815E,
            sequence_hex: WINDOWS_CAP_SEQUENCE,
            cap_rva: 0x183816D,
            original_hex: WINDOWS_CAP_ORIGINAL,
        }),
        "2.36.0" => Ok(X64ContextCapPatch {
            sequence_rva: 0x19C709E,
            sequence_hex: WINDOWS_CAP_SEQUENCE,
            cap_rva: 0x19C70AD,
            original_hex: WINDOWS_CAP_ORIGINAL,
        }),
        other => Err(format!(
            "Unsupported Windows x64 context cap patch version: {other}"
        )),
    }
}

fn patch_x64_login_image(image: &mut Pe64Image, layout: &X64Layout) -> Result<(), String> {
    if image.read_rva(layout.cave_rva - 1, 49)?.iter().any(|&b| b != 0) {
        return Err("Credential storage literal region is not empty".to_string());
    }
    for (rva, expected, desc) in [
        (layout.original_account_rva, b"antigravity".as_slice(), "native credential storage name"),
        (layout.original_fallback_rva, b".gemini".as_slice(), "native credential fallback directory"),
        (layout.original_plugin_rva, b"antigravity.plugins".as_slice(), "native plugin storage name"),
    ] {
        if image.read_rva(rva, expected.len())? != expected {
            return Err(format!("Unexpected {desc}"));
        }
    }
    for patch in layout.loads {
        let expected = decode_hex(patch.expected_hex)?;
        if expected.len() != 7 {
            return Err("Internal LEA patch template must be 7 bytes".to_string());
        }
        if image.read_rva(patch.rva, 7)? != expected.as_slice() {
            return Err(format!(
                "Unsupported credential storage code at {:#x} in {}",
                patch.rva, patch.function
            ));
        }
        let disp = i32::from_le_bytes(expected[3..7].try_into().unwrap());
        let old_target = (i64::from(patch.rva) + 7 + i64::from(disp)) as u32;
        let expected_orig = match patch.literal {
            LiteralKind::Account => layout.original_account_rva,
            LiteralKind::Fallback => layout.original_fallback_rva,
            LiteralKind::Plugin => layout.original_plugin_rva,
        };
        if old_target != expected_orig {
            return Err(format!(
                "Internal LEA patch template target mismatch at {:#x}",
                patch.rva
            ));
        }
    }
    for patch in layout.length_loads {
        let expected = decode_hex(patch.expected_hex)?;
        if image.read_rva(patch.rva, expected.len())? != expected.as_slice() {
            return Err(format!(
                "Unsupported credential storage length code at {:#x} in {}",
                patch.rva, patch.function
            ));
        }
        if &expected[patch.immediate_offset..patch.immediate_offset + 4] != &7u32.to_le_bytes() {
            return Err("Internal length patch template does not contain length 7".to_string());
        }
    }

    image.write_rva(layout.cave_rva, STORAGE_LITERALS)?;
    for patch in layout.loads {
        let target = match patch.literal {
            LiteralKind::Account => layout.account_rva,
            LiteralKind::Fallback => layout.fallback_rva,
            LiteralKind::Plugin => layout.plugin_rva,
        };
        let displacement = i64::from(target) - (i64::from(patch.rva) + 7);
        let disp_i32 = i32::try_from(displacement).map_err(|_| {
            format!(
                "Credential storage literal is outside RIP-relative range at {:#x}",
                patch.rva
            )
        })?;
        image.write_rva(patch.rva + 3, &disp_i32.to_le_bytes())?;
    }
    for patch in layout.length_loads {
        image.write_rva(
            patch.rva + patch.immediate_offset as u32,
            &8u32.to_le_bytes(),
        )?;
    }
    Ok(())
}

fn patch_x64_cap_image(image: &mut Pe64Image, patch: &X64ContextCapPatch) -> Result<(), String> {
    let sequence = decode_hex(patch.sequence_hex)?;
    let original = decode_hex(patch.original_hex)?;
    if original.len() != X64_CAP_REPLACEMENT.len() {
        return Err("Internal Windows context cap patch length mismatch".to_string());
    }
    let seq_off = (patch.cap_rva - patch.sequence_rva) as usize;
    if &sequence[seq_off..seq_off + original.len()] != original.as_slice() {
        return Err("Internal Windows context cap sequence mismatch".to_string());
    }
    if image.read_rva(patch.sequence_rva, sequence.len())? != sequence.as_slice() {
        return Err(format!(
            "Unsupported checkpoint cap code at {:#x} in utils.GetCheckpointConfig",
            patch.sequence_rva
        ));
    }
    if image.read_rva(patch.cap_rva, original.len())? != original.as_slice() {
        return Err(format!(
            "Unsupported checkpoint cap instruction at {:#x} in utils.GetCheckpointConfig",
            patch.cap_rva
        ));
    }
    image.write_rva(patch.cap_rva, &X64_CAP_REPLACEMENT)
}

// ---------- macOS ARM64 Login & Context Cap Layouts ----------

#[derive(Clone, Copy)]
struct MacLoad {
    offset: usize,
    expected_hex: &'static str,
    register: u32,
    literal: LiteralKind,
    length_register: Option<u32>,
}

struct MacLayout {
    cave_offset: usize,
    native_account_offset: usize,
    native_fallback_offset: usize,
    native_plugin_offset: usize,
    loads: &'static [MacLoad],
}

const MACOS_2_35_LOADS: &[MacLoad] = &[
    MacLoad { offset: 0x27FA254, expected_hex: "437000d063082f91610180d2", register: 3, literal: LiteralKind::Account, length_register: None },
    MacLoad { offset: 0x2416818, expected_hex: "638c00f063142591e40b40b2", register: 3, literal: LiteralKind::Fallback, length_register: Some(4) },
    MacLoad { offset: 0x23EB530, expected_hex: "c58d00d0a5142591e60b40b2", register: 5, literal: LiteralKind::Fallback, length_register: Some(6) },
    MacLoad { offset: 0x0DA81D4, expected_hex: "e342019063082f91640180d2", register: 3, literal: LiteralKind::Account, length_register: None },
    MacLoad { offset: 0x0DA9288, expected_hex: "c34201f063082f91640180d2", register: 3, literal: LiteralKind::Account, length_register: None },
    MacLoad { offset: 0x0DA76EC, expected_hex: "2248019042482191630280d2", register: 2, literal: LiteralKind::Plugin, length_register: None },
    MacLoad { offset: 0x0DA7740, expected_hex: "2448019084482191650280d2", register: 4, literal: LiteralKind::Plugin, length_register: None },
    MacLoad { offset: 0x0DA779C, expected_hex: "2248019042482191630280d2", register: 2, literal: LiteralKind::Plugin, length_register: None },
];

const MACOS_2_35: MacLayout = MacLayout {
    cave_offset: 0x789D590,
    native_account_offset: 0x3604BC2,
    native_fallback_offset: 0x35A5945,
    native_plugin_offset: 0x36AB852,
    loads: MACOS_2_35_LOADS,
};

const MACOS_2_36_LOADS: &[MacLoad] = &[
    MacLoad { offset: 0x296B184, expected_hex: "a35f00f063c80891610180d2", register: 3, literal: LiteralKind::Account, length_register: None },
    MacLoad { offset: 0x25D5228, expected_hex: "637900b063482c91e40b40b2", register: 3, literal: LiteralKind::Fallback, length_register: Some(4) },
    MacLoad { offset: 0x25A31C0, expected_hex: "e57a00f0a5482c91e60b40b2", register: 5, literal: LiteralKind::Fallback, length_register: Some(6) },
    MacLoad { offset: 0x0EA51E4, expected_hex: "e33501b063c80891640180d2", register: 3, literal: LiteralKind::Account, length_register: None },
    MacLoad { offset: 0x0EA6298, expected_hex: "e335019063c80891640180d2", register: 3, literal: LiteralKind::Account, length_register: None },
    MacLoad { offset: 0x0EA46FC, expected_hex: "223b01d042000e91630280d2", register: 2, literal: LiteralKind::Plugin, length_register: None },
    MacLoad { offset: 0x0EA4750, expected_hex: "243b01d084000e91650280d2", register: 4, literal: LiteralKind::Plugin, length_register: None },
    MacLoad { offset: 0x0EA47AC, expected_hex: "223b01d042000e91630280d2", register: 2, literal: LiteralKind::Plugin, length_register: None },
];

const MACOS_2_36: MacLayout = MacLayout {
    cave_offset: 0x7AC3D40,
    native_account_offset: 0x3562232,
    native_fallback_offset: 0x3502B12,
    native_plugin_offset: 0x360A380,
    loads: MACOS_2_36_LOADS,
};

const MACOS_CAP_CODE_HEX: &str = "04009dd26400a0f27f00046b04009dd26400a0f26330849a";

fn encode_arm64_adrp_add(instruction_offset: usize, target_offset: usize, register: u32) -> Result<[u8; 8], String> {
    let instruction_page = ((IMAGE_BASE + instruction_offset as u64) >> 12) as i64;
    let target_address = IMAGE_BASE + target_offset as u64;
    let page_delta = ((target_address >> 12) as i64) - instruction_page;
    if !(-(1i64 << 20)..(1i64 << 20)).contains(&page_delta) {
        return Err("Credential storage literal is outside ARM64 ADRP range".to_string());
    }
    let immediate = (page_delta as u32) & 0x1F_FFFF;
    let adrp = 0x9000_0000 | ((immediate & 3) << 29) | ((immediate >> 2) << 5) | register;
    let add = 0x9100_0000 | (((target_address & 0xFFF) as u32) << 10) | (register << 5) | register;
    let mut out = [0u8; 8];
    out[0..4].copy_from_slice(&adrp.to_le_bytes());
    out[4..8].copy_from_slice(&add.to_le_bytes());
    Ok(out)
}

fn patch_macos_arm64_bytes(bytes: &mut [u8], version: &str) -> Result<(), String> {
    let layout = match version {
        "2.35.1" | "2.35.2" => &MACOS_2_35,
        "2.36.0" => &MACOS_2_36,
        other => return Err(format!("Unsupported macOS ARM64 language server version: {other}")),
    };
    let cap_offset = match version {
        "2.35.1" | "2.35.2" => 0x1468994usize,
        "2.36.0" => 0x157B254usize,
        _ => unreachable!(),
    };
    if bytes.len() < 8 || bytes[0..8] != ARM64_MACHO_MAGIC {
        return Err("Expected an ARM64 Mach-O language server".to_string());
    }
    if layout.cave_offset == 0 || layout.cave_offset + 48 > bytes.len() {
        return Err("Mach-O cave offset out of bounds".to_string());
    }
    if bytes[layout.cave_offset - 1..layout.cave_offset + 48].iter().any(|&b| b != 0) {
        return Err("Credential storage literal region is not empty".to_string());
    }
    for (off, expected, desc) in [
        (layout.native_account_offset, b"antigravity".as_slice(), "native credential storage name"),
        (layout.native_fallback_offset, b".gemini".as_slice(), "native credential fallback directory"),
        (layout.native_plugin_offset, b"antigravity.plugins".as_slice(), "native plugin storage name"),
    ] {
        if off + expected.len() > bytes.len() || &bytes[off..off + expected.len()] != expected {
            return Err(format!("Unexpected {desc}"));
        }
    }
    for load in layout.loads {
        let expected = decode_hex(load.expected_hex)?;
        if load.offset + 12 > bytes.len() || &bytes[load.offset..load.offset + 12] != expected.as_slice() {
            return Err(format!("Unsupported credential storage code at {:#x}", load.offset));
        }
    }
    let cap_code = decode_hex(MACOS_CAP_CODE_HEX)?;
    if cap_offset + cap_code.len() > bytes.len()
        || &bytes[cap_offset..cap_offset + cap_code.len()] != cap_code.as_slice()
    {
        return Err(format!("Unsupported checkpoint cap code at {cap_offset:#x}"));
    }

    bytes[layout.cave_offset..layout.cave_offset + STORAGE_LITERALS.len()]
        .copy_from_slice(STORAGE_LITERALS);
    for load in layout.loads {
        let target = match load.literal {
            LiteralKind::Account => layout.cave_offset,
            LiteralKind::Fallback => layout.cave_offset + 12,
            LiteralKind::Plugin => layout.cave_offset + 21,
        };
        let encoded = encode_arm64_adrp_add(load.offset, target, load.register)?;
        bytes[load.offset..load.offset + 8].copy_from_slice(&encoded);
        if let Some(len_reg) = load.length_register {
            let movz = 0xD280_0100u32 | len_reg;
            bytes[load.offset + 8..load.offset + 12].copy_from_slice(&movz.to_le_bytes());
        }
    }
    bytes[cap_offset + 20..cap_offset + 24].copy_from_slice(&ARM64_NOP);
    Ok(())
}

// ---------- Embedded Renderer ZIP Patcher ----------

pub(crate) fn patch_renderer_source(source: &str) -> Result<String, String> {
    let re = Regex::new(r#"d\.has\(f\.modelId\.replace\(([A-Za-z_$][\w$]*),""\)\)"#)
        .map_err(|e| format!("Failed to compile renderer role filter regex: {e}"))?;
    let count = re.find_iter(source).count();
    if count != 1 {
        return Err(format!(
            "Unsupported runtime: expected 1 Orchestrator role filter match, found {count}"
        ));
    }
    Ok(re
        .replace(source, r#"($0||f.modelId.startsWith("agy-ext-"))"#)
        .into_owned())
}

fn find_subslice(haystack: &[u8], needle: &[u8], start: usize) -> Option<usize> {
    if needle.is_empty() || start + needle.len() > haystack.len() {
        return None;
    }
    haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|pos| start + pos)
}

/// Patches the embedded `main.js` inside `language_server`'s bundled ZIP in place.
pub(crate) fn patch_embedded_renderer_bytes(binary: &mut [u8]) -> Result<String, String> {
    // Locate unique local ZIP header: PK\x03\x04 + 26 bytes + "main.js"
    let mut local_matches = Vec::new();
    let mut pos = 0;
    while let Some(idx) = find_subslice(binary, b"PK\x03\x04", pos) {
        if idx + 37 <= binary.len() && &binary[idx + 30..idx + 37] == b"main.js" {
            local_matches.push(idx);
        }
        pos = idx + 4;
    }
    if local_matches.len() != 1 {
        return Err(format!(
            "Embedded renderer local ZIP entry was not unique (found {})",
            local_matches.len()
        ));
    }
    let local = local_matches[0];
    let flags = u16::from_le_bytes(binary[local + 6..local + 8].try_into().unwrap());
    let method = u16::from_le_bytes(binary[local + 8..local + 10].try_into().unwrap());
    let crc = u32::from_le_bytes(binary[local + 14..local + 18].try_into().unwrap());
    let comp_size = u32::from_le_bytes(binary[local + 18..local + 22].try_into().unwrap()) as usize;
    let raw_size = u32::from_le_bytes(binary[local + 22..local + 26].try_into().unwrap()) as usize;
    let name_len = u16::from_le_bytes(binary[local + 26..local + 28].try_into().unwrap()) as usize;
    let extra_len = u16::from_le_bytes(binary[local + 28..local + 30].try_into().unwrap()) as usize;
    if flags != 0 || method != 8 {
        return Err("Embedded renderer ZIP layout is unsupported".to_string());
    }
    let data_start = local + 30 + name_len + extra_len;
    if data_start + comp_size > binary.len() {
        return Err("Embedded renderer ZIP data exceeds binary length".to_string());
    }

    let mut central_matches = Vec::new();
    let mut cpos = data_start + comp_size;
    while let Some(idx) = find_subslice(binary, b"PK\x01\x02", cpos) {
        if idx + 53 <= binary.len() && &binary[idx + 46..idx + 53] == b"main.js" {
            let c_crc = u32::from_le_bytes(binary[idx + 16..idx + 20].try_into().unwrap());
            let c_size = u32::from_le_bytes(binary[idx + 20..idx + 24].try_into().unwrap()) as usize;
            let c_raw = u32::from_le_bytes(binary[idx + 24..idx + 28].try_into().unwrap()) as usize;
            if (c_crc, c_size, c_raw) == (crc, comp_size, raw_size) {
                central_matches.push(idx);
            }
        }
        cpos = idx + 4;
    }
    if central_matches.len() != 1 {
        return Err(format!(
            "Embedded renderer central ZIP entry was not unique (found {})",
            central_matches.len()
        ));
    }
    let central = central_matches[0];
    let local_offset = u32::from_le_bytes(binary[central + 42..central + 46].try_into().unwrap()) as usize;
    if local < local_offset {
        return Err("Embedded renderer ZIP archive start underflow".to_string());
    }
    let archive_start = local - local_offset;
    let eocd = find_subslice(binary, b"PK\x05\x06", central)
        .ok_or_else(|| "Embedded renderer ZIP EOCD directory is incomplete".to_string())?;
    if eocd + 20 > binary.len() {
        return Err("Embedded renderer ZIP EOCD is truncated".to_string());
    }
    let central_size = u32::from_le_bytes(binary[eocd + 12..eocd + 16].try_into().unwrap()) as usize;
    let central_offset = u32::from_le_bytes(binary[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
    if eocd < central_size + central_offset || eocd - central_size - central_offset != archive_start {
        return Err("Embedded renderer ZIP offsets are inconsistent".to_string());
    }

    let mut decoder = DeflateDecoder::new(&binary[data_start..data_start + comp_size]);
    let mut source = String::new();
    decoder
        .read_to_string(&mut source)
        .map_err(|e| format!("Failed to decompress embedded renderer main.js: {e}"))?;

    let patched = patch_renderer_source(&source)?;
    let updated = patched.as_bytes();
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder
        .write_all(updated)
        .map_err(|e| format!("Failed to compress patched renderer: {e}"))?;
    let compressed = encoder
        .finish()
        .map_err(|e| format!("Failed to finalize patched renderer deflate stream: {e}"))?;
    if compressed.len() > comp_size {
        return Err(format!(
            "Patched renderer ({} bytes) no longer fits in original slot ({comp_size} bytes)",
            compressed.len()
        ));
    }

    let mut metadata = [0u8; 12];
    metadata[0..4].copy_from_slice(&crc32_ieee(updated).to_le_bytes());
    metadata[4..8].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
    metadata[8..12].copy_from_slice(&(updated.len() as u32).to_le_bytes());
    binary[local + 14..local + 26].copy_from_slice(&metadata);
    binary[central + 16..central + 28].copy_from_slice(&metadata);
    binary[data_start..data_start + compressed.len()].copy_from_slice(&compressed);
    binary[data_start + compressed.len()..data_start + comp_size].fill(0);

    Ok(patched)
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BinaryPatchReport {
    pub login_isolated: bool,
    pub context_cap_lifted: bool,
    pub renderer_patched: bool,
    pub pe_signature_stripped: bool,
}

/// Applies all binary patches to a **copied** `language_server(.exe)` inside the staging build directory.
pub(crate) fn patch_windows_x64_language_server(
    binary_path: &Path,
    version: &str,
) -> Result<BinaryPatchReport, String> {
    let raw = std::fs::read(binary_path)
        .map_err(|e| format!("Failed to read language_server.exe '{}': {e}", binary_path.display()))?;
    let mut pe = Pe64Image::parse(raw)?;
    let layout = windows_x64_login_layout(version)?;
    patch_x64_login_image(&mut pe, layout)?;
    let cap = windows_x64_cap_patch(version)?;
    patch_x64_cap_image(&mut pe, &cap)?;
    pe.strip_pe_signature()?;
    let mut bytes = pe.into_bytes();
    patch_embedded_renderer_bytes(&mut bytes)?;

    let mut file = OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(binary_path)
        .map_err(|e| format!("Failed to write patched language_server.exe: {e}"))?;
    file.seek(SeekFrom::Start(0))
        .and_then(|_| file.write_all(&bytes))
        .and_then(|_| file.flush())
        .map_err(|e| format!("Failed to flush patched language_server.exe: {e}"))?;

    Ok(BinaryPatchReport {
        login_isolated: true,
        context_cap_lifted: true,
        renderer_patched: true,
        pe_signature_stripped: true,
    })
}

/// Applies all binary patches to a **copied** macOS ARM64 `language_server`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn patch_macos_arm64_language_server(
    binary_path: &Path,
    version: &str,
) -> Result<BinaryPatchReport, String> {
    let mut bytes = std::fs::read(binary_path)
        .map_err(|e| format!("Failed to read language_server '{}': {e}", binary_path.display()))?;
    patch_macos_arm64_bytes(&mut bytes, version)?;
    patch_embedded_renderer_bytes(&mut bytes)?;
    std::fs::write(binary_path, &bytes)
        .map_err(|e| format!("Failed to write patched language_server: {e}"))?;
    Ok(BinaryPatchReport {
        login_isolated: true,
        context_cap_lifted: true,
        renderer_patched: true,
        pe_signature_stripped: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_pe64(total_size: usize, with_cert: bool) -> Vec<u8> {
        let mut buf = vec![0u8; total_size];
        buf[0..2].copy_from_slice(b"MZ");
        let pe_off: u32 = 0x80;
        buf[0x3c..0x40].copy_from_slice(&pe_off.to_le_bytes());
        let p = pe_off as usize;
        buf[p..p + 4].copy_from_slice(b"PE\0\0");
        buf[p + 4..p + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        buf[p + 6..p + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        let opt_size: u16 = 240;
        buf[p + 20..p + 22].copy_from_slice(&opt_size.to_le_bytes());
        let opt = p + 24;
        buf[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes()); // PE32+
        buf[opt + 60..opt + 64].copy_from_slice(&0x600u32.to_le_bytes()); // SizeOfHeaders
        buf[opt + 64..opt + 68].copy_from_slice(&0x12345678u32.to_le_bytes()); // CheckSum
        buf[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes()); // NumberOfRvaAndSizes

        // Section 0: covers RVA 0x1000..total_size directly mapped at file offset 0x1000
        let sec = opt + opt_size as usize;
        buf[sec..sec + 5].copy_from_slice(b".text");
        let span = (total_size - 0x1000) as u32;
        buf[sec + 8..sec + 12].copy_from_slice(&span.to_le_bytes()); // VirtualSize
        buf[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
        buf[sec + 16..sec + 20].copy_from_slice(&span.to_le_bytes()); // RawSize
        buf[sec + 20..sec + 24].copy_from_slice(&0x1000u32.to_le_bytes()); // RawOffset

        if with_cert {
            let cert_offset = buf.len() as u32;
            let cert_size = 32u32;
            buf.extend_from_slice(&[0xAA; 32]);
            let cert_dir = opt + 112 + 4 * 8;
            buf[cert_dir..cert_dir + 4].copy_from_slice(&cert_offset.to_le_bytes());
            buf[cert_dir + 4..cert_dir + 8].copy_from_slice(&cert_size.to_le_bytes());
        }
        buf
    }

    fn build_synthetic_embedded_zip(js_source: &str) -> Vec<u8> {
        let raw = js_source.as_bytes();
        let crc = crc32_ieee(raw);
        // Simulate a fast-compressed bundle (like Go's default zip) that level-9 recompression shrinks
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::none());
        enc.write_all(raw).unwrap();
        let comp = enc.finish().unwrap();

        let mut zip = Vec::new();
        // Local header
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20u16.to_le_bytes()); // version
        zip.extend_from_slice(&0u16.to_le_bytes()); // flags
        zip.extend_from_slice(&8u16.to_le_bytes()); // method deflate
        zip.extend_from_slice(&0u32.to_le_bytes()); // time/date
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(7u16).to_le_bytes()); // "main.js"
        zip.extend_from_slice(&0u16.to_le_bytes()); // extra
        zip.extend_from_slice(b"main.js");
        zip.extend_from_slice(&comp);

        let central_offset = zip.len() as u32;
        zip.extend_from_slice(b"PK\x01\x02");
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(7u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes()); // extra
        zip.extend_from_slice(&0u16.to_le_bytes()); // comment
        zip.extend_from_slice(&0u16.to_le_bytes()); // disk
        zip.extend_from_slice(&0u16.to_le_bytes()); // int attr
        zip.extend_from_slice(&0u32.to_le_bytes()); // ext attr
        zip.extend_from_slice(&0u32.to_le_bytes()); // local offset
        zip.extend_from_slice(b"main.js");
        let central_size = zip.len() as u32 - central_offset;

        // EOCD
        zip.extend_from_slice(b"PK\x05\x06");
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&central_size.to_le_bytes());
        zip.extend_from_slice(&central_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip
    }

    #[test]
    fn synthetic_pe64_patches_login_cap_and_strips_signature() {
        // Place a small custom layout inside a tiny 64KB synthetic PE64 to test exact patcher logic
        let mut buf = build_synthetic_pe64(0x10000, true);
        let original_len = 0x10000;
        let orig_acc = 0x4000u32;
        let orig_fb = 0x4020u32;
        let orig_pl = 0x4040u32;
        buf[orig_acc as usize..orig_acc as usize + 11].copy_from_slice(b"antigravity");
        buf[orig_fb as usize..orig_fb as usize + 7].copy_from_slice(b".gemini");
        buf[orig_pl as usize..orig_pl as usize + 19].copy_from_slice(b"antigravity.plugins");

        // Encode 1 LEA at 0x2000 pointing to orig_acc (disp = 0x4000 - 0x2007 = 0x1FF9)
        let lea_rva = 0x2000u32;
        let disp = (orig_acc as i32 - (lea_rva as i32 + 7)).to_le_bytes();
        let mut lea_bytes = vec![0x48, 0x8d, 0x15];
        lea_bytes.extend_from_slice(&disp);
        buf[lea_rva as usize..lea_rva as usize + 7].copy_from_slice(&lea_bytes);
        let lea_hex: String = lea_bytes.iter().map(|b| format!("{b:02x}")).collect();

        // Encode 1 length immediate at 0x2100
        let len_rva = 0x2100u32;
        let len_bytes = decode_hex("48c744245007000000").unwrap();
        buf[len_rva as usize..len_rva as usize + len_bytes.len()].copy_from_slice(&len_bytes);

        // Encode context cap sequence at 0x3000
        let seq_rva = 0x3000u32;
        let seq_bytes = decode_hex(WINDOWS_CAP_SEQUENCE).unwrap();
        buf[seq_rva as usize..seq_rva as usize + seq_bytes.len()].copy_from_slice(&seq_bytes);

        let mut pe = Pe64Image::parse(buf).unwrap();
        let leaked_hex: &'static str = Box::leak(lea_hex.into_boxed_str());
        let loads: &'static [X64LeaPatch] = Box::leak(
            vec![X64LeaPatch {
                rva: lea_rva,
                expected_hex: leaked_hex,
                literal: LiteralKind::Account,
                function: "test.fn",
            }]
            .into_boxed_slice(),
        );
        let lengths: &'static [X64LengthPatch] = Box::leak(
            vec![X64LengthPatch {
                rva: len_rva,
                expected_hex: "48c744245007000000",
                immediate_offset: 5,
                function: "test.len",
            }]
            .into_boxed_slice(),
        );
        let layout = X64Layout {
            cave_rva: 0x400,
            account_rva: 0x400,
            fallback_rva: 0x40C,
            plugin_rva: 0x415,
            original_account_rva: orig_acc,
            original_fallback_rva: orig_fb,
            original_plugin_rva: orig_pl,
            loads,
            length_loads: lengths,
        };
        patch_x64_login_image(&mut pe, &layout).unwrap();
        patch_x64_cap_image(
            &mut pe,
            &X64ContextCapPatch {
                sequence_rva: seq_rva,
                sequence_hex: WINDOWS_CAP_SEQUENCE,
                cap_rva: seq_rva + 0x0f,
                original_hex: WINDOWS_CAP_ORIGINAL,
            },
        )
        .unwrap();
        pe.strip_pe_signature().unwrap();

        let patched = pe.into_bytes();
        assert_eq!(patched.len(), original_len);
        assert_eq!(&patched[0x400..0x400 + STORAGE_LITERALS.len()], STORAGE_LITERALS);
        let new_disp = i32::from_le_bytes(patched[lea_rva as usize + 3..lea_rva as usize + 7].try_into().unwrap());
        assert_eq!((lea_rva as i64 + 7 + i64::from(new_disp)) as u32, 0x400);
        assert_eq!(&patched[len_rva as usize + 5..len_rva as usize + 9], &8u32.to_le_bytes());
        assert_eq!(&patched[seq_rva as usize + 0x0f..seq_rva as usize + 0x12], &X64_CAP_REPLACEMENT);
    }

    #[test]
    fn embedded_renderer_zip_patch_updates_js_crc_and_sizes() {
        // Add compressible padding so recompressed patched stream fits in original slot
        let padding = "/* filler filler filler filler filler filler filler filler */".repeat(30);
        let js = format!(
            "{padding}\nfunction filter(d,f){{return d.has(f.modelId.replace(r1,\"\"));}}\n"
        );
        let mut binary = vec![0x90u8; 256];
        binary.extend_from_slice(&build_synthetic_embedded_zip(&js));
        binary.extend_from_slice(&[0xCCu8; 128]);

        let patched = patch_embedded_renderer_bytes(&mut binary).unwrap();
        assert!(patched.contains(r#"(d.has(f.modelId.replace(r1,""))||f.modelId.startsWith("agy-ext-"))"#));

        // Verify the patched ZIP entry decompresses cleanly and matches stored CRC
        let local = find_subslice(&binary, b"PK\x03\x04", 0).unwrap();
        let crc = u32::from_le_bytes(binary[local + 14..local + 18].try_into().unwrap());
        let comp_size = u32::from_le_bytes(binary[local + 18..local + 22].try_into().unwrap()) as usize;
        let data_start = local + 30 + 7;
        let mut dec = DeflateDecoder::new(&binary[data_start..data_start + comp_size]);
        let mut roundtrip = String::new();
        dec.read_to_string(&mut roundtrip).unwrap();
        assert_eq!(roundtrip, patched);
        assert_eq!(crc32_ieee(roundtrip.as_bytes()), crc);
    }
}
