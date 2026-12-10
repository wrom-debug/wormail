//! Windows 系统托盘。
//!
//! - 托盘图标：优先用 exe 里嵌入的图标（`build.rs` 通过 winres 写入），
//!   没有就用编译期嵌进来的 `packaging/windows/wormail.ico`
//! - 左键双击：打开浏览器里的 wormail 页面
//! - 右键菜单：
//!   - 打开 wormail
//!   - 仅本机访问（127.0.0.1）/ 局域网可访问（0.0.0.0）——打勾表示当前状态
//!   - 重置访问密码…
//!   - 退出
//!
//! 实现直接用 Win32（`Shell_NotifyIconW` + 隐藏窗口消息循环），不引入 GUI 框架，
//! 也不占用 tokio 的线程：托盘跑在自己的 `std::thread` 里。需要主进程配合的操作
//! （重绑监听器、清密码）通过 `Request` 发给主循环，再同步等一个回执。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::api::auth;
use crate::autostart;
use crate::config;
use crate::AppState;

type Hwnd = *mut c_void;
type HMenu = *mut c_void;
type HIcon = *mut c_void;
type HInstance = *mut c_void;

const WM_NULL: u32 = 0x0000;
const WM_DESTROY: u32 = 0x0002;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_APP: u32 = 0x8000;
const WM_TRAY: u32 = WM_APP + 1;

const NIM_ADD: u32 = 0;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_ICON: u32 = 0x0000_0002;
const NIF_TIP: u32 = 0x0000_0004;

const MF_STRING: u32 = 0x0000_0000;
const MF_SEPARATOR: u32 = 0x0000_0800;
const MF_CHECKED: u32 = 0x0000_0008;
const MF_GRAYED: u32 = 0x0000_0001;
const TPM_RIGHTBUTTON: u32 = 0x0002;
const TPM_RETURNCMD: u32 = 0x0100;
const TPM_NONOTIFY: u32 = 0x0080;

const IMAGE_ICON: u32 = 1;
const LR_DEFAULTSIZE: u32 = 0x0000_0040;
const LR_SHARED: u32 = 0x0000_8000;

const MB_OK: u32 = 0x0000_0000;
const MB_OKCANCEL: u32 = 0x0000_0001;
const MB_YESNO: u32 = 0x0000_0004;
const MB_ICONWARNING: u32 = 0x0000_0030;
const MB_ICONERROR: u32 = 0x0000_0010;
const MB_ICONINFORMATION: u32 = 0x0000_0040;
const MB_DEFBUTTON2: u32 = 0x0000_0100;
const IDOK: i32 = 1;
const IDYES: i32 = 6;

const ID_OPEN: usize = 1001;
const ID_BIND_LOCAL: usize = 1010;
const ID_BIND_LAN: usize = 1011;
const ID_RESET_PASSWORD: usize = 1020;
const ID_SHOW_QR: usize = 1030;
const ID_AUTOSTART: usize = 1040;
const ID_QUIT: usize = 1100;

/// 托盘需要主进程做的事。
pub enum Request {
    /// 切换监听地址；回执是切换后的访问地址
    SetBind {
        bind: String,
        reply: std::sync::mpsc::Sender<Result<String, String>>,
    },
    /// 清空访问密码与所有会话
    ResetPassword {
        reply: std::sync::mpsc::Sender<Result<(), String>>,
    },
}

struct Context {
    url: Mutex<String>,
    quit: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    state: Arc<AppState>,
    requests: tokio::sync::mpsc::UnboundedSender<Request>,
}

static CONTEXT: OnceLock<Arc<Context>> = OnceLock::new();

#[repr(C)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
    cls_extra: i32,
    wnd_extra: i32,
    instance: HInstance,
    icon: HIcon,
    cursor: *mut c_void,
    background: *mut c_void,
    menu_name: *const u16,
    class_name: *const u16,
    icon_small: HIcon,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
