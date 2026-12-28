//! Binary patchers for the isolated Antigravity CPA `language_server` binary
//! (PE64 x64, Mach-O ARM64, and Mach-O x64 login isolation, context cap lift,
//! embedded renderer ZIP patch, and PE signature strip).

use crate::StrErr;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use regex::{Captures, Regex};
use std::io::{Read, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

pub(crate) const SUPPORTED_VERSIONS: &[&str] = &["2.35.1", "2.35.2", "2.36.0", "2.37.0", "2.38.0", "2.39.0", "2.41.1", "2.43.0", "2.43.1"];
pub(crate) const SUPPORTED_MACOS_ARM64_VERSIONS: &[&str] = &["2.35.1", "2.35.2", "2.36.0", "2.37.0", "2.38.0", "2.39.0", "2.41.1", "2.42.0", "2.43.0", "2.43.1"];
pub(crate) const SUPPORTED_MACOS_X64_VERSIONS: &[&str] = &["2.36.0", "2.37.0", "2.38.0", "2.39.0", "2.43.0", "2.43.1"];

const IMAGE_BASE: u64 = 0x10000_0000;
// Preserves exact native string lengths (except fallback `.gemini` 7 -> `.ecpa-ag` 8):
//   0..12: "ecpa-ag-001\0"         (11, replaces "antigravity")
//  12..21: ".ecpa-ag\0"            (8,  replaces ".gemini")
//  21..41: "ecpa-ag-001.plugins\0" (19, replaces "antigravity.plugins")
//  41..58: "ecpa-ag-001.byok\0"    (16, replaces "antigravity.byok")
//  58..78: "ecpa-ag-001-unified\0" (19, replaces "antigravity-unified")
const STORAGE_LITERALS: &[u8] =
    b"ecpa-ag-001\0.ecpa-ag\0ecpa-ag-001.plugins\0ecpa-ag-001.byok\0ecpa-ag-001-unified\0";
const LITERAL_OFFSETS: [usize; 5] = [0, 12, 21, 41, 58];
const LITERAL_END_OFFSETS: [usize; 5] = [12, 21, 41, 58, 78];
const NATIVE_LITERALS: [&[u8]; 5] = [
    b"antigravity",
    b".gemini",
    b"antigravity.plugins",
    b"antigravity.byok",
    b"antigravity-unified",
];
const NATIVE_DESCS: [&str; 5] = [
    "native credential storage name",
    "native credential fallback directory",
    "native plugin storage name",
    "native Gemini API key storage name",
    "native unified session credential storage name",
];
const ARM64_MACHO_MAGIC: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01];
const X64_MACHO_MAGIC: [u8; 8] = [0xcf, 0xfa, 0xed, 0xfe, 0x07, 0x00, 0x00, 0x01];
const ARM64_NOP: [u8; 4] = [0x1f, 0x20, 0x03, 0xd5];
const X64_CAP_REPLACEMENT: [u8; 3] = [0x8b, 0xf2, 0x90];

static RENDERER_ROLE_FILTER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"d\.has\(f\.modelId\.replace\(([A-Za-z_$][\w$]*),""\)\)"#).expect("valid regex"));
static RENDERER_SORT_LABEL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"a\.forEach\(d=>\{var f=([A-Za-z_$][\w$]*)\(d\);f&&c\.set\(d\.label,f\)\}\);return b\.map\("#)
        .expect("valid regex")
});
static RENDERER_EXEC_RESOLVE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"else x=(?P<e1>[A-Za-z_$][\w$]*)\(n,y\),x=\{planner:x!==(?P<unspec>[A-Za-z_$][\w$]*\.Model\.UNSPECIFIED)\?x:(?P<e2>[A-Za-z_$][\w$]*)\(p,y\),executor:(?P<e3>[A-Za-z_$][\w$]*)\(q,z\),defaultPlanner:A,defaultExecutor:B\}"#,
    )
    .expect("valid regex")
});
// In 2.43 the full model list is t. C holds only the filtered executor candidates.
static RENDERER_EXEC_RESOLVE_243_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(let A=(?P<filter>[\w$]+)\(t,"orchestrator",u\),C=(?P<exec_filter>[\w$]+)\(t,"executor",u\),[^;]+;if\(n==="default"\)var y=\{[^{}]+\};else y=(?P<e1>[\w$]+)\(n,A\),y=\{planner:y!==[\w$]+\.Model\.UNSPECIFIED\?y:(?P<e2>[\w$]+)\(p,A\),executor:)(?P<e3>[\w$]+)\(q,C\),defaultPlanner:z,defaultExecutor:B\}"#,
    )
    .expect("valid regex")
});
static RENDERER_CTX_INDICATOR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?P<pre>[^\w$])(?P<expr>[\w$]+\?\.get\("contextUsageIndicatorEnabled"\))==="true""#)
        .expect("valid regex")
});
static RENDERER_CTX_HOVER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"\{asChild:!0\}(?P<tail>,[\w$]+\.createElement\([\w$]+,\{[^}]{0,160}"data-testid":"context-usage-indicator")"#,
    )
    .expect("valid regex")
});

const ECPA_MAP_EXECUTOR_HELPER: &str =
    r#"function ecpaMapExecutor(v,c){if(!v||!Array.isArray(c))return v;const r=c.find(i=>i?.value===v);if(!r?.modelId?.startsWith("ecpa-ext-")||r.modelId.startsWith("ecpa-ext--exec-"))return v;const e=c.find(i=>!i?.disabled&&i?.modelId==="ecpa-ext--exec-"+r.modelId.slice(9)&&i?.value);return e?e.value:v}"#;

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
#[inline] fn u64_le(b: &[u8], off: usize) -> u64 { u64::from_le_bytes(b[off..off + 8].try_into().unwrap()) }

// ---------- Shared x64 Binary Image Trait ----------

trait X64Binary {
    fn image_base(&self) -> u64;
    fn read_rva(&self, rva: u32, size: usize) -> Result<&[u8], String>;
    fn write_rva(&mut self, rva: u32, data: &[u8]) -> Result<(), String>;
}

// ---------- PE64 Image Helper ----------

#[derive(Clone, Copy)]
struct PeSection { va: u32, vsz: u32, raw_off: u32, raw_sz: u32 }

pub(crate) struct Pe64Image {
    bytes: Vec<u8>,
    image_base: u64,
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
            image_base: u64_le(opt, 24),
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

impl X64Binary for Pe64Image {
    fn image_base(&self) -> u64 { self.image_base }
    fn read_rva(&self, rva: u32, size: usize) -> Result<&[u8], String> { Ok(&self.bytes[self.rva_range(rva, size)?]) }
    fn write_rva(&mut self, rva: u32, data: &[u8]) -> Result<(), String> { let r = self.rva_range(rva, data.len())?; self.bytes[r].copy_from_slice(data); Ok(()) }
}

// ---------- Mach-O x64 Image Helper ----------

struct MachOX64Image {
    bytes: Vec<u8>,
    text_filesz: usize,
    data_const: Option<(Range<usize>, usize)>,
}

impl MachOX64Image {
    fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.len() < 32 || bytes.get(0..8) != Some(&X64_MACHO_MAGIC) {
            return Err("Expected an x86-64 Mach-O language server".into());
        }
        let ncmds = u32_le(&bytes, 16) as usize;
        let sizeofcmds = u32_le(&bytes, 20) as usize;
        let mut off = 32usize;
        let end = off.saturating_add(sizeofcmds);
        if end > bytes.len() { return Err("Truncated Mach-O load commands".into()); }
        let mut text_filesz = None;
        let mut data_const = None;
        for _ in 0..ncmds {
            if off + 8 > end { return Err("Truncated Mach-O load command header".into()); }
            let (cmd, cmdsize) = (u32_le(&bytes, off), u32_le(&bytes, off + 4) as usize);
            if cmdsize < 8 || off + cmdsize > end { return Err("Invalid Mach-O load command size".into()); }
            if cmd == 0x19 {
                if cmdsize < 72 { return Err("Truncated Mach-O segment".into()); }
                let segment = &bytes[off..off + cmdsize];
                let name = &segment[8..24];
                let text = name.starts_with(b"__TEXT\0");
                if text || name.starts_with(b"__DATA_CONST\0") {
                    let vmaddr = u64_le(segment, 24);
                    let fileoff = u64_le(segment, 40) as usize;
                    let size = u64_le(segment, 48) as usize;
                    if vmaddr < IMAGE_BASE || size as u64 > u64_le(segment, 32)
                        || fileoff.checked_add(size).is_none_or(|end| end > bytes.len())
                    {
                        return Err("Invalid Mach-O segment bounds".into());
                    }
                    let start = (vmaddr - IMAGE_BASE) as usize;
                    if text {
                        if start != 0 || fileoff != 0 || text_filesz.is_some() {
                            return Err("Invalid Mach-O __TEXT mapping".into());
                        }
                        text_filesz = Some(size);
                    } else {
                        let end = start.checked_add(size).ok_or("Mach-O segment overflow")?;
                        if data_const.replace((start..end, fileoff)).is_some() {
                            return Err("Duplicate Mach-O __DATA_CONST".into());
                        }
                    }
                }
            }
            off += cmdsize;
        }
        let text_filesz = text_filesz.ok_or_else(|| "Expected a Mach-O __TEXT segment".to_string())?;
        if data_const.as_ref().is_some_and(|(range, offset)| range.start < text_filesz || *offset < text_filesz) {
            return Err("Overlapping Mach-O patch segments".into());
        }
        Ok(Self { bytes, text_filesz, data_const })
    }

