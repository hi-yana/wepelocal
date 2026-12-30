use std::{
    ptr::{null, null_mut},
    slice,
};

use windows_sys::Win32::{
    Foundation::{GetLastError, LocalFree},
    Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom, CRYPT_INTEGER_BLOB,
        CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::{Zeroize, Zeroizing};

use super::Error;

const SECRET_LEN: usize = 32;
const MAX_SEALED_LEN: usize = 4096;
const PURPOSE: &[u8] = b"WepeLocal/MariaDB/admin/v1";

/// Current-user DPAPI ciphertext. This type does not read or write files and
/// does not expose plaintext. Store the ciphertext only in an ACL-restricted
/// location when the persistence gate is implemented.
pub struct SealedAdminCredential(Vec<u8>);

impl SealedAdminCredential {
    pub fn generate() -> Result<Self, Error> {
        let secret = random_bytes()?;
        let input = input_blob(&secret[..]);
        let entropy = input_blob(PURPOSE);
        let mut output = LocalBlob::default();
        // SAFETY: Input buffers are live and read-only for the call. `output`
        // provides writable storage for a blob owned by LocalFree on success.
        if unsafe {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output.0,
            )
        } == 0
        {
            return Err(dpapi_error("CryptProtectData"));
        }
        let bytes = output.bytes();
        check_sealed_length(bytes)?;
        Ok(Self(bytes.to_vec()))
    }

    /// Accept a bounded ciphertext only after checking that the current user
    /// can decrypt it and that it has the expected payload length.
    pub fn from_sealed_bytes(bytes: &[u8]) -> Result<Self, Error> {
        check_sealed_length(bytes)?;
        let plaintext = unprotect(bytes)?;
        if plaintext.bytes().len() != SECRET_LEN {
            return Err(Error::InvalidCredentialBlob);
        }
        Ok(Self(bytes.to_vec()))
    }

    pub(super) fn password(&self) -> Result<Zeroizing<String>, Error> {
        let plain = unprotect(&self.0)?;
        if plain.bytes().len() != SECRET_LEN {
            return Err(Error::InvalidCredentialBlob);
        }
        hex_secret(plain.bytes())
    }

    pub fn sealed_bytes(&self) -> &[u8] {
        &self.0
    }
}

pub(crate) fn random_hex() -> Result<Zeroizing<String>, Error> {
    let bytes = random_bytes()?;
    hex_secret(&bytes[..])
}

fn hex_secret(bytes: &[u8]) -> Result<Zeroizing<String>, Error> {
    use std::fmt::Write;
    let mut secret = Zeroizing::new(String::with_capacity(SECRET_LEN * 2));
    for byte in bytes {
        write!(&mut *secret, "{byte:02x}").map_err(|_| Error::InvalidCredentialBlob)?;
    }
    Ok(secret)
}

fn random_bytes() -> Result<Zeroizing<[u8; SECRET_LEN]>, Error> {
    let mut secret = Zeroizing::new([0u8; SECRET_LEN]);
    // SAFETY: System RNG accepts a null provider and the full output buffer is writable.
    let status = unsafe {
        BCryptGenRandom(
            null_mut(),
            secret.as_mut_ptr(),
            SECRET_LEN as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(Error::Random(status));
    }
    Ok(secret)
}

fn check_sealed_length(bytes: &[u8]) -> Result<(), Error> {
    if bytes.is_empty() || bytes.len() > MAX_SEALED_LEN {
        Err(Error::InvalidCredentialBlob)
    } else {
        Ok(())
    }
}

fn unprotect(bytes: &[u8]) -> Result<LocalBlob, Error> {
    let input = input_blob(bytes);
    let entropy = input_blob(PURPOSE);
    let mut output = LocalBlob::default();
    // SAFETY: Input buffers are live and read-only; output is writable. We
    // request no optional description allocation and forbid DPAPI prompts.
    if unsafe {
        CryptUnprotectData(
            &input,
            null_mut(),
            &entropy,
            null(),
            null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output.0,
        )
    } == 0
    {
        return Err(dpapi_error("CryptUnprotectData"));
    }
    Ok(output)
}

fn dpapi_error(operation: &'static str) -> Error {
    // SAFETY: Read the current thread's Win32 error immediately after failure.
    let code = unsafe { GetLastError() };
    Error::Dpapi { operation, code }
}

fn input_blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    }
}

#[derive(Default)]
struct LocalBlob(CRYPT_INTEGER_BLOB);

impl LocalBlob {
    fn bytes(&self) -> &[u8] {
        if self.0.pbData.is_null() {
            return &[];
        }
        // SAFETY: DPAPI supplies the size of this live allocation. The slice
        // cannot outlive it.
        unsafe { slice::from_raw_parts(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for LocalBlob {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // SAFETY: DPAPI returned this exclusively owned writable buffer;
            // wipe it (it may contain plaintext) before freeing it.
            unsafe {
                slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize).zeroize();
                LocalFree(self.0.pbData.cast());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_round_trip_uses_distinct_random_secrets() {
        let first = SealedAdminCredential::generate().unwrap();
        let second = SealedAdminCredential::generate().unwrap();
        let reopened = SealedAdminCredential::from_sealed_bytes(first.sealed_bytes()).unwrap();
        let plaintext = unprotect(reopened.sealed_bytes()).unwrap();
        let other = unprotect(second.sealed_bytes()).unwrap();
        assert_eq!(plaintext.bytes().len(), SECRET_LEN);
        assert!(plaintext.bytes() != other.bytes());
    }

    #[test]
    fn refuses_unbounded_or_invalid_ciphertext() {
        assert!(matches!(
            SealedAdminCredential::from_sealed_bytes(&[0; MAX_SEALED_LEN + 1]),
            Err(Error::InvalidCredentialBlob)
        ));
        assert!(matches!(
            SealedAdminCredential::from_sealed_bytes(b"not a DPAPI blob"),
            Err(Error::Dpapi { .. })
        ));
    }
}
