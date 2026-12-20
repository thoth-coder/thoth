//! Reading a compiled file: what it is, what is in it, and the bytes.
//!
//! `read_file` stops being useful on a binary at its first null byte, and the
//! only other route was the shell with `strings` on it, which may not be
//! installed and whose output the model then cannot filter. These three answer
//! the questions the first ten minutes of reverse engineering are made of,
//! with no external program and no dependency: a hash and a header, the string
//! table with offsets, and a hex dump of a range.
//!
//! The header work is deliberately shallow. It reports what is in the file —
//! format, word size, endianness, sections, the mitigation flags a loader
//! would read — and does not try to be a disassembler. Anything past that
//! (`objdump -d`, a debugger) is the shell's job, and the focus rules say so.

use crate::tools::fs;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// Refuse to slurp a bigger file than this. A binary that is bigger is still
/// readable, by `hexdump` with an offset, which is why this is a refusal and
/// not a truncation: half a header is worse than an error that says so.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
pub struct PathArgs {
    pub path: String,
}

fn load(a: &PathArgs) -> Result<(std::path::PathBuf, Vec<u8>)> {
    let path = fs::resolve(&a.path);
    let meta = std::fs::metadata(&path).with_context(|| {
        format!(
            "cannot find {}. Paths are relative to the working directory",
            path.display()
        )
    })?;
    if meta.is_dir() {
        bail!("{} is a directory", path.display());
    }
    if meta.len() > MAX_BYTES {
        bail!(
            "{} is {} MB. Use hexdump with an offset and a length to read a range",
            path.display(),
            meta.len() / 1_048_576
        );
    }
    let bytes = std::fs::read(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok((path, bytes))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u16_be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// A name out of a fixed-width, NUL-padded field. Bytes are read as latin-1
/// so nothing is lost to a decode error.
fn field(b: &[u8], at: usize, len: usize) -> String {
    let raw = b.get(at..at + len).unwrap_or(&[]);
    let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
    raw[..end].iter().map(|&c| c as char).collect()
}

pub fn info(a: PathArgs) -> Result<String> {
    let (path, b) = load(&a)?;
    let sha = Sha256::digest(&b);
    let mut out = format!(
        "{}\nsha256: {sha:x}\nsize: {} bytes\n",
        path.display(),
        b.len()
    );
    let magic = b.get(..4).unwrap_or(&[]);
    let body = match magic {
        [0x7f, b'E', b'L', b'F'] => elf(&b),
        [b'M', b'Z', ..] => pe(&b),
        [0xfe, 0xed, 0xfa, 0xce] | [0xce, 0xfa, 0xed, 0xfe] => macho(&b),
        [b'P', b'K', 0x03, 0x04] => Ok("ZIP container (a jar, an apk, a docx, or a zip)\n".into()),
        [..] if b.starts_with(b"%PDF") => Ok("PDF document\n".into()),
        [..] if b.starts_with(b"\xca\xfe\xba\xbe") => {
            Ok("Mach-O universal binary (thin it with `lipo -thin`)\n".into())
        }
        _ => Ok(format!(
            "not a known executable format. First bytes: {}\n",
            hex(&b[..b.len().min(32)])
        )),
    };
    out.push_str(&body?);
    if looks_textual(&b) {
        out.push_str("\nthis looks like text: read_file is the better tool\n");
    }
    Ok(out)
}

fn elf(b: &[u8]) -> Result<String> {
    let class = match b.get(4) {
        Some(1) => 32,
        Some(2) => 64,
        _ => bail!("ELF with a class this does not know"),
    };
    let le = b.get(5) != Some(&2);
    let w = |at: usize| if le { u16_at(b, at) } else { u16_be(b, at) };
    let ty = w(16).unwrap_or(0);
    let machine = w(18).unwrap_or(0);
    let (shoff, shentsize, shnum) = if class == 64 {
        (u64_at(b, 0x28), w(0x3a), w(0x3c))
    } else {
        (u32_at(b, 0x20).map(u64::from), w(0x2e), w(0x30))
    };
    let entry = if class == 64 {
        u64_at(b, 0x18)
    } else {
        u32_at(b, 0x18).map(u64::from)
    };
    let mut out = format!(
        "format: ELF{class} ({})\ntype: {}\nmachine: {}\nentry: {}\n",
        if le { "little endian" } else { "big endian" },
        match ty {
            1 => "REL (object file)",
            2 => "EXEC (fixed load address)",
            3 => "DYN (PIC, usually a shared object or PIE)",
            4 => "CORE (a memory dump)",
            _ => "other",
        },
        match machine {
            3 => "x86",
            62 => "x86-64",
            40 => "ARM",
            183 => "AArch64",
            8 => "MIPS",
            22 => "S/390",
            243 => "RISC-V",
            _ => "other",
        },
        entry
            .map(|e| format!("0x{e:x}"))
            .unwrap_or_else(|| "?".into()),
    );
    let (Some(shoff), Some(num)) = (shoff, shnum.filter(|&n| n > 0 && n < 512)) else {
        out.push_str("sections: (none: stripped or truncated header)\n");
        return Ok(out);
    };
    let size = shentsize.unwrap_or(if class == 64 { 64 } else { 40 }) as usize;
    // names live in the section the header points at, not at the start of the
    // file, and the offset into it comes out of the file so it is bounded
    let strtab = w(if class == 64 { 0x3e } else { 0x32 })
        .map(|idx| shoff as usize + idx as usize * size)
        .and_then(|at| {
            if class == 64 {
                u64_at(b, at + 0x18)
            } else {
                u32_at(b, at + 0x10).map(u64::from)
            }
        })
        .unwrap_or(0) as usize;
    let mut packed = false;
    out.push_str("\nsections (name vaddr size flags):\n");
    for i in 0..num as usize {
        let at = shoff as usize + i * size;
        let Some(name_at) = u32_at(b, at) else {
            break;
        };
        let name = name_from_table(b, strtab + name_at as usize);
        let addr = if class == 64 {
            u64_at(b, at + 0x10)
        } else {
            u32_at(b, at + 0x0c).map(u64::from)
        };
        let len = if class == 64 {
            u64_at(b, at + 0x20)
        } else {
            u32_at(b, at + 0x14).map(u64::from)
        };
        let flags = if class == 64 {
            u64_at(b, at + 0x08)
        } else {
            u32_at(b, at + 0x08).map(u64::from)
        }
        .unwrap_or(0);
        if name == "UPX0" || name == "UPX1" {
            packed = true;
        }
        let perms = format!(
            "{}{}{}",
            if flags & 0x4 != 0 { "X" } else { "-" },
            if flags & 0x2 != 0 { "W" } else { "-" },
            if flags & 0x1 != 0 {
                "A"
            } else if flags & 0x10 != 0 {
                "L"
            } else {
                "-"
            },
        );
        out.push_str(&format!(
            "  {:16} 0x{:08x} {:>10} {perms}{}\n",
            if name.is_empty() { "(null)" } else { &name },
            addr.unwrap_or(0),
            len.unwrap_or(0),
            if flags & 0x2 != 0 && flags & 0x4 != 0 {
                "  W+X"
            } else {
                ""
            },
        ));
    }
    if packed {
        out.push_str(
            "\npacked with UPX: unpack first (`upx -d`) or the sections are meaningless\n",
        );
    }
    Ok(out)
}

/// A section name through its table's string table. Bounded, because the
/// offset comes out of the file and an unchecked one runs off the end.
fn name_from_table(b: &[u8], at: usize) -> String {
    let raw = b.get(at..).unwrap_or(&[]);
    let end = raw.iter().take(64).position(|&c| c == 0).unwrap_or(0);
    raw[..end.min(raw.len())]
        .iter()
        .map(|&c| {
            if (0x20..0x7f).contains(&c) {
                c as char
            } else {
                '?'
            }
        })
        .collect()
}

fn pe(b: &[u8]) -> Result<String> {
    let pe_at = u32_at(b, 0x3c)
        .map(|v| v as usize)
        .filter(|&at| b.get(at..at + 4) == Some(b"PE\0\0"))
        .context("MZ header but no PE header the loader would find")?;
    let machine = u16_at(b, pe_at + 4).unwrap_or(0);
    let sections = u16_at(b, pe_at + 6).unwrap_or(0);
    let kind = u16_at(b, pe_at + 0x14).unwrap_or(0);
    let opt = pe_at + 24;
    let magic = u16_at(b, opt).unwrap_or(0);
    let (dll_chars, image_base) = match magic {
        0x20b => (u16_at(b, opt + 70).unwrap_or(0), u64_at(b, opt + 24)),
        0x10b => (
            u16_at(b, opt + 70).unwrap_or(0),
            u32_at(b, opt + 28).map(u64::from),
        ),
        _ => bail!("PE with an optional header magic this does not know: {magic:#x}"),
    };
    let characteristics = u16_at(b, pe_at + 0x16).unwrap_or(0);
    let opt_size = u16_at(b, pe_at + 20).unwrap_or(0);
    let mut guard = Vec::new();
    for (bit, name) in [
        (0x0040, "ASLR (DYNAMICBASE)"),
        (0x0100, "DEP/NX"),
        (0x4000, "CFG"),
        (0x0400, "no SEH"),
        // 0x20 is HIGH_ENTROPY_VA; 0x80 is FORCE_INTEGRITY and used to be
        // reported as the ASLR bit
        (0x0020, "HIGHENTROPYVA"),
        (0x0080, "FORCE_INTEGRITY"),
        (0x8000, "TERMINAL_SERVER_AWARE"),
    ] {
        guard.push(if dll_chars & bit != 0 {
            format!("{name}: on")
        } else {
            format!("{name}: OFF")
        });
    }
    let entry = u32_at(b, opt + 16).unwrap_or(0);
    let image_size = u32_at(b, opt + 56).unwrap_or(0);
    let subsystem = u16_at(b, opt + 68).unwrap_or(0);
    let mut out = format!(
        "format: PE{} (Windows)\nmachine: {}\ntype: {}\nimage base: {}\nentry rva: {entry:#x}\n\
         image size: 0x{image_size:x}\nsubsystem: {}\n{}\n",
        if magic == 0x20b { "32+" } else { "32" },
        match machine {
            0x8664 => "x86-64",
            0x14c => "x86",
            0xaa64 => "AArch64",
            0x1c0 => "ARM",
            _ => "other",
        },
        match kind {
            2 => "EXE",
            3 => "DLL",
            1 => "object",
            _ => "other",
        },
        image_base
            .map(|v| format!("0x{v:x}"))
            .unwrap_or_else(|| "?".into()),
        match subsystem {
            1 => "native",
            2 => "GUI",
            3 => "console",
            _ => "other",
        },
        guard.join(", "),
    );
    if characteristics & 0x2000 != 0 {
        out.push_str("writable and executable image\n");
    }
    // the section table sits after the optional header, whose real length is a
    // header field: the fixed 112/96 is only every field *except* the data
    // directories, and a 16-directory PE is longer than that
    let table = opt + opt_size as usize;
    out.push_str("\nsections (name vaddr size flags):\n");
    for i in 0..sections.min(96) as usize {
        let at = table + i * 40;
        let Some(addr) = u32_at(b, at + 12) else {
            break;
        };
        // VirtualSize is the memory size, SizeOfRawData the file size: both
        // are shown, because a packer is exactly where they disagree
        let vsize = u32_at(b, at + 8).unwrap_or(0);
        let len = u32_at(b, at + 16).unwrap_or(0);
        let flags = u32_at(b, at + 36).unwrap_or(0);
        let perms = format!(
            "{}{}{}",
            if flags & 0x2000_0000 != 0 { "X" } else { "-" },
            if flags & 0x8000_0000 != 0 { "W" } else { "-" },
            if flags & 0x4000_0000 != 0 { "R" } else { "-" },
        );
        out.push_str(&format!(
            "  {:10} 0x{addr:08x} vsize {vsize:>8} raw {len:>8} {perms}\n",
            field(b, at, 8),
        ));
    }
    Ok(out)
}

fn macho(b: &[u8]) -> Result<String> {
    let le = b.first() == Some(&0xce);
    let n = |at: usize| {
        if le {
            u32_at(b, at)
        } else {
            u32_at(b, at).map(u32::swap_bytes)
        }
    };
    let cputype = n(4).unwrap_or(0);
    let filetype = n(12).unwrap_or(0);
    let mut out = format!(
        "format: Mach-O ({})\ncputype: {:#x}\ntype: {}\n",
        if le { "little endian" } else { "big endian" },
        cputype,
        match filetype {
            2 => "MH_EXECUTE",
            6 => "MH_DYLIB",
            1 => "MH_OBJECT",
            8 => "MH_BUNDLE",
            _ => "other",
        },
    );
    if n(24).unwrap_or(0) & 0x0020_0000 != 0 {
        out.push_str("no PIE flag: loads at a fixed address\n");
    }
    let ncmds = n(16).unwrap_or(0);
    let mut at = 32;
    let mut count = 0;
    out.push_str("\nsegments:\n");
    while count < ncmds.min(512) {
        let Some(cmd) = n(at) else { break };
        let Some(size) = n(at + 4) else { break };
        // LC_SEGMENT / LC_SEGMENT_64
        if cmd == 0x1 || cmd == 0x19 {
            let segname = field(b, at + 8, 16);
            let perms = n(at + if cmd == 0x19 { 68 } else { 56 }).unwrap_or(0);
            out.push_str(&format!(
                "  {:16} {}{}{}\n",
                segname,
                if perms & 1 != 0 { "R" } else { "-" },
                if perms & 2 != 0 { "W" } else { "-" },
                if perms & 4 != 0 { "X" } else { "-" },
            ));
        }
        if size < 8 {
            break;
        }
        at += size as usize;
        count += 1;
    }
    Ok(out)
}

fn looks_textual(b: &[u8]) -> bool {
    let sample = &b[..b.len().min(4096)];
    if sample.is_empty() {
        return false;
    }
    let ok = sample
        .iter()
        .filter(|c| **c == b'\n' || **c == b'\r' || **c == b'\t' || (0x20..0x7f).contains(*c))
        .count();
    ok * 100 / sample.len() > 95
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|c| format!("{c:02x}")).collect()
}

#[derive(Deserialize)]
pub struct StringsArgs {
    pub path: String,
    /// Default 4. Shorter runs are mostly noise.
    pub min_len: Option<usize>,
    /// Only runs containing this text (case-insensitive).
    pub contains: Option<String>,
}

/// Runs of printable bytes with their offsets. Bounded by `cap`, and it says
/// how much it left out rather than stopping silently.
pub fn strings(a: StringsArgs, cap: usize) -> Result<String> {
    let (path, b) = load(&PathArgs { path: a.path })?;
    let min = a.min_len.unwrap_or(4).clamp(1, 256);
    let needle = a.contains.as_ref().map(|s| s.to_ascii_lowercase());
    let mut out = format!("{}\n", path.display());
    let mut run = Vec::new();
    let mut run_at = 0usize;
    let mut shown = 0usize;
    let mut found = 0usize;
    let mut flush = |run: &mut Vec<u8>, at: usize, out: &mut String, found: &mut usize| {
        if run.len() < min {
            run.clear();
            return;
        }
        let s: String = run.iter().map(|&c| c as char).collect();
        *found += 1;
        let keep = needle
            .as_ref()
            .is_none_or(|n| s.to_ascii_lowercase().contains(n));
        if keep && out.len() < cap {
            out.push_str(&format!("{at:#010x}  {s}\n"));
            shown += 1;
        }
        run.clear();
    };
    for (i, &c) in b.iter().enumerate() {
        if (0x20..0x7f).contains(&c) || c == b'\t' {
            if run.is_empty() {
                run_at = i;
            }
            run.push(c);
        } else {
            flush(&mut run, run_at, &mut out, &mut found);
        }
    }
    flush(&mut run, run_at, &mut out, &mut found);
    if shown == 0 {
        out.push_str(&format!("no runs of {min}+ printable bytes\n"));
    } else if out.len() >= cap {
        out.push_str(&format!(
            "(stopped at the budget after {shown} of {found} runs. Filter with `contains`, or \
             read a range with hexdump)\n"
        ));
    } else {
        out.push_str(&format!("({found} runs of {min}+ printable bytes)\n"));
    }
    Ok(out)
}

#[derive(Deserialize)]
pub struct HexdumpArgs {
    pub path: String,
    /// Byte offset, default 0. Decimal or 0x-prefixed.
    pub offset: Option<String>,
    /// Default 512, at most 8192.
    pub length: Option<usize>,
}

fn number(s: &str) -> Result<usize> {
    let s = s.trim();
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => usize::from_str_radix(h, 16).with_context(|| format!("not a number: {s}")),
        None => s.parse().with_context(|| format!("not a number: {s}")),
    }
}

