//! A ZIP archive written as a stream: each entry stored, not compressed, its size and CRC behind
//! its bytes, so nothing is known or kept but the directory at the end. ZIP64 wherever a number
//! needs it. Names come from a target and are hostile: [`Names`] makes each one safe to unpack.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::{DefaultHasher, Hash, Hasher};

/// The largest directory an archive's entries may make, which is held until its end.
const MAX_DIRECTORY: usize = 64 * 1024 * 1024;
/// The longest name, in bytes: what every unpacker takes.
const MAX_NAME: usize = 4096;
/// The last size and offset a field of 32 bits holds as itself.
const MAX_32: u64 = 0xffff_fffe;

/// Names made safe and unique.
#[derive(Default)]
pub(super) struct Names {
    /// The names given, each by its hash, in lower case: Windows and macOS don't tell case apart.
    /// With each, the number the next one of that name tries.
    seen: HashMap<u64, u64>,
}

/// One part of a path as Windows, macOS and Linux all take it.
fn safe_part(part: &str) -> String {
    let mut out: String = part
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if out.ends_with(['.', ' ']) {
        out.pop();
        out.push('_');
    }
    let stem = out.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    let numbered = |p: &str| {
        upper
            .strip_prefix(p)
            .is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit() && n != "0")
    };
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
    {
        out.insert(0, '_');
    }
    out
}

/// A target's path as a relative one of safe parts; empty when nothing of it is left.
pub(super) fn safe_path(name: &str) -> String {
    let parts: Vec<String> = name
        .split('/')
        .filter(|p| !matches!(*p, "" | "." | ".."))
        .map(safe_part)
        .collect();
    let mut path = parts.join("/");
    if path.len() > MAX_NAME {
        let mut at = MAX_NAME;
        while !path.is_char_boundary(at) {
            at -= 1;
        }
        path.truncate(at);
    }
    path
}

impl Names {
    fn hash(name: &str) -> u64 {
        let mut hash = DefaultHasher::new();
        name.to_lowercase().hash(&mut hash);
        hash.finish()
    }

    fn new_name(&mut self, name: &str) -> bool {
        match self.seen.entry(Self::hash(name)) {
            Entry::Occupied(_) => false,
            Entry::Vacant(free) => {
                free.insert(2);
                true
            }
        }
    }

    /// The name an entry gets for a target's `name`.
    pub(super) fn take(&mut self, name: &str, folder: bool) -> String {
        let mut path = safe_path(name);
        if path.is_empty() {
            path = "unnamed".into();
        }
        if folder {
            // The same folder twice is one folder.
            path.push('/');
            self.new_name(&path);
            return path;
        }
        if self.new_name(&path) {
            return path;
        }
        let (folder, file) = path
            .rsplit_once('/')
            .map_or(("", &path[..]), |(f, n)| (f, n));
        let slash = if folder.is_empty() { "" } else { "/" };
        let (stem, dot, ext) = match file.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem, ".", ext),
            _ => (file, "", ""),
        };
        let own = Self::hash(&path);
        let mut n = self.seen.get(&own).copied().unwrap_or(2);
        loop {
            let name = format!("{folder}{slash}{stem} ({n}){dot}{ext}");
            n += 1;
            if self.new_name(&name) {
                self.seen.insert(own, n);
                return name;
            }
        }
    }
}

/// An archive's fields, as its entries are written: each method answers the bytes to send.
#[derive(Default)]
pub(super) struct Zip {
    offset: u64,
    directory: Vec<u8>,
    entries: u64,
    /// The entry being written.
    open: Option<Open>,
}

struct Open {
    name: String,
    folder: bool,
    wide: bool,
    at: u64,
    size: u64,
    crc: crc32fast::Hasher,
    modified: Option<i64>,
}

/// An MS-DOS time and date, in UTC: 1980 to 2107, in steps of two seconds.
fn dos_time(unix: i64) -> (u16, u16) {
    let text = salsa_ipc::time::rfc3339(unix);
    let number = |from: usize, to: usize| -> u16 {
        text.get(from..to)
            .and_then(|t| t.parse().ok())
            .unwrap_or_default()
    };
    let year = number(0, 4);
    if !(1980..=2107).contains(&year) {
        return (0, 0x21);
    }
    (
        (number(11, 13) << 11) | (number(14, 16) << 5) | (number(17, 19) / 2),
        ((year - 1980) << 9) | (number(5, 7) << 5) | number(8, 10),
    )
}