    fn file_range(&self, rva: u32, size: usize) -> Result<Range<usize>, String> {
        let start = rva as usize;
        let end = start.checked_add(size).ok_or("Mach-O range overflow")?;
        if end <= self.text_filesz { return Ok(start..end); }
        if let Some((range, fileoff)) = &self.data_const {
            if start >= range.start && end <= range.end {
                let offset = fileoff + (start - range.start);
                return Ok(offset..offset + size);
            }
        }
        Err(format!("Mach-O range {rva:#x}+{size:#x} is outside patchable segments"))
    }

    fn validate_unwind_padding_243(&self) -> Result<(), String> {
        // The final compressed unwind page must end before the storage literals.
        if self.text_filesz != 0x9caa000 {
            return Err("Unexpected macOS x64 2.43 __TEXT size".into());
        }
        let base = 0x9c9efc4;
        for (offset, words) in [
            (0, &[1u32, 28, 18, 100, 1, 104, 8][..]),
            (176, &[0x49abab0, 0x9dd8, 0x3470, 0x4a0954c, 0, 0x3dd8]),
            (0x9dd8, &[3, (802 << 16) | 12, 3220]),
        ] {
            let bytes = self.read_rva(base + offset, words.len() * 4)?;
            if words.iter().enumerate().any(|(i, &word)| u32_le(bytes, i * 4) != word) {
                return Err("Unexpected macOS x64 2.43 unwind layout".into());
            }
        }
        Ok(())
    }

    fn into_bytes(self) -> Vec<u8> { self.bytes }
}

impl X64Binary for MachOX64Image {
    fn image_base(&self) -> u64 { IMAGE_BASE }
    fn read_rva(&self, rva: u32, size: usize) -> Result<&[u8], String> {
        Ok(&self.bytes[self.file_range(rva, size)?])
    }
    fn write_rva(&mut self, rva: u32, data: &[u8]) -> Result<(), String> {
        let range = self.file_range(rva, data.len())?;
        self.bytes[range].copy_from_slice(data);
        Ok(())
    }
}

// ---------- Windows x64, macOS ARM64 & macOS x64 Layouts ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lit { Acc = 0, Fb = 1, Pl = 2, Byok = 3, Uni = 4 }

#[derive(Clone, Copy)] struct X64Lea(u32, [u8; 7], Lit, &'static str);
#[derive(Clone, Copy)] struct X64Len(u32, &'static [u8], usize, &'static str);
#[derive(Clone, Copy)] struct X64Ptr(u32, Lit, &'static str);

struct X64Layout {
    cave_rva: u32,
    lit_count: usize, // 3 (Acc..Pl), 4 (+Byok), or 5 (+Uni)
    originals: [u32; 5],
    cap_seq_rva: u32,
    cap_rva: u32,
    loads: &'static [X64Lea],
    length_loads: &'static [X64Len],
    pointers: &'static [X64Ptr],
}

const LEN_12_B0: [u8; 12] = hex(b"48c78424b000000007000000");
const LEN_12_80: [u8; 12] = hex(b"48c784248000000007000000");
const LEN_9_50: [u8; 9] = hex(b"48c744245007000000");
const LEN_9_40: [u8; 9] = hex(b"48c744244007000000");
const LEN_9_70: [u8; 9] = hex(b"48c744247007000000");
const WINDOWS_CAP_SEQUENCE: [u8; 22] = hex(b"8b54244c81fa00e80300be00e803000f42f289742450");
const WINDOWS_CAP_ORIGINAL: [u8; 3] = [0x0f, 0x42, 0xf2];

