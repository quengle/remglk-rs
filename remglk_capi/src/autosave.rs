/*

Glk library autosave: C API (quengle patch)
===========================================

glkunix_save_library_state and friends, for Bocfel's autosave_librarystate. See remglk's glkapi/autosave.rs.

Ownership: C holds one strong reference to each window/stream it got from a create call. Restoring closes the old
objects through that reference (as glk_window_close/glk_stream_close from C would), and hands the new ones out with
one leaked reference each, as glk_window_open/glk_stream_open_file would. The interpreter then finds them by rock.

*/

use std::ffi::c_void;
use std::ptr;

use remglk::glkapi::LibraryState;

use crate::common::*;
use crate::glkapi::*;

const LIBRARY_STATE_VERSION: u32 = 1;

#[no_mangle]
pub extern "C" fn glkunix_save_library_state(file: StreamPtr, omitstream: StreamPtr, _extra_state_func: *const c_void, _extra_state_rock: *const c_void) {
    let omit = from_ptr_opt(omitstream);
    let state = GLKAPI.lock().unwrap().autosave_library_state(omit.as_ref());
    drop(omit);
    let json = serde_json::to_vec(&state).unwrap();
    GlkApi::glk_put_buffer_stream(&mut lock!(from_ptr(file, "glkunix_save_library_state")), &json).unwrap();
}

#[no_mangle]
pub extern "C" fn glkunix_load_library_state(file: StreamPtr, _extra_state_func: *const c_void, _extra_state_rock: *const c_void) -> *mut LibraryState {
    let str = from_ptr(file, "glkunix_load_library_state");
    let mut data = vec![];
    let mut buf = [0u8; 8192];
    loop {
        let count = GlkApi::glk_get_buffer_stream(&mut lock!(str), &mut buf).unwrap() as usize;
        if count == 0 {
            break;
        }
        data.extend_from_slice(&buf[..count]);
    }
    match serde_json::from_slice::<LibraryState>(&data) {
        Ok(state) if state.version == LIBRARY_STATE_VERSION => Box::into_raw(Box::new(state)),
        _ => ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "C" fn glkunix_update_from_library_state(state: *mut LibraryState) -> u32 {
    if state.is_null() {
        return 0;
    }
    let state = unsafe {&*state};
    let mut glkapi = GLKAPI.lock().unwrap();

    // the resource map holds the blorb stream, which is about to be closed (rebuild sets a new one)
    let _ = glkapi.giblorb_unset_resource_map();

    // leaves one at a time: closing them collapses the pairs, and each close releases C's reference
    while let Some(win) = glkapi.autosave_any_leaf_window() {
        if glkapi.glk_window_close(reclaim(win, "glkunix_update_from_library_state")).is_err() {
            return 0;
        }
    }
    // window streams went with their windows; what's left was opened from C. only those the state recreates (rock != 0):
    // the rest stay with whoever opened them
    while let Some(str) = glkapi.autosave_any_stream() {
        if glkapi.glk_stream_close(reclaim(str, "glkunix_update_from_library_state")).is_err() {
            return 0;
        }
    }

    match glkapi.autosave_rebuild(state) {
        Ok(restored) => {
            for win in restored.windows {
                let _ = to_owned(win);
            }
            for str in restored.streams {
                let _ = to_owned(str);
            }
            1
        },
        Err(_) => 0,
    }
}

#[no_mangle]
pub extern "C" fn glkunix_library_state_free(state: *mut LibraryState) {
    if !state.is_null() {
        drop(unsafe {Box::from_raw(state)});
    }
}