fn put16(out: &mut Vec<u8>, values: &[u16]) {
    values.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

fn put32(out: &mut Vec<u8>, values: &[u32]) {
    values.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

fn put64(out: &mut Vec<u8>, values: &[u64]) {
    values.iter().for_each(|v| out.extend(v.to_le_bytes()));
}

/// A number's field of 32 bits, all ones when it is in the ZIP64 field.
fn field(value: u64) -> u32 {
    if value > MAX_32 {
        u32::MAX
    } else {
        value as u32
    }
}

/// UTF-8 names, and sizes behind the data.
const FLAGS: u16 = 0x0808;

impl Zip {
    /// Whether the directory has room for another entry.
    pub(super) fn has_room(&self) -> bool {
        self.directory.len() < MAX_DIRECTORY
    }

    /// Starts an entry of at most `size` bytes, when that is known.
    pub(super) fn start(
        &mut self,
        name: String,
        folder: bool,
        size: Option<u64>,
        modified: Option<i64>,
    ) -> Vec<u8> {
        let wide = size.is_none_or(|s| s > MAX_32);
        let (time, date) = modified.map_or((0, 0x21), dos_time);
        let mut out = Vec::with_capacity(64 + name.len());
        put32(&mut out, &[0x0403_4b50]);
        // A folder has no data, so nothing behind it.
        let flags = if folder { 0x0800 } else { FLAGS };
        put16(
            &mut out,
            &[if wide { 45 } else { 20 }, flags, 0, time, date],
        );
        let sizes = if wide { u32::MAX } else { 0 };
        put32(&mut out, &[0, sizes, sizes]);
        put16(&mut out, &[name.len() as u16, if wide { 20 } else { 0 }]);
        out.extend(name.as_bytes());
        if wide {
            put16(&mut out, &[1, 16]);
            put64(&mut out, &[0, 0]);
        }
        self.open = Some(Open {
            name,
            folder,
            wide,
            at: self.offset,
            size: 0,
            crc: crc32fast::Hasher::new(),
            modified,
        });
        self.offset += out.len() as u64;
        out
    }

    /// Counts bytes of the entry, which the caller sends as they are.
    pub(super) fn data(&mut self, data: &[u8]) {
        if let Some(entry) = &mut self.open {
            entry.crc.update(data);
            entry.size += data.len() as u64;
            self.offset += data.len() as u64;
        }
    }

    /// Ends the entry.
    pub(super) fn end(&mut self) -> Vec<u8> {
        let Some(e) = self.open.take() else {
            return Vec::new();
        };
        let crc = e.crc.finalize();
        let mut out = Vec::with_capacity(24);
        if !e.folder {
            put32(&mut out, &[0x0807_4b50, crc]);
            if e.wide {
                put64(&mut out, &[e.size, e.size]);
            } else {
                put32(&mut out, &[e.size as u32, e.size as u32]);
            }
            self.offset += out.len() as u64;
        }
        let mut wide = Vec::new();
        if e.size > MAX_32 {
            put64(&mut wide, &[e.size, e.size]);
        }
        if e.at > MAX_32 {
            put64(&mut wide, &[e.at]);
        }
        let version = if e.wide || !wide.is_empty() { 45 } else { 20 };
        let (time, date) = e.modified.map_or((0, 0x21), dos_time);
        // The time to the second, as Unix has it, where its 32 bits hold it.
        let stamp = e.modified.and_then(|m| i32::try_from(m).ok());
        let extra = if wide.is_empty() { 0 } else { 4 + wide.len() } + stamp.map_or(0, |_| 9);
        let d = &mut self.directory;
        put32(d, &[0x0201_4b50]);
        // Made on Unix, for the mode below.
        let flags = if e.folder { 0x0800 } else { FLAGS };
        put16(d, &[(3 << 8) | 45, version, flags, 0, time, date]);
        put32(d, &[crc, field(e.size), field(e.size)]);
        put16(d, &[e.name.len() as u16, extra as u16, 0, 0, 0]);
        let mode: u32 = if e.folder {
            0o40755 << 16 | 0x10
        } else {
            0o100644 << 16
        };
        put32(d, &[mode, field(e.at)]);
        d.extend(e.name.as_bytes());
        if !wide.is_empty() {
            put16(d, &[1, wide.len() as u16]);
            d.extend(wide);
        }
        if let Some(stamp) = stamp {
            put16(d, &[0x5455, 5]);
            d.push(1);
            d.extend(stamp.to_le_bytes());
        }
        self.entries += 1;
        out
    }

    /// The directory and the archive's end.
    pub(super) fn finish(mut self) -> Vec<u8> {
        let mut out = std::mem::take(&mut self.directory);
        let (at, len, n) = (self.offset, out.len() as u64, self.entries);
        if at > MAX_32 || n > 0xfffe {
            put32(&mut out, &[0x0606_4b50]);
            put64(&mut out, &[44]);
            put16(&mut out, &[(3 << 8) | 45, 45]);
            put32(&mut out, &[0, 0]);
            put64(&mut out, &[n, n, len, at]);
            put32(&mut out, &[0x0706_4b50, 0]);
            put64(&mut out, &[at + len]);
            put32(&mut out, &[1]);
        }
        let count = n.min(0xffff) as u16;
        put32(&mut out, &[0x0605_4b50]);
        put16(&mut out, &[0, 0, count, count]);
        put32(&mut out, &[len as u32, field(at)]);
        put16(&mut out, &[0]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Names that are one once they are safe cost no more each than the first.
    #[test]
    fn files_many_names_that_are_one_are_told_apart_at_once() {
        let mut names = Names::default();
        let mut given = std::collections::HashSet::new();
        for i in 0..50_000u32 {
            // Each differs on the target, in its control characters alone.
            let name: String = (0..16)
                .map(|bit| if i >> bit & 1 == 1 { '<' } else { '>' })
                .collect();
            assert!(given.insert(names.take(&name, false)));
        }
        assert!(given.contains(&format!("{} (50000)", "_".repeat(16))));
    }

    #[test]
    fn files_zip_names_are_safe_to_unpack_and_unique() {
        let mut names = Names::default();
        for (name, folder, want) in [
            ("photos/a.jpg", false, "photos/a.jpg"),
            ("photos/A.JPG", false, "photos/A (2).JPG"),
            ("photos/a.jpg", false, "photos/a (3).jpg"),
            ("../../etc/passwd", false, "etc/passwd"),
            ("/abs//x/./y", false, "abs/x/y"),
            ("a\\..\\b", false, "a_.._b"),
            ("line\nbreak\u{7}", false, "line_break_"),
            ("c:evil?", false, "c_evil_"),
            ("con.txt", false, "_con.txt"),
            ("COM1", false, "_COM1"),
            ("com0", false, "com0"),
            ("dots...", false, "dots.._"),
            ("..", false, "unnamed"),
            ("", false, "unnamed (2)"),
            (".profile", false, ".profile"),
            (".profile", false, ".profile (2)"),
            ("photos", true, "photos/"),
            ("photos", true, "photos/"),
            ("日本/語.txt", false, "日本/語.txt"),
        ] {
            assert_eq!(names.take(name, folder), want, "{name:?}");
        }
    }

    #[test]
    fn files_zip_times_are_dos_times() {
        // 2026-12-31T23:59:58Z.
        assert_eq!(
            dos_time(1_798_761_598),
            ((23 << 11) | (59 << 5) | 29, (46 << 9) | (12 << 5) | 31)
        );
        assert_eq!(dos_time(0), (0, 0x21));
    }

    /// Another program's reader takes the archive, its ZIP64 fields too: an entry past 4 GiB is
    /// written sparse, and never held.
    #[test]
    fn files_zip_reads_back_past_4_gib() {
        use std::io::{Seek, SeekFrom, Write};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        let mut file = std::fs::File::create(&path).unwrap();
        let mut zip = Zip::default();
        file.write_all(&zip.start("d/".into(), true, None, Some(1_700_000_000)))
            .unwrap();
        file.write_all(&zip.end()).unwrap();
        file.write_all(&zip.start("d/hello.txt".into(), false, Some(5), Some(1_700_000_000)))
            .unwrap();
        zip.data(b"hello");
        file.write_all(b"hello").unwrap();
        file.write_all(&zip.end()).unwrap();
        let big = (1u64 << 32) + 7;
        file.write_all(&zip.start("big".into(), false, Some(big), None))
            .unwrap();
        let zeros = vec![0u8; 1 << 20];
        let mut left = big;
        while left > 0 {
            let n = left.min(zeros.len() as u64);
            zip.data(&zeros[..n as usize]);
            left -= n;
        }
        file.seek(SeekFrom::Current(big as i64)).unwrap();
        file.write_all(&zip.end()).unwrap();
        file.write_all(&zip.start("after".into(), false, None, None))
            .unwrap();
        zip.data(b"x");
        file.write_all(b"x").unwrap();
        file.write_all(&zip.end()).unwrap();
        file.write_all(&zip.finish()).unwrap();
        drop(file);
        let out = std::process::Command::new("python3")
            .args(["-I", "-c"])
            .arg(
                "import sys, zipfile\n\
                 z = zipfile.ZipFile(sys.argv[1])\n\
                 print([(i.filename, i.file_size) for i in z.infolist()])\n\
                 print(z.read('d/hello.txt'), z.read('after'), z.testzip())\n",
            )
            .arg(&path)
            .output()
            .expect("python3 runs");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "[('d/', 0), ('d/hello.txt', 5), ('big', 4294967303), ('after', 1)]\n\
             b'hello' b'x' None\n",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