const WINDOWS_X64_2_35: X64Layout = X64Layout {
    cave_rva: 0x4DD4A60, lit_count: 3, originals: [0x3DEA75E, 0x3D8B201, 0x3E92D39, 0, 0],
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
        X64Len(0x2B1FF4D, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2B5329D, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[],
};

const WINDOWS_X64_2_36: X64Layout = X64Layout {
    cave_rva: 0x400, lit_count: 3, originals: [0x403DD64, 0x3FDE340, 0x40E7936, 0, 0],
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
        X64Len(0x2D69E2D, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2DA5CBD, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[],
};

const WINDOWS_X64_2_37: X64Layout = X64Layout {
    cave_rva: 0x400, lit_count: 3, originals: [0x407DD99, 0x401E34C, 0x4127AAA, 0, 0],
    cap_seq_rva: 0x19CADFE, cap_rva: 0x19CAE0D,
    loads: &[
        X64Lea(0x323BBF7, hex(b"488d159b21e400"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x11CC366, hex(b"488d152c1aeb02"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x11CD591, hex(b"488d150108eb02"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x2D8C2F9, hex(b"488d154c202901"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2DC9046, hex(b"488d15ff522501"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x11CB6D3, hex(b"488d0dd0c3f502"), Lit::Pl, "authstore.pluginKeychain.Get"),
        X64Lea(0x11CB738, hex(b"488d356bc3f502"), Lit::Pl, "authstore.pluginKeychain.Set"),
        X64Lea(0x11CB793, hex(b"488d0d10c3f502"), Lit::Pl, "authstore.pluginKeychain.Delete"),
        X64Lea(0x11CBFB9, hex(b"488d1deabaf502"), Lit::Pl, "authstore.keychainAvailable"),
        X64Lea(0x11CEC3E, hex(b"488d0d658ef502"), Lit::Pl, "authstore.(*pluginKeychain).Delete"),
        X64Lea(0x11CEC9E, hex(b"488d0d058ef502"), Lit::Pl, "authstore.(*pluginKeychain).Get"),
        X64Lea(0x11CED09, hex(b"488d359a8df502"), Lit::Pl, "authstore.(*pluginKeychain).Set"),
    ],
    length_loads: &[
        X64Len(0x2D8C2ED, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2DC903D, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[],
};

const WINDOWS_X64_2_38: X64Layout = X64Layout {
    cave_rva: 0x400, lit_count: 4, originals: [0x4218359, 0x41B849F, 0x42C2C9B, 0x428B1B6, 0],
    cap_seq_rva: 0x1A1579E, cap_rva: 0x1A157AD,
    loads: &[
        X64Lea(0x336D4CB, hex(b"488d0d87aeea00"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x11F3EE6, hex(b"488d156c440203"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x11F5631, hex(b"488d15212d0203"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x11F43E6, hex(b"488d156c3f0203"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0x2E95A79, hex(b"488d151f2a3201"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2ED5306, hex(b"488d1592312e01"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x11F3B39, hex(b"488d1d5bf10c03"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x2E95A6D, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2ED52FD, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[
        X64Ptr(0x4C4D180, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x4C4D190, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

const WINDOWS_X64_2_39: X64Layout = X64Layout {
    cave_rva: 0x400, lit_count: 5, originals: [0x4356377, 0x42F64AA, 0x44017FD, 0x43C97B0, 0x4401FEE],
    cap_seq_rva: 0x195299E, cap_rva: 0x19529AD,
    loads: &[
        X64Lea(0x3450419, hex(b"488d05575ff000"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x34506A5, hex(b"488d05cb5cf000"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x34506E9, hex(b"488d0d875cf000"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x3450880, hex(b"488d156717fb00"), Lit::Uni, "authclient.NewAuthClient"),
        X64Lea(0x1225006, hex(b"488d156a131303"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x1225506, hex(b"488d156a0e1303"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0x1226751, hex(b"488d151ffc1203"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x14B2951, hex(b"488d151f3aea02"), Lit::Acc, "sandboxproxy.defaultNeedsAuthCachePath"),
        X64Lea(0x2E641D9, hex(b"488d15ca224901"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2EA3164, hex(b"488d153f334501"), Lit::Fb, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Lea(0x2EA8FA6, hex(b"488d15fdd44401"), Lit::Fb, "codeassistclient.DefaultTokenFilePath"),
        X64Lea(0x1224C59, hex(b"488d1d9dcb1d03"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x2E641CD, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2EA3158, &LEN_12_80, 8, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Len(0x2EA8F9D, &LEN_9_40, 5, "codeassistclient.DefaultTokenFilePath"),
    ],
    pointers: &[
        X64Ptr(0x4DA6D90, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x4DA6DA0, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

const WINDOWS_X64_2_41_1: X64Layout = X64Layout {
    cave_rva: 0x400, lit_count: 5, originals: [0x48ab586, 0x484ab09, 0x4959a0f, 0x4920610, 0x4958cc6],
    cap_seq_rva: 0x1a7377e, cap_rva: 0x1a7378d,
    loads: &[
        X64Lea(0x243972c, hex(b"488d05531e4702"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x2439756, hex(b"488d05291e4702"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x243979a, hex(b"488d0de51d4702"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x2439938, hex(b"488d1587f35102"), Lit::Uni, "authclient.NewAuthClient"),
        X64Lea(0x1025b46, hex(b"488d15395a8803"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x1026046, hex(b"488d1539558803"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0x1027711, hex(b"488d156e3e8803"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x12fa911, hex(b"488d156e0c5b03"), Lit::Acc, "sandboxproxy.defaultNeedsAuthCachePath"),
        X64Lea(0x23a267a, hex(b"488d1588844a02"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x23ef0a5, hex(b"488d155dba4502"), Lit::Fb, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Lea(0x23f8fc7, hex(b"488d153b1b4502"), Lit::Fb, "codeassistclient.DefaultTokenFilePath"),
        X64Lea(0x1025799, hex(b"488d1d6f429303"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x23a266e, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x23ef099, &LEN_12_80, 8, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Len(0x23f8fbe, &LEN_9_40, 5, "codeassistclient.DefaultTokenFilePath"),
    ],
    pointers: &[
        X64Ptr(0x52a0f30, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x52a0f40, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

const MACOS_X64_2_36: X64Layout = X64Layout {
    cave_rva: 0x9DDEE00, lit_count: 3, originals: [0x3CC4A59, 0x3C650CC, 0x3D6D704, 0, 0],
    cap_seq_rva: 0x179C87E, cap_rva: 0x179C88D,
    loads: &[
        X64Lea(0x2F33877, hex(b"488d15db11d900"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x0F9D126, hex(b"488d152c79d202"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x0F9E351, hex(b"488d150167d202"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x2ADA000, hex(b"488d15c5b01801"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2B15EA6, hex(b"488d151ff21401"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x0F9C493, hex(b"488d0d6a12dd02"), Lit::Pl, "authstore.pluginKeychain.Get"),
        X64Lea(0x0F9C4F8, hex(b"488d350512dd02"), Lit::Pl, "authstore.pluginKeychain.Set"),
        X64Lea(0x0F9C553, hex(b"488d0daa11dd02"), Lit::Pl, "authstore.pluginKeychain.Delete"),
        X64Lea(0x0F9CD79, hex(b"488d1d8409dd02"), Lit::Pl, "authstore.keychainAvailable"),
        X64Lea(0x0F9FA3E, hex(b"488d0dbfdcdc02"), Lit::Pl, "authstore.(*pluginKeychain).Delete"),
        X64Lea(0x0F9FA9E, hex(b"488d0d5fdcdc02"), Lit::Pl, "authstore.(*pluginKeychain).Get"),
        X64Lea(0x0F9FB09, hex(b"488d35f4dbdc02"), Lit::Pl, "authstore.(*pluginKeychain).Set"),
    ],
    length_loads: &[
        X64Len(0x2AD9FF7, &LEN_9_70, 5, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2B15E9D, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[],
};

const MACOS_X64_2_37: X64Layout = X64Layout {
    cave_rva: 0x9E73EF0, lit_count: 3, originals: [0x3D00E46, 0x3CA1498, 0x3DA9C0D, 0, 0],
    cap_seq_rva: 0x179DEFE, cap_rva: 0x179DF0D,
    loads: &[
        X64Lea(0x2F58677, hex(b"488d15c887da00"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x0F9E766, hex(b"488d15d926d602"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x0F9F991, hex(b"488d15ae14d602"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x2AF9E20, hex(b"488d1571761a01"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2B36B86, hex(b"488d150ba91601"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x0F9DAD3, hex(b"488d0d33c1e002"), Lit::Pl, "authstore.pluginKeychain.Get"),
        X64Lea(0x0F9DB38, hex(b"488d35cec0e002"), Lit::Pl, "authstore.pluginKeychain.Set"),
        X64Lea(0x0F9DB93, hex(b"488d0d73c0e002"), Lit::Pl, "authstore.pluginKeychain.Delete"),
        X64Lea(0x0F9E3B9, hex(b"488d1d4db8e002"), Lit::Pl, "authstore.keychainAvailable"),
        X64Lea(0x0FA107E, hex(b"488d0d888be002"), Lit::Pl, "authstore.(*pluginKeychain).Delete"),
        X64Lea(0x0FA10DE, hex(b"488d0d288be002"), Lit::Pl, "authstore.(*pluginKeychain).Get"),
        X64Lea(0x0FA1149, hex(b"488d35bd8ae002"), Lit::Pl, "authstore.(*pluginKeychain).Set"),
    ],
    length_loads: &[
        X64Len(0x2AF9E17, &LEN_9_70, 5, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2B36B7D, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[],
};

const MACOS_X64_2_38: X64Layout = X64Layout {
    cave_rva: 0xA27EE00, lit_count: 4, originals: [0x3E89EFC, 0x3E2A100, 0x3F338CA, 0x3EFC598, 0],
    cap_seq_rva: 0x17DDFFE, cap_rva: 0x17DE00D,
    loads: &[
        X64Lea(0x307CB8B, hex(b"488d0d6ad3e000"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x0FBB9C6, hex(b"488d152fe5ec02"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x0FBD111, hex(b"488d15e4cdec02"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x0FBBEC6, hex(b"488d152fe0ec02"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0x2BF8FC0, hex(b"488d1539112301"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2C38866, hex(b"488d1593181f01"), Lit::Fb, "codeassistclient.NewFileTokenStorage"),
        X64Lea(0x0FBB619, hex(b"488d1daa82f702"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x2BF8FB7, &LEN_9_70, 5, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2C3885D, &LEN_9_50, 5, "codeassistclient.NewFileTokenStorage"),
    ],
    pointers: &[
        X64Ptr(0x48B7620, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x48B7630, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

const MACOS_X64_2_39: X64Layout = X64Layout {
    cave_rva: 0xA54E900, lit_count: 5, originals: [0x3FBED8B, 0x3F5EF4B, 0x40692A3, 0x40319E9, 0x40699E9],
    cap_seq_rva: 0x1714F1E, cap_rva: 0x1714F2D,
    loads: &[
        X64Lea(0x31584F9, hex(b"488d058b68e600"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x3158785, hex(b"488d05ff65e600"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x31587C9, hex(b"488d0dbb65e600"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x3158960, hex(b"488d158210f100"), Lit::Uni, "authclient.NewAuthClient"),
        X64Lea(0x0FE67C6, hex(b"488d15be85fd02"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x0FE6CC6, hex(b"488d15be80fd02"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0x0FE7F11, hex(b"488d15736efd02"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x1273B91, hex(b"488d15f3b1d402"), Lit::Acc, "sandboxproxy.defaultNeedsAuthCachePath"),
        X64Lea(0x2BBFE60, hex(b"488d15e4f03901"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2BFEDCA, hex(b"488d157a013601"), Lit::Fb, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Lea(0x2C04C06, hex(b"488d153ea33501"), Lit::Fb, "codeassistclient.DefaultTokenFilePath"),
        X64Lea(0x0FE6419, hex(b"488d1d832e0803"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x2BBFE57, &LEN_9_70, 5, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2BFEDC1, &LEN_9_40, 5, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Len(0x2C04BFD, &LEN_9_40, 5, "codeassistclient.DefaultTokenFilePath"),
    ],
    pointers: &[
        X64Ptr(0x4A08090, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x4A080A0, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

const WINDOWS_X64_2_43: X64Layout = X64Layout {
    cave_rva: 0x400, lit_count: 5, originals: [0x4e661c6, 0x4e04d72, 0x4f16f08, 0x4edcb7e, 0x4f15fab],
    cap_seq_rva: 0x1af3ade, cap_rva: 0x1af3aed,
    loads: &[
        X64Lea(0x255ac51, hex(b"488d056eb59002"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x255ac7b, hex(b"488d0544b59002"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x255acbf, hex(b"488d0d00b59002"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x255ae5b, hex(b"488d1549b19b02"), Lit::Uni, "authclient.NewAuthClient"),
        X64Lea(0x106b386, hex(b"488d1539aedf03"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0x106b886, hex(b"488d1539a9df03"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0x106cf51, hex(b"488d156e92df03"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x1345031, hex(b"488d158e11b203"), Lit::Acc, "sandboxproxy.defaultNeedsAuthCachePath"),
        X64Lea(0x24b161a, hex(b"488d1551379502"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x2506e85, hex(b"488d15e6de8f02"), Lit::Fb, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Lea(0x25124c7, hex(b"488d15a4288f02"), Lit::Fb, "codeassistclient.DefaultTokenFilePath"),
        X64Lea(0x106afd9, hex(b"488d1d28bfea03"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x24b160e, &LEN_12_B0, 8, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2506e79, &LEN_12_80, 8, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Len(0x25124be, &LEN_9_40, 5, "codeassistclient.DefaultTokenFilePath"),
    ],
    pointers: &[
        X64Ptr(0x58a0ec0, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x58a0ed0, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

const MACOS_X64_2_43: X64Layout = X64Layout {
    cave_rva: 0x9ca9a40, lit_count: 5, originals: [0x4a9e076, 0x4a3ccc2, 0x4b4de2b, 0x4b14269, 0x4b4cece],
    cap_seq_rva: 0x188eefe, cap_rva: 0x188ef0d,
    loads: &[
        X64Lea(0x22e4ed1, hex(b"488d059e917b02"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x22e4efb, hex(b"488d0574917b02"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x22e4f3f, hex(b"488d0d30917b02"), Lit::Acc, "authclient.NewAuthClient"),
        X64Lea(0x22e50db, hex(b"488d15ec7d8602"), Lit::Uni, "authclient.NewAuthClient"),
        X64Lea(0xe84b66, hex(b"488d150995c103"), Lit::Acc, "authstore.pluginFallbackPath"),
        X64Lea(0xe85066, hex(b"488d150990c103"), Lit::Acc, "authstore.geminiAPIKeyFallbackPath"),
        X64Lea(0xe86731, hex(b"488d153e79c103"), Lit::Acc, "authstore.scopeFilePath"),
        X64Lea(0x115e0b1, hex(b"488d15beff9303"), Lit::Acc, "sandboxproxy.defaultNeedsAuthCachePath"),
        X64Lea(0x223b8e1, hex(b"488d15da138002"), Lit::Fb, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Lea(0x229110b, hex(b"488d15b0bb7a02"), Lit::Fb, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Lea(0x229c747, hex(b"488d1574057a02"), Lit::Fb, "codeassistclient.DefaultTokenFilePath"),
        X64Lea(0xe847b9, hex(b"488d1d6b96cc03"), Lit::Pl, "authstore.keychainAvailable"),
    ],
    length_loads: &[
        X64Len(0x223b8d8, &LEN_9_70, 5, "codeassistclient.DefaultKeyringMarkerPath"),
        X64Len(0x2291102, &LEN_9_40, 5, "codeassistclient.DefaultUnifiedSessionFlagPath"),
        X64Len(0x229c73e, &LEN_9_40, 5, "codeassistclient.DefaultTokenFilePath"),
    ],
    pointers: &[
        X64Ptr(0x9cbae10, Lit::Pl, "authstore.newUnscopedPluginAuthStore"),
        X64Ptr(0x9cbae20, Lit::Byok, "authstore.NewGeminiAPIKeyStore"),
    ],
};

fn patch_x64_login_image<B: X64Binary>(image: &mut B, layout: &X64Layout) -> Result<(), String> {
    let block_len = LITERAL_END_OFFSETS[layout.lit_count - 1];
    let block = &STORAGE_LITERALS[..block_len];
    if image.read_rva(layout.cave_rva - 1, block_len + 8)?.iter().any(|&b| b != 0) {
        return Err("Credential storage literal region is not empty".into());
    }
    for i in 0..layout.lit_count {
        if image.read_rva(layout.originals[i], NATIVE_LITERALS[i].len())? != NATIVE_LITERALS[i] {
            return Err(format!("Unexpected {}", NATIVE_DESCS[i]));
        }
    }
    for p in layout.loads {
        let idx = p.2 as usize;
        if idx >= layout.lit_count { return Err("Internal x64 load references unavailable literal".into()); }
        if image.read_rva(p.0, 7)? != p.1 { return Err(format!("Unsupported credential storage code at {:#x} in {}", p.0, p.3)); }
        let old_target = (i64::from(p.0) + 7 + i64::from(i32::from_le_bytes(p.1[3..7].try_into().unwrap()))) as u32;
        if old_target != layout.originals[idx] { return Err(format!("Internal LEA patch template target mismatch at {:#x}", p.0)); }
    }
    for p in layout.length_loads {
        if image.read_rva(p.0, p.1.len())? != p.1 { return Err(format!("Unsupported credential storage length code at {:#x} in {}", p.0, p.3)); }
        if &p.1[p.2..p.2 + 4] != &7u32.to_le_bytes() { return Err("Internal length patch template does not contain length 7".into()); }
    }
    let base = image.image_base();
    for p in layout.pointers {
        let idx = p.1 as usize;
        if idx >= layout.lit_count || p.1 == Lit::Fb { return Err("Internal x64 pointer references unsupported literal".into()); }
        let hdr = image.read_rva(p.0, 16)?;
        if u64_le(hdr, 0) != base + u64::from(layout.originals[idx]) || u64_le(hdr, 8) != NATIVE_LITERALS[idx].len() as u64 {
            return Err(format!("Unsupported credential storage name header at {:#x} in {}", p.0, p.2));
        }
    }

    image.write_rva(layout.cave_rva, block)?;
    for p in layout.loads {
        let target = layout.cave_rva + LITERAL_OFFSETS[p.2 as usize] as u32;
        let disp = i32::try_from(i64::from(target) - (i64::from(p.0) + 7))
            .map_err(|_| format!("Credential storage literal is outside RIP-relative range at {:#x}", p.0))?;
        image.write_rva(p.0 + 3, &disp.to_le_bytes())?;
    }
    for p in layout.length_loads { image.write_rva(p.0 + p.2 as u32, &8u32.to_le_bytes())?; }
    for p in layout.pointers {
        let target = layout.cave_rva + LITERAL_OFFSETS[p.1 as usize] as u32;
        image.write_rva(p.0, &(base + u64::from(target)).to_le_bytes())?;
    }
    Ok(())
}

fn patch_x64_cap_image<B: X64Binary>(image: &mut B, seq_rva: u32, cap_rva: u32) -> Result<(), String> {
    let off = (cap_rva - seq_rva) as usize;
    if &WINDOWS_CAP_SEQUENCE[off..off + WINDOWS_CAP_ORIGINAL.len()] != WINDOWS_CAP_ORIGINAL {
        return Err("Internal x64 context cap sequence mismatch".into());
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
#[derive(Clone, Copy)] struct MacPtr(usize, Lit);
struct MacLayout {
    cave_offset: usize,
    lit_count: usize,
    natives: [usize; 5],
    cap_offset: usize,
    loads: &'static [MacLoad],
    pointers: &'static [MacPtr],
}
const MACOS_CAP_CODE: [u8; 24] = hex(b"04009dd26400a0f27f00046b04009dd26400a0f26330849a");

const MACOS_2_35: MacLayout = MacLayout {
    cave_offset: 0x789D590, lit_count: 3, natives: [0x3604BC2, 0x35A5945, 0x36AB852, 0, 0], cap_offset: 0x1468994,
    loads: &[
        MacLoad(0x27FA254, hex(b"437000d063082f91610180d2"), 3, Lit::Acc, None),
        MacLoad(0x2416818, hex(b"638c00f063142591e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x23EB530, hex(b"c58d00d0a5142591e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x0DA81D4, hex(b"e342019063082f91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0DA9288, hex(b"c34201f063082f91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0DA76EC, hex(b"2248019042482191630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0DA7740, hex(b"2448019084482191650280d2"), 4, Lit::Pl, None),
        MacLoad(0x0DA779C, hex(b"2248019042482191630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0DA7E24, hex(b"2148019021482191620280d2"), 1, Lit::Pl, None),
        MacLoad(0x0DAA8A8, hex(b"024801b042482191630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0DAA918, hex(b"024801b042482191630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0DAA994, hex(b"044801b084482191650280d2"), 4, Lit::Pl, None),
    ],
    pointers: &[],
};

const MACOS_2_36: MacLayout = MacLayout {
    cave_offset: 0x7AC3D40, lit_count: 3, natives: [0x3562232, 0x3502B12, 0x360A380, 0, 0], cap_offset: 0x157B254,
    loads: &[
        MacLoad(0x296B184, hex(b"a35f00f063c80891610180d2"), 3, Lit::Acc, None),
        MacLoad(0x25D5228, hex(b"637900b063482c91e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x25A31C0, hex(b"e57a00f0a5482c91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x0EA51E4, hex(b"e33501b063c80891640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EA6298, hex(b"e335019063c80891640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EA46FC, hex(b"223b01d042000e91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA4750, hex(b"243b01d084000e91650280d2"), 4, Lit::Pl, None),
        MacLoad(0x0EA47AC, hex(b"223b01d042000e91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA4E34, hex(b"213b01d021000e91620280d2"), 1, Lit::Pl, None),
        MacLoad(0x0EA78B8, hex(b"023b01f042000e91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA7928, hex(b"023b01f042000e91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA79A4, hex(b"043b01f084000e91650280d2"), 4, Lit::Pl, None),
    ],
    pointers: &[],
};

const MACOS_2_37: MacLayout = MacLayout {
    cave_offset: 0x7B3F000, lit_count: 3, natives: [0x359805F, 0x353891E, 0x36402B9, 0, 0], cap_offset: 0x157C714,
    loads: &[
        MacLoad(0x298CD5C, hex(b"63600090637c0191610180d2"), 3, Lit::Acc, None),
        MacLoad(0x25F29A8, hex(b"237a00d063782491e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x25BFC40, hex(b"c57b00b0a5782491e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x0EA6694, hex(b"833701d0637c0191640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EA7748, hex(b"833701b0637c0191640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EA5BAC, hex(b"c23c01f042e40a91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA5C00, hex(b"c43c01f084e40a91650280d2"), 4, Lit::Pl, None),
        MacLoad(0x0EA5C5C, hex(b"c23c01f042e40a91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA62E4, hex(b"c13c01d021e40a91620280d2"), 1, Lit::Pl, None),
        MacLoad(0x0EA8D68, hex(b"c23c019042e40a91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA8DD8, hex(b"c23c019042e40a91630280d2"), 2, Lit::Pl, None),
        MacLoad(0x0EA8E54, hex(b"c43c019084e40a91650280d2"), 4, Lit::Pl, None),
    ],
    pointers: &[],
};

const MACOS_2_38: MacLayout = MacLayout {
    cave_offset: 0x7E8F000, lit_count: 4, natives: [0x36E8F3A, 0x36893C6, 0x3791D1D, 0x375B08C, 0], cap_offset: 0x15B3544,
    loads: &[
        MacLoad(0x2A879E4, hex(b"026300b042e83c91610180d2"), 2, Lit::Acc, None),
        MacLoad(0x26CF6E8, hex(b"c37d00d063180f91e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x269A6A0, hex(b"657f00f0a5180f91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x0EC2BC4, hex(b"234101d063e83c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EC4168, hex(b"2341019063e83c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EC30A4, hex(b"234101b063e83c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EC2814, hex(b"614601f021743491620280d2"), 1, Lit::Pl, None),
    ],
    pointers: &[
        MacPtr(0x7E9FDF0, Lit::Pl),
        MacPtr(0x7E9FE00, Lit::Byok),
    ],
};

const MACOS_2_39: MacLayout = MacLayout {
    cave_offset: 0x80C9000, lit_count: 5, natives: [0x37EE30F, 0x378E731, 0x3897C2A, 0x3860A13, 0x389834A], cap_offset: 0x1517F04,
    loads: &[
        MacLoad(0x2B416A4, hex(b"606500b0003c0c91610180d2"), 0, Lit::Acc, None),
        MacLoad(0x2B41860, hex(b"606500b0003c0c91610180d2"), 0, Lit::Acc, None),
        MacLoad(0x2B41890, hex(b"626500b0423c0c91630180d2"), 2, Lit::Acc, None),
        MacLoad(0x2B419A8, hex(b"a86a00f008290d91690280d2"), 8, Lit::Uni, None),
        MacLoad(0x2673BD0, hex(b"c58800f0a5c41c91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x26A83B8, hex(b"258700d0a5c41c91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x26AD624, hex(b"038700b063c41c91e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0x0EEA014, hex(b"23480190633c0c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EEA4F4, hex(b"23480190633c0c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EEB5B8, hex(b"034801f0633c0c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x1130ED8, hex(b"e33501d0633c0c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0x0EE9C64, hex(b"614d01d021a83091620280d2"), 1, Lit::Pl, None),
    ],
    pointers: &[
        MacPtr(0x80DC060, Lit::Pl),
        MacPtr(0x80DC070, Lit::Byok),
    ],
};

const MACOS_2_41_1: MacLayout = MacLayout {
    cave_offset: 0xa583100, lit_count: 5, natives: [0x3c10300, 0x3bafb71, 0x3cbcaaa, 0x3c8469a, 0x3cbbd87], cap_offset: 0x15e2dd4,
    loads: &[
        MacLoad(0x1e23078, hex(b"60ef00b000000c91610180d2"), 0, Lit::Acc, None),
        MacLoad(0x1e23094, hex(b"60ef00b000000c91610180d2"), 0, Lit::Acc, None),
        MacLoad(0x1e230c4, hex(b"62ef00b042000c91630180d2"), 2, Lit::Acc, None),
        MacLoad(0x1e231dc, hex(b"c8f40090081d3691690280d2"), 8, Lit::Uni, None),
        MacLoad(0x1d9fb94, hex(b"85f00090a5c42d91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x1dde66c, hex(b"85ee00b0a5c42d91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x1de71b8, hex(b"43ee009063c42d91e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0xd71e94, hex(b"e37401f063000c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0xd72374, hex(b"e37401d063000c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0xd737e8, hex(b"e37401b063000c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0xff4ff8, hex(b"e360019063000c91640180d2"), 3, Lit::Acc, None),
        MacLoad(0xd71ae4, hex(b"417a01f021a82a91620280d2"), 1, Lit::Pl, None),
    ],
    pointers: &[
        MacPtr(0x8895160, Lit::Pl),
        MacPtr(0x8895170, Lit::Byok),
    ],
};

const MACOS_2_42: MacLayout = MacLayout {
    cave_offset: 0xad5a100, lit_count: 5, natives: [0x3fae087, 0x3f4d2f3, 0x405c04f, 0x402331d, 0x405b281], cap_offset: 0x1625320,
    loads: &[
        MacLoad(0x1ed07c4, hex(b"e00601d0001c0291610180d2"), 0, Lit::Acc, None),
        MacLoad(0x1ed07e0, hex(b"e00601d0001c0291610180d2"), 0, Lit::Acc, None),
        MacLoad(0x1ed0810, hex(b"e20601d0421c0291630180d2"), 2, Lit::Acc, None),
        MacLoad(0x1ed0928, hex(b"480c01f008050a91690280d2"), 8, Lit::Uni, None),
        MacLoad(0x1e43e84, hex(b"450801d0a5cc0b91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x1e87a3c, hex(b"250601d0a5cc0b91e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x1e90628, hex(b"e30501b063cc0b91e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0xd8c504, hex(b"039101d0631c0291640180d2"), 3, Lit::Acc, None),
        MacLoad(0xd8c9e4, hex(b"039101d0631c0291640180d2"), 3, Lit::Acc, None),
        MacLoad(0xd8de58, hex(b"039101b0631c0291640180d2"), 3, Lit::Acc, None),
        MacLoad(0x1011708, hex(b"e37c01b0631c0291640180d2"), 3, Lit::Acc, None),
        MacLoad(0xd8c154, hex(b"81960190213c0191620280d2"), 1, Lit::Pl, None),
    ],
    pointers: &[
        MacPtr(0x8fadc10, Lit::Pl),
        MacPtr(0x8fadc20, Lit::Byok),
    ],
};

const MACOS_2_43: MacLayout = MacLayout {
    cave_offset: 0x9279200, lit_count: 5, natives: [0x410f9bb, 0x40ae8a6, 0x41be71e, 0x4185575, 0x41bd846], cap_offset: 0x1646680,
    loads: &[
        MacLoad(0x1f14ab4, hex(b"c00f01f000ec2691610180d2"), 0, Lit::Acc, None),
        MacLoad(0x1f14ad0, hex(b"c00f01f000ec2691610180d2"), 0, Lit::Acc, None),
        MacLoad(0x1f14b00, hex(b"c20f01f042ec2691630180d2"), 2, Lit::Acc, None),
        MacLoad(0x1f14c18, hex(b"481501b008192191690280d2"), 8, Lit::Uni, None),
        MacLoad(0xda3b14, hex(b"639b019063ec2691640180d2"), 3, Lit::Acc, None),
        MacLoad(0xda3ff4, hex(b"639b019063ec2691640180d2"), 3, Lit::Acc, None),
        MacLoad(0xda5468, hex(b"439b01d063ec2691640180d2"), 3, Lit::Acc, None),
        MacLoad(0x102b528, hex(b"2387019063ec2691640180d2"), 3, Lit::Acc, None),
        MacLoad(0x1e81b14, hex(b"651101b0a5982291e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x1ec78dc, hex(b"250f01f0a5982291e60b40b2"), 5, Lit::Fb, Some(6)),
        MacLoad(0x1ed1898, hex(b"e30e01b063982291e40b40b2"), 3, Lit::Fb, Some(4)),
        MacLoad(0xda3764, hex(b"c1a001f021781c91620280d2"), 1, Lit::Pl, None),
    ],
    pointers: &[
        MacPtr(0x928df30, Lit::Pl),
        MacPtr(0x928df40, Lit::Byok),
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
        "2.37.0" => &MACOS_2_37,
        "2.38.0" => &MACOS_2_38,
        "2.39.0" => &MACOS_2_39,
        "2.41.1" => &MACOS_2_41_1,
        "2.42.0" => &MACOS_2_42,
        "2.43.0" | "2.43.1" => &MACOS_2_43,
        other => return Err(format!("Unsupported macOS ARM64 language server version: {other}")),
    };
    let block_len = LITERAL_END_OFFSETS[layout.lit_count - 1];
    let block = &STORAGE_LITERALS[..block_len];
    if bytes.get(0..8) != Some(&ARM64_MACHO_MAGIC) { return Err("Expected an ARM64 Mach-O language server".into()); }
    if layout.cave_offset == 0 || layout.cave_offset + block_len + 7 > bytes.len() { return Err("Mach-O cave offset out of bounds".into()); }
    if bytes[layout.cave_offset - 1..layout.cave_offset - 1 + block_len + 8].iter().any(|&b| b != 0) {
        return Err("Credential storage literal region is not empty".into());
    }
    for i in 0..layout.lit_count {
        if bytes.get(layout.natives[i]..layout.natives[i] + NATIVE_LITERALS[i].len()) != Some(NATIVE_LITERALS[i]) {
            return Err(format!("Unexpected {}", NATIVE_DESCS[i]));
        }
    }
    for l in layout.loads {
        if bytes.get(l.0..l.0 + 12) != Some(&l.1) { return Err(format!("Unsupported credential storage code at {:#x}", l.0)); }
    }
    for p in layout.pointers {
        let idx = p.1 as usize;
        let Some(hdr) = bytes.get(p.0..p.0 + 16) else { return Err(format!("Mach-O pointer out of bounds at {:#x}", p.0)); };
        if u64_le(hdr, 0) != IMAGE_BASE + layout.natives[idx] as u64 || u64_le(hdr, 8) != NATIVE_LITERALS[idx].len() as u64 {
            return Err(format!("Unsupported credential storage name header at {:#x}", p.0));
        }
    }
    if bytes.get(layout.cap_offset..layout.cap_offset + MACOS_CAP_CODE.len()) != Some(&MACOS_CAP_CODE) {
        return Err(format!("Unsupported checkpoint cap code at {:#x}", layout.cap_offset));
    }

    bytes[layout.cave_offset..layout.cave_offset + block_len].copy_from_slice(block);
    for l in layout.loads {
        bytes[l.0..l.0 + 8].copy_from_slice(&encode_arm64_adrp_add(l.0, layout.cave_offset + LITERAL_OFFSETS[l.3 as usize], l.2)?);
        if let Some(reg) = l.4 { bytes[l.0 + 8..l.0 + 12].copy_from_slice(&(0xD280_0100u32 | reg).to_le_bytes()); }
    }
    for p in layout.pointers {
        let target_addr = IMAGE_BASE + (layout.cave_offset + LITERAL_OFFSETS[p.1 as usize]) as u64;
        bytes[p.0..p.0 + 8].copy_from_slice(&target_addr.to_le_bytes());
    }
    bytes[layout.cap_offset + 20..layout.cap_offset + 24].copy_from_slice(&ARM64_NOP);
    Ok(())
}

// ---------- Embedded Renderer ZIP Patcher ----------

pub(crate) fn patch_renderer_source(source: &str) -> Result<String, String> {
    let count = RENDERER_ROLE_FILTER_RE.find_iter(source).count();
    if count != 1 { return Err(format!("Unsupported runtime: expected 1 Orchestrator role filter match, found {count}")); }
    let mut patched = RENDERER_ROLE_FILTER_RE
        .replace(source, r#"(($0||f.modelId.startsWith("ecpa-ext-"))&&!f.modelId.startsWith("ecpa-ext--exec-"))"#)
        .into_owned();

    // Prevent hidden executor context companions from overwriting regular picker entries in sort index.
    if RENDERER_SORT_LABEL_RE.find_iter(&patched).count() == 1 {
        patched = RENDERER_SORT_LABEL_RE
            .replace(
                &patched,
                r#"a.forEach(d=>{var f=$1(d);f&&!f.modelId?.startsWith("ecpa-ext--exec-")&&c.set(d.label,f)});return b.map("#,
            )
            .into_owned();
    }

    // Map Orchestrator executor selections to their dedicated execution-context companion slot when present.
    if RENDERER_EXEC_RESOLVE_RE.find_iter(&patched).count() == 1 {
        let mut mapped = false;
        let next = RENDERER_EXEC_RESOLVE_RE.replace(&patched, |caps: &Captures<'_>| {
            let (e1, e2, e3, unspec) = (&caps["e1"], &caps["e2"], &caps["e3"], &caps["unspec"]);
            if e1 == e2 && e1 == e3 {
                mapped = true;
                format!(
                    "else x={e1}(n,y),x={{planner:x!=={unspec}?x:{e1}(p,y),executor:ecpaMapExecutor({e1}(q,z),r),defaultPlanner:A,defaultExecutor:ecpaMapExecutor(B,r)}}"
                )
            } else {
                caps[0].to_string()
            }
        });
        if mapped {
            patched = format!("{ECPA_MAP_EXECUTOR_HELPER}\n{next}");
        }
    }

    if RENDERER_EXEC_RESOLVE_243_RE.find_iter(&patched).count() == 1 {
        let next = RENDERER_EXEC_RESOLVE_243_RE.replace(&patched, |caps: &Captures<'_>| {
            if caps["filter"] == caps["exec_filter"] && caps["e1"] == caps["e2"] && caps["e1"] == caps["e3"] {
                format!("{}ecpaMapExecutor({}(q,C),t),defaultPlanner:z,defaultExecutor:ecpaMapExecutor(B,t)}}", &caps[1], &caps["e3"])
            } else {
                caps[0].to_string()
            }
        });
        if next != patched {
            patched = format!("{ECPA_MAP_EXECUTOR_HELPER}\n{next}");
        }
    }

    // Default context & quota usage indicator to enabled when unset, and enable hover preview.
    if RENDERER_CTX_INDICATOR_RE.find_iter(&patched).count() == 1 {
        patched = RENDERER_CTX_INDICATOR_RE
            .replace(&patched, r#"${pre}(${expr}??"true")==="true""#)
            .into_owned();
    }
    if patched.contains(r#""data-testid":"context-usage-indicator""#)
        && RENDERER_CTX_HOVER_RE.find_iter(&patched).count() == 1
    {
        patched = RENDERER_CTX_HOVER_RE
            .replace(&patched, r#"{asChild:!0,openOnHover:!0,delay:250,closeDelay:150}${tail}"#)
            .into_owned();
    }

    Ok(patched)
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MacArch { Arm64, X64 }

pub(crate) fn detect_macos_arch(binary_path: &Path) -> Result<MacArch, String> {
    let mut header = [0u8; 8];
    let mut f = std::fs::File::open(binary_path).path_ctx("open Mach-O binary", binary_path)?;
    f.read_exact(&mut header).path_ctx("read Mach-O header", binary_path)?;
    if header == ARM64_MACHO_MAGIC { Ok(MacArch::Arm64) }
    else if header == X64_MACHO_MAGIC { Ok(MacArch::X64) }
    else { Err(format!("Unsupported Mach-O architecture in {}", binary_path.display())) }
}

pub(crate) fn patch_language_server(binary_path: &Path, version: &str, is_windows: bool) -> Result<BinaryPatchReport, String> {
    let mut bytes = std::fs::read(binary_path).path_ctx("read language_server", binary_path)?;
    if is_windows {
        let layout = match version {
            "2.35.1" | "2.35.2" => &WINDOWS_X64_2_35,
            "2.36.0" => &WINDOWS_X64_2_36,
            "2.37.0" => &WINDOWS_X64_2_37,
            "2.38.0" => &WINDOWS_X64_2_38,
            "2.39.0" => &WINDOWS_X64_2_39,
            "2.41.1" => &WINDOWS_X64_2_41_1,
            "2.43.0" | "2.43.1" => &WINDOWS_X64_2_43,
            other => return Err(format!("Unsupported Windows x64 language server version: {other}")),
        };
        let mut pe = Pe64Image::parse(bytes)?;
        patch_x64_login_image(&mut pe, layout)?;
        patch_x64_cap_image(&mut pe, layout.cap_seq_rva, layout.cap_rva)?;
        pe.strip_pe_signature()?;
        bytes = pe.into_bytes();
    } else if bytes.get(0..8) == Some(&X64_MACHO_MAGIC) {
        let layout = match version {
            "2.36.0" => &MACOS_X64_2_36,
            "2.37.0" => &MACOS_X64_2_37,
            "2.38.0" => &MACOS_X64_2_38,
            "2.39.0" => &MACOS_X64_2_39,
            "2.43.0" | "2.43.1" => &MACOS_X64_2_43,
            other => return Err(format!("Unsupported macOS x64 language server version: {other}")),
        };
        let mut macho = MachOX64Image::parse(bytes)?;
        if matches!(version, "2.43.0" | "2.43.1") {
            macho.validate_unwind_padding_243()?;
        }
        patch_x64_login_image(&mut macho, layout)?;
        patch_x64_cap_image(&mut macho, layout.cap_seq_rva, layout.cap_rva)?;
        bytes = macho.into_bytes();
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

    #[test]
    fn arm64_loads_reference_the_expected_storage_names() {
        for layout in [&MACOS_2_42, &MACOS_2_43] {
            for &MacLoad(offset, original, register, literal, _) in layout.loads {
                let target = layout.natives[literal as usize];
                let encoded = encode_arm64_adrp_add(offset, target, register).unwrap();
                assert_eq!(encoded, original[..8], "unexpected target at {offset:#x}");
            }
        }
    }

    #[test]
    fn arm64_243_rejects_old_storage_and_patches_verified_image() {
        let layout = &MACOS_2_43;
        let mut bytes = vec![0; 0x928e000];
        bytes[..8].copy_from_slice(&ARM64_MACHO_MAGIC);
        assert_eq!(patch_macos_arm64_bytes(&mut bytes, "2.43.1").unwrap_err(),
            "Unexpected native credential storage name");
        for (offset, name) in layout.natives.into_iter().zip(NATIVE_LITERALS) {
            bytes[offset..offset + name.len()].copy_from_slice(name);
        }
        for load in layout.loads {
            bytes[load.0..load.0 + 12].copy_from_slice(&load.1);
        }
        for &MacPtr(offset, literal) in layout.pointers {
            let idx = literal as usize;
            bytes[offset..offset + 8].copy_from_slice(&(IMAGE_BASE + layout.natives[idx] as u64).to_le_bytes());
            bytes[offset + 8..offset + 16].copy_from_slice(&(NATIVE_LITERALS[idx].len() as u64).to_le_bytes());
        }
        bytes[0x1646680..0x1646698].copy_from_slice(&MACOS_CAP_CODE);
        patch_macos_arm64_bytes(&mut bytes, "2.43.1").unwrap();
        assert_eq!(&bytes[0x9279200..0x9279200 + STORAGE_LITERALS.len()], STORAGE_LITERALS);
        assert_eq!(u64_le(&bytes, 0x928df30), IMAGE_BASE + 0x9279200 + 21);
        assert_eq!(u64_le(&bytes, 0x928df40), IMAGE_BASE + 0x9279200 + 41);
        assert_eq!(bytes[0x1646694..0x1646698], ARM64_NOP);
    }

    #[test]
    fn x64_243_loads_reference_the_expected_storage_names() {
        for layout in [&WINDOWS_X64_2_43, &MACOS_X64_2_43] {
            assert_eq!(layout.loads.len(), 12);
            for load in layout.loads {
                let disp = i32::from_le_bytes(load.1[3..].try_into().unwrap());
                let target = i64::from(load.0) + 7 + i64::from(disp);
                assert_eq!(target, i64::from(layout.originals[load.2 as usize]), "{}", load.3);
            }
            assert_eq!(layout.cap_rva, layout.cap_seq_rva + 15);
        }
    }

    #[test]
    fn intel_243_maps_data_const_and_validates_unwind_padding() {
        let mut bytes = vec![0; 0x9cac000];
        bytes[..8].copy_from_slice(&X64_MACHO_MAGIC);
        bytes[16..20].copy_from_slice(&2u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&144u32.to_le_bytes());
        for (off, name, rva, file, size) in [
            (32, "__TEXT", 0, 0u64, 0x9caa000u64),
            (104, "__DATA_CONST", 0x9cba000, 0x9caa000, 0x2000),
        ] {
            bytes[off..off + 4].copy_from_slice(&0x19u32.to_le_bytes());
            bytes[off + 4..off + 8].copy_from_slice(&72u32.to_le_bytes());
            bytes[off + 8..off + 8 + name.len()].copy_from_slice(name.as_bytes());
            for (i, value) in [IMAGE_BASE + rva, size, file, size].into_iter().enumerate() {
                let field = off + 24 + i * 8;
                bytes[field..field + 8].copy_from_slice(&value.to_le_bytes());
            }
        }
        let mut image = MachOX64Image::parse(bytes).unwrap();
        assert!(image.validate_unwind_padding_243().is_err());
        for (offset, words) in [
            (0x9c9efc4, &[1u32, 28, 18, 100, 1, 104, 8][..]),
            (0x9c9f074, &[0x49abab0, 0x9dd8, 0x3470, 0x4a0954c, 0, 0x3dd8]),
            (0x9ca8d9c, &[3, 0x0322000c, 3220]),
        ] {
            for (i, word) in words.iter().enumerate() {
                image.write_rva(offset + i as u32 * 4, &word.to_le_bytes()).unwrap();
            }
        }
        image.validate_unwind_padding_243().unwrap();
        image.write_rva(0x9cbae10, &[42; 8]).unwrap();
        assert_eq!(&image.bytes[0x9caae10..0x9caae18], &[42; 8]);
        assert!(image.read_rva(0x9ca9fff, 2).is_err());
        assert!(image.write_rva(0x9cbbfff, &[0; 2]).is_err());
        image.bytes[104 + 24..104 + 32].copy_from_slice(&IMAGE_BASE.to_le_bytes());
        assert!(MachOX64Image::parse(image.bytes).is_err());
    }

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
        buf[opt + 24..opt + 32].copy_from_slice(&0x1_4000_0000u64.to_le_bytes());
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
    fn synthetic_pe64_patches_login_pointers_cap_and_strips_signature() {
        let mut buf = build_synthetic_pe64(0x10000, true);
        let original_len = 0x10000;
        let image_base = 0x1_4000_0000u64;
        let (orig_acc, orig_fb, orig_pl, orig_byok, orig_uni) = (0x4000u32, 0x4020u32, 0x4040u32, 0x4060u32, 0x4080u32);
        buf[orig_acc as usize..orig_acc as usize + 11].copy_from_slice(b"antigravity");
        buf[orig_fb as usize..orig_fb as usize + 7].copy_from_slice(b".gemini");
        buf[orig_pl as usize..orig_pl as usize + 19].copy_from_slice(b"antigravity.plugins");
        buf[orig_byok as usize..orig_byok as usize + 16].copy_from_slice(b"antigravity.byok");
        buf[orig_uni as usize..orig_uni as usize + 19].copy_from_slice(b"antigravity-unified");

        let lea_rva = 0x2000u32;
        let disp = (orig_uni as i32 - (lea_rva as i32 + 7)).to_le_bytes();
        let lea_bytes: [u8; 7] = [0x48, 0x8d, 0x15, disp[0], disp[1], disp[2], disp[3]];
        buf[lea_rva as usize..lea_rva as usize + 7].copy_from_slice(&lea_bytes);

        let ptr_rva = 0x5000usize;
        buf[ptr_rva..ptr_rva + 8].copy_from_slice(&(image_base + u64::from(orig_byok)).to_le_bytes());
        buf[ptr_rva + 8..ptr_rva + 16].copy_from_slice(&16u64.to_le_bytes());

        let len_rva = 0x2100u32;
        buf[len_rva as usize..len_rva as usize + LEN_9_50.len()].copy_from_slice(&LEN_9_50);

        let seq_rva = 0x3000u32;
        buf[seq_rva as usize..seq_rva as usize + WINDOWS_CAP_SEQUENCE.len()].copy_from_slice(&WINDOWS_CAP_SEQUENCE);

        let mut pe = Pe64Image::parse(buf).unwrap();
        let loads: &'static [X64Lea] = Box::leak(vec![X64Lea(lea_rva, lea_bytes, Lit::Uni, "test.fn")].into_boxed_slice());
        let lengths: &'static [X64Len] = Box::leak(vec![X64Len(len_rva, &LEN_9_50, 5, "test.len")].into_boxed_slice());
        let ptrs: &'static [X64Ptr] = Box::leak(vec![X64Ptr(ptr_rva as u32, Lit::Byok, "test.ptr")].into_boxed_slice());
        let layout = X64Layout {
            cave_rva: 0x400,
            lit_count: 5,
            originals: [orig_acc, orig_fb, orig_pl, orig_byok, orig_uni],
            cap_seq_rva: seq_rva,
            cap_rva: seq_rva + 0x0f,
            loads,
            length_loads: lengths,
            pointers: ptrs,
        };
        patch_x64_login_image(&mut pe, &layout).unwrap();
        patch_x64_cap_image(&mut pe, layout.cap_seq_rva, layout.cap_rva).unwrap();
        pe.strip_pe_signature().unwrap();

        let patched = pe.into_bytes();
        assert_eq!(patched.len(), original_len);
        assert_eq!(&patched[0x400..0x400 + STORAGE_LITERALS.len()], STORAGE_LITERALS);
        let new_disp = i32::from_le_bytes(patched[lea_rva as usize + 3..lea_rva as usize + 7].try_into().unwrap());
        assert_eq!((lea_rva as i64 + 7 + i64::from(new_disp)) as u32, 0x400 + 58);
        assert_eq!(u64_le(&patched, ptr_rva), image_base + 0x400 + 41);
        assert_eq!(&patched[len_rva as usize + 5..len_rva as usize + 9], &8u32.to_le_bytes());
        assert_eq!(&patched[seq_rva as usize + 0x0f..seq_rva as usize + 0x12], &X64_CAP_REPLACEMENT);
    }

    #[test]
    fn renderer_243_maps_execution_models_using_the_full_list() {
        let source = r#"d.has(f.modelId.replace(re,""));let A=pick(t,"orchestrator",u),C=pick(t,"executor",u),z=first(A),B=first(C);if(n==="default")var y={planner:J.Model.UNSPECIFIED,executor:J.Model.UNSPECIFIED,defaultPlanner:z,defaultExecutor:B};else y=resolve(n,A),y={planner:y!==J.Model.UNSPECIFIED?y:resolve(p,A),executor:resolve(q,C),defaultPlanner:z,defaultExecutor:B}"#;
        let patched = patch_renderer_source(source).unwrap();
        assert_eq!(patched.matches("function ecpaMapExecutor").count(), 1);
        assert!(patched.contains("executor:ecpaMapExecutor(resolve(q,C),t),defaultPlanner:z,defaultExecutor:ecpaMapExecutor(B,t)"));
        let other = source.replace("C=pick(t,", "C=pick(other,");
        assert!(!patch_renderer_source(&other).unwrap().contains("ecpaMapExecutor"));
    }

    #[test]
    fn embedded_renderer_zip_patch_updates_js_crc_and_sizes() {
        let padding = "/* filler filler filler filler filler filler filler filler */".repeat(40);
        let js = format!(
            "{padding}\nfunction sort(a,b,c){{a.forEach(d=>{{var f=resolve(d);f&&c.set(d.label,f)}});return b.map(x=>x)}}\nfunction filter(d,f){{return d.has(f.modelId.replace(r1,\"\"));}}\nfunction resolveRole(){{if(n===\"default\")var x=0;else x=el(n,y),x={{planner:x!==H.Model.UNSPECIFIED?x:el(p,y),executor:el(q,z),defaultPlanner:A,defaultExecutor:B}}}}\nconst ind=cfg?.get(\"contextUsageIndicatorEnabled\")===\"true\";\nconst tip=R.createElement(P,{{asChild:!0}},R.createElement(B,{{\"data-testid\":\"context-usage-indicator\"}}));\n"
        );
        let mut binary = vec![0x90u8; 256];
        binary.extend_from_slice(&build_synthetic_embedded_zip(&js));
        binary.extend_from_slice(b"PK\x05\x06");
        binary.extend_from_slice(&[0xCCu8; 128]);

        let patched = patch_embedded_renderer_bytes(&mut binary).unwrap();
        assert!(patched.contains(r#"((d.has(f.modelId.replace(r1,""))||f.modelId.startsWith("ecpa-ext-"))&&!f.modelId.startsWith("ecpa-ext--exec-"))"#));
        assert!(patched.contains(r#"!f.modelId?.startsWith("ecpa-ext--exec-")&&c.set(d.label,f)"#));
        assert!(patched.contains("ecpaMapExecutor(el(q,z),r)"));
        assert!(patched.contains(r#"(cfg?.get("contextUsageIndicatorEnabled")??"true")==="true""#));
        assert!(patched.contains("openOnHover:!0,delay:250,closeDelay:150"));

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
