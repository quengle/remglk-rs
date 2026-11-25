/*

Emglken system
==============

Copyright (c) 2025 Dannii Willis
MIT licenced
https://github.com/curiousdannii/remglk-rs

*/

use std::collections::HashMap;
use std::mem::MaybeUninit;
use std::path::PathBuf;
use std::slice;
use std::sync::LazyLock;
use std::time::SystemTime;

use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::*;
use remglk::GlkSystem;
use glkapi::protocol::{Event, Update};

extern "C" {
    fn emglken_buffer_canon_decompose(buffer_ptr: *mut u32, buffer_len: usize, initlen: usize) -> usize;
    fn emglken_buffer_canon_normalize(buffer_ptr: *mut u32, buffer_len: usize, initlen: usize) -> usize;
    fn emglken_buffer_to_lower_case(buffer_ptr: *mut u32, buffer_len: usize, initlen: usize) -> usize;
    fn emglken_buffer_to_title_case(buffer_ptr: *mut u32, buffer_len: usize, initlen: usize, lowerrest: bool) -> usize;
    fn emglken_buffer_to_upper_case(buffer_ptr: *mut u32, buffer_len: usize, initlen: usize) -> usize;
    fn emglken_file_delete(path_ptr: *const u8, path_len: usize);
    fn emglken_file_delete_sync(path_ptr: *const u8, path_len: usize);
    fn emglken_file_exists(path_ptr: *const u8, path_len: usize) -> bool;
    fn emglken_file_flush();
    fn emglken_file_flush_sync();
    fn emglken_file_read(path_ptr: *const u8, path_len: usize, buffer: *mut EmglkenBuffer) -> bool;
    fn emglken_file_write_buffer(path_ptr: *const u8, path_len: usize, buf_ptr: *const u8, buf_len: usize);
    fn emglken_get_dirs(buffer: *mut EmglkenBuffer);
    fn emglken_get_glkote_event(buffer: *mut EmglkenBuffer);
    fn emglken_get_local_tz() -> i32;
    fn emglken_send_glkote_update(update_ptr: *const u8, update_len: usize);
    fn emglken_set_storyfile_dir(path_ptr: *const u8, path_len: usize, buffer: *mut EmglkenBuffer);
    fn emglken_quengle_image(id: u32, buf_ptr: *const u8, buf_len: usize);
    fn emglken_quengle_sound(id: u32, buf_ptr: *const u8, buf_len: usize);
    fn emglken_quengle_overlay(op: u32, id: u32, left: u32, top: u32, right: u32, bottom: u32);
    fn emglken_quengle_video_data(id: u32, buf_ptr: *const u8, buf_len: usize);
    fn emglken_quengle_video_busy() -> u32;
    fn emglken_quengle_overlay_text(args: *const u32, text_ptr: *const u8, text_len: usize);
    fn emglken_quengle_resource(file_ptr: *const u8, file_len: usize, name_ptr: *const u8, name_len: usize, buffer: *mut EmglkenBuffer) -> bool;
}

/** quengle: one resource out of a hugo resourcefile, read in place by the display (Dialog.quengle_resource).
    returns a malloc'd buffer the caller frees, or null */
#[no_mangle]
pub extern "C" fn quengle_resource_read(file: *const std::ffi::c_char, name: *const std::ffi::c_char, len: *mut u32) -> *mut u8 {
    let file = unsafe {std::ffi::CStr::from_ptr(file)}.to_bytes();
    let name = unsafe {std::ffi::CStr::from_ptr(name)}.to_bytes();
    let mut buf: MaybeUninit<EmglkenBuffer> = MaybeUninit::uninit();
    if unsafe {emglken_quengle_resource(file.as_ptr(), file.len(), name.as_ptr(), name.len(), buf.as_mut_ptr())} {
        let buf = unsafe {buf.assume_init()};
        unsafe {*len = buf.len as u32};
        buf.ptr
    }
    else {
        std::ptr::null_mut()
    }
}

/** quengle: text hugo prints into a floating window (glk has none), for the display to draw. window rect
    (0-10000), its size in cells, then the run's column, row, colours and font */
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn quengle_overlay_text(left: u32, top: u32, right: u32, bottom: u32, cols: u32, rows: u32,
        col: u32, row: u32, fg: u32, bg: u32, font: u32, text: *const u8, len: u32) {
    let args = [left, top, right, bottom, cols, rows, col, row, fg, bg, font];
    unsafe {emglken_quengle_overlay_text(args.as_ptr(), text, len as usize)};
}

