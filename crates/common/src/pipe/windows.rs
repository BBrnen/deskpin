//! Shared Win32 security, Named Pipe, and session helpers.

use std::ffi::{OsStr, OsString, c_void};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{BOOL, HANDLE, INVALID_HANDLE_VALUE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER, TokenLogonSid,
    TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING,
    SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcessToken, QueryFullProcessImageNameW,
};

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

pub fn check(ok: BOOL) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Takes ownership only on success; pseudo-handles must never be passed here.
///
/// # Safety
/// `raw` must be a newly owned Win32 handle (or a failed API result).
pub unsafe fn owned(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        Err(io::Error::last_os_error())
    } else {
        // SAFETY: the caller transfers this real handle exactly once.
        Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
    }
}

pub fn current_token() -> io::Result<OwnedHandle> {
    let mut token = null_mut();
    // SAFETY: valid pseudo-process handle and writable output; owned() checks the result.
    unsafe {
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        owned(token)
    }
}

pub fn session_id(pid: u32) -> io::Result<u32> {
    let mut id = 0;
    // SAFETY: output points to a live u32.
    unsafe { check(ProcessIdToSessionId(pid, &mut id))? };
    Ok(id)
}

/// A fresh random 64-bit key per UI launch so no other program can pre-create the pipe name.
pub fn pipe_key() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

pub fn pipe_name(session: u32, key: u64) -> String {
    format!(r"\\.\pipe\Deskpin.Lifeline.{session}.{key:016x}")
}

/// Opens the local Lifeline pipe from the UI process.
/// Explicit rights omit `FILE_CREATE_PIPE_INSTANCE` (0x4); SQOS identification prevents spoofing.
pub fn open_pipe(name: &str) -> io::Result<OwnedHandle> {
    let name = wide(name);
    // SAFETY: NUL-terminated name and null optional pointers; owned() checks the result.
    unsafe {
        owned(CreateFileW(
            name.as_ptr(),
            (FILE_GENERIC_READ | FILE_GENERIC_WRITE) & !0x4,
            0,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            null_mut(),
        ))
    }
}

/// Interactive logon SID (`S-1-5-5-...`), which rotates on sign-out even if the session ID is reused.
pub fn logon_sid(token: &OwnedHandle) -> io::Result<String> {
    let mut bytes = 0;
    // SAFETY: first call queries the required buffer size.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenLogonSid,
            null_mut(),
            0,
            &mut bytes,
        )
    };
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    unsafe {
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenLogonSid,
            buffer.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        ))?;
        let groups = &*buffer.as_ptr().cast::<TOKEN_GROUPS>();
        if groups.GroupCount != 1 {
            return Err(io::Error::other("interactive logon SID not found"));
        }
        sid_to_string(groups.Groups[0].Sid)
    }
}

/// User SID (`S-1-5-21-...`) of a token, used to access `HKEY_USERS\<SID>` from Session 0.
pub fn user_sid(token: &OwnedHandle) -> io::Result<String> {
    let mut bytes = 0;
    unsafe {
        GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut bytes);
    }
    if bytes == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
    unsafe {
        check(GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.as_mut_ptr().cast(),
            bytes,
            &mut bytes,
        ))?;
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        sid_to_string(user.User.Sid)
    }
}

unsafe fn sid_to_string(sid: *mut c_void) -> io::Result<String> {
    let mut text = null_mut();
    unsafe {
        check(ConvertSidToStringSidW(sid, &mut text))?;
        let text = LocalMemory(text.cast());
        let ptr = text.0.cast::<u16>();
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16(std::slice::from_raw_parts(ptr, len)).map_err(io::Error::other)
    }
}

pub fn image_path(process: &OwnedHandle) -> io::Result<PathBuf> {
    let mut path = vec![0u16; 32768];
    let mut size = path.len() as u32;
    // SAFETY: process has QUERY_LIMITED_INFORMATION and buffer length matches `size`.
    unsafe {
        check(QueryFullProcessImageNameW(
            process.as_raw_handle(),
            0,
            path.as_mut_ptr(),
            &mut size,
        ))?
    };
    Ok(PathBuf::from(OsString::from_wide(&path[..size as usize])))
}

struct LocalMemory(*mut c_void);
impl Drop for LocalMemory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: allocated by Windows LocalAlloc-based security APIs.
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

pub struct SecurityDescriptor(LocalMemory);

impl SecurityDescriptor {
    /// Builds a security descriptor granting SYSTEM full access and `sid` pipe-client rights
    /// (without `FILE_CREATE_PIPE_INSTANCE`) when `pipe = true`, or full access for session mutex/event.
    pub fn for_logon(sid: &str, pipe: bool) -> io::Result<Self> {
        let rights = if pipe { "0x12019b" } else { "GA" };
        Self::from_sddl(&format!("D:P(A;;GA;;;SY)(A;;{rights};;;{sid})"))
    }

    fn from_sddl(sddl: &str) -> io::Result<Self> {
        let wide_sddl = wide(sddl);
        let mut descriptor = null_mut();
        // SAFETY: NUL-terminated SDDL string; allocation freed by Drop.
        unsafe {
            check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide_sddl.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            ))?;
        }
        Ok(Self(LocalMemory(descriptor)))
    }

    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{ACCESS_ALLOWED_ACE, GetAce, GetSecurityDescriptorDacl};

    #[test]
    fn current_logon_and_descriptors_and_pipe_names_are_valid() {
        let tok = current_token().unwrap();
        let sid = logon_sid(&tok).unwrap();
        assert!(sid.starts_with("S-1-5-5-"), "{sid}");
        let u_sid = user_sid(&tok).unwrap();
        assert!(u_sid.starts_with("S-1-5-"), "{u_sid}");
        SecurityDescriptor::for_logon(&sid, true).unwrap();
        SecurityDescriptor::for_logon(&sid, false).unwrap();
        assert_eq!(
            pipe_name(2, 0xab),
            r"\\.\pipe\Deskpin.Lifeline.2.00000000000000ab"
        );
        assert_ne!(pipe_key(), pipe_key());
    }

    #[test]
    fn pipe_acl_withholds_create_instance() {
        let sid = logon_sid(&current_token().unwrap()).unwrap();
        let pipe_sd = SecurityDescriptor::for_logon(&sid, true).unwrap();
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = null_mut();
        unsafe {
            check(GetSecurityDescriptorDacl(
                pipe_sd.0.0,
                &mut present,
                &mut acl,
                &mut defaulted,
            ))
            .unwrap();
            assert_ne!(present, 0);
            assert_eq!((*acl).AceCount, 2);
            let mut ace = null_mut();
            check(GetAce(acl, 1, &mut ace)).unwrap();
            let logon_ace = &*ace.cast::<ACCESS_ALLOWED_ACE>();
            assert_eq!(logon_ace.Mask, 0x12019b);
            assert_eq!(logon_ace.Mask & 0x4, 0);
        }
    }
}