/// offset hex ascii, the `hexdump -C` shape everyone reads.
pub fn hexdump(a: HexdumpArgs) -> Result<String> {
    let (path, b) = load(&PathArgs { path: a.path })?;
    let start = match &a.offset {
        Some(o) => number(o)?,
        None => 0,
    };
    if start >= b.len() {
        bail!(
            "{} is {} bytes; offset {start} is past the end",
            path.display(),
            b.len()
        );
    }
    let len = a.length.unwrap_or(512).clamp(1, 8192);
    let slice = &b[start..(start + len).min(b.len())];
    let mut out = format!("{} at {start:#x}\n", path.display());
    for (row, chunk) in slice.chunks(16).enumerate() {
        let at = start + row * 16;
        let mut hexpart = String::new();
        let mut ascii = String::new();
        for (i, &c) in chunk.iter().enumerate() {
            if i == 8 {
                hexpart.push(' ');
            }
            hexpart.push_str(&format!("{c:02x} "));
            ascii.push(if (0x20..0x7f).contains(&c) {
                c as char
            } else {
                '.'
            });
        }
        out.push_str(&format!("{at:08x}  {hexpart:<49} |{ascii}|\n"));
    }
    if start + len < b.len() {
        out.push_str(&format!("(next at offset {:#x})\n", start + len));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal but real ELF64 header, section header and string table, so
    /// the parser is exercised against the shape a linker writes and not
    /// against a description of it.
    fn tiny_elf() -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2; // 64-bit
        b[5] = 1; // little endian
        b[6] = 1; // version
        b[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN: PIE
        b[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86-64
        b[0x18..0x20].copy_from_slice(&0x1040u64.to_le_bytes()); // entry
        // section header table at 0x300, two entries of 64 bytes: a null one
        // and one holding the names. The header points the names at index 1
        b[0x28..0x30].copy_from_slice(&0x300u64.to_le_bytes());
        b[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
        b[0x3c..0x3e].copy_from_slice(&2u16.to_le_bytes());
        b[0x3e..0x40].copy_from_slice(&1u16.to_le_bytes());
        // string table at 0x200, named "UPX0" by the entry at index 1, which
        // is what the packed warning looks at
        b[0x200..0x205].copy_from_slice(b"\0UPX0");
        // entry 1 (at 0x340): name=1 ("UPX0"), flags AX, addr 0x2000, offset
        // 0x200, size 0x10. Entry 0 stays the all-zero null entry
        b[0x340..0x344].copy_from_slice(&1u32.to_le_bytes());
        b[0x348..0x350].copy_from_slice(&6u64.to_le_bytes());
        b[0x350..0x358].copy_from_slice(&0x2000u64.to_le_bytes());
        b[0x358..0x360].copy_from_slice(&0x200u64.to_le_bytes());
        b[0x360..0x368].copy_from_slice(&0x10u64.to_le_bytes());
        b
    }

    /// A PE with the real header layout, which is the shape the first version
    /// of this got wrong: the section table sits after
    /// `SizeOfOptionalHeader`, not at a fixed offset, and `DllCharacteristics`
    /// is at 0x46 of the optional header.
    fn tiny_pe() -> Vec<u8> {
        let mut b = vec![0u8; 0x400];
        b[..2].copy_from_slice(b"MZ");
        let pe = 0x80usize;
        b[0x3c..0x40].copy_from_slice(&(pe as u32).to_le_bytes());
        b[pe..pe + 4].copy_from_slice(b"PE\0\0");
        b[pe + 4..pe + 6].copy_from_slice(&0x8664u16.to_le_bytes()); // x86-64
        b[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // one section
        b[pe + 0x14..pe + 0x16].copy_from_slice(&0xF0u16.to_le_bytes());
        b[pe + 0x16..pe + 0x18].copy_from_slice(&0x0022u16.to_le_bytes());
        let opt = pe + 24;
        b[opt..opt + 2].copy_from_slice(&0x20bu16.to_le_bytes()); // PE32+
        b[opt + 16..opt + 20].copy_from_slice(&0x1040u32.to_le_bytes()); // entry
        b[opt + 24..opt + 32].copy_from_slice(&0x1400_0000u64.to_le_bytes());
        b[opt + 56..opt + 60].copy_from_slice(&0x9000u32.to_le_bytes());
        b[opt + 68..opt + 70].copy_from_slice(&3u16.to_le_bytes()); // console
        // CFG, TERMINAL_SERVER_AWARE, HIGH_ENTROPY_VA, DYNAMICBASE, NX
        b[opt + 70..opt + 72].copy_from_slice(&0xC160u16.to_le_bytes());
        let sect = opt + 0xF0;
        b[sect..sect + 5].copy_from_slice(b".text");
        b[sect + 8..sect + 12].copy_from_slice(&0xE00u32.to_le_bytes()); // vsize
        b[sect + 12..sect + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // rva
        b[sect + 16..sect + 20].copy_from_slice(&0xE00u32.to_le_bytes()); // raw size
        b[sect + 36..sect + 40].copy_from_slice(&0x6000_0020u32.to_le_bytes());
        b
    }

    #[test]
    fn a_pe_is_read_at_the_offsets_a_loader_uses() {
        let path = std::env::temp_dir().join("thoth-tiny-pe");
        std::fs::write(&path, tiny_pe()).unwrap();
        let out = info(PathArgs {
            path: path.display().to_string(),
        })
        .unwrap();
        assert!(out.contains("PE32+"), "{out}");
        assert!(out.contains("x86-64"), "{out}");
        assert!(out.contains("console"), "{out}");
        assert!(out.contains("ASLR (DYNAMICBASE): on"), "{out}");
        assert!(out.contains("CFG: on"), "{out}");
        assert!(out.contains("HIGHENTROPYVA: on"), "{out}");
        assert!(out.contains("DEP/NX: on"), "{out}");
        // the section table was found through SizeOfOptionalHeader
        assert!(out.contains(".text"), "sections missing: {out}");
        assert!(out.contains("vsize"), "{out}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_elf_header_is_read_and_its_warnings_said() {
        let path = std::env::temp_dir().join("thoth-tiny-elf");
        std::fs::write(&path, tiny_elf()).unwrap();
        let p = path.display().to_string();
        let out = info(PathArgs { path: p.clone() }).unwrap();
        assert!(out.contains("ELF64"), "{out}");
        assert!(out.contains("little endian"), "{out}");
        assert!(out.contains("EXEC") || out.contains("DYN"), "{out}");
        assert!(out.contains("x86-64"), "{out}");
        assert!(out.contains("UPX0"), "{out}");
        assert!(out.contains("packed with UPX"), "{out}");
        assert!(out.contains("sha256: "), "{out}");
        // and the same bytes are never reported as text
        assert!(!out.contains("looks like text"), "{out}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_unknown_format_says_what_the_first_bytes_are() {
        let path = std::env::temp_dir().join("thoth-tiny-raw");
        std::fs::write(&path, [0xde, 0xad, 0xbe, 0xef, 0x00]).unwrap();
        let out = info(PathArgs {
            path: path.display().to_string(),
        })
        .unwrap();
        assert!(out.contains("not a known executable format"), "{out}");
        assert!(out.contains("deadbeef"), "{out}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn strings_carry_their_offset_and_can_be_filtered() {
        let path = std::env::temp_dir().join("thoth-tiny-str");
        let mut b = b"\x00\x01secret token here\x00".to_vec();
        b.extend_from_slice(b"\x00noise\x00");
        std::fs::write(&path, &b).unwrap();
        let p = path.display().to_string();
        let all = strings(
            StringsArgs {
                path: p.clone(),
                min_len: None,
                contains: None,
            },
            10_000,
        )
        .unwrap();
        assert!(all.contains("0x00000002  secret token here"), "{all}");
        assert!(all.contains("noise"), "{all}");

        let one = strings(
            StringsArgs {
                path: p.clone(),
                min_len: None,
                contains: Some("TOKEN".into()),
            },
            10_000,
        )
        .unwrap();
        assert!(one.contains("secret token here"), "{one}");
        assert!(!one.contains("noise"), "{one}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_dump_reads_a_range_and_says_where_the_next_one_is() {
        let path = std::env::temp_dir().join("thoth-tiny-hex");
        std::fs::write(&path, (0u8..64).collect::<Vec<_>>()).unwrap();
        let out = hexdump(HexdumpArgs {
            path: path.display().to_string(),
            offset: Some("0x10".into()),
            length: Some(16),
        })
        .unwrap();
        assert!(out.contains("00000010  10 11 12"), "{out}");
        assert!(out.contains("next at offset 0x20"), "{out}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_offset_past_the_end_is_refused_with_the_size() {
        let path = std::env::temp_dir().join("thoth-tiny-end");
        std::fs::write(&path, [1, 2, 3]).unwrap();
        let e = hexdump(HexdumpArgs {
            path: path.display().to_string(),
            offset: Some("9".into()),
            length: None,
        })
        .unwrap_err()
        .to_string();
        assert!(e.contains("3 bytes"), "{e}");
        let _ = std::fs::remove_file(&path);
    }
}