/** quengle: a hugo video clip's bytes, for the display (Dialog.quengle_video_data) */
#[no_mangle]
pub extern "C" fn quengle_video_data(id: u32, buf: *const u8, len: u32) {
    unsafe {emglken_quengle_video_data(id, buf, len as usize)};
}

/** quengle: 1 while the display is still playing a video (hugo waits for non-background clips) */
#[no_mangle]
pub extern "C" fn quengle_video_busy() -> u32 {
    unsafe {emglken_quengle_video_busy()}
}

/** quengle: hugo's pictures in arbitrary windows, laid over the game by the display (see quengle-heglk.c).
    straight through to Dialog.quengle_overlay */
#[no_mangle]
pub extern "C" fn quengle_overlay(op: u32, id: u32, left: u32, top: u32, right: u32, bottom: u32) {
    unsafe {emglken_quengle_overlay(op, id, left, top, right, bottom)};
}

/** quengle: a sound from outside any blorb (hugo), like quengle_add_image. returns its sound number */
#[no_mangle]
pub extern "C" fn quengle_add_sound(buf: *const u8, len: u32) -> u32 {
    let data = unsafe {slice::from_raw_parts(buf, len as usize)};
    let id = GLKAPI.lock().unwrap().quengle_add_sound(data);
    unsafe {emglken_quengle_sound(id, buf, len as usize)};
    id
}

/** quengle: a picture from outside any blorb (hugo's resource files). returns its image number, 0 if it isn't a
    png/jpeg. the display gets the bytes under that number */
#[no_mangle]
pub extern "C" fn quengle_add_image(buf: *const u8, len: u32) -> u32 {
    let data = unsafe {slice::from_raw_parts(buf, len as usize)};
    match GLKAPI.lock().unwrap().quengle_add_image(data) {
        Some(id) => {
            unsafe {emglken_quengle_image(id, buf, len as usize)};
            id
        },
        None => 0,
    }
}

pub type GlkApi = glkapi::GlkApi<EmglkenSystem>;

pub static GLKAPI: LazyLock<Mutex<GlkApi>> = LazyLock::new(|| {
    Mutex::new(GlkApi::new(EmglkenSystem::default()))
});

#[derive(Default)]
pub struct EmglkenSystem {
    cache: HashMap<String, Box<[u8]>>,
}

impl GlkSystem for EmglkenSystem {
    fn file_delete(&mut self, path: &str) {
        self.cache.remove(path);
        unsafe {emglken_file_delete(path.as_ptr(), path.len())};
    }

    fn file_delete_sync(&mut self, path: &str) {
        unsafe {emglken_file_delete_sync(path.as_ptr(), path.len())};
    }

    fn file_exists(&mut self, path: &str) -> bool {
        self.cache.contains_key(path) || {
            unsafe {emglken_file_exists(path.as_ptr(), path.len())}
        }
    }

    fn file_read(&mut self, path: &str) -> Option<Box<[u8]>> {
        // Check the cache first
        if let Some(buf) = self.cache.get(path) {
            Some(buf.clone())
        }
        else {
            let mut buf: MaybeUninit<EmglkenBuffer> = MaybeUninit::uninit();
            let result = unsafe {emglken_file_read(path.as_ptr(), path.len(), buf.as_mut_ptr())};
            if result {
                return Some(buffer_to_boxed_slice(buf));
            }
            None
        }
    }

    fn file_write_buffer(&mut self, path: &str, buf: Box<[u8]>) {
        self.cache.insert(path.to_string(), buf);
    }

    fn get_glkote_event(&mut self) -> Option<Event> {
        let mut buf: MaybeUninit<EmglkenBuffer> = MaybeUninit::uninit();
        unsafe {emglken_get_glkote_event(buf.as_mut_ptr())};
        Some(buffer_to_protocol_struct(buf))
    }