struct NotifyIconDataW {
    cb_size: u32,
    hwnd: Hwnd,
    id: u32,
    flags: u32,
    callback_message: u32,
    icon: HIcon,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: Guid,
    balloon_icon: HIcon,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
    private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassExW(class: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class_name: *const u16,
        window_name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: HMenu,
        instance: HInstance,
        param: *mut c_void,
    ) -> Hwnd;
    fn DefWindowProcW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
    fn TranslateMessage(msg: *const Msg) -> i32;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn PostQuitMessage(exit_code: i32);
    fn PostMessageW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> i32;
    fn CreatePopupMenu() -> HMenu;
    fn AppendMenuW(menu: HMenu, flags: u32, id: usize, item: *const u16) -> i32;
    fn DestroyMenu(menu: HMenu) -> i32;
    fn TrackPopupMenu(
        menu: HMenu,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        hwnd: Hwnd,
        rect: *const c_void,
    ) -> i32;
    fn SetForegroundWindow(hwnd: Hwnd) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn LoadImageW(
        instance: HInstance,
        name: *const u16,
        kind: u32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> HIcon;
    fn CreateIconFromResourceEx(
        bits: *const u8,
        size: u32,
        is_icon: i32,
        version: u32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> HIcon;
    fn MessageBoxW(hwnd: Hwnd, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn Shell_NotifyIconW(message: u32, data: *const NotifyIconDataW) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HInstance;
}

/// 启动托盘线程。
pub fn spawn(
    url: String,
    quit: tokio::sync::oneshot::Sender<()>,
    state: Arc<AppState>,
    requests: tokio::sync::mpsc::UnboundedSender<Request>,
) -> std::io::Result<()> {
    let context = Arc::new(Context {
        url: Mutex::new(url),
        quit: Mutex::new(Some(quit)),
        state,
        requests,
    });
    let _ = CONTEXT.set(context);

    std::thread::Builder::new()
        .name("wormail-tray".to_string())
        .spawn(|| unsafe { run_message_loop() })
        .map(|_| ())
}

/// 主进程重绑成功后调用，更新「双击打开」的目标地址。
pub fn update_url(url: &str) {
    if let Some(context) = CONTEXT.get() {
        if let Ok(mut guard) = context.url.lock() {
            *guard = url.to_string();
        }
    }
}

unsafe fn run_message_loop() {
    let instance = unsafe { GetModuleHandleW(null()) };
    let class_name = wide("wormailTrayWindow");
    let window_name = wide("wormail");

    let mut class: WndClassExW = unsafe { std::mem::zeroed() };
    class.cb_size = std::mem::size_of::<WndClassExW>() as u32;
    class.wnd_proc = Some(wnd_proc);
    class.instance = instance;
    class.class_name = class_name.as_ptr();
    let atom = unsafe { RegisterClassExW(&class) };
    if atom == 0 {
        tracing::warn!("托盘窗口类注册失败，托盘图标不可用");
        return;
    }

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_name.as_ptr(),
            0, // 不可见窗口
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        tracing::warn!("托盘窗口创建失败，托盘图标不可用");
        return;
    }

    let mut data = unsafe { notify_data(hwnd) };
    data.flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.callback_message = WM_TRAY;
    data.icon = unsafe { load_icon(instance) };
    fill_wide(&mut data.tip, "wormail · 双击打开，右键菜单");

    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) } == 0 {
        tracing::warn!("添加托盘图标失败（资源管理器可能未运行）");
    } else {
        tracing::info!("托盘图标已添加：双击打开界面，右键切换绑定 / 重置密码 / 退出");
    }

