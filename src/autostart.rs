//! Windows 开机自启动：写 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`。
//!
//! 用当前用户注册表项（不需要管理员权限），值形如
//! `"C:\path\wormail.exe" --autostart`；带 `--autostart` 启动时不自动开浏览器。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;

type Hkey = *mut c_void;

const HKEY_CURRENT_USER: Hkey = 0x8000_0001u64 as usize as Hkey;
const KEY_SET_VALUE: u32 = 0x0002;
const REG_SZ: u32 = 1;
const RRF_RT_REG_SZ: u32 = 0x0000_0002;
const ERROR_SUCCESS: i32 = 0;

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "wormail";

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(
        hkey: Hkey,
        sub_key: *const u16,
        reserved: u32,
        class: *const u16,
        options: u32,
        desired: u32,
        security: *mut c_void,
        result: *mut Hkey,
        disposition: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        hkey: Hkey,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        bytes: u32,
    ) -> i32;
    fn RegGetValueW(
        hkey: Hkey,
        sub_key: *const u16,
        value: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        bytes: *mut u32,
    ) -> i32;
    fn RegDeleteValueW(hkey: Hkey, name: *const u16) -> i32;
    fn RegCloseKey(hkey: Hkey) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn current_command() -> String {
    let exe = std::env::current_exe()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    format!("\"{exe}\" --autostart")
}

/// 是否已在「启动」项里注册过。
pub fn is_enabled() -> bool {
    let sub_key = wide(RUN_KEY);
    let value = wide(VALUE_NAME);
    let mut size: u32 = 0;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            sub_key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    code == ERROR_SUCCESS && size > 0
}

fn open_run_key() -> Result<Hkey, String> {
    let sub_key = wide(RUN_KEY);
    let mut hkey: Hkey = null_mut();
    let mut disposition: u32 = 0;
    let code = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_key.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE,
            null_mut(),
            &mut hkey,
            &mut disposition,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(format!("打开注册表失败（错误码 {code}）"));
    }
    Ok(hkey)
}

pub fn enable() -> Result<(), String> {
    let hkey = open_run_key()?;
    let name = wide(VALUE_NAME);
    let mut data: Vec<u16> = current_command().encode_utf16().collect();
    data.push(0);
    let bytes = (data.len() * 2) as u32;
    let code = unsafe {
        RegSetValueExW(
            hkey,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr() as *const u8,
            bytes,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if code != ERROR_SUCCESS {
        return Err(format!("写入注册表失败（错误码 {code}）"));
    }
    Ok(())
}

pub fn disable() -> Result<(), String> {
    let hkey = open_run_key()?;
    let name = wide(VALUE_NAME);
    let code = unsafe { RegDeleteValueW(hkey, name.as_ptr()) };
    unsafe {
        RegCloseKey(hkey);
    }
    // 本来就不存在也算成功
    if code != ERROR_SUCCESS && code != 2 {
        return Err(format!("删除注册表项失败（错误码 {code}）"));
    }
    Ok(())
}

pub fn set(enabled: bool) -> Result<(), String> {
    if enabled { enable() } else { disable() }
}
