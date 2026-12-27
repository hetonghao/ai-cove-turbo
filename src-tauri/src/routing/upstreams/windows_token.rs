//! Protect the resumable Codex token for the current Windows user. API keys and
//! client backups stay in Credential Manager. Removing the receipt retires the token.
use super::{LOCAL_PREFIX, Result, random_id};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};
use zeroize::Zeroize;

const ERROR: &str = "Windows 无法保护或验证 Codex 本机令牌，请使用原 Windows 用户重试。";

#[derive(Clone, Serialize, Deserialize)]
pub(in crate::routing) struct SealedToken {
    dpapi: String,
}

pub(super) fn codex_token(
    context: &str,
    previous: Option<&SealedToken>,
) -> Result<(String, SealedToken)> {
    if let Some(saved) = previous {
        let encrypted = URL_SAFE_NO_PAD.decode(&saved.dpapi).map_err(|_| ERROR)?;
        let token = String::from_utf8(dpapi(&encrypted, context, false)?).map_err(|_| ERROR)?;
        if !token.starts_with(LOCAL_PREFIX) {
            return Err(ERROR.into());
        }
        return Ok((token, saved.clone()));
    }
    let token = format!("{LOCAL_PREFIX}{}", random_id()?);
    let dpapi = URL_SAFE_NO_PAD.encode(dpapi(token.as_bytes(), context, true)?);
    Ok((token, SealedToken { dpapi }))
}

fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(bytes.len()).map_err(|_| ERROR)?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

fn dpapi(bytes: &[u8], context: &str, protect: bool) -> Result<Vec<u8>> {
    let input = blob(bytes)?;
    let entropy = blob(context.as_bytes())?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    // Both calls borrow read-only buffers for their duration. Do not opt into
    // machine-wide access or allow an interactive prompt during startup.
    let ok = if protect {
        // SAFETY: input and entropy point to live slices, output is writable.
        unsafe {
            CryptProtectData(
                &input,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    } else {
        // SAFETY: as above. No description buffer is requested.
        unsafe {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return Err(ERROR.into());
    }
    // SAFETY: DPAPI returns exclusive ownership of cbData initialized bytes.
    let data = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
    let result = data.to_vec();
    data.zeroize();
    // SAFETY: DPAPI allocated this buffer with LocalAlloc. No borrow remains.
    unsafe { LocalFree(output.pbData.cast()) };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_receipt_is_bound_to_the_user_and_route_context() -> Result<()> {
        let (token, sealed) = codex_token("codex/one", None)?;
        let bytes = serde_json::to_string(&sealed).map_err(|e| e.to_string())?;
        assert!(!bytes.contains(&token));
        let mut saved: SealedToken = serde_json::from_str(&bytes).map_err(|e| e.to_string())?;
        assert!(codex_token("codex/one", Some(&saved))?.0 == token);
        assert!(codex_token("codex/two", Some(&saved)).is_err());
        saved.dpapi.truncate(saved.dpapi.len() / 2);
        assert!(codex_token("codex/one", Some(&saved)).is_err());
        Ok(())
    }
}
