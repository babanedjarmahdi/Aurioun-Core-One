//! The few Win32 calls the desktop tool needs, declared directly (no binding crates).
#![allow(non_snake_case, dead_code, clippy::upper_case_acronyms)]

use std::ffi::c_void;

pub type HWND = isize;
pub type HDC = isize;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MouseInput {
    pub dx: i32,
    pub dy: i32,
    pub data: u32,
    pub flags: u32,
    pub time: u32,
    pub extra: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeybdInput {
    pub vk: u16,
    pub scan: u16,
    pub flags: u32,
    pub time: u32,
    pub extra: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union InputU {
    pub mi: MouseInput,
    pub ki: KeybdInput,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct INPUT {
    pub kind: u32,
    pub u: InputU,
}

#[repr(C)]
pub struct BITMAPINFOHEADER {
    pub size: u32,
    pub width: i32,
    pub height: i32,
    pub planes: u16,
    pub bit_count: u16,
    pub compression: u32,
    pub size_image: u32,
    pub x_ppm: i32,
    pub y_ppm: i32,
    pub clr_used: u32,
    pub clr_important: u32,
}

#[repr(C)]
pub struct SYSTEM_POWER_STATUS {
    pub ac_line: u8,
    pub battery_flag: u8,
    pub battery_percent: u8,
    pub system_status: u8,
    pub life_time: u32,
    pub full_life_time: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct FILETIME {
    pub low: u32,
    pub high: u32,
}

#[link(name = "user32")]
extern "system" {
    pub fn SetProcessDPIAware() -> i32;
    pub fn GetSystemMetrics(i: i32) -> i32;
    pub fn SetCursorPos(x: i32, y: i32) -> i32;
    pub fn GetCursorPos(p: *mut POINT) -> i32;
    pub fn SendInput(n: u32, inputs: *const INPUT, size: i32) -> u32;
    pub fn EnumWindows(cb: extern "system" fn(HWND, isize) -> i32, lparam: isize) -> i32;
    pub fn GetWindowTextW(h: HWND, buf: *mut u16, max: i32) -> i32;
    pub fn IsWindowVisible(h: HWND) -> i32;
    pub fn IsIconic(h: HWND) -> i32;
    pub fn ShowWindow(h: HWND, cmd: i32) -> i32;
    pub fn SetForegroundWindow(h: HWND) -> i32;
    pub fn GetForegroundWindow() -> HWND;
    pub fn GetWindowRect(h: HWND, r: *mut RECT) -> i32;
    pub fn GetDC(h: HWND) -> HDC;
    pub fn ReleaseDC(h: HWND, dc: HDC) -> i32;
    pub fn VkKeyScanW(c: u16) -> i16;
    pub fn LockWorkStation() -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    pub fn CreateCompatibleDC(dc: HDC) -> HDC;
    pub fn CreateCompatibleBitmap(dc: HDC, w: i32, h: i32) -> isize;
    pub fn SelectObject(dc: HDC, obj: isize) -> isize;
    pub fn BitBlt(dst: HDC, x: i32, y: i32, w: i32, h: i32, src: HDC, sx: i32, sy: i32, rop: u32) -> i32;
    pub fn GetDIBits(dc: HDC, bmp: isize, start: u32, lines: u32, bits: *mut c_void, info: *mut BITMAPINFOHEADER, usage: u32) -> i32;
    pub fn DeleteObject(obj: isize) -> i32;
    pub fn DeleteDC(dc: HDC) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    pub fn GetSystemPowerStatus(s: *mut SYSTEM_POWER_STATUS) -> i32;
    pub fn GetSystemTimes(idle: *mut FILETIME, kernel: *mut FILETIME, user: *mut FILETIME) -> i32;
}

pub const SM_XVIRTUALSCREEN: i32 = 76;
pub const SM_YVIRTUALSCREEN: i32 = 77;
pub const SM_CXVIRTUALSCREEN: i32 = 78;
pub const SM_CYVIRTUALSCREEN: i32 = 79;
pub const SM_CXSCREEN: i32 = 0;
pub const SM_CYSCREEN: i32 = 1;
pub const SRCCOPY: u32 = 0x00CC_0020;
pub const CAPTUREBLT: u32 = 0x4000_0000;
