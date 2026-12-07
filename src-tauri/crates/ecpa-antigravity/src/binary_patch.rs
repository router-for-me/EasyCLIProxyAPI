//! Binary patchers for the isolated Antigravity CPA `language_server` binary
//! (PE64 x64 & Mach-O ARM64 login isolation, context cap lift, embedded renderer ZIP patch, PE signature strip).

use crate::StrErr;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use regex::Regex;
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

pub(crate) const SUPPORTED_VERSIONS: &[&str] = &["2.35.1", "2.35.2", "2.36.0"];

const IMAGE_BASE: u64 = 0x10000_0000;
const STORAGE_LITERALS: &[u8] = b"ecpa-ag-001\0.ecpa-ag\0ecpa-ag-001.plugins\0";
const NATIVE_LITERALS: [&[u8]; 3] = [b"antigravity", b".gemini", b"antigravity.plugins"];
const NATIVE_DESCS: [&str; 3] = ["native credential storage name", "native credential fallback directory", "native plugin storage name"];
const ARM64_MACHO_MAGIC: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01];
const ARM64_NOP: [u8; 4] = [0x1f, 0x20, 0x03, 0xd5];
const X64_CAP_REPLACEMENT: [u8; 3] = [0x8b, 0xf2, 0x90];

static RENDERER_ROLE_FILTER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"d\.has\(f\.modelId\.replace\(([A-Za-z_$][\w$]*),""\)\)"#).expect("valid regex"));

const fn hex_nibble(b: u8) -> u8 {
    match b { b'0'..=b'9' => b - b'0', b'a'..=b'f' => b - b'a' + 10, b'A'..=b'F' => b - b'A' + 10, _ => panic!("invalid hex digit") }
}

const fn hex<const N: usize>(s: &[u8]) -> [u8; N] {
    assert!(s.len() == N * 2);
    let (mut out, mut i) = ([0u8; N], 0);
    while i < N { out[i] = (hex_nibble(s[i * 2]) << 4) | hex_nibble(s[i * 2 + 1]); i += 1; }
    out
}

fn crc32_ieee(bytes: &[u8]) -> u32 { let mut c = Crc::new(); c.update(bytes); c.sum() }
#[inline] fn u16_le(b: &[u8], off: usize) -> u16 { u16::from_le_bytes(b[off..off + 2].try_into().unwrap()) }
#[inline] fn u32_le(b: &[u8], off: usize) -> u32 { u32::from_le_bytes(b[off..off + 4].try_into().unwrap()) }

// ---------- PE64 Image Helper ----------

#[derive(Clone, Copy)]
struct PeSection { va: u32, vsz: u32, raw_off: u32, raw_sz: u32 }

pub(crate) struct Pe64Image {
    bytes: Vec<u8>,
    size_of_headers: u32,
    checksum_offset: usize,
    cert_dir_offset: Option<usize>,
    sections: Vec<PeSection>,
}