    let mut msg: Msg = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let data = unsafe { notify_data(hwnd) };
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

unsafe fn notify_data(hwnd: Hwnd) -> NotifyIconDataW {
    let mut data: NotifyIconDataW = unsafe { std::mem::zeroed() };
    data.cb_size = std::mem::size_of::<NotifyIconDataW>() as u32;
    data.hwnd = hwnd;
    data.id = 1;
    data
}

unsafe extern "system" fn wnd_proc(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize {
    match message {
        WM_TRAY => {
            // 旧版回调约定：lParam 的低字是鼠标消息
            match (lparam as u32) & 0xFFFF {
                WM_LBUTTONDBLCLK => open_ui(),
                WM_RBUTTONUP => unsafe { show_menu(hwnd) },
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn base_url() -> String {
    CONTEXT
        .get()
        .and_then(|context| context.url.lock().ok().map(|guard| guard.clone()))
        .unwrap_or_else(|| "http://127.0.0.1:8765".to_string())
}

fn open_url(url: &str) {
    if let Err(err) = open::that(url) {
        tracing::warn!("打开浏览器失败（{err}）：{url}");
    }
}

fn open_ui() {
    open_url(&base_url());
}

/// 托盘里的「显示局域网二维码」：打开内置的扫码页面。
fn show_qr_page(hwnd: Hwnd) {
    let Some(context) = CONTEXT.get() else { return };
    if context.state.is_loopback() {
        // 仅本机时二维码没意义，先提示一下（页面里也有说明）
        let answer = unsafe {
            message_box(
                hwnd,
                "当前是「仅本机访问」，手机扫码打不开。\n\n先切换到「局域网可访问」吗？\n\
                 （切换后如果没有设置访问密码，会再提示一次风险）",
                "wormail · 手机访问",
                MB_OKCANCEL | MB_ICONINFORMATION,
            )
        };
        if answer != IDOK {
            open_url(&format!("{}/qr", base_url()));
            return;
        }
        switch_bind(hwnd, context, false);
    }
    open_url(&format!("{}/qr", base_url()));
}

unsafe fn show_menu(hwnd: Hwnd) {
    let Some(context) = CONTEXT.get() else {
        return;
    };
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return;
    }

    let loopback = context.state.is_loopback();
    let has_password = auth::password_is_set(&context.state);
    let open_item = wide("打开 wormail");
    let local_item = wide("仅本机访问（127.0.0.1）");
    let lan_item = wide("局域网可访问（0.0.0.0）");
    let qr_item = wide("显示局域网二维码…");
    let autostart_item = wide("开机自启动");
    let reset_item = wide("重置访问密码…");
    let quit_item = wide("退出");

    unsafe {
        AppendMenuW(menu, MF_STRING, ID_OPEN, open_item.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(
            menu,
            MF_STRING | if loopback { MF_CHECKED } else { 0 },
            ID_BIND_LOCAL,
            local_item.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING | if loopback { 0 } else { MF_CHECKED },
            ID_BIND_LAN,
            lan_item.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, ID_SHOW_QR, qr_item.as_ptr());
        AppendMenuW(
            menu,
            MF_STRING | if autostart::is_enabled() { MF_CHECKED } else { 0 },
            ID_AUTOSTART,
            autostart_item.as_ptr(),
        );
        AppendMenuW(
            menu,
            MF_STRING | if has_password { 0 } else { MF_GRAYED },
            ID_RESET_PASSWORD,
            reset_item.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, ID_QUIT, quit_item.as_ptr());

        let mut point = Point::default();
        GetCursorPos(&mut point);
        // 必须先置前，否则点菜单外面不会消失
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
        PostMessageW(hwnd, WM_NULL, 0, 0);

        match command as usize {
            ID_OPEN => open_ui(),
            ID_BIND_LOCAL => switch_bind(hwnd, context, true),
            ID_BIND_LAN => switch_bind(hwnd, context, false),
            ID_SHOW_QR => show_qr_page(hwnd),
            ID_AUTOSTART => toggle_autostart(hwnd),
            ID_RESET_PASSWORD => reset_password(hwnd, context),
            ID_QUIT => request_quit(hwnd, context),
            _ => {}
        }
    }
}

/// 切换监听地址；`local = true` 表示仅本机。
fn switch_bind(hwnd: Hwnd, context: &Arc<Context>, local: bool) {
    if local == context.state.is_loopback() {
        return;
    }
    let port = context
        .state
        .bind_string()
        .rsplit_once(':')
        .map(|(_, port)| port.to_string())
        .unwrap_or_else(|| "8765".to_string());
    let bind = if local {
        format!("127.0.0.1:{port}")
    } else {
        format!("0.0.0.0:{port}")
    };

    if !local && !auth::password_is_set(&context.state) {
        let answer = unsafe {
            message_box(
                hwnd,
                "切到局域网后，同一网段的任何设备都能直接打开 wormail，\n\
                 但目前还没有设置访问密码 —— 别人可以直接看到你的全部邮件。\n\n\
                 建议先在界面里设置访问密码再切换。\n\n仍要切换吗？",
                "wormail · 安全隐患",
                MB_OKCANCEL | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        };
        if answer != IDOK {
            return;
        }
    }

    let result = request_set_bind(context, bind);
    match result {
        Ok(url) => {
            let mut text = format!("已切换访问范围。\n\n当前地址：{url}");
            if !local {
                if let Some(ip) = config::lan_ip() {
                    text.push_str(&format!("\n手机/平板访问：http://{ip}:{port}"));
                }
                if !auth::password_is_set(&context.state) {
                    text.push_str("\n\n⚠ 还没有设置访问密码，请尽快在界面「设置 → 访问密码」里设置。");
                }
            }
            if context.state.bind_from_env {
                text.push_str(
                    "\n\n注意：当前绑定地址来自环境变量 WORMAIL_BIND，\n\
                     下次启动会以环境变量为准（本次切换只在本次运行有效）。",
                );
            }
            unsafe { message_box(hwnd, &text, "wormail", MB_OK | MB_ICONINFORMATION) };
        }
        Err(err) => {
            unsafe {
                message_box(
                    hwnd,
                    &format!("切换失败：{err}\n\n仍在使用原来的访问范围。"),
                    "wormail",
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }
}

fn reset_password(hwnd: Hwnd, context: &Arc<Context>) {
    let mut text = String::from(
        "确定要重置访问密码吗？\n\n\
         · 当前密码会被清除\n\
         · 所有设备（包括本机）都会退出登录\n\
         · 之后需要在界面里重新设置密码",
    );
    if !context.state.is_loopback() {
        text.push_str(
            "\n\n⚠ 当前已允许局域网访问：重置后会有一段时间完全没有密码保护，\n\
             建议重置完立刻设置新密码，或先从托盘切回「仅本机访问」。",
        );
    }
    let answer = unsafe {
        message_box(
            hwnd,
            &text,
            "wormail · 重置访问密码",
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    if answer != IDYES {
        return;
    }

    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    if context
        .requests
        .send(Request::ResetPassword { reply: reply_tx })
        .is_err()
    {
        unsafe {
            message_box(hwnd, "主进程已退出，无法重置。", "wormail", MB_OK | MB_ICONERROR);
        }
        return;
    }
    match reply_rx.recv_timeout(Duration::from_secs(8)) {
        Ok(Ok(())) => {
            unsafe {
                message_box(
                    hwnd,
                    "访问密码已重置。\n\n已打开界面，请设置新的访问密码。",
                    "wormail",
                    MB_OK | MB_ICONINFORMATION,
                )
            };
            open_ui();
        }
        Ok(Err(err)) => {
            unsafe {
                message_box(
                    hwnd,
                    &format!("重置失败：{err}"),
                    "wormail",
                    MB_OK | MB_ICONERROR,
                );
            }
        }
        Err(_) => {
            unsafe {
                message_box(hwnd, "重置超时，请稍后重试。", "wormail", MB_OK | MB_ICONERROR);
            }
        }
    }
}

/// 开机自启动开关：写/删当前用户的 Run 注册表项。
fn toggle_autostart(hwnd: Hwnd) {
    let enabled = autostart::is_enabled();
    let result = autostart::set(!enabled);
    match result {
        Ok(()) => {
            tracing::info!("开机自启动已{}", if enabled { "关闭" } else { "开启" });
            let text = if enabled {
                "已关闭开机自启动。"
            } else {
                "已开启开机自启动。\n\n下次登录 Windows 时会自动在后台启动 wormail（不会自动打开浏览器），\
                 右下角托盘里可以看到图标。"
            };
            unsafe { message_box(hwnd, text, "wormail", MB_OK | MB_ICONINFORMATION) };
        }
        Err(err) => {
            tracing::warn!("切换开机自启动失败: {err}");
            unsafe {
                message_box(
                    hwnd,
                    &format!("切换开机自启动失败：{err}"),
                    "wormail",
                    MB_OK | MB_ICONERROR,
                );
            }
        }
    }
}

fn request_set_bind(context: &Arc<Context>, bind: String) -> Result<String, String> {
    let (reply_tx, reply_rx) = std::sync::mpsc::channel();
    context
        .requests
        .send(Request::SetBind {
            bind,
            reply: reply_tx,
        })
        .map_err(|_| "主进程已退出".to_string())?;
    match reply_rx.recv_timeout(Duration::from_secs(10)) {
        Ok(result) => result,
        Err(_) => Err("等待切换超时".to_string()),
    }
}

unsafe fn request_quit(hwnd: Hwnd, context: &Arc<Context>) {
    if let Ok(mut guard) = context.quit.lock() {
        if let Some(sender) = guard.take() {
            let _ = sender.send(());
        }
    }
    let data = unsafe { notify_data(hwnd) };
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &data);
        PostQuitMessage(0);
    }
}

unsafe fn message_box(hwnd: Hwnd, text: &str, title: &str, flags: u32) -> i32 {
    let text = wide(text);
    let title = wide(title);
    unsafe { MessageBoxW(hwnd, text.as_ptr(), title.as_ptr(), flags) }
}

unsafe fn load_icon(instance: HInstance) -> HIcon {
    // 1) exe 里嵌入的图标（build.rs 用 winres 写入，资源 ID 1）
    let embedded = unsafe {
        LoadImageW(
            instance,
            1 as *const u16,
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTSIZE | LR_SHARED,
        )
    };
    if !embedded.is_null() {
        return embedded;
    }

    // 2) 编译期嵌进来的 .ico 字节
    const ICO: &[u8] = include_bytes!("../packaging/windows/wormail.ico");
    match best_ico_image(ICO, 32) {
        Some((bytes, len)) => unsafe {
            CreateIconFromResourceEx(bytes.as_ptr(), len, 1, 0x0003_0000, 0, 0, 0)
        },
        None => null_mut(),
    }
}

/// 从 ICO 文件里挑一个最接近 `prefer` 尺寸的图像（BMP 格式的条目）。
fn best_ico_image(ico: &'static [u8], prefer: u32) -> Option<(&'static [u8], u32)> {
    if ico.len() < 6 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut best: Option<(u32, &'static [u8], u32)> = None;
    for index in 0..count {
        let start = 6 + index * 16;
        if start + 16 > ico.len() {
            return None;
        }
        let width = if ico[start] == 0 {
            256
        } else {
            ico[start] as u32
        };
        let size = u32::from_le_bytes([
            ico[start + 8],
            ico[start + 9],
            ico[start + 10],
            ico[start + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            ico[start + 12],
            ico[start + 13],
            ico[start + 14],
            ico[start + 15],
        ]) as usize;
        if size == 0 || offset.saturating_add(size) > ico.len() {
            continue;
        }
        let distance = width.abs_diff(prefer);
        let data: &'static [u8] = &ico[offset..offset + size];
        if best.map(|(d, _, _)| distance < d).unwrap_or(true) {
            best = Some((distance, data, size as u32));
        }
    }
    best.map(|(_, data, len)| (data, len))
}

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn fill_wide(buffer: &mut [u16], text: &str) {
    for slot in buffer.iter_mut() {
        *slot = 0;
    }
    for (slot, unit) in buffer.iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ico_pixels_are_picked() {
        const ICO: &[u8] = include_bytes!("../packaging/windows/wormail.ico");
        let (bytes, len) = best_ico_image(ICO, 32).expect("ico 应包含可用图像");
        assert!(len > 0 && bytes.len() == len as usize);
    }

    #[test]
    fn ico_garbage_is_rejected() {
        assert!(best_ico_image(b"not an ico", 32).is_none());
    }
}
