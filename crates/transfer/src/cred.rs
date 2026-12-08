//! Windows DPAPI credential sealing for saved WebDAV/SFTP passwords.
use base64::Engine as _;

pub fn protect_secret(plaintext: &str) -> Result<String, String> {
    if plaintext.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        use std::ptr;
        use windows::Win32::{
            Foundation::{HLOCAL, LocalFree},
            Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData},
        };
        let mut input = plaintext.as_bytes().to_vec();
        let in_blob = CRYPT_INTEGER_BLOB {
            cbData: input.len() as u32,
            pbData: input.as_mut_ptr(),
        };
        let mut out_blob = CRYPT_INTEGER_BLOB::default();
        let ok = unsafe {
            CryptProtectData(
                &in_blob,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        ok.map_err(|e| format!("Windows DPAPI CryptProtectData failed: {e}"))?;
        let sealed = unsafe {
            std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
        };
        unsafe {
            let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
        }
        let _ = ptr::addr_of!(input);
        Ok(format!(
            "dpapi:{}",
            base64::engine::general_purpose::STANDARD.encode(sealed)
        ))
    }
    #[cfg(not(windows))]
    {
        Ok(format!(
            "b64:{}",
            base64::engine::general_purpose::STANDARD.encode(plaintext.as_bytes())
        ))
    }
}

pub fn unprotect_secret(sealed: &str) -> Result<String, String> {
    if sealed.is_empty() {
        return Ok(String::new());
    }
    if let Some(b64) = sealed.strip_prefix("dpapi:") {
        #[cfg(windows)]
        {
            use windows::Win32::{
                Foundation::{HLOCAL, LocalFree},
                Security::Cryptography::{
                    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
                },
            };
            let mut raw = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("Invalid DPAPI base64: {e}"))?;
            let in_blob = CRYPT_INTEGER_BLOB {
                cbData: raw.len() as u32,
                pbData: raw.as_mut_ptr(),
            };
            let mut out_blob = CRYPT_INTEGER_BLOB::default();
            let ok = unsafe {
                CryptUnprotectData(
                    &in_blob,
                    None,
                    None,
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out_blob,
                )
            };
            ok.map_err(|e| format!("Windows DPAPI CryptUnprotectData failed: {e}"))?;
            let plain = unsafe {
                std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize).to_vec()
            };
            unsafe {
                let _ = LocalFree(Some(HLOCAL(out_blob.pbData.cast())));
            }
            return String::from_utf8(plain).map_err(|e| format!("Invalid UTF-8 secret: {e}"));
        }
        #[cfg(not(windows))]
        {
            let _ = b64;
            return Err("DPAPI secrets require Windows".into());
        }
    }
    if let Some(b64) = sealed.strip_prefix("b64:") {
        let raw = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|e| format!("Invalid secret encoding: {e}"))?;
        return String::from_utf8(raw).map_err(|e| format!("Invalid UTF-8 secret: {e}"));
    }
    Ok(sealed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_hides_plaintext() {
        let secret = "s3cr3t-WebDAV-P@ss!";
        let sealed = protect_secret(secret).unwrap();
        assert!(!sealed.contains(secret));
        assert_eq!(unprotect_secret(&sealed).unwrap(), secret);
    }
}