impl Pe64Image {
    pub(crate) fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" { return Err("Expected a PE32+ x86-64 language server".into()); }
        let pe = u32_le(&bytes, 0x3c) as usize;
        if pe + 24 > bytes.len() || &bytes[pe..pe + 4] != b"PE\0\0" { return Err("Expected a PE32+ x86-64 language server".into()); }
        let coff = &bytes[pe + 4..pe + 24];
        let (machine, sec_count, opt_size, opt_off) = (u16_le(coff, 0), u16_le(coff, 2) as usize, u16_le(coff, 16) as usize, pe + 24);
        if opt_size < 112 || opt_off + opt_size > bytes.len() { return Err("Truncated PE32+ optional header".into()); }
        let opt = &bytes[opt_off..opt_off + opt_size];
        if machine != 0x8664 || u16_le(opt, 0) != 0x20B { return Err("Expected a PE32+ x86-64 language server".into()); }
        let sec_table = opt_off + opt_size;
        if sec_table + sec_count * 40 > bytes.len() { return Err("Truncated PE section table".into()); }
        let sections = (0..sec_count).map(|i| {
            let r = &bytes[sec_table + i * 40..sec_table + (i + 1) * 40];
            PeSection { vsz: u32_le(r, 8), va: u32_le(r, 12), raw_sz: u32_le(r, 16), raw_off: u32_le(r, 20) }
        }).collect();
        Ok(Self {
            size_of_headers: u32_le(opt, 60), checksum_offset: opt_off + 64,
            cert_dir_offset: (opt_size >= 152 && u32_le(opt, 108) > 4).then_some(opt_off + 144),
            sections, bytes,
        })
    }

    fn rva_range(&self, rva: u32, size: usize) -> Result<Range<usize>, String> {
        let off = if rva < self.size_of_headers { rva as usize } else {
            let s = self.sections.iter().find(|s| rva >= s.va && rva < s.va.saturating_add(s.vsz.max(s.raw_sz)))
                .ok_or_else(|| format!("RVA {rva:#x} is not mapped by the PE section table"))?;
            let delta = rva - s.va;
            if delta >= s.raw_sz { return Err(format!("RVA {rva:#x} is outside the file-backed part of its section")); }
            (s.raw_off + delta) as usize
        };
        if off + size > self.bytes.len() { return Err(format!("RVA {rva:#x} (+{size}) exceeds file bounds")); }
        Ok(off..off + size)
    }

    fn read_rva(&self, rva: u32, size: usize) -> Result<&[u8], String> { Ok(&self.bytes[self.rva_range(rva, size)?]) }
    fn write_rva(&mut self, rva: u32, data: &[u8]) -> Result<(), String> { let r = self.rva_range(rva, data.len())?; self.bytes[r].copy_from_slice(data); Ok(()) }

    pub(crate) fn strip_pe_signature(&mut self) -> Result<(), String> {
        let Some(off) = self.cert_dir_offset else { return Ok(()); };
        let (cert_off, cert_sz) = (u32_le(&self.bytes, off) as usize, u32_le(&self.bytes, off + 4) as usize);
        if cert_sz == 0 { return Ok(()); }
        if cert_off + cert_sz != self.bytes.len() || cert_off >= self.bytes.len() {
            return Err("PE certificate table does not describe a trailing signature block".into());
        }
        self.bytes[off..off + 8].fill(0);
        self.bytes.truncate(cert_off);
        self.bytes[self.checksum_offset..self.checksum_offset + 4].fill(0);
        Ok(())
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> { self.bytes }
}

// ---------- Windows x64 & macOS ARM64 Layouts ----------

#[derive(Clone, Copy)] enum Lit { Acc = 0, Fb = 1, Pl = 2 }
#[derive(Clone, Copy)] struct X64Lea(u32, [u8; 7], Lit, &'static str);
#[derive(Clone, Copy)] struct X64Len(u32, &'static [u8], usize, &'static str);
struct X64Layout { cave_rva: u32, targets: [u32; 3], originals: [u32; 3], cap_seq_rva: u32, cap_rva: u32, loads: &'static [X64Lea], length_loads: &'static [X64Len] }

const LEN_12: [u8; 12] = hex(b"48c78424b000000007000000");
const LEN_9: [u8; 9] = hex(b"48c744245007000000");
const WINDOWS_CAP_SEQUENCE: [u8; 22] = hex(b"8b54244c81fa00e80300be00e803000f42f289742450");
const WINDOWS_CAP_ORIGINAL: [u8; 3] = [0x0f, 0x42, 0xf2];

