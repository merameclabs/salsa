//! A program's ELF interpreter (`PT_INTERP`): Landlock checks `Execute` on the loader as well as
//! on the program, so a profile that lets a program run must name both.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const PT_INTERP: u32 = 3;
/// The longest interpreter path read.
const MAX_INTERP: u64 = 4096;

/// The interpreter `program` names, or None for a static program. Only 64-bit little-endian ELF
/// is read: the architectures Salsa builds for.
pub fn interpreter(program: &Path) -> Result<Option<PathBuf>, String> {
    let shown = program.display();
    let bad = |why: &str| format!("{shown}: {why}");
    let mut file = std::fs::File::open(program).map_err(|e| bad(&e.to_string()))?;
    let mut header = Vec::with_capacity(64);
    (&mut file)
        .take(64)
        .read_to_end(&mut header)
        .map_err(|e| bad(&format!("reading its ELF header: {e}")))?;
    if !header.starts_with(b"\x7fELF") || header.len() < 64 {
        return Err(bad("isn't an ELF file"));
    }
    if header[4] != 2 || header[5] != 1 {
        return Err(bad("isn't a 64-bit little-endian ELF file"));
    }
    let u16_at = |b: &[u8], at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
    let u32_at =
        |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"));
    let u64_at =
        |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"));
    let phoff = u64_at(&header, 0x20);
    let phentsize = u64::from(u16_at(&header, 0x36));
    let phnum = u64::from(u16_at(&header, 0x38));
    if phentsize < 56 {
        return Err(bad("has program headers too small for ELF64"));
    }
    for i in 0..phnum {
        let mut ph = [0u8; 56];
        file.seek(SeekFrom::Start(phoff + i * phentsize))
            .and_then(|_| file.read_exact(&mut ph))
            .map_err(|e| bad(&format!("reading its program headers: {e}")))?;
        if u32_at(&ph, 0) != PT_INTERP {
            continue;
        }
        let (offset, size) = (u64_at(&ph, 8), u64_at(&ph, 32));
        if size == 0 || size > MAX_INTERP {
            return Err(bad("has a PT_INTERP of a bad size"));
        }
        let mut path = vec![0u8; size as usize];
        file.seek(SeekFrom::Start(offset))
            .and_then(|_| file.read_exact(&mut path))
            .map_err(|e| bad(&format!("reading its PT_INTERP: {e}")))?;
        let end = path.iter().position(|b| *b == 0).unwrap_or(path.len());
        path.truncate(end);
        let path = String::from_utf8(path).map_err(|_| bad("has a PT_INTERP that isn't UTF-8"))?;
        return Ok(Some(PathBuf::from(path)));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_running_program_names_its_loader() {
        let exe = std::fs::read_link("/proc/self/exe").unwrap();
        let interp = interpreter(&exe)
            .unwrap()
            .expect("the tests are linked dynamically");
        assert!(interp.is_absolute(), "{}", interp.display());
        assert!(interp.exists(), "{}", interp.display());
        let name = interp.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("ld-linux"), "{name}");
        let not_elf = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(not_elf.path(), b"#!/bin/sh\n").unwrap();
        assert!(
            interpreter(not_elf.path())
                .unwrap_err()
                .contains("isn't an ELF file")
        );
    }
}