    #[inline(always)]
    fn send_glkote_update(&mut self, update: Update, sync: bool) {
        // Flush files
        for (path, buf) in &self.cache {
            unsafe {emglken_file_write_buffer(path.as_ptr(), path.len(), buf.as_ptr(), buf.len())};
        }
        // Signal we've written all the files
        if sync {
            unsafe {emglken_file_flush_sync()};
        }
        else {
            unsafe {emglken_file_flush()};
        }
        self.cache.clear();
        self.cache.shrink_to(4);

        // Send the update
        let json = update_to_string(&update);
        unsafe {emglken_send_glkote_update(json.as_ptr(), json.len())};
    }

    fn buffer_canon_decompose(buf: &mut [u32], initlen: usize) -> usize {
        unsafe {emglken_buffer_canon_decompose(buf.as_mut_ptr(), buf.len(), initlen)}
    }

    fn buffer_canon_normalize(buf: &mut [u32], initlen: usize) -> usize {
        unsafe {emglken_buffer_canon_normalize(buf.as_mut_ptr(), buf.len(), initlen)}
    }

    fn buffer_to_lower_case(buf: &mut [u32], initlen: usize) -> usize {
        unsafe {emglken_buffer_to_lower_case(buf.as_mut_ptr(), buf.len(), initlen)}
    }

    fn buffer_to_title_case(buf: &mut [u32], initlen: usize, lowerrest: bool) -> usize {
        unsafe {emglken_buffer_to_title_case(buf.as_mut_ptr(), buf.len(), initlen, lowerrest)}
    }

    fn buffer_to_upper_case(buf: &mut [u32], initlen: usize) -> usize {
        unsafe {emglken_buffer_to_upper_case(buf.as_mut_ptr(), buf.len(), initlen)}
    }

    fn get_directories() -> Directories {
        let mut buf: MaybeUninit<EmglkenBuffer> = MaybeUninit::uninit();
        unsafe {emglken_get_dirs(buf.as_mut_ptr())};
        let dirs: EmglkenDirectories = buffer_to_protocol_struct(buf);
        Directories {
            storyfile: PathBuf::from(dirs.storyfile),
            system_cwd: PathBuf::from(dirs.system_cwd),
            temp: PathBuf::from(dirs.temp),
            working: PathBuf::from(dirs.working),
        }
    }

    fn get_local_tz() -> TimeZone {
        let offset = Offset::from_seconds(unsafe {emglken_get_local_tz()}).unwrap();
        TimeZone::fixed(offset)
    }

    fn get_now() -> Timestamp {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap();
        Timestamp::new(now.as_secs() as i64, now.subsec_nanos() as i32).unwrap()
    }

    fn set_base_file(dirs: &mut Directories, path: String) {
        let mut path = PathBuf::from(path);
        path.pop();
        let path = path.to_str().unwrap();
        let mut buf: MaybeUninit<EmglkenBuffer> = MaybeUninit::uninit();
        unsafe {emglken_set_storyfile_dir(path.as_ptr(), path.len(), buf.as_mut_ptr())};
        let emglken_dirs: EmglkenSetBaseFileDirectories = buffer_to_protocol_struct(buf);
        if let Some(path) = emglken_dirs.storyfile {
            dirs.storyfile = PathBuf::from(path);
        }
        if let Some(path) = emglken_dirs.working {
            dirs.working = PathBuf::from(path);
        }
    }
}

#[repr(C)]
pub struct EmglkenBuffer {
    pub ptr: *mut u8,
    pub len: usize,
}

#[derive(Deserialize)]
struct EmglkenDirectories {
    pub storyfile: String,
    pub system_cwd: String,
    pub temp: String,
    pub working: String,
}

#[derive(Deserialize)]
struct EmglkenSetBaseFileDirectories {
    pub storyfile: Option<String>,
    pub working: Option<String>,
}

fn buffer_to_boxed_slice(buffer: MaybeUninit<EmglkenBuffer>) -> Box<[u8]> {
    let buffer = unsafe {buffer.assume_init()};
    unsafe {Box::from_raw(slice::from_raw_parts_mut(buffer.ptr, buffer.len))}
}

fn buffer_to_protocol_struct<T: DeserializeOwned>(buffer: MaybeUninit<EmglkenBuffer>) -> T {
    let data = buffer_to_boxed_slice(buffer);
    serde_json::from_slice(&data).unwrap()
}

#[inline(never)]
fn update_to_string(update: &Update) -> String {
    serde_json::to_string(&update).unwrap()
}