const WINDOWS_X64_2_35: X64Layout = X64Layout {
    cave_rva: 0x4DD4A60, targets: [0x4DD4A60, 0x4DD4A6C, 0x4DD4A75], originals: [0x3DEA75E, 0x3D8B201, 0x3E92D39],
    cap_seq_rva: 0x183815E, cap_rva: 0x183816D,
    loads: &[
        X64Lea(0x30508F7, hex(b"488d15609ed900"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x10533E6, hex(b"488d157173d902"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x1054611, hex(b"488d154661d902"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x2B1FF59, hex(b"488d15a1b22601"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2B532A6, hex(b"488d15547f2301"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x1052753, hex(b"488d0ddf05e402"), Lit::Pl, "authstore.pluginKeychain.Get"),
        X64Lea(0x10527B8, hex(b"488d357a05e402"), Lit::Pl, "authstore.pluginKeychain.Set"),
        X64Lea(0x1052813, hex(b"488d0d1f05e402"), Lit::Pl, "authstore.pluginKeychain.Delete"),
        X64Lea(0x1053039, hex(b"488d1df9fce302"), Lit::Pl, "authstore.keychainAvailable"),
        X64Lea(0x1055CBE, hex(b"488d0d74d0e302"), Lit::Pl, "authstore.(*pluginKeychain).Delete"),
        X64Lea(0x1055D1E, hex(b"488d0d14d0e302"), Lit::Pl, "authstore.(*pluginKeychain).Get"),
        X64Lea(0x1055D89, hex(b"488d35a9cfe302"), Lit::Pl, "authstore.(*pluginKeychain).Set"),
    ],
    length_loads: &[
        X64Len(0x2B1FF4D, &LEN_12, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2B5329D, &LEN_9, 5, "codeassistclient.NewFileTokenStorage"),
    ],
};

const WINDOWS_X64_2_36: X64Layout = X64Layout {
    cave_rva: 0x400, targets: [0x400, 0x40C, 0x415], originals: [0x403DD64, 0x3FDE340, 0x40E7936],
    cap_seq_rva: 0x19C709E, cap_rva: 0x19C70AD,
    loads: &[
        X64Lea(0x3213057, hex(b"488d1506ade200"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x11C8646, hex(b"488d151757e702"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x11C9871, hex(b"488d15ec44e702"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x2D69E39, hex(b"488d1500452701"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2DA5CC6, hex(b"488d1573862301"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x11C79B3, hex(b"488d0d7cfff102"), Lit::Pl, "authstore.pluginKeychain.Get"),
        X64Lea(0x11C7A18, hex(b"488d3517fff102"), Lit::Pl, "authstore.pluginKeychain.Set"),
        X64Lea(0x11C7A73, hex(b"488d0dbcfef102"), Lit::Pl, "authstore.pluginKeychain.Delete"),
        X64Lea(0x11C8299, hex(b"488d1d96f6f102"), Lit::Pl, "authstore.keychainAvailable"),
        X64Lea(0x11CAF1E, hex(b"488d0d11caf102"), Lit::Pl, "authstore.(*pluginKeychain).Delete"),
        X64Lea(0x11CAF7E, hex(b"488d0db1c9f102"), Lit::Pl, "authstore.(*pluginKeychain).Get"),
        X64Lea(0x11CAFE9, hex(b"488d3546c9f102"), Lit::Pl, "authstore.(*pluginKeychain).Set"),
    ],
    length_loads: &[
        X64Len(0x2D69E2D, &LEN_12, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2DA5CBD, &LEN_9, 5, "codeassistclient.NewFileTokenStorage"),
    ],
};

fn patch_x64_login_image(image: &mut Pe64Image, layout: &X64Layout) -> Result<(), String> {
    if image.read_rva(layout.cave_rva - 1, 49)?.iter().any(|&b| b != 0) { return Err("Credential storage literal region is not empty".into()); }
    for i in 0..3 {
        if image.read_rva(layout.originals[i], NATIVE_LITERALS[i].len())? != NATIVE_LITERALS[i] { return Err(format!("Unexpected {}", NATIVE_DESCS[i])); }
    }
    for p in layout.loads {
        if image.read_rva(p.0, 7)? != p.1 { return Err(format!("Unsupported credential storage code at {:#x} in {}", p.0, p.3)); }
        let old_target = (i64::from(p.0) + 7 + i64::from(i32::from_le_bytes(p.1[3..7].try_into().unwrap()))) as u32;
        if old_target != layout.originals[p.2 as usize] { return Err(format!("Internal LEA patch template target mismatch at {:#x}", p.0)); }
    }
    for p in layout.length_loads {
        if image.read_rva(p.0, p.1.len())? != p.1 { return Err(format!("Unsupported credential storage length code at {:#x} in {}", p.0, p.3)); }
        if &p.1[p.2..p.2 + 4] != &7u32.to_le_bytes() { return Err("Internal length patch template does not contain length 7".into()); }
    }
    image.write_rva(layout.cave_rva, STORAGE_LITERALS)?;
    for p in layout.loads {
        let disp = i32::try_from(i64::from(layout.targets[p.2 as usize]) - (i64::from(p.0) + 7))
            .map_err(|_| format!("Credential storage literal is outside RIP-relative range at {:#x}", p.0))?;
        image.write_rva(p.0 + 3, &disp.to_le_bytes())?;
    }
    for p in layout.length_loads { image.write_rva(p.0 + p.2 as u32, &8u32.to_le_bytes())?; }
    Ok(())
}

fn patch_x64_cap_image(image: &mut Pe64Image, seq_rva: u32, cap_rva: u32) -> Result<(), String> {
    let off = (cap_rva - seq_rva) as usize;
    if &WINDOWS_CAP_SEQUENCE[off..off + WINDOWS_CAP_ORIGINAL.len()] != WINDOWS_CAP_ORIGINAL {
        return Err("Internal Windows context cap sequence mismatch".into());
    }
    if image.read_rva(seq_rva, WINDOWS_CAP_SEQUENCE.len())? != WINDOWS_CAP_SEQUENCE {
        return Err(format!("Unsupported checkpoint cap code at {seq_rva:#x} in utils.GetCheckpointConfig"));
    }
    if image.read_rva(cap_rva, WINDOWS_CAP_ORIGINAL.len())? != WINDOWS_CAP_ORIGINAL {
        return Err(format!("Unsupported checkpoint cap instruction at {cap_rva:#x} in utils.GetCheckpointConfig"));
    }
    image.write_rva(cap_rva, &X64_CAP_REPLACEMENT)
}

#[derive(Clone, Copy)] struct MacLoad(usize, [u8; 12], u32, Lit, Option<u32>);
struct MacLayout { cave_offset: usize, natives: [usize; 3], cap_offset: usize, loads: &'static [MacLoad] }
const MACOS_CAP_CODE: [u8; 24] = hex(b"04009dd26400a0f27f00046b04009dd26400a0f26330849a");

const MACOS_2_35: MacLayout = MacLayout {
    cave_offset: 0x789D590, natives: [0x3604BC2, 0x35A5945, 0x36AB852], cap_offset: 0x1468994,
    loads: &[
        MacLoad(0x27FA254, hex(b"437000d063082f91610180d2"), 3, Lit::Acc, None),
        MacLoad(0x2416818, hex(b"638c00f063142591e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x23EB530, hex(b"c58d00d0a5142591e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x0DA81D4, hex(b"e342019063082f91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0DA9288, hex(b"c34201f063082f91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0DA76EC, hex(b"2248019042482191630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0DA7740, hex(b"2448019084482191650280d2"), 4, Lit::Pl, None),
        MacLoad(0x0DA779C, hex(b"2248019042482191630280d2"), 2, Lit::Pl, None),
    ],
};

const MACOS_2_36: MacLayout = MacLayout {
    cave_offset: 0x7AC3D40, natives: [0x3562232, 0x3502B12, 0x360A380], cap_offset: 0x157B254,
    loads: &[
        MacLoad(0x296B184, hex(b"a35f00f063c80891610180d2"), 3, Lit::Acc, None),
        MacLoad(0x25D5228, hex(b"637900b063482c91e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x25A31C0, hex(b"e57a00f0a5482c91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x0EA51E4, hex(b"e33501b063c80891640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EA6298, hex(b"e335019063c80891640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EA46FC, hex(b"223b01d042000e91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA4750, hex(b"243b01d084000e91650280d2"), 4, Lit::Pl, None),
        MacLoad(0x0EA47AC, hex(b"223b01d042000e91630280d2"), 2, Lit::Pl, None),
    ],
};

fn encode_arm64_adrp_add(ins_off: usize, target_off: usize, reg: u32) -> Result<[u8; 8], String> {
    let target_addr = IMAGE_BASE + target_off as u64;
    let delta = ((target_addr >> 12) as i64) - (((IMAGE_BASE + ins_off as u64) >> 12) as i64);
    if !(-(1i64 << 20)..(1i64 << 20)).contains(&delta) {
        return Err("Credential storage literal is outside ARM64 ADRP range".into());
    }
    let imm = (delta as u32) & 0x1F_FFFF;
    let adrp = 0x9000_0000 | ((imm & 3) << 29) | ((imm >> 2) << 5) | reg;
    let add = 0x9100_0000 | (((target_addr & 0xFFF) as u32) << 10) | (reg << 5) | reg;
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
    if bytes.get(0..8) != Some(&ARM64_MACHO_MAGIC) { return Err("Expected an ARM64 Mach-O language server".into()); }
    if layout.cave_offset == 0 || layout.cave_offset + 48 > bytes.len() { return Err("Mach-O cave offset out of bounds".into()); }
    if bytes[layout.cave_offset - 1..layout.cave_offset + 48].iter().any(|&b| b != 0) { return Err("Credential storage literal region is not empty".into()); }
    for i in 0..3 {
        if bytes.get(layout.natives[i]..layout.natives[i] + NATIVE_LITERALS[i].len()) != Some(NATIVE_LITERALS[i]) {
            return Err(format!("Unexpected {}", NATIVE_DESCS[i]));
        }
    }
    for l in layout.loads {
        if bytes.get(l.0..l.0 + 12) != Some(&l.1) { return Err(format!("Unsupported credential storage code at {:#x}", l.0)); }
    }
    if bytes.get(layout.cap_offset..layout.cap_offset + MACOS_CAP_CODE.len()) != Some(&MACOS_CAP_CODE) {
        return Err(format!("Unsupported checkpoint cap code at {:#x}", layout.cap_offset));
    }
    bytes[layout.cave_offset..layout.cave_offset + STORAGE_LITERALS.len()].copy_from_slice(STORAGE_LITERALS);
    for l in layout.loads {
        bytes[l.0..l.0 + 8].copy_from_slice(&encode_arm64_adrp_add(l.0, layout.cave_offset + [0, 12, 21][l.3 as usize], l.2)?);
        if let Some(reg) = l.4 { bytes[l.0 + 8..l.0 + 12].copy_from_slice(&(0xD280_0100u32 | reg).to_le_bytes()); }
    }
    bytes[layout.cap_offset + 20..layout.cap_offset + 24].copy_from_slice(&ARM64_NOP);
    Ok(())
}

// ---------- Embedded Renderer ZIP Patcher ----------

pub(crate) fn patch_renderer_source(source: &str) -> Result<String, String> {
    let count = RENDERER_ROLE_FILTER_RE.find_iter(source).count();
    if count != 1 { return Err(format!("Unsupported runtime: expected 1 Orchestrator role filter match, found {count}")); }
    Ok(RENDERER_ROLE_FILTER_RE.replace(source, r#"($0||f.modelId.startsWith("ecpa-ext-"))"#).into_owned())
}

/// Locates `main.js` via reverse EOCD scan + direct central-directory walk.
fn locate_embedded_main_js(binary: &[u8]) -> Result<(usize, usize, usize, usize), String> {
    let mut end = binary.len().saturating_sub(18);
    while end >= 4 {
        let Some(eocd) = binary[3..end].iter().rposition(|&b| b == 0x06) else { break; };
        end = eocd + 3;
        if &binary[eocd..eocd + 4] != b"PK\x05\x06" { continue; }
        let (cd_sz, cd_off) = (u32_le(binary, eocd + 12) as usize, u32_le(binary, eocd + 16) as usize);
        if cd_sz < 46 || cd_sz > eocd || cd_off > eocd - cd_sz { continue; }
        let (cd_start, archive_start) = (eocd - cd_sz, eocd - cd_sz - cd_off);
        let (mut c, mut valid, mut matches) = (cd_start, true, Vec::new());
        while c < eocd {
            if c + 46 > eocd || &binary[c..c + 4] != b"PK\x01\x02" { valid = false; break; }
            let nlen = u16_le(binary, c + 28) as usize;
            let next = c + 46 + nlen + u16_le(binary, c + 30) as usize + u16_le(binary, c + 32) as usize;
            if next > eocd { valid = false; break; }
            if &binary[c + 46..c + 46 + nlen] == b"main.js" { matches.push(c); }
            c = next;
        }
        if !valid || c != eocd || matches.is_empty() { continue; }
        if matches.len() != 1 { return Err(format!("Embedded renderer central ZIP entry was not unique (found {})", matches.len())); }
        let central = matches[0];
        let local = archive_start.checked_add(u32_le(binary, central + 42) as usize)
            .ok_or_else(|| "Embedded renderer ZIP local header offset overflow".to_string())?;
        if local + 30 > cd_start || &binary[local..local + 4] != b"PK\x03\x04" { return Err("Embedded renderer ZIP local header is invalid".into()); }
        if u16_le(binary, local + 6) != 0 || u16_le(binary, local + 8) != 8 { return Err("Embedded renderer ZIP layout is unsupported".into()); }
        let (crc, comp_sz, raw_sz) = (u32_le(binary, local + 14), u32_le(binary, local + 18) as usize, u32_le(binary, local + 22) as usize);
        let (nlen, xlen) = (u16_le(binary, local + 26) as usize, u16_le(binary, local + 28) as usize);
        if (crc, comp_sz, raw_sz) != (u32_le(binary, central + 16), u32_le(binary, central + 20) as usize, u32_le(binary, central + 24) as usize)
            || binary.get(local + 30..local + 30 + nlen) != Some(b"main.js")
        { return Err("Embedded renderer ZIP local/central headers do not match".into()); }
        let data_start = local + 30 + nlen + xlen;
        if data_start + comp_sz > cd_start { return Err("Embedded renderer ZIP data exceeds archive bounds".into()); }
        return Ok((local, central, data_start, comp_sz));
    }
    Err("Embedded renderer ZIP entry 'main.js' not found".into())
}

pub(crate) fn patch_embedded_renderer_bytes(binary: &mut [u8]) -> Result<String, String> {
    let (local, central, data_start, comp_size) = locate_embedded_main_js(binary)?;
    let mut source = String::new();
    DeflateDecoder::new(&binary[data_start..data_start + comp_size])
        .read_to_string(&mut source).ctx("Failed to decompress embedded renderer main.js")?;
    let patched = patch_renderer_source(&source)?;
    let updated = patched.as_bytes();
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(updated).ctx("Failed to compress patched renderer")?;
    let compressed = encoder.finish().ctx("Failed to finalize patched renderer deflate stream")?;
    if compressed.len() > comp_size {
        return Err(format!("Patched renderer ({} bytes) no longer fits in original slot ({comp_size} bytes)", compressed.len()));
    }
    let mut meta = [0u8; 12];
    meta[0..4].copy_from_slice(&crc32_ieee(updated).to_le_bytes());
    meta[4..8].copy_from_slice(&(compressed.len() as u32).to_le_bytes());
    meta[8..12].copy_from_slice(&(updated.len() as u32).to_le_bytes());
    binary[local + 14..local + 26].copy_from_slice(&meta);
    binary[central + 16..central + 28].copy_from_slice(&meta);
    binary[data_start..data_start + compressed.len()].copy_from_slice(&compressed);
    binary[data_start + compressed.len()..data_start + comp_size].fill(0);
    Ok(patched)
}

#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BinaryPatchReport {
    pub login_isolated: bool,
    pub context_cap_lifted: bool,
    pub renderer_patched: bool,
    pub pe_signature_stripped: bool,
}

pub(crate) fn patch_language_server(binary_path: &Path, version: &str, is_windows: bool) -> Result<BinaryPatchReport, String> {
    let mut bytes = std::fs::read(binary_path).path_ctx("read language_server", binary_path)?;
    if is_windows {
        let layout = match version {
            "2.35.1" | "2.35.2" => &WINDOWS_X64_2_35,
            "2.36.0" => &WINDOWS_X64_2_36,
            other => return Err(format!("Unsupported Windows x64 language server version: {other}")),
        };
        let mut pe = Pe64Image::parse(bytes)?;
        patch_x64_login_image(&mut pe, layout)?;
        patch_x64_cap_image(&mut pe, layout.cap_seq_rva, layout.cap_rva)?;
        pe.strip_pe_signature()?;
        bytes = pe.into_bytes();
    } else {
        patch_macos_arm64_bytes(&mut bytes, version)?;
    }
    patch_embedded_renderer_bytes(&mut bytes)?;
    std::fs::write(binary_path, &bytes).ctx("Failed to write patched language_server")?;
    Ok(BinaryPatchReport { login_isolated: true, context_cap_lifted: true, renderer_patched: true, pe_signature_stripped: is_windows })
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
        buf[p + 4..p + 6].copy_from_slice(&0x8664u16.to_le_bytes());
        buf[p + 6..p + 8].copy_from_slice(&1u16.to_le_bytes());
        let opt_size: u16 = 240;
        buf[p + 20..p + 22].copy_from_slice(&opt_size.to_le_bytes());
        let opt = p + 24;
        buf[opt..opt + 2].copy_from_slice(&0x20Bu16.to_le_bytes());
        buf[opt + 60..opt + 64].copy_from_slice(&0x600u32.to_le_bytes());
        buf[opt + 64..opt + 68].copy_from_slice(&0x12345678u32.to_le_bytes());
        buf[opt + 108..opt + 112].copy_from_slice(&16u32.to_le_bytes());

        let sec = opt + opt_size as usize;
        buf[sec..sec + 5].copy_from_slice(b".text");
        let span = (total_size - 0x1000) as u32;
        buf[sec + 8..sec + 12].copy_from_slice(&span.to_le_bytes());
        buf[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        buf[sec + 16..sec + 20].copy_from_slice(&span.to_le_bytes());
        buf[sec + 20..sec + 24].copy_from_slice(&0x1000u32.to_le_bytes());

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
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::none());
        enc.write_all(raw).unwrap();
        let comp = enc.finish().unwrap();

        let mut zip = Vec::new();
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        zip.extend_from_slice(&7u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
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
        zip.extend_from_slice(&7u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(b"main.js");
        let central_size = zip.len() as u32 - central_offset;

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
        let mut buf = build_synthetic_pe64(0x10000, true);
        let original_len = 0x10000;
        let (orig_acc, orig_fb, orig_pl) = (0x4000u32, 0x4020u32, 0x4040u32);
        buf[orig_acc as usize..orig_acc as usize + 11].copy_from_slice(b"antigravity");
        buf[orig_fb as usize..orig_fb as usize + 7].copy_from_slice(b".gemini");
        buf[orig_pl as usize..orig_pl as usize + 19].copy_from_slice(b"antigravity.plugins");

        let lea_rva = 0x2000u32;
        let disp = (orig_acc as i32 - (lea_rva as i32 + 7)).to_le_bytes();
        let lea_bytes: [u8; 7] = [0x48, 0x8d, 0x15, disp[0], disp[1], disp[2], disp[3]];
        buf[lea_rva as usize..lea_rva as usize + 7].copy_from_slice(&lea_bytes);

        let len_rva = 0x2100u32;
        buf[len_rva as usize..len_rva as usize + LEN_9.len()].copy_from_slice(&LEN_9);

        let seq_rva = 0x3000u32;
        buf[seq_rva as usize..seq_rva as usize + WINDOWS_CAP_SEQUENCE.len()].copy_from_slice(&WINDOWS_CAP_SEQUENCE);

        let mut pe = Pe64Image::parse(buf).unwrap();
        let loads: &'static [X64Lea] = Box::leak(vec![X64Lea(lea_rva, lea_bytes, Lit::Acc, "test.fn")].into_boxed_slice());
        let lengths: &'static [X64Len] = Box::leak(vec![X64Len(len_rva, &LEN_9, 5, "test.len")].into_boxed_slice());
        let layout = X64Layout {
            cave_rva: 0x400,
            targets: [0x400, 0x40C, 0x415],
            originals: [orig_acc, orig_fb, orig_pl],
            cap_seq_rva: seq_rva,
            cap_rva: seq_rva + 0x0f,
            loads,
            length_loads: lengths,
        };
        patch_x64_login_image(&mut pe, &layout).unwrap();
        patch_x64_cap_image(&mut pe, layout.cap_seq_rva, layout.cap_rva).unwrap();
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
        let padding = "/* filler filler filler filler filler filler filler filler */".repeat(30);
        let js = format!("{padding}\nfunction filter(d,f){{return d.has(f.modelId.replace(r1,\"\"));}}\n");
        let mut binary = vec![0x90u8; 256];
        binary.extend_from_slice(&build_synthetic_embedded_zip(&js));
        binary.extend_from_slice(b"PK\x05\x06");
        binary.extend_from_slice(&[0xCCu8; 128]);

        let patched = patch_embedded_renderer_bytes(&mut binary).unwrap();
        assert!(patched.contains(r#"(d.has(f.modelId.replace(r1,""))||f.modelId.startsWith("ecpa-ext-"))"#));

        let local = binary.windows(4).position(|w| w == b"PK\x03\x04").unwrap();
        let crc = u32_le(&binary, local + 14);
        let comp_size = u32_le(&binary, local + 18) as usize;
        let data_start = local + 30 + 7;
        let mut roundtrip = String::new();
        DeflateDecoder::new(&binary[data_start..data_start + comp_size]).read_to_string(&mut roundtrip).unwrap();
        assert_eq!(roundtrip, patched);
        assert_eq!(crc32_ieee(roundtrip.as_bytes()), crc);
    }
}
