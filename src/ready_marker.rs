//! Installer/child on-disk receipt format prototype; no renderer or installer integration.
use std::{fs::{self, OpenOptions}, io::{self, Write}, path::{Path, PathBuf}};

const MARKER: &str = "frame.ready";
const HEAD: &str = "harbor-console-ready-v1";
const LIMIT: usize = 180;

fn nonce_ok(n: &str) -> bool {
    n.len() == 32 && n.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn tag_ok(s: &str) -> bool {
    s.starts_with('v') && (5..=96).contains(&s.len()) &&
        s.as_bytes()[1].is_ascii_digit() &&
        s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')) &&
        !s.contains("..") && !s.ends_with(['.', '-'])
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid update receipt identity")
}

pub fn path_for(exe: &Path, nonce: &str) -> io::Result<PathBuf> {
    if !exe.is_absolute() || !nonce_ok(nonce) { return Err(invalid()) }
    let dir = exe.parent().ok_or_else(invalid)?.join(format!(".fag-console-ready-{nonce}"));
    Ok(dir.join(MARKER))
}

fn expected(nonce: &str, pid: u32, tag: &str) -> io::Result<String> {
    if !nonce_ok(nonce) || pid == 0 || !tag_ok(tag) { return Err(invalid()) }
    Ok(format!("{HEAD} {nonce} {pid} {tag}\n"))
}

#[derive(Debug, Eq, PartialEq)]
pub enum Reading { Pending, Match, Reject }

pub fn classify(bytes: &[u8], nonce: &str, pid: u32, tag: &str) -> Reading {
    let Ok(want) = expected(nonce, pid, tag) else { return Reading::Reject };
    if bytes.len() <= LIMIT && bytes == want.as_bytes() { return Reading::Match }
    // A partially written exact prefix is not ready. Caller enforces monotonic timeout.
    if bytes.len() < want.len() && want.as_bytes().starts_with(bytes) { return Reading::Pending }
    Reading::Reject
}

pub fn write_after_render(exe: &Path, nonce: &str, pid: u32, tag: &str) -> io::Result<()> {
    let path = path_for(exe, nonce)?;
    // Installer must create a fresh nonce directory next to its executable before startup.
    // No arbitrary env-provided file or directory, and never overwrite existing markers.
    let meta = fs::symlink_metadata(path.parent().ok_or_else(invalid)?)?;
    if !meta.is_dir() || meta.file_type().is_symlink() { return Err(invalid()) }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return Err(invalid()) } // reparse point
    }
    let record = expected(nonce, pid, tag)?;
    let mut f = OpenOptions::new().write(true).create_new(true).open(path)?;
    f.write_all(record.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    const N: &str = "0123456789abcdeffedcba9876543210";
    const T: &str = "v0.1.0-rc.3";

    #[test] fn exact_match() {
        let x=expected(N,21,T).unwrap();
        assert_eq!(classify(x.as_bytes(),N,21,T),Reading::Match);
    }
    #[test] fn any_exact_prefix_is_pending() {
        let x=expected(N,21,T).unwrap();
        for n in 0..x.len() { assert_eq!(classify(&x.as_bytes()[..n],N,21,T),Reading::Pending); }
    }
    #[test] fn wrong_identity_fails() {
        let x=expected(N,21,T).unwrap();
        for (n,p,t) in [(N,22,T),(N,21,"v0.1.0-rc.2"),("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",21,T)] {
            assert_eq!(classify(x.as_bytes(),n,p,t),Reading::Reject);
        }
    }
    #[test] fn rejects_extra_line_and_oversized_records() {
        let x=format!("{}extra\n",expected(N,21,T).unwrap());
        assert_eq!(classify(x.as_bytes(),N,21,T),Reading::Reject);
        assert_eq!(classify(&[b'a';181],N,21,T),Reading::Reject);
    }
    #[test] fn traversal_ambiguity_is_not_valid() {
        assert!(path_for(Path::new("relative.exe"),N).is_err());
        assert!(expected("../bad",21,T).is_err());
        assert!(expected(N,0,T).is_err());
        assert!(expected(N,21,"v1../config").is_err());
        assert!(expected(N,21,"v1.0.0\nx").is_err());
    }
    #[test] fn installer_directory_and_no_overwrite() {
        let d=std::env::temp_dir().join(format!("rc3-receipt-test-{}",std::process::id()));
        fs::create_dir(&d).unwrap();
        let exe=d.join("fag-console.exe");
        assert_eq!(write_after_render(&exe,N,21,T).unwrap_err().kind(),io::ErrorKind::NotFound);
        let ready=path_for(&exe,N).unwrap();
        fs::create_dir(ready.parent().unwrap()).unwrap();
        write_after_render(&exe,N,21,T).unwrap();
        assert_eq!(write_after_render(&exe,N,22,T).unwrap_err().kind(),io::ErrorKind::AlreadyExists);
        assert_eq!(classify(&fs::read(&ready).unwrap(),N,21,T),Reading::Match);
        fs::remove_dir_all(d).unwrap();
    }
    #[cfg(unix)]
    #[test] fn refuses_link_as_receipt_directory() {
        let d=std::env::temp_dir().join(format!("rc3-receipt-link-{}",std::process::id()));
        fs::create_dir(&d).unwrap();
        let real=d.join("user");
        fs::create_dir(&real).unwrap();
        let exe=d.join("fag-console.exe");
        let ready=path_for(&exe,N).unwrap();
        std::os::unix::fs::symlink(&real,ready.parent().unwrap()).unwrap();
        assert!(write_after_render(&exe,N,21,T).is_err());
        assert!(!real.join(MARKER).exists());
        fs::remove_dir_all(d).unwrap();
    }
}
