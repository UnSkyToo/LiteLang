//! Fingerprints let an editor identify a preview. The write guard always
//! compares the complete bytes and file identity, independently of the hash.
#[cfg(windows)]
pub(super) fn fingerprint(bytes: &[u8]) -> Result<String, String> {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(
            handle: *mut *mut c_void,
            algorithm: *const u16,
            provider: *const u16,
            flags: u32,
        ) -> i32;
        fn BCryptHash(
            handle: *mut c_void,
            secret: *const u8,
            key_len: u32,
            input: *const u8,
            len: u32,
            out: *mut u8,
            out_len: u32,
        ) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: *mut c_void, flags: u32) -> i32;
    }
    let len = u32::try_from(bytes.len()).map_err(|_| "源码过大，无法计算 SHA-256")?;
    let mut handle = null_mut();
    let algorithm = "SHA256\0".encode_utf16().collect::<Vec<_>>();
    let mut digest = [0; 32];
    // SAFETY: the name is NUL-terminated, input and digest outlive the
    // synchronous call, and the handle is closed once on both return paths.
    unsafe {
        if BCryptOpenAlgorithmProvider(&mut handle, algorithm.as_ptr(), null(), 0) < 0 {
            return Err("无法初始化 SHA-256".into());
        }
        let status = BCryptHash(
            handle,
            null(),
            0,
            bytes.as_ptr(),
            len,
            digest.as_mut_ptr(),
            32,
        );
        BCryptCloseAlgorithmProvider(handle, 0);
        if status < 0 {
            return Err("无法计算源码指纹".into());
        }
    }
    Ok(format!(
        "sha256:{}",
        digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

#[cfg(not(windows))]
pub(super) fn fingerprint(bytes: &[u8]) -> Result<String, String> {
    use std::hash::{DefaultHasher, Hasher};
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    Ok(format!("rust-default:{:016x}", hash.finish()))
}

#[cfg(all(test, windows))]
#[test]
fn windows_sha256_fingerprint() {
    assert_eq!(
        fingerprint(b"abc").unwrap(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